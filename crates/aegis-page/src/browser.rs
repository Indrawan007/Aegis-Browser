//! The browser side: starts the process of a page and answers its requests.
//!
//! This is the only part with access to the network. It decides what a page may
//! load, and expects that the process of the page can be hostile.

use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::pin::pin;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::{Duration, Instant};

use aegis_browser::{BrowserError, BrowserNetwork, BrowserRequest};
use aegis_compositor::{MAX_RASTER_DIMENSION, RasterImage};
use aegis_core::{
    BlockReason, CredentialMode, FetchMode, FetchRequest, FetchResponse, Origin, RedirectMode,
    RequestMethod, ResourceType, Site, Url,
};
use aegis_ipc::page::{BrowserToPage, FileKind, LoadError, MAX_UPLOAD_BYTES, PageToBrowser, PageView};
use aegis_ipc::{Channel, IpcError, PROTOCOL_VERSION};
use aegis_network::NetworkResponse;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::{timeout, timeout_at};

use crate::{NO_SANDBOX_ARG, PAGE_PROCESS_ARG, PageError, Session, SessionOptions, site_of};

/// Maximum number of scripts and stylesheets fetched for one page.
const MAX_SUBRESOURCES: usize = 64;
/// Maximum number of modules fetched for one page.
const MAX_MODULES: usize = 256;
/// Maximum number of different images fetched for one page.
const MAX_IMAGES: usize = 256;
/// Requests that scripts of one page can make with `fetch` and
/// `XMLHttpRequest`.
const MAX_FETCHES: usize = 64;
/// Bytes of all responses to them together.
const MAX_FETCH_BYTES: usize = 64 * 1024 * 1024;
/// Time that the page can wait for them in total, so that a server that never
/// answers leaves some for the stylesheets and images.
const MAX_FETCH_TIME: Duration = Duration::from_secs(15);
/// Requests that run at the same time.
const MAX_DOWNLOADS: usize = 24;
/// Those of them that start at the same host.
const MAX_DOWNLOADS_PER_HOST: usize = 6;
/// Requests that the page did not wait for yet. It never has that many.
const MAX_PENDING: usize = 1024;
/// Bytes of all bodies that wait for the page or for a server.
const MAX_HELD_BYTES: usize = 256 * 1024 * 1024;
/// Bytes of console output and warnings that are kept.
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
/// What one line takes besides its text.
const LINE_BYTES: usize = 64;

/// Stops one page from another thread, also while the page is loading or a script
/// runs without end.
#[derive(Clone, Debug)]
pub struct Stopper(Arc<StopState>);

#[derive(Debug)]
struct StopState {
    /// It has no permits, and is closed when the page has to stop.
    signal: Semaphore,
    process: Mutex<Option<Child>>,
}

impl Default for Stopper {
    fn default() -> Self {
        Self(Arc::new(StopState {
            signal: Semaphore::new(0),
            process: Mutex::new(None),
        }))
    }
}

impl Stopper {
    /// End the process of the page and its requests. A page that did not start yet
    /// never does.
    pub fn stop(&self) {
        // First, so that no process starts afterwards.
        self.0.signal.close();
        self.end_process();
    }

    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.0.signal.is_closed()
    }

    fn end_process(&self) {
        let process = self.process().take();
        if let Some(mut process) = process {
            // It can have ended already.
            let _ = process.kill();
            let _ = process.wait();
        }
    }

    fn process(&self) -> std::sync::MutexGuard<'_, Option<Child>> {
        self.0.process.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait for something, but no longer than until the page has to stop.
    async fn unless_stopped<T>(&self, work: impl Future<Output = T>) -> Result<T, PageError> {
        let mut work = pin!(work);
        let mut stopped = pin!(self.0.signal.acquire());
        std::future::poll_fn(|context| {
            if stopped.as_mut().poll(context).is_ready() {
                return Poll::Ready(Err(PageError::Stopped));
            }
            work.as_mut().poll(context).map(Ok)
        })
        .await
    }
}

/// The process that renders the page. It ends with this value.
pub(crate) struct PageProcess {
    stopper: Stopper,
    pub(crate) channel: Channel<BufReader<ChildStdout>, ChildStdin>,
}

impl PageProcess {
    /// Start the process and wait until its sandbox is closed.
    pub(crate) fn start(options: &SessionOptions, stopper: &Stopper) -> Result<Self, PageError> {
        let is_debug = cfg!(debug_assertions);
        if !options.sandbox && !is_debug {
            let reason = "release builds do not run without it";
            return Err(PageError::Sandbox(reason.into()));
        }
        let mut command = Command::new(&options.page_program);
        command.arg(PAGE_PROCESS_ARG);
        if !options.sandbox {
            command.arg(NO_SANDBOX_ARG);
        }
        // A page could write control sequences to the terminal.
        let errors = if is_debug {
            Stdio::inherit()
        } else {
            Stdio::null()
        };
        let mut place = stopper.process();
        if stopper.is_stopped() {
            return Err(PageError::Stopped);
        }
        let mut child = command
            // It can hold secrets, such as access tokens.
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(errors)
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            unreachable!("both are pipes");
        };
        *place = Some(child);
        drop(place);
        let mut process = Self {
            stopper: stopper.clone(),
            channel: Channel::new(BufReader::new(output), input),
        };
        match process.channel.receive(|_| 0)?.0 {
            PageToBrowser::Ready { version } if version == PROTOCOL_VERSION => Ok(process),
            PageToBrowser::NoSandbox(reason) => Err(PageError::Sandbox(reason)),
            _ => Err(PageError::Protocol),
        }
    }
}

impl Drop for PageProcess {
    fn drop(&mut self) {
        self.stopper.end_process();
    }
}

/// What the process of a page returned. All of it is untrusted.
#[derive(Debug)]
pub(crate) struct RenderedPage {
    pub(crate) image: RasterImage,
    pub(crate) view: PageView,
    pub(crate) console: Vec<String>,
    pub(crate) warnings: Vec<String>,
}

/// Answer the requests of a page until it is rendered.
pub(crate) fn serve_page<R: Read, W: Write>(
    channel: &mut Channel<R, W>,
    loader: &mut PageLoader,
) -> Result<RenderedPage, PageError> {
    let mut console = Vec::new();
    let mut warnings = Vec::new();
    let mut text_left = MAX_TEXT_BYTES;
    let mut keep = |lines: &mut Vec<String>, line: String| {
        if let Some(left) = text_left.checked_sub(line.len() + LINE_BYTES) {
            text_left = left;
            lines.push(line);
        }
    };
    loop {
        let (message, payload) = channel.receive(max_payload)?;
        match message {
            PageToBrowser::Load { id, url, kind } => loader.load(id, url, kind)?,
            PageToBrowser::Fetch { id, request } => {
                let body = payload;
                loader.fetch(id, FetchRequest { body, ..request })?;
            }
            PageToBrowser::Wait(id) => send_answer(channel, loader.wait(id)?)?,
            PageToBrowser::Console(line) => {
                keep(&mut console, line);
            }
            PageToBrowser::Warning(line) => {
                keep(&mut warnings, line);
            }
            PageToBrowser::Rendered {
                width,
                height,
                view,
            } => {
                let image = RasterImage::from_rgba8(width, height, &payload)
                    .filter(|_| width.max(height) <= MAX_RASTER_DIMENSION)
                    .ok_or(PageError::Protocol)?;
                return Ok(RenderedPage {
                    image,
                    view,
                    console,
                    warnings,
                });
            }
            PageToBrowser::Failed(reason) => return Err(PageError::Page(reason)),
            PageToBrowser::Ready { .. }
            | PageToBrowser::NoSandbox(_)
            | PageToBrowser::Link(_) => {
                return Err(PageError::Protocol);
            }
        }
    }
}

fn send_answer<R: Read, W: Write>(
    channel: &mut Channel<R, W>,
    answer: Result<Loaded, LoadError>,
) -> Result<(), IpcError> {
    let sent = match answer {
        Ok(loaded) => channel.send(&loaded.message, &loaded.body),
        Err(error) => channel.send(&BrowserToPage::Failed(error), &[]),
    };
    match sent {
        // Such as a response with extremely long headers.
        Err(error @ IpcError::FrameTooLarge { .. }) => {
            channel.send(&BrowserToPage::Failed(LoadError::new(error)), &[])
        }
        sent => sent,
    }
}

/// Bytes that may follow a message of a page.
fn max_payload(message: &PageToBrowser) -> u64 {
    match message {
        PageToBrowser::Rendered { .. } => 4 * u64::from(MAX_RASTER_DIMENSION).pow(2),
        PageToBrowser::Fetch { .. } => MAX_UPLOAD_BYTES,
        _ => 0,
    }
}

/// The network, as one page may use it.
#[derive(Clone)]
struct PageNetwork {
    network: Arc<BrowserNetwork>,
    top_level_site: Site,
    origin: Origin,
}

type Answer = Result<(BrowserToPage, Vec<u8>), LoadError>;

impl PageNetwork {
    async fn load(self, url: Url, kind: FileKind) -> Answer {
        let resource_type = match kind {
            FileKind::Script => ResourceType::Script,
            FileKind::Stylesheet => ResourceType::Stylesheet,
            FileKind::Image => ResourceType::Image,
            FileKind::Module => return self.load_module(url, false).await,
            FileKind::JsonModule => return self.load_module(url, true).await,
        };
        let request = BrowserRequest {
            top_level_site: self.top_level_site,
            initiator: self.origin,
            url,
            method: RequestMethod::Get,
            resource_type,
            is_user_initiated: false,
            is_top_level_navigation: false,
            credentials: CredentialMode::Include,
            headers: Vec::new(),
            body: Vec::new(),
        };
        let response = self.network.fetch(request).await.map_err(load_error)?;
        check_status(response.status)?;
        Ok((BrowserToPage::Loaded { url: response.url }, response.body))
    }

    /// Scripts can read what a module exports, and with JSON the whole file. So
    /// other origins must agree.
    async fn load_module(self, url: Url, is_json: bool) -> Answer {
        let request = FetchRequest {
            url: url.clone(),
            method: "GET".into(),
            headers: Vec::new(),
            body: Vec::new(),
            mode: FetchMode::Cors,
            credentials: CredentialMode::SameOrigin,
            redirect: RedirectMode::Follow,
        };
        let response = self.send_for_script(request, ResourceType::Script).await?;
        check_status(response.status)?;
        let content_type = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or("", |(_, value)| value.as_str());
        if !is_module_type(content_type, is_json) {
            let reason = format!("wrong content type `{content_type}`");
            return Err(LoadError::new(reason));
        }
        let url = response.url.unwrap_or(url);
        Ok((BrowserToPage::Loaded { url }, response.body))
    }

    /// Send a request of a script. `_memory` is for its body.
    async fn fetch(self, request: FetchRequest, _memory: OwnedSemaphorePermit) -> Answer {
        let mut response = self.send_for_script(request, ResourceType::Fetch).await?;
        let body = std::mem::take(&mut response.body);
        Ok((BrowserToPage::Fetched(response), body))
    }

    /// Send a request whose response scripts can read.
    async fn send_for_script(
        &self,
        request: FetchRequest,
        resource_type: ResourceType,
    ) -> Result<FetchResponse, LoadError> {
        self.network
            .fetch_for_script(&self.top_level_site, &self.origin, resource_type, request)
            .await
            .map_err(load_error)
    }
}

fn load_error(error: BrowserError) -> LoadError {
    LoadError {
        reason: error.to_string(),
        is_tracker: matches!(error, BrowserError::Blocked(BlockReason::Tracker)),
    }
}

fn check_status(status: u16) -> Result<(), LoadError> {
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(LoadError::new(format!("HTTP {status}")))
    }
}

/// An answer that is ready for the page.
#[derive(Debug)]
struct Loaded {
    message: BrowserToPage,
    body: Vec<u8>,
    _memory: OwnedSemaphorePermit,
}

/// A request that the page did not wait for yet.
enum Pending {
    File(JoinHandle<Result<Loaded, LoadError>>),
    Fetch(JoinHandle<Result<Loaded, LoadError>>),
    /// It was never sent.
    Refused(LoadError),
}

/// Loads what a page asks for, several files at the same time. Every request
/// goes through the browser policy layer.
pub(crate) struct PageLoader {
    /// Has its own thread, so that requests go on while the page works.
    runtime: Arc<tokio::runtime::Runtime>,
    stopper: Stopper,
    page: PageNetwork,
    deadline: Instant,
    pending: HashMap<u32, Pending>,
    downloads: Arc<Semaphore>,
    downloads_per_host: HashMap<String, Arc<Semaphore>>,
    /// One permit for each byte.
    memory: Arc<Semaphore>,
    subresources_left: usize,
    modules_left: usize,
    images_left: usize,
    fetches_left: usize,
    fetch_bytes_left: usize,
    fetch_time_left: Duration,
}

impl Drop for PageLoader {
    fn drop(&mut self) {
        for pending in self.pending.values() {
            if let Pending::File(task) | Pending::Fetch(task) = pending {
                task.abort();
            }
        }
    }
}

impl PageLoader {
    pub(crate) fn new(session: &Session, url: &Url, stopper: &Stopper) -> Result<Self, PageError> {
        Ok(Self {
            runtime: Arc::clone(&session.runtime),
            stopper: stopper.clone(),
            page: PageNetwork {
                network: Arc::clone(&session.network),
                top_level_site: site_of(url)?,
                origin: Origin::from_url(url),
            },
            deadline: Instant::now() + session.options.network_budget,
            pending: HashMap::new(),
            downloads: Arc::new(Semaphore::new(MAX_DOWNLOADS)),
            downloads_per_host: HashMap::new(),
            memory: Arc::new(Semaphore::new(MAX_HELD_BYTES)),
            subresources_left: MAX_SUBRESOURCES,
            modules_left: MAX_MODULES,
            images_left: MAX_IMAGES,
            fetches_left: MAX_FETCHES,
            fetch_bytes_left: MAX_FETCH_BYTES,
            fetch_time_left: MAX_FETCH_TIME,
        })
    }

    /// Load the document and make its final address the page's first party.
    pub(crate) fn navigate(&mut self, url: &Url) -> Result<NetworkResponse, PageError> {
        let request = BrowserRequest::document_get(self.page.top_level_site.clone(), url.clone());
        let deadline = self.deadline.into();
        let response = self
            .runtime
            .block_on(self.stopper.unless_stopped(async {
                timeout_at(deadline, self.page.network.fetch(request)).await
            }))?
            .map_err(|_| PageError::Timeout)??;
        self.page.top_level_site = site_of(&response.url)?;
        self.page.origin = Origin::from_url(&response.url);
        Ok(response)
    }

    /// Start to load a file.
    fn load(&mut self, id: u32, url: Url, kind: FileKind) -> Result<(), PageError> {
        let (left, max, name) = match kind {
            FileKind::Script | FileKind::Stylesheet => (
                &mut self.subresources_left,
                MAX_SUBRESOURCES,
                "subresources",
            ),
            FileKind::Image => (&mut self.images_left, MAX_IMAGES, "images"),
            FileKind::Module | FileKind::JsonModule => {
                (&mut self.modules_left, MAX_MODULES, "modules")
            }
        };
        let pending = if let Some(rest) = left.checked_sub(1) {
            *left = rest;
            let host = self.host(&url);
            let work = self.page.clone().load(url, kind);
            Pending::File(self.spawn(host, work))
        } else {
            Pending::Refused(LoadError::new(format!("page exceeds {max} {name}")))
        };
        self.add(id, pending)
    }

    /// Start a request of a script.
    fn fetch(&mut self, id: u32, request: FetchRequest) -> Result<(), PageError> {
        let pending = if let Some(rest) = self.fetches_left.checked_sub(1) {
            self.fetches_left = rest;
            match reserve(&self.memory, &request.body) {
                Ok(memory) => {
                    let host = self.host(&request.url);
                    let work = self.page.clone().fetch(request, memory);
                    Pending::Fetch(self.spawn(host, work))
                }
                Err(error) => Pending::Refused(error),
            }
        } else {
            Pending::Refused(LoadError::new(format!(
                "page exceeds {MAX_FETCHES} requests"
            )))
        };
        self.add(id, pending)
    }

    fn add(&mut self, id: u32, pending: Pending) -> Result<(), PageError> {
        if self.pending.len() >= MAX_PENDING || self.pending.insert(id, pending).is_some() {
            return Err(PageError::Protocol);
        }
        Ok(())
    }

    /// Permits for requests to the host of an address.
    fn host(&mut self, url: &Url) -> Arc<Semaphore> {
        let host = url.host_str().unwrap_or_default().to_owned();
        let permits = self
            .downloads_per_host
            .entry(host)
            .or_insert_with(|| Arc::new(Semaphore::new(MAX_DOWNLOADS_PER_HOST)));
        Arc::clone(permits)
    }

    /// Run a request as soon as there is a place for it.
    fn spawn(
        &self,
        host: Arc<Semaphore>,
        work: impl Future<Output = Answer> + Send + 'static,
    ) -> JoinHandle<Result<Loaded, LoadError>> {
        let downloads = Arc::clone(&self.downloads);
        let memory = Arc::clone(&self.memory);
        let deadline = self.deadline.into();
        self.runtime.spawn(async move {
            let answer = timeout_at(deadline, async {
                // In this order: a request that waits for its host must not take
                // the place of one to another host.
                let _host = host.acquire().await;
                let _download = downloads.acquire().await;
                work.await
            });
            let (message, body) = answer
                .await
                .map_err(|_| LoadError::new(PageError::Timeout))??;
            let memory = reserve(&memory, &body)?;
            Ok(Loaded {
                message,
                body,
                _memory: memory,
            })
        })
    }

    /// Wait for the answer to a request.
    fn wait(&mut self, id: u32) -> Result<Result<Loaded, LoadError>, PageError> {
        let pending = self.pending.remove(&id).ok_or(PageError::Protocol)?;
        let mut task = match pending {
            Pending::Refused(error) => return Ok(Err(error)),
            Pending::File(task) => {
                let result = self.runtime.block_on(self.stopper.unless_stopped(task))?;
                return Ok(result.unwrap_or_else(|error| Err(LoadError::new(error))));
            }
            Pending::Fetch(task) => task,
        };
        let start = Instant::now();
        let time = self.fetch_time_left;
        let result = self
            .runtime
            .block_on(
                self.stopper
                    .unless_stopped(async { timeout(time, &mut task).await }),
            )?;
        self.fetch_time_left = time.saturating_sub(start.elapsed());
        let Ok(result) = result else {
            task.abort();
            let reason = "the time for requests of scripts is used up";
            return Ok(Err(LoadError::new(reason)));
        };
        let loaded = match result {
            Ok(Ok(loaded)) => loaded,
            Ok(Err(error)) => return Ok(Err(error)),
            Err(error) => return Ok(Err(LoadError::new(error))),
        };
        let Some(left) = self.fetch_bytes_left.checked_sub(loaded.body.len()) else {
            let reason = format!("responses exceed {MAX_FETCH_BYTES} bytes");
            return Ok(Err(LoadError::new(reason)));
        };
        self.fetch_bytes_left = left;
        Ok(Ok(loaded))
    }
}

/// Take a part of the memory for a body.
fn reserve(memory: &Arc<Semaphore>, body: &[u8]) -> Result<OwnedSemaphorePermit, LoadError> {
    u32::try_from(body.len())
        .ok()
        .and_then(|bytes| Arc::clone(memory).try_acquire_many_owned(bytes).ok())
        .ok_or_else(|| LoadError::new(format!("the page holds more than {MAX_HELD_BYTES} bytes")))
}

/// Whether a module may have this content type. Otherwise a page could run files
/// that are not meant to be scripts.
fn is_module_type(content_type: &str, is_json: bool) -> bool {
    let mime = content_type.split(';').next().unwrap_or_default();
    let mime = mime.trim().to_ascii_lowercase();
    if is_json {
        return matches!(mime.as_str(), "application/json" | "text/json")
            || mime.ends_with("+json");
    }
    matches!(
        mime.as_str(),
        "text/javascript"
            | "application/javascript"
            | "application/x-javascript"
            | "text/ecmascript"
            | "application/ecmascript"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Let a hostile page process send these messages, and return the answers.
    fn answers(
        messages: &[(PageToBrowser, &[u8])],
    ) -> (Vec<BrowserToPage>, Result<RenderedPage, PageError>) {
        let mut sent = Vec::new();
        let mut page = Channel::new(std::io::empty(), &mut sent);
        for (message, payload) in messages {
            page.send(message, payload).unwrap();
        }
        let url = Url::parse("https://page.example/").unwrap();
        let session = Session::new(SessionOptions::default()).unwrap();
        let mut loader = PageLoader::new(&session, &url, &Stopper::default()).unwrap();
        let mut received = Vec::new();
        let result = serve_page(&mut Channel::new(&sent[..], &mut received), &mut loader);
        let mut browser = Channel::new(&received[..], std::io::sink());
        let mut answers = Vec::new();
        while let Ok((answer, _)) = browser.receive(|_| u64::MAX) {
            answers.push(answer);
        }
        (answers, result)
    }

    fn rendered(width: u32, height: u32) -> PageToBrowser {
        PageToBrowser::Rendered {
            width,
            height,
            view: PageView::default(),
        }
    }

    #[test]
    fn stopped_pages_do_not_start() {
        let stopper = Stopper::default();
        stopper.stop();
        let result = PageProcess::start(&SessionOptions::default(), &stopper);
        assert!(matches!(result.err(), Some(PageError::Stopped)));
    }

    #[test]
    fn hostile_pages_get_no_files_and_no_trackers() {
        let load = |id, url: &str, kind| PageToBrowser::Load {
            id,
            url: Url::parse(url).unwrap(),
            kind,
        };
        let request = FetchRequest {
            url: Url::parse("file:///etc/passwd").unwrap(),
            method: "GET".into(),
            headers: Vec::new(),
            body: Vec::new(),
            mode: FetchMode::NoCors,
            credentials: CredentialMode::Include,
            redirect: RedirectMode::Follow,
        };
        let (answers, result) = answers(&[
            (load(7, "file:///etc/passwd", FileKind::Image), &[]),
            (load(1, "file:///etc/passwd", FileKind::JsonModule), &[]),
            (
                load(
                    2,
                    "https://www.google-analytics.com/collect",
                    FileKind::Image,
                ),
                &[],
            ),
            (PageToBrowser::Fetch { id: 3, request }, &[]),
            (PageToBrowser::Wait(7), &[]),
            (PageToBrowser::Wait(2), &[]),
            (PageToBrowser::Wait(1), &[]),
            (PageToBrowser::Wait(3), &[]),
            (rendered(1, 1), &[1, 2, 3, 4]),
        ]);
        let trackers: Vec<bool> = answers
            .iter()
            .map(|answer| match answer {
                BrowserToPage::Failed(error) => error.is_tracker,
                _ => panic!("{answer:?}"),
            })
            .collect();
        assert_eq!(trackers, [false, true, false, false]);
        assert_eq!(result.unwrap().image.to_rgba8(), [1, 2, 3, 4]);
    }

    #[test]
    fn hostile_pages_cannot_break_the_protocol() {
        for (message, payload) in [
            (PageToBrowser::Ready { version: 1 }, &[][..]),
            (rendered(2, 2), &[0; 4]),
            (rendered(u32::MAX, u32::MAX), &[]),
            (rendered(MAX_RASTER_DIMENSION + 1, 0), &[]),
            (PageToBrowser::Wait(0), &[]),
            (PageToBrowser::Link(None), &[]),
        ] {
            let result = answers(&[(message, payload)]).1;
            assert!(matches!(result, Err(PageError::Protocol)), "{result:?}");
        }
        // The same number twice.
        let load = PageToBrowser::Load {
            id: 1,
            url: Url::parse("file:///etc/passwd").unwrap(),
            kind: FileKind::Image,
        };
        let result = answers(&[(load.clone(), &[]), (load, &[])]).1;
        assert!(matches!(result, Err(PageError::Protocol)), "{result:?}");
        // Bytes that do not belong there, and a process that ended.
        for payload in [&b"unexpected"[..], &[]] {
            let result = answers(&[(PageToBrowser::Console("text".into()), payload)]).1;
            assert!(matches!(result, Err(PageError::Ipc(_))), "{result:?}");
        }
    }

    #[test]
    fn pages_cannot_load_files_without_end() {
        let load = |id| PageToBrowser::Load {
            id,
            url: Url::parse("file:///etc/passwd").unwrap(),
            kind: FileKind::Image,
        };
        let count = MAX_IMAGES as u32;
        let mut messages: Vec<_> = (0..=count).map(|id| (load(id), &[][..])).collect();
        messages.push((PageToBrowser::Wait(count), &[]));
        let (answers, _) = answers(&messages);
        assert_eq!(
            answers,
            [BrowserToPage::Failed(LoadError::new(
                "page exceeds 256 images"
            ))]
        );
        let result = self::answers(
            &(0..=MAX_PENDING as u32)
                .map(|id| (load(id), &[][..]))
                .collect::<Vec<_>>(),
        );
        assert!(matches!(result.1, Err(PageError::Protocol)));
    }

    #[test]
    fn output_of_pages_is_limited() {
        let line = "x".repeat(1024 * 1024 - 100);
        let mut messages = vec![(PageToBrowser::Console(line), &[][..]); 20];
        messages.push((rendered(0, 0), &[]));
        let page = answers(&messages).1.unwrap();
        assert_eq!(page.console.len(), 16);
        assert!(page.warnings.is_empty());
    }
}

//! The browser side: starts the process of a page and answers its requests.
//!
//! This is the only part with access to the network. It decides what a page may
//! load, and expects that the process of the page can be hostile.

use std::io::{BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aegis_browser::{BrowserError, BrowserNetwork, BrowserRequest};
use aegis_compositor::{MAX_RASTER_DIMENSION, RasterImage};
use aegis_core::{
    BlockReason, CredentialMode, FetchMode, FetchRequest, FetchResponse, Origin, RedirectMode,
    RequestMethod, ResourceType, Site, Url,
};
use aegis_ipc::page::{BrowserToPage, LoadError, MAX_UPLOAD_BYTES, PageToBrowser, SubresourceKind};
use aegis_ipc::{Channel, IpcError, PROTOCOL_VERSION};
use aegis_network::{NetworkConfig, NetworkResponse};
use aegis_privacy::PrivacyConfig;
use aegis_storage::{StorageConfig, StorageService};

use crate::{NO_SANDBOX_ARG, PAGE_PROCESS_ARG, SnapshotError, SnapshotOptions, site_of};

/// Maximum number of scripts and stylesheets fetched for one page.
const MAX_SUBRESOURCES: usize = 64;
/// Maximum number of modules fetched for one page.
const MAX_MODULES: usize = 256;
/// Maximum number of different images fetched for one page.
const MAX_IMAGES: usize = 128;
/// Requests that scripts of one page can make with `fetch` and
/// `XMLHttpRequest`.
const MAX_FETCHES: usize = 64;
/// Bytes of all responses to them together.
const MAX_FETCH_BYTES: usize = 64 * 1024 * 1024;
/// Time for all of them together, so that a server that never answers leaves
/// some for the stylesheets and images.
const MAX_FETCH_TIME: Duration = Duration::from_secs(15);
/// Bytes of console output and warnings that are kept.
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
/// What one line takes besides its text.
const LINE_BYTES: usize = 64;

/// The process that renders the page. It ends with this value.
pub(crate) struct PageProcess {
    child: Child,
    pub(crate) channel: Channel<BufReader<ChildStdout>, ChildStdin>,
}

impl PageProcess {
    /// Start the process and wait until its sandbox is closed.
    pub(crate) fn start(options: &SnapshotOptions) -> Result<Self, SnapshotError> {
        let is_debug = cfg!(debug_assertions);
        if !options.sandbox && !is_debug {
            let reason = "release builds do not run without it";
            return Err(SnapshotError::Sandbox(reason.into()));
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
        let mut process = Self {
            child,
            channel: Channel::new(BufReader::new(output), input),
        };
        match process.channel.receive(|_| 0)?.0 {
            PageToBrowser::Ready { version } if version == PROTOCOL_VERSION => Ok(process),
            PageToBrowser::NoSandbox(reason) => Err(SnapshotError::Sandbox(reason)),
            _ => Err(SnapshotError::Protocol),
        }
    }
}

impl Drop for PageProcess {
    fn drop(&mut self) {
        // It can have ended already.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What the process of a page returned. All of it is untrusted.
#[derive(Debug)]
pub(crate) struct RenderedPage {
    pub(crate) image: RasterImage,
    pub(crate) console: Vec<String>,
    pub(crate) warnings: Vec<String>,
}

/// Answer the requests of a page until it is rendered.
pub(crate) fn serve_page<R: Read, W: Write>(
    channel: &mut Channel<R, W>,
    loader: &mut PageLoader,
) -> Result<RenderedPage, SnapshotError> {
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
        let answer = match message {
            PageToBrowser::Load { url, kind } => loader
                .load(url, kind)
                .map(|response| (BrowserToPage::Loaded { url: response.url }, response.body)),
            PageToBrowser::LoadModule { url, is_json } => loader
                .load_module(url, is_json)
                .map(|(url, body)| (BrowserToPage::Loaded { url }, body))
                .map_err(LoadError::new),
            PageToBrowser::Fetch(request) => loader
                .script_fetch(FetchRequest {
                    body: payload,
                    ..request
                })
                .map(|mut response| {
                    let body = std::mem::take(&mut response.body);
                    (BrowserToPage::Fetched(response), body)
                })
                .map_err(LoadError::new),
            PageToBrowser::Console(line) => {
                keep(&mut console, line);
                continue;
            }
            PageToBrowser::Warning(line) => {
                keep(&mut warnings, line);
                continue;
            }
            PageToBrowser::Rendered { width, height } => {
                let image = RasterImage::from_rgba8(width, height, &payload)
                    .filter(|_| width.max(height) <= MAX_RASTER_DIMENSION)
                    .ok_or(SnapshotError::Protocol)?;
                return Ok(RenderedPage {
                    image,
                    console,
                    warnings,
                });
            }
            PageToBrowser::Failed(reason) => return Err(SnapshotError::Page(reason)),
            PageToBrowser::Ready { .. } | PageToBrowser::NoSandbox(_) => {
                return Err(SnapshotError::Protocol);
            }
        };
        let sent = match answer {
            Ok((message, body)) => channel.send(&message, &body),
            Err(error) => channel.send(&BrowserToPage::Failed(error), &[]),
        };
        match sent {
            // Such as a response with extremely long headers.
            Err(error @ IpcError::FrameTooLarge { .. }) => {
                channel.send(&BrowserToPage::Failed(LoadError::new(error)), &[])?;
            }
            sent => sent?,
        }
    }
}

/// Bytes that may follow a message of a page.
fn max_payload(message: &PageToBrowser) -> u64 {
    match message {
        PageToBrowser::Rendered { .. } => 4 * u64::from(MAX_RASTER_DIMENSION).pow(2),
        PageToBrowser::Fetch(_) => MAX_UPLOAD_BYTES,
        _ => 0,
    }
}

/// Blocking loader that sends every request through the browser policy layer.
pub(crate) struct PageLoader {
    runtime: tokio::runtime::Runtime,
    browser: BrowserNetwork,
    deadline: Instant,
    subresources_left: usize,
    modules_left: usize,
    images_left: usize,
    fetches_left: usize,
    fetch_bytes_left: usize,
    fetch_time_left: Duration,
    top_level_site: Site,
    origin: Origin,
}

impl PageLoader {
    pub(crate) fn new(url: &Url, options: &SnapshotOptions) -> Result<Self, SnapshotError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        // `:memory:` is SQLite's name for a database without a backing file.
        let storage = StorageService::open(StorageConfig::new(":memory:"))?;
        let privacy = PrivacyConfig::default()
            .with_tracker_domains(&options.blocked_domains)
            .with_allowed_domains(&options.allowed_domains);
        let browser = BrowserNetwork::new(
            privacy,
            NetworkConfig::default(),
            Arc::new(Mutex::new(storage)),
        )?;
        Ok(Self {
            runtime,
            browser,
            deadline: Instant::now() + options.network_budget,
            subresources_left: MAX_SUBRESOURCES,
            modules_left: MAX_MODULES,
            images_left: MAX_IMAGES,
            fetches_left: MAX_FETCHES,
            fetch_bytes_left: MAX_FETCH_BYTES,
            fetch_time_left: MAX_FETCH_TIME,
            top_level_site: site_of(url)?,
            origin: Origin::from_url(url),
        })
    }

    fn fetch(&self, request: BrowserRequest) -> Result<NetworkResponse, SnapshotError> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        self.runtime
            .block_on(async { tokio::time::timeout(remaining, self.browser.fetch(request)).await })
            .map_err(|_| SnapshotError::Timeout)?
            .map_err(SnapshotError::from)
    }

    /// Load the document and make its final address the page's first party.
    pub(crate) fn navigate(&mut self, url: &Url) -> Result<NetworkResponse, SnapshotError> {
        let request = BrowserRequest::document_get(self.top_level_site.clone(), url.clone());
        let response = self.fetch(request)?;
        self.top_level_site = site_of(&response.url)?;
        self.origin = Origin::from_url(&response.url);
        Ok(response)
    }

    /// Load a file that the page may use, whether its server agrees or not.
    fn load(&mut self, url: Url, kind: SubresourceKind) -> Result<NetworkResponse, LoadError> {
        let resource_type = match kind {
            SubresourceKind::Script => ResourceType::Script,
            SubresourceKind::Stylesheet => ResourceType::Stylesheet,
            SubresourceKind::Image => ResourceType::Image,
        };
        let (left, limit) = if kind == SubresourceKind::Image {
            (&mut self.images_left, format!("{MAX_IMAGES} images"))
        } else {
            let limit = format!("{MAX_SUBRESOURCES} subresources");
            (&mut self.subresources_left, limit)
        };
        if *left == 0 {
            return Err(LoadError::new(format!("page exceeds {limit}")));
        }
        *left -= 1;
        self.fetch_subresource(url, resource_type)
    }

    /// Send a request for a script.
    fn script_fetch(&mut self, request: FetchRequest) -> Result<FetchResponse, String> {
        if self.fetches_left == 0 {
            return Err(format!("page exceeds {MAX_FETCHES} requests"));
        }
        self.fetches_left -= 1;
        let start = Instant::now();
        let time = self
            .deadline
            .saturating_duration_since(start)
            .min(self.fetch_time_left);
        let response = self.send_for_script(request, ResourceType::Fetch, time);
        self.fetch_time_left = self.fetch_time_left.saturating_sub(start.elapsed());
        let response = response?;
        self.fetch_bytes_left = self
            .fetch_bytes_left
            .checked_sub(response.body.len())
            .ok_or_else(|| format!("responses exceed {MAX_FETCH_BYTES} bytes"))?;
        Ok(response)
    }

    /// Send a request whose response scripts can read.
    fn send_for_script(
        &self,
        request: FetchRequest,
        resource_type: ResourceType,
        time: Duration,
    ) -> Result<FetchResponse, String> {
        let fetch = self.browser.fetch_for_script(
            &self.top_level_site,
            &self.origin,
            resource_type,
            request,
        );
        self.runtime
            .block_on(async { tokio::time::timeout(time, fetch).await })
            .map_err(|_| "the time for requests of scripts is used up".to_owned())?
            .map_err(|error| error.to_string())
    }

    fn fetch_subresource(
        &self,
        url: Url,
        resource_type: ResourceType,
    ) -> Result<NetworkResponse, LoadError> {
        let response = self
            .fetch(BrowserRequest {
                top_level_site: self.top_level_site.clone(),
                initiator: self.origin.clone(),
                url,
                method: RequestMethod::Get,
                resource_type,
                is_user_initiated: false,
                is_top_level_navigation: false,
                credentials: CredentialMode::Include,
                headers: Vec::new(),
                body: Vec::new(),
            })
            .map_err(|error| LoadError {
                reason: error.to_string(),
                is_tracker: matches!(
                    error,
                    SnapshotError::Browser(BrowserError::Blocked(BlockReason::Tracker))
                ),
            })?;
        if !(200..300).contains(&response.status) {
            return Err(LoadError::new(format!("HTTP {}", response.status)));
        }
        Ok(response)
    }

    /// Scripts can read what a module exports, and with JSON the whole file. So
    /// other origins must agree.
    fn load_module(&mut self, url: Url, is_json: bool) -> Result<(Url, Vec<u8>), String> {
        if self.modules_left == 0 {
            return Err(format!("page exceeds {MAX_MODULES} modules"));
        }
        self.modules_left -= 1;
        let request = FetchRequest {
            url: url.clone(),
            method: "GET".into(),
            headers: Vec::new(),
            body: Vec::new(),
            mode: FetchMode::Cors,
            credentials: CredentialMode::SameOrigin,
            redirect: RedirectMode::Follow,
        };
        let time = self.deadline.saturating_duration_since(Instant::now());
        let response = self.send_for_script(request, ResourceType::Script, time)?;
        if !(200..300).contains(&response.status) {
            return Err(format!("HTTP {}", response.status));
        }
        let content_type = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or("", |(_, value)| value.as_str());
        if !is_module_type(content_type, is_json) {
            return Err(format!("wrong content type `{content_type}`"));
        }
        Ok((response.url.unwrap_or(url), response.body))
    }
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
    ) -> (Vec<BrowserToPage>, Result<RenderedPage, SnapshotError>) {
        let mut sent = Vec::new();
        let mut page = Channel::new(std::io::empty(), &mut sent);
        for (message, payload) in messages {
            page.send(message, payload).unwrap();
        }
        let url = Url::parse("https://page.example/").unwrap();
        let mut loader = PageLoader::new(&url, &SnapshotOptions::default()).unwrap();
        let mut received = Vec::new();
        let result = serve_page(&mut Channel::new(&sent[..], &mut received), &mut loader);
        let mut browser = Channel::new(&received[..], std::io::sink());
        let mut answers = Vec::new();
        while let Ok((answer, _)) = browser.receive(|_| u64::MAX) {
            answers.push(answer);
        }
        (answers, result)
    }

    #[test]
    fn hostile_pages_get_no_files_and_no_trackers() {
        let load = |url: &str| PageToBrowser::Load {
            url: Url::parse(url).unwrap(),
            kind: SubresourceKind::Image,
        };
        let module = PageToBrowser::LoadModule {
            url: Url::parse("file:///etc/passwd").unwrap(),
            is_json: true,
        };
        let fetch = PageToBrowser::Fetch(FetchRequest {
            url: Url::parse("file:///etc/passwd").unwrap(),
            method: "GET".into(),
            headers: Vec::new(),
            body: Vec::new(),
            mode: FetchMode::NoCors,
            credentials: CredentialMode::Include,
            redirect: RedirectMode::Follow,
        });
        let (width, height) = (1, 1);
        let (answers, result) = answers(&[
            (load("file:///etc/passwd"), &[]),
            (load("https://www.google-analytics.com/collect"), &[]),
            (module, &[]),
            (fetch, &[]),
            (PageToBrowser::Rendered { width, height }, &[1, 2, 3, 4]),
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
        let rendered = |width, height| PageToBrowser::Rendered { width, height };
        for (message, payload) in [
            (PageToBrowser::Ready { version: 1 }, &[][..]),
            (rendered(2, 2), &[0; 4]),
            (rendered(u32::MAX, u32::MAX), &[]),
            (rendered(MAX_RASTER_DIMENSION + 1, 0), &[]),
        ] {
            let result = answers(&[(message, payload)]).1;
            assert!(matches!(result, Err(SnapshotError::Protocol)), "{result:?}");
        }
        // Bytes that do not belong there, and a process that ended.
        for payload in [&b"unexpected"[..], &[]] {
            let result = answers(&[(PageToBrowser::Console("text".into()), payload)]).1;
            assert!(matches!(result, Err(SnapshotError::Ipc(_))), "{result:?}");
        }
    }

    #[test]
    fn output_of_pages_is_limited() {
        let line = "x".repeat(1024 * 1024 - 100);
        let mut messages = vec![(PageToBrowser::Console(line), &[][..]); 20];
        let (width, height) = (0, 0);
        messages.push((PageToBrowser::Rendered { width, height }, &[]));
        let page = answers(&messages).1.unwrap();
        assert_eq!(page.console.len(), 16);
        assert!(page.warnings.is_empty());
    }
}

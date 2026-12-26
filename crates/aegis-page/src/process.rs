//! The process of a page. It renders in a sandbox, and asks the browser for
//! everything that it needs.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{StdinLock, StdoutLock};
use std::rc::Rc;

use aegis_compositor::{MAX_RASTER_DIMENSION, RasterImage, RasterPart};
use aegis_core::{FetchRequest, FetchResponse, Url};
use aegis_dom::{Document, DomError, NodeId, NodeKind};
use aegis_html::{HtmlError, parse_document, parse_document_with_scripts};
use aegis_ipc::page::{
    Action, BrowserToPage, FileKind, LoadError, MAX_COOKIE_TEXT_BYTES, MAX_STORAGE_CHANGE_BYTES,
    MAX_UPLOAD_BYTES, Navigation, PageToBrowser, PageWishes, RenderPage, ViewChange,
};
use aegis_ipc::{Channel, IpcError, PROTOCOL_VERSION, decode_payload, encode_payload};
use aegis_layout::Viewport;
use aegis_renderer::RenderError;
use aegis_security::{LinuxSandbox, SandboxEnforcer, SandboxProfile};
use aegis_webapi::{
    FetchId, ModuleSource, PageLayout, ReadyState, ScriptFile, ScriptLoader, SiteData, StorageArea,
    StorageChange, WebConfig, WebContext, WebError,
};

use crate::data_url;
use crate::surface::{LoadedFile, Surface, media_context, shorten_url, stylesheet_link};
use crate::view::{choices_of, find_link, scroll_to_fragment, text_field_of, view_of};

/// Files that the browser loads before they are needed, at most.
const MAX_PREPARED: usize = 384;
/// Longest line that is sent to the browser.
const MAX_LINE_CHARS: usize = 10_000;
/// Longest address of a link that can be followed.
const MAX_LINK_BYTES: usize = 64 * 1024;
/// Scripts may insert further scripts; bound how often the document is rescanned.
const MAX_SCRIPT_ROUNDS: usize = 8;
/// Virtual time granted to timers before the page is painted.
const SETTLE_MS: u64 = 1_000;
const SETTLE_STEP_MS: u64 = 10;
const MAX_TIMER_CALLBACKS_PER_STEP: usize = 256;
/// Scripts can change a page again when they learn what happened to it. More of
/// that has to wait until the browser lets the page continue.
const MAX_UPDATE_ROUNDS: usize = 4;
/// Deeply nested pages recurse through layout and script execution, which can
/// exceed the stack of the main thread.
const STACK_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum RenderFailure {
    #[error(transparent)]
    Html(#[from] HtmlError),
    #[error(transparent)]
    Web(#[from] WebError),
    #[error(transparent)]
    Dom(#[from] DomError),
    #[error(transparent)]
    Render(#[from] RenderError),
}

/// Render the page that the browser sends over standard input, until the browser
/// closes the page. Returns whether the browser got an answer.
///
/// Without `sandbox`, a page that takes over this process can do what the user
/// can do. Release builds ignore this and always have a sandbox.
#[must_use]
pub fn run_page_process(sandbox: bool) -> bool {
    let sandbox = sandbox || !cfg!(debug_assertions);
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(move || serve_browser(sandbox).is_ok())
        .is_ok_and(|thread| thread.join().unwrap_or(false))
}

fn serve_browser(sandbox: bool) -> Result<(), IpcError> {
    let mut channel = Channel::new(std::io::stdin().lock(), std::io::stdout().lock());
    if sandbox && let Err(error) = LinuxSandbox::default().apply(SandboxProfile::Renderer) {
        return channel.send(&PageToBrowser::NoSandbox(error.to_string()), &[]);
    }
    let version = PROTOCOL_VERSION;
    channel.send(&PageToBrowser::Ready { version }, &[])?;
    let (message, html) = channel.receive(|_| u64::MAX)?;
    let BrowserToPage::Render(page) = message else {
        return Err(IpcError::InvalidHello {
            reason: "there is no page to render",
        });
    };
    let browser = Rc::new(RefCell::new(Browser::new(channel)));
    let result = OpenPage::render(&page, &html, &browser);
    let mut page = match result.and_then(|page| Ok((page.picture()?, page))) {
        Ok((image, mut page)) => {
            page.answer(&Picture::Whole(image))?;
            page
        }
        Err(error) => return browser.borrow_mut().fail(&error),
    };
    loop {
        let received = browser.borrow_mut().channel.receive(|_| 0);
        // The browser closes a page by leaving.
        let Ok((message, _)) = received else {
            return Ok(());
        };
        match message {
            BrowserToPage::Continue {
                action,
                elapsed_ms,
                finished,
                granted,
            } => {
                // What the user grants now: a revocation (or grant)
                // applies before the page reacts to this interaction.
                page.context.set_granted_permissions(granted);
                // Some can be files of the page.
                if !finished.is_empty() {
                    page.surface.expect_files();
                }
                {
                    let mut browser = browser.borrow_mut();
                    browser.arrived.extend(finished);
                    // Other tabs can have changed something.
                    browser.is_fresh.clear();
                }
                match page.act(action, elapsed_ms.into()) {
                    Ok(picture) => page.answer(&picture)?,
                    Err(error) => return browser.borrow_mut().fail(&error),
                }
            }
            BrowserToPage::FindLink { x, y } => {
                let link = find_link(&page.surface.renderer, &page.address, x as f32, y as f32);
                // One that is extremely long.
                let link = link.filter(|link| link.as_str().len() <= MAX_LINK_BYTES);
                let answer = PageToBrowser::Link(link);
                browser.borrow_mut().channel.send(&answer, &[])?;
            }
            // The page did not ask for anything.
            _ => return Ok(()),
        }
    }
}

/// What the browser has to know about the look of a page.
enum Picture {
    Same,
    Part(RasterPart),
    Whole(RasterImage),
}

type BrowserChannel = Channel<StdinLock<'static>, StdoutLock<'static>>;

fn shorten(line: &str) -> String {
    line.chars().take(MAX_LINE_CHARS).collect()
}

/// The browser, as this process sees it.
pub(crate) struct Browser {
    channel: BrowserChannel,
    next_id: u32,
    /// Numbers of files that nothing waited for yet.
    prepared: HashMap<(FileKind, Url), u32>,
    /// Modules that the runtime does not load again.
    modules: HashSet<(FileKind, Url)>,
    /// Requests whose answers are there.
    arrived: HashSet<u32>,
    /// Whether the page is shown already. It must not wait for files then.
    is_open: bool,
    /// The versions of stored data that scripts know.
    stored: HashMap<StorageArea, u64>,
    /// Areas that cannot change until the browser lets the page continue, as far as
    /// scripts know.
    is_fresh: HashSet<StorageArea>,
    /// Whether the site can keep data. The browser decides that; this is for scripts.
    keeps_data: bool,
}

impl Browser {
    fn new(channel: BrowserChannel) -> Self {
        Self {
            channel,
            next_id: 0,
            prepared: HashMap::new(),
            modules: HashSet::new(),
            arrived: HashSet::new(),
            is_open: false,
            stored: HashMap::new(),
            is_fresh: HashSet::new(),
            keeps_data: true,
        }
    }

    fn fail(&mut self, error: &RenderFailure) -> Result<(), IpcError> {
        let reason = shorten(&error.to_string());
        self.channel.send(&PageToBrowser::Failed(reason), &[])
    }

    /// Send a request without waiting for its answer. Returns its number.
    fn start(
        &mut self,
        request: impl FnOnce(u32) -> PageToBrowser,
        body: &[u8],
    ) -> Result<u32, LoadError> {
        let id = self.next_id;
        self.channel
            .send(&request(id), body)
            .map_err(LoadError::new)?;
        self.next_id = id.wrapping_add(1);
        Ok(id)
    }

    /// Start to load a file, unless that happened already. Returns whether
    /// [`Self::load`] can be called now.
    pub(crate) fn request(&mut self, url: &Url, kind: FileKind) -> bool {
        self.prepare(url.clone(), kind);
        let id = self.prepared.get(&(kind, url.clone()));
        !self.is_open || id.is_none_or(|id| self.arrived.contains(id))
    }

    /// Whether scripts can run without waiting for files of theirs.
    fn has_scripts(&self) -> bool {
        let mut files = self.prepared.iter();
        !self.is_open
            || files.all(|((kind, _), id)| {
                matches!(kind, FileKind::Image | FileKind::Stylesheet) || self.arrived.contains(id)
            })
    }

    fn wait(&mut self, id: u32) -> Result<(BrowserToPage, Vec<u8>), LoadError> {
        self.arrived.remove(&id);
        self.channel
            .send(&PageToBrowser::Wait(id), &[])
            .map_err(LoadError::new)?;
        let answer = self.channel.receive(|_| u64::MAX).map_err(LoadError::new)?;
        match answer {
            (BrowserToPage::Failed(error), _) => Err(error),
            answer => Ok(answer),
        }
    }

    /// Start to load a file that will be needed, probably. Files that are
    /// prepared together load at the same time.
    fn prepare(&mut self, url: Url, kind: FileKind) {
        let key = (kind, url);
        if self.is_open && self.prepared.len() >= MAX_PREPARED {
            self.drop_unused();
        }
        // The data in such an address is there already.
        if key.1.scheme() == "data"
            || self.prepared.len() >= MAX_PREPARED
            || self.prepared.contains_key(&key)
            || self.modules.contains(&key)
        {
            return;
        }
        let url = key.1.clone();
        // Otherwise there is an error when the file is needed.
        if let Ok(id) = self.start(|id| PageToBrowser::Load { id, url, kind }, &[]) {
            self.prepared.insert(key, id);
        }
    }

    /// Forget files that arrived when nothing needed them anymore.
    fn drop_unused(&mut self) {
        let unused = self.prepared.extract_if(|_, id| self.arrived.contains(id));
        for (_, id) in unused.collect::<Vec<_>>() {
            // Without an answer, the page ends soon.
            let _ = self.wait(id);
        }
    }

    /// Load a file. Returns its address after redirects too.
    pub(crate) fn load(&mut self, url: Url, kind: FileKind) -> Result<(Url, Vec<u8>), LoadError> {
        let key = (kind, url);
        let id = match self.prepared.remove(&key) {
            Some(id) => id,
            None => {
                let url = key.1.clone();
                self.start(|id| PageToBrowser::Load { id, url, kind }, &[])?
            }
        };
        if matches!(kind, FileKind::Module | FileKind::JsonModule) {
            self.modules.insert(key);
        }
        match self.wait(id)? {
            (BrowserToPage::Loaded { url }, body) => Ok((url, body)),
            _ => Err(LoadError::new("wrong answer")),
        }
    }

    pub(crate) fn image(&mut self, url: Url) -> Result<Vec<u8>, LoadError> {
        if url.scheme() == "data" {
            return data_url::decode(url.as_str()).map_err(LoadError::new);
        }
        Ok(self.load(url, FileKind::Image)?.1)
    }

    /// Send a request of a script. Returns its number.
    fn start_fetch(&mut self, mut request: FetchRequest) -> Result<u32, LoadError> {
        let body = std::mem::take(&mut request.body);
        if body.len() as u64 > MAX_UPLOAD_BYTES {
            let reason = format!("the request is larger than {MAX_UPLOAD_BYTES} bytes");
            return Err(LoadError::new(reason));
        }
        self.start(|id| PageToBrowser::Fetch { id, request }, &body)
    }

    fn finish_fetch(&mut self, id: u32) -> Result<FetchResponse, LoadError> {
        match self.wait(id)? {
            (BrowserToPage::Fetched(response), body) => Ok(FetchResponse { body, ..response }),
            _ => Err(LoadError::new("wrong answer")),
        }
    }
}

const fn file_kind(kind: ScriptFile) -> FileKind {
    match kind {
        ScriptFile::Classic => FileKind::Script,
        ScriptFile::Module => FileKind::Module,
        ScriptFile::Json => FileKind::JsonModule,
    }
}

impl ScriptLoader for Browser {
    fn prepare(&mut self, url: &str, kind: ScriptFile) {
        if let Ok(url) = Url::parse(url) {
            Browser::prepare(self, url, file_kind(kind));
        }
    }

    fn load(&mut self, url: &str) -> Result<String, String> {
        let url = Url::parse(url).map_err(|error| error.to_string())?;
        let (_, text) = Browser::load(self, url, FileKind::Script).map_err(|error| error.reason)?;
        Ok(String::from_utf8_lossy(&text).into_owned())
    }

    fn load_module(&mut self, url: &str, is_json: bool) -> Result<ModuleSource, String> {
        let url = Url::parse(url).map_err(|error| error.to_string())?;
        let kind = if is_json {
            FileKind::JsonModule
        } else {
            FileKind::Module
        };
        let (url, text) = Browser::load(self, url, kind).map_err(|error| error.reason)?;
        Ok(ModuleSource {
            url: url.into(),
            text: decode_text(&text),
        })
    }
}

/// After an error there is no browser anymore, and the page ends soon.
impl SiteData for Browser {
    fn keeps_data(&self) -> bool {
        self.keeps_data
    }

    fn cookies(&mut self) -> String {
        let sent = self.channel.send(&PageToBrowser::ReadCookies, &[]);
        match sent.and_then(|()| self.channel.receive(|_| u64::MAX)) {
            Ok((BrowserToPage::Cookies, text)) => String::from_utf8_lossy(&text).into_owned(),
            _ => String::new(),
        }
    }

    fn set_cookie(&mut self, text: String) {
        if text.len() as u64 <= MAX_COOKIE_TEXT_BYTES {
            let _ = self
                .channel
                .send(&PageToBrowser::WriteCookie, text.as_bytes());
        }
    }

    fn stored(&mut self, area: StorageArea) -> Option<Vec<(String, String)>> {
        if !self.is_fresh.insert(area) {
            return None;
        }
        let known = self.stored.get(&area).copied();
        let version = known;
        let request = PageToBrowser::ReadStorage { area, version };
        self.channel.send(&request, &[]).ok()?;
        match self.channel.receive(|_| u64::MAX).ok()? {
            (BrowserToPage::Stored { version }, items) if known != Some(version) => {
                self.stored.insert(area, version);
                decode_payload(&items).ok()
            }
            _ => None,
        }
    }

    fn change_storage(&mut self, area: StorageArea, change: StorageChange) {
        let change = encode_payload(&change).unwrap_or_default();
        // The browser refuses such a change, and ends the page.
        if change.is_empty() || change.len() as u64 > MAX_STORAGE_CHANGE_BYTES {
            return;
        }
        let _ = self
            .channel
            .send(&PageToBrowser::ChangeStorage(area), &change);
        if let Some(version) = self.stored.get_mut(&area) {
            *version += 1;
        }
    }
}

/// Decode UTF-8 without the byte order mark.
fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// A page with its scripts, which live as long as the page.
pub(crate) struct OpenPage {
    /// The address that the user sees. Scripts can change it.
    address: Url,
    browser: Rc<RefCell<Browser>>,
    context: WebContext,
    pub(crate) surface: Surface,
    /// Where scripts find the surface. While they do not run, an empty one is there
    /// instead.
    script_surface: Rc<RefCell<Surface>>,
    /// Requests of scripts with the numbers that the browser knows.
    fetches: Vec<(FetchId, u32, String)>,
    navigations: Vec<Navigation>,
    /// The list whose options the browser shows, or did.
    open_select: Option<NodeId>,
    /// Text for the clipboard.
    pub(crate) copied: Option<String>,
}

impl OpenPage {
    /// Run the scripts of a page and draw it.
    fn render(
        page: &RenderPage,
        html: &[u8],
        browser: &Rc<RefCell<Browser>>,
    ) -> Result<Self, RenderFailure> {
        let runs_scripts = page.settings.scripts;
        browser.borrow_mut().keeps_data = page.settings.cookies;
        let html = decode_text(html);
        let document = if runs_scripts {
            parse_document_with_scripts(&html)?
        } else {
            parse_document(&html)?
        };
        let viewport = Viewport::new(page.width as f32, page.height as f32);
        prepare_links(
            &document,
            &page.url,
            viewport,
            runs_scripts,
            &mut browser.borrow_mut(),
        )?;

        let config = WebConfig {
            runs_scripts,
            ..WebConfig::default()
        };
        let mut context = WebContext::with_config(document, config)?;
        context.set_page(&page.url, viewport.width, viewport.height);
        context.set_granted_permissions(page.granted.clone());
        let script_loader = Rc::clone(browser);
        context.set_script_loader(script_loader);
        context.set_site_data(Rc::clone(browser) as Rc<RefCell<dyn SiteData>>);
        let new_surface = || Surface::new(&page.url, viewport, runs_scripts, browser);
        let script_surface = Rc::new(RefCell::new(new_surface()));
        context.set_layout(Rc::clone(&script_surface) as Rc<RefCell<dyn PageLayout>>);
        run_scripts(&mut context, browser, &script_surface)?;

        let mut open = Self {
            address: page.url.clone(),
            browser: Rc::clone(browser),
            context,
            surface: new_surface(),
            script_surface,
            fetches: Vec::new(),
            navigations: Vec::new(),
            open_select: None,
            copied: None,
        };
        open.end_scripts();
        open.update()?;
        if page.full_page {
            open.grow(viewport)?;
        }
        open.surface.animate();
        browser.borrow_mut().is_open = true;
        Ok(open)
    }

    /// Make the page as tall as its content.
    fn grow(&mut self, viewport: Viewport) -> Result<(), RenderFailure> {
        let layout = self.surface.renderer.layout();
        let content = layout.map_or(0.0, |layout| layout.document_height().ceil());
        let limit = MAX_RASTER_DIMENSION as f32;
        if content > limit {
            self.surface.warnings.push(format!(
                "the page is {content} px tall; the image stops at {MAX_RASTER_DIMENSION} px"
            ));
        }
        let height = content.clamp(viewport.height, limit);
        self.surface
            .renderer
            .set_viewport(Viewport::new(viewport.width, height));
        self.update()?;
        Ok(())
    }

    /// Hand over the document and the surface to the scripts.
    fn start_scripts(&mut self) {
        self.surface.swap_document(&mut self.context.document_mut());
        std::mem::swap(&mut self.surface, &mut *self.script_surface.borrow_mut());
    }

    /// Take back what [`Self::start_scripts`] gave away.
    fn end_scripts(&mut self) {
        std::mem::swap(&mut self.surface, &mut *self.script_surface.borrow_mut());
        self.surface.swap_document(&mut self.context.document_mut());
    }

    /// Do something that can run scripts.
    pub(crate) fn with_scripts<T>(&mut self, work: impl FnOnce(&mut WebContext) -> T) -> T {
        self.start_scripts();
        let result = work(&mut self.context);
        self.end_scripts();
        result
    }

    /// Do what the user wants and what is due. Returns what changed.
    fn act(&mut self, action: Action, elapsed_ms: u64) -> Result<Picture, RenderFailure> {
        self.surface.allow_layouts();
        self.surface.pass_time(elapsed_ms);
        // The time passed before the action, so that scripts measure right.
        self.context.skip_time(elapsed_ms);
        match action {
            Action::None => {}
            Action::View(change) => self.change_view(change),
            Action::Click { x, y, kind } => {
                let (x, y) = (x as f32, y as f32);
                let target = self.surface.renderer.element_at(x, y).or_else(|| {
                    let document = self.surface.renderer.document()?;
                    document.document_element()
                });
                if let Some(target) = target {
                    let place = self.surface.renderer.text_place_at(target, x, y);
                    self.with_scripts(|context| context.click(target, x, y, place, kind));
                }
            }
            Action::Press(keys) => keys.iter().for_each(|key| self.press(key)),
            Action::Type(text) => self.type_text(&text),
            Action::Paste(text) => self.paste(&text),
            Action::Copy { cut } => self.copy(cut),
            Action::Choose(option) => {
                if let Some(select) = self.open_select {
                    self.with_scripts(|context| context.choose_option(select, option));
                }
            }
        }
        self.with_scripts(|context| context.run_due_timers(MAX_TIMER_CALLBACKS_PER_STEP))?;
        self.finish_fetches();
        let has_changed = self.update()?;
        let moved = self.surface.animate();
        if has_changed {
            return Ok(Picture::Whole(self.picture()?));
        }
        let Some(area) = moved else {
            return Ok(Picture::Same);
        };
        let part = self.surface.renderer.rasterize_part(area)?;
        Ok(Picture::Part(part))
    }

    fn picture(&self) -> Result<RasterImage, RenderFailure> {
        Ok(self.surface.renderer.rasterize()?)
    }

    /// Draw another part of the page, or the page at another size.
    fn change_view(&mut self, change: ViewChange) {
        let renderer = &mut self.surface.renderer;
        match change {
            ViewChange::Resize { width, height } => {
                let (width, height) = (width as f32, height as f32);
                renderer.set_viewport(Viewport::new(width, height));
                // Media queries can ask for other stylesheets.
                self.surface.expect_files();
                self.with_scripts(|context| context.resize(width, height));
            }
            ViewChange::ScrollTo { x, y } => {
                renderer.scroll_viewport_to(x as f32, y as f32);
            }
            ViewChange::ScrollAt { x, y, dx, dy } => {
                renderer.scroll_at(x as f32, y as f32, dx as f32, dy as f32);
            }
            ViewChange::ScrollToFragment(fragment) => scroll_to_fragment(renderer, &fragment),
            ViewChange::Return { url, x, y } => {
                renderer.scroll_viewport_to(x as f32, y as f32);
                self.with_scripts(|context| context.return_to(&url));
                self.address = url;
            }
        }
    }

    /// Bring the page up to date with its document. Returns whether it looks
    /// different.
    fn update(&mut self) -> Result<bool, RenderFailure> {
        let mut has_changed = false;
        for _ in 0..MAX_UPDATE_ROUNDS {
            self.run_new_scripts()?;
            self.surface.load_files()?;
            has_changed |= self.surface.draw(self.context.take_scroll_request())?;
            for file in self.surface.take_loaded() {
                self.with_scripts(|context| match file {
                    LoadedFile::Image(node, size) => context.finish_image(node, size),
                    LoadedFile::NoImage(node) => context.forget_image(node),
                    LoadedFile::Link(node, is_ok) => context.tell_loaded(node, is_ok),
                });
            }
            let scroll = self
                .surface
                .renderer
                .layout()
                .map(|it| it.viewport_scroll());
            if let Some(scroll) = scroll {
                self.with_scripts(|context| context.set_scroll(scroll.x, scroll.y));
            }
            for node in self.surface.take_scrolled() {
                self.with_scripts(|context| context.tell_scrolled(node));
            }
            self.with_scripts(WebContext::check_observers);
            self.start_fetches();
            if !self.has_work() {
                break;
            }
        }
        Ok(has_changed)
    }

    /// Whether there is something to do without waiting for anything.
    fn has_work(&self) -> bool {
        self.surface.has_work()
            || self.context.has_scroll_request()
            || (self.context.has_new_scripts() && self.browser.borrow().has_scripts())
    }

    /// Run scripts that others inserted, once all of their files are there.
    fn run_new_scripts(&mut self) -> Result<(), RenderFailure> {
        if !self.context.has_new_scripts() {
            return Ok(());
        }
        self.with_scripts(|context| context.prepare_document_scripts())?;
        if self.browser.borrow().has_scripts() {
            self.with_scripts(run_pending_scripts)?;
        }
        Ok(())
    }

    /// Send the requests that scripts made so far.
    fn start_fetches(&mut self) {
        for (id, request) in self.context.take_fetches() {
            let url = shorten_url(request.url.as_str());
            let number = self.browser.borrow_mut().start_fetch(request);
            match number {
                Ok(number) => self.fetches.push((id, number, url)),
                Err(error) => {
                    let error = format!("failed to fetch {url}: {error}");
                    self.with_scripts(|context| context.finish_fetch(id, Err(error)));
                }
            }
        }
    }

    /// Give scripts the answers that are there.
    fn finish_fetches(&mut self) {
        let arrived: Vec<_> = {
            let browser = self.browser.borrow();
            self.fetches
                .extract_if(.., |(_, number, _)| browser.arrived.contains(number))
                .collect()
        };
        for (id, number, url) in arrived {
            // The answer can make the page import modules, which needs the browser.
            let result = self.browser.borrow_mut().finish_fetch(number);
            let result = result.map_err(|error| format!("failed to fetch {url}: {error}"));
            self.with_scripts(|context| context.finish_fetch(id, result));
        }
    }

    /// Tell the browser that everything is done.
    fn answer(&mut self, picture: &Picture) -> Result<(), IpcError> {
        let timer = self.context.next_timer_ms();
        let continue_ms = if self.has_work() { Some(0) } else { timer };
        self.navigations.extend(self.context.take_navigations());
        for navigation in &self.navigations {
            if let Navigation::Show { url, .. } = navigation {
                self.address = url.clone();
            }
        }
        let wishes = PageWishes {
            continue_ms: continue_ms.map(|wait| u32::try_from(wait).unwrap_or(u32::MAX)),
            next_frame_ms: self
                .surface
                .next_frame_ms()
                .map(|wait| u32::try_from(wait).unwrap_or(u32::MAX)),
            navigations: std::mem::take(&mut self.navigations),
            text_field: text_field_of(&self.surface.renderer),
            choices: self.context.take_open_select().and_then(|select| {
                self.open_select = Some(select);
                choices_of(&self.surface.renderer, select)
            }),
            copied: self.copied.take(),
            refused: self.context.take_refused(),
        };
        let mut warnings = self.context.take_errors();
        warnings.append(&mut self.surface.warnings);
        let channel = &mut self.browser.borrow_mut().channel;
        for message in self.context.take_console_messages() {
            let line = format!("{:?}: {}", message.level, message.text);
            channel.send(&PageToBrowser::Console(shorten(&line)), &[])?;
        }
        for line in &warnings {
            channel.send(&PageToBrowser::Warning(shorten(line)), &[])?;
        }
        let image = match picture {
            Picture::Same => return channel.send(&PageToBrowser::Unchanged(wishes), &[]),
            Picture::Part(RasterPart { left, top, image }) => {
                let message = PageToBrowser::Moved {
                    left: *left,
                    top: *top,
                    width: image.width(),
                    height: image.height(),
                    wishes,
                };
                return channel.send(&message, &image.to_rgba8());
            }
            Picture::Whole(image) => image,
        };
        let message = PageToBrowser::Rendered {
            width: image.width(),
            height: image.height(),
            view: view_of(&self.surface.renderer),
            wishes,
        };
        channel.send(&message, &image.to_rgba8())
    }
}

/// Run the page's scripts, the events that follow them, and timers due within
/// [`SETTLE_MS`] of virtual time.
fn run_scripts(
    context: &mut WebContext,
    loader: &RefCell<Browser>,
    surface: &RefCell<Surface>,
) -> Result<(), WebError> {
    run_pending_scripts(context)?;
    context.set_ready_state(ReadyState::Interactive);
    run_pending_scripts(context)?;
    // From now on, images are there when scripts ask for a size.
    surface.borrow_mut().show_images();
    context.set_ready_state(ReadyState::Complete);
    for _ in 0..SETTLE_MS / SETTLE_STEP_MS {
        if context.has_new_scripts() {
            run_pending_scripts(context)?;
        }
        answer_fetches(context, loader);
        context.advance_time(SETTLE_STEP_MS, MAX_TIMER_CALLBACKS_PER_STEP)?;
        context.check_observers();
    }
    run_pending_scripts(context)
}

/// Send the requests that scripts made so far, all at the same time. The page
/// gets the answers in the order of the requests, so that it always looks the
/// same.
fn answer_fetches(context: &mut WebContext, loader: &RefCell<Browser>) {
    let requests: Vec<_> = context
        .take_fetches()
        .into_iter()
        .map(|(id, request)| {
            let url = shorten_url(request.url.as_str());
            (id, url, loader.borrow_mut().start_fetch(request))
        })
        .collect();
    for (id, url, number) in requests {
        // The answer can make the page import modules, which needs the loader.
        let result = number
            .and_then(|number| loader.borrow_mut().finish_fetch(number))
            .map_err(|error| format!("failed to fetch {url}: {error}"));
        context.finish_fetch(id, result);
    }
}

fn run_pending_scripts(context: &mut WebContext) -> Result<(), WebError> {
    for _ in 0..MAX_SCRIPT_ROUNDS {
        if context.run_document_scripts()?.is_empty() {
            break;
        }
    }
    Ok(())
}

/// Start to load what the `<link>` elements of a new document name: stylesheets
/// and modules. The scripts that run first can take long.
fn prepare_links(
    document: &Document,
    page_url: &Url,
    viewport: Viewport,
    runs_scripts: bool,
    browser: &mut Browser,
) -> Result<(), DomError> {
    let media = media_context(viewport);
    for node in document.descendants(document.root())? {
        let (href, kind) = if let Some(link) = stylesheet_link(document, node, &media) {
            (link.href, FileKind::Stylesheet)
        } else if runs_scripts && let Some(href) = module_href(document, node) {
            (href, FileKind::Module)
        } else {
            continue;
        };
        if let Ok(url) = page_url.join(&href) {
            browser.prepare(url, kind);
        }
    }
    Ok(())
}

/// The address in `<link rel="modulepreload">`.
fn module_href(document: &Document, node: NodeId) -> Option<String> {
    let NodeKind::Element(element) = document.node(node).ok()?.kind() else {
        return None;
    };
    let mut rel = element.attribute("rel")?.split_ascii_whitespace();
    if element.name() != "link" || !rel.any(|name| name.eq_ignore_ascii_case("modulepreload")) {
        return None;
    }
    let href = element.attribute("href")?.trim();
    (!href.is_empty()).then(|| href.to_owned())
}

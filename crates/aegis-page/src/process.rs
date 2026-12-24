//! The process of a page. It renders in a sandbox, and asks the browser for
//! everything that it needs.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{StdinLock, StdoutLock};
use std::rc::Rc;
use std::sync::Arc;

use aegis_compositor::{MAX_RASTER_DIMENSION, RasterImage};
use aegis_core::{FetchRequest, FetchResponse, Url};
use aegis_css::{MediaContext, MediaQueryList};
use aegis_dom::{Document, DomError, NodeId, NodeKind};
use aegis_html::{HtmlError, parse_document};
use aegis_ipc::page::{
    Action, BrowserToPage, FileKind, LoadError, MAX_UPLOAD_BYTES, Navigation, PageToBrowser,
    PageWishes, RenderPage, ViewChange,
};
use aegis_ipc::{Channel, IpcError, PROTOCOL_VERSION};
use aegis_layout::Viewport;
use aegis_renderer::{LinkedStylesheet, LoadedImage, RenderError, Renderer, load_image};
use aegis_security::{LinuxSandbox, SandboxEnforcer, SandboxProfile};
use aegis_webapi::{
    FetchId, ModuleSource, ReadyState, ScriptFile, ScriptLoader, ScrollRequest, WebContext,
    WebError,
};

use crate::data_url;
use crate::view::{
    choices_of, find_link, scroll_to_fragment, scroll_to_node, text_field_of, view_of,
};

/// Pixels of all decoded images of a page together. Each one takes about 5.3
/// bytes of memory.
const MAX_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;
/// Stands for an image of a tracker.
const EMPTY_IMAGE: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>";
/// Longest part of a page-supplied URL quoted in a warning.
const MAX_QUOTED_URL_CHARS: usize = 200;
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
enum RenderFailure {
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
    if sandbox && let Err(error) = LinuxSandbox.apply(SandboxProfile::Renderer) {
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
            page.answer(Some(&image))?;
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
            } => {
                // Some can be files of the page.
                page.needs_files |= !finished.is_empty();
                browser.borrow_mut().arrived.extend(finished);
                match page.act(action, elapsed_ms.into()) {
                    Ok(image) => page.answer(image.as_ref())?,
                    Err(error) => return browser.borrow_mut().fail(&error),
                }
            }
            BrowserToPage::FindLink { x, y } => {
                let link = find_link(&page.renderer, &page.address, x as f32, y as f32);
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

type BrowserChannel = Channel<StdinLock<'static>, StdoutLock<'static>>;

fn shorten(line: &str) -> String {
    line.chars().take(MAX_LINE_CHARS).collect()
}

/// The browser, as this process sees it.
struct Browser {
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
    fn request(&mut self, url: &Url, kind: FileKind) -> bool {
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
    fn load(&mut self, url: Url, kind: FileKind) -> Result<(Url, Vec<u8>), LoadError> {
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

    fn image(&mut self, url: Url) -> Result<Vec<u8>, LoadError> {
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

/// Decode UTF-8 without the byte order mark.
fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// A page with its scripts, which live as long as the page.
pub(crate) struct OpenPage {
    /// The address that relative ones refer to.
    url: Url,
    /// The address that the user sees. Scripts can change it.
    address: Url,
    browser: Rc<RefCell<Browser>>,
    context: WebContext,
    /// Has the document while no scripts run.
    pub(crate) renderer: Renderer,
    stylesheets: HashMap<Url, Option<Arc<LinkedStylesheet>>>,
    images: ImageCache,
    /// The addresses in `<img>` elements whose images are shown, or failed.
    shown_images: HashMap<NodeId, String>,
    /// Links whose files are there.
    told_links: HashSet<(NodeId, String)>,
    /// Requests of scripts with the numbers that the browser knows.
    fetches: Vec<(FetchId, u32, String)>,
    /// Files arrived, or others can be necessary now.
    needs_files: bool,
    navigations: Vec<Navigation>,
    /// The list whose options the browser shows, or did.
    open_select: Option<NodeId>,
    /// Text for the clipboard.
    pub(crate) copied: Option<String>,
    warnings: Vec<String>,
}

impl OpenPage {
    /// Run the scripts of a page and draw it.
    fn render(
        page: &RenderPage,
        html: &[u8],
        browser: &Rc<RefCell<Browser>>,
    ) -> Result<Self, RenderFailure> {
        let document = parse_document(&decode_text(html))?;
        let viewport = Viewport::new(page.width as f32, page.height as f32);
        prepare_links(&document, &page.url, viewport, &mut browser.borrow_mut())?;

        let mut context = WebContext::new(document)?;
        context.set_page(&page.url, viewport.width, viewport.height);
        let script_loader = Rc::clone(browser);
        context.set_script_loader(script_loader);
        run_scripts(&mut context, browser)?;

        let mut renderer = Renderer::new(viewport);
        // Scripts ran, so fallback content must not be shown.
        renderer.add_author_css("noscript { display: none; }");
        renderer.load_document(Document::new());
        let mut open = Self {
            url: page.url.clone(),
            address: page.url.clone(),
            browser: Rc::clone(browser),
            context,
            renderer,
            stylesheets: HashMap::new(),
            images: ImageCache::default(),
            shown_images: HashMap::new(),
            told_links: HashSet::new(),
            fetches: Vec::new(),
            needs_files: true,
            navigations: Vec::new(),
            open_select: None,
            copied: None,
            warnings: Vec::new(),
        };
        open.move_document();
        open.update()?;
        if page.full_page {
            open.grow(viewport)?;
        }
        browser.borrow_mut().is_open = true;
        Ok(open)
    }

    /// Make the page as tall as its content.
    fn grow(&mut self, viewport: Viewport) -> Result<(), RenderFailure> {
        let layout = self.renderer.layout();
        let content = layout.map_or(0.0, |layout| layout.document_height().ceil());
        let limit = MAX_RASTER_DIMENSION as f32;
        if content > limit {
            self.warnings.push(format!(
                "the page is {content} px tall; the image stops at {MAX_RASTER_DIMENSION} px"
            ));
        }
        let height = content.clamp(viewport.height, limit);
        self.renderer
            .set_viewport(Viewport::new(viewport.width, height));
        self.update()?;
        Ok(())
    }

    /// Move the document from the renderer to the scripts, or back.
    fn move_document(&mut self) {
        if let Some(document) = self.renderer.document_mut() {
            std::mem::swap(document, &mut *self.context.document_mut());
        }
    }

    /// Do something that can run scripts.
    pub(crate) fn with_scripts<T>(&mut self, work: impl FnOnce(&mut WebContext) -> T) -> T {
        self.move_document();
        let result = work(&mut self.context);
        self.move_document();
        result
    }

    /// Do what the user wants and what is due. Returns the image if it changed.
    fn act(
        &mut self,
        action: Action,
        elapsed_ms: u64,
    ) -> Result<Option<RasterImage>, RenderFailure> {
        // The time passed before the action, so that scripts measure right.
        self.context.skip_time(elapsed_ms);
        match action {
            Action::None => {}
            Action::View(change) => self.change_view(change),
            Action::Click { x, y } => {
                let (x, y) = (x as f32, y as f32);
                let target = self.renderer.element_at(x, y).or_else(|| {
                    let document = self.renderer.document()?;
                    document.document_element()
                });
                if let Some(target) = target {
                    let place = self.renderer.text_place_at(target, x, y);
                    self.with_scripts(|context| context.click(target, x, y, place));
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
        Ok(if has_changed {
            Some(self.picture()?)
        } else {
            None
        })
    }

    fn picture(&self) -> Result<RasterImage, RenderFailure> {
        Ok(self.renderer.rasterize()?)
    }

    /// Draw another part of the page, or the page at another size.
    fn change_view(&mut self, change: ViewChange) {
        let renderer = &mut self.renderer;
        match change {
            ViewChange::Resize { width, height } => {
                let (width, height) = (width as f32, height as f32);
                renderer.set_viewport(Viewport::new(width, height));
                // Media queries can ask for other stylesheets.
                self.needs_files = true;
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
            let loaded = self.load_files()?;
            has_changed |= self.draw()?;
            for file in loaded {
                self.with_scripts(|context| match file {
                    LoadedFile::Image(node, size) => context.finish_image(node, size),
                    LoadedFile::Link(node, is_ok) => context.tell_loaded(node, is_ok),
                });
            }
            let scroll = self.renderer.layout().map(|it| it.viewport_scroll());
            if let Some(scroll) = scroll {
                self.with_scripts(|context| context.set_scroll(scroll.x, scroll.y));
            }
            self.start_fetches();
            if !self.has_work() {
                break;
            }
        }
        Ok(has_changed)
    }

    /// Whether there is something to do without waiting for anything.
    fn has_work(&self) -> bool {
        self.renderer.needs_render()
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

    /// Use the files that the document refers to and that are there, and request
    /// the others. Returns what scripts have to know.
    fn load_files(&mut self) -> Result<Vec<LoadedFile>, RenderFailure> {
        let mut loaded = Vec::new();
        if !self.needs_files && !self.renderer.needs_render() {
            return Ok(loaded);
        }
        self.needs_files = false;
        self.load_stylesheets(&mut loaded)?;
        self.load_images(&mut loaded)?;
        Ok(loaded)
    }

    fn load_stylesheets(&mut self, loaded: &mut Vec<LoadedFile>) -> Result<(), RenderFailure> {
        let Some(document) = self.renderer.document() else {
            return Ok(());
        };
        let media = media_context(self.renderer.viewport());
        let browser = &mut *self.browser.borrow_mut();
        let mut links = Vec::new();
        for node in document.descendants(document.root())? {
            let Some(link) = stylesheet_link(document, node, &media) else {
                continue;
            };
            match self.url.join(&link.href) {
                Ok(url) => {
                    // All of them load at the same time.
                    if !self.stylesheets.contains_key(&url) {
                        browser.request(&url, FileKind::Stylesheet);
                    }
                    links.push((node, link, url));
                }
                Err(error) => {
                    if self.told_links.insert((node, link.href.clone())) {
                        let href = shorten_url(&link.href);
                        let warning = format!("failed to load stylesheet {href}: {error}");
                        self.warnings.push(warning);
                        loaded.push(LoadedFile::Link(node, false));
                    }
                }
            }
        }
        let mut sheets = HashMap::new();
        for (node, link, url) in links {
            if !self.stylesheets.contains_key(&url) {
                if !browser.request(&url, FileKind::Stylesheet) {
                    continue;
                }
                let sheet = match browser.load(url.clone(), FileKind::Stylesheet) {
                    Ok((address, text)) => Some(Arc::new(LinkedStylesheet {
                        css: String::from_utf8_lossy(&text).into_owned(),
                        url: address.into(),
                    })),
                    Err(error) => {
                        let href = shorten_url(&link.href);
                        let warning = format!("failed to load stylesheet {href}: {error}");
                        self.warnings.push(warning);
                        None
                    }
                };
                self.stylesheets.insert(url.clone(), sheet);
            }
            let sheet = self.stylesheets.get(&url).and_then(Option::as_ref);
            if self.told_links.insert((node, link.href)) {
                loaded.push(LoadedFile::Link(node, sheet.is_some()));
            }
            if let Some(sheet) = sheet.filter(|_| link.applies) {
                sheets.insert(node, Arc::clone(sheet));
            }
        }
        self.renderer.set_linked_stylesheets(sheets);
        Ok(())
    }

    /// Show the images of `<img src>` elements. One that fails leaves a warning and
    /// a placeholder.
    fn load_images(&mut self, loaded: &mut Vec<LoadedFile>) -> Result<(), RenderFailure> {
        let Some(document) = self.renderer.document() else {
            return Ok(());
        };
        let sources: HashMap<NodeId, String> = document
            .descendants(document.root())?
            .filter_map(|node| Some((node, image_source(document, node)?.to_owned())))
            .collect();
        let new: Vec<(NodeId, String)> = document
            .descendants(document.root())?
            .filter_map(|node| {
                let source = sources.get(&node)?;
                let is_new = self.shown_images.get(&node) != Some(source);
                is_new.then(|| (node, source.clone()))
            })
            .collect();
        let gone: Vec<NodeId> = self
            .shown_images
            .keys()
            .filter(|node| !sources.contains_key(node))
            .copied()
            .collect();
        for node in gone {
            self.shown_images.remove(&node);
            self.renderer.remove_image(node);
            self.context.forget_image(node);
        }

        let browser = &mut *self.browser.borrow_mut();
        let used = sources.values().filter_map(|src| self.url.join(src).ok());
        self.images.make_room(|| used.collect());
        for (_, src) in &new {
            self.images.request(src, &self.url, browser);
        }
        for (node, src) in new {
            // Until then, the image before stays visible.
            if !self.images.request(&src, &self.url, browser) {
                continue;
            }
            let image = self
                .images
                .load(&src, &self.url, browser, &mut self.warnings);
            let size = image.as_ref().map(|image| {
                let size = image.size();
                (size.width.round() as u32, size.height.round() as u32)
            });
            match image {
                Some(image) => self.renderer.set_image(node, image),
                None => self.renderer.remove_image(node),
            }
            self.shown_images.insert(node, src);
            loaded.push(LoadedFile::Image(node, size));
        }
        Ok(())
    }

    /// Render what changed. Returns whether something did.
    fn draw(&mut self) -> Result<bool, RenderFailure> {
        let mut has_changed = self.renderer.render()?.did_work();
        if let Some(request) = self.context.take_scroll_request() {
            match request {
                ScrollRequest::To(x, y) => {
                    self.renderer.scroll_viewport_to(x, y);
                }
                ScrollRequest::Node(node) => scroll_to_node(&mut self.renderer, node),
                ScrollRequest::Fragment(name) => scroll_to_fragment(&mut self.renderer, &name),
            }
            has_changed |= self.renderer.render()?.did_work();
        }
        // Only now it is known which of the images in stylesheets are needed. They
        // do not change the layout.
        let missing: Vec<_> = self
            .renderer
            .missing_style_images()
            .into_iter()
            .map(|url| {
                let base = url.base.as_deref().and_then(|base| Url::parse(base).ok());
                (url, base.unwrap_or_else(|| self.url.clone()))
            })
            .collect();
        let browser = &mut *self.browser.borrow_mut();
        for (url, base) in &missing {
            self.images.request(&url.url, base, browser);
        }
        for (url, base) in missing {
            if !self.images.request(&url.url, &base, browser) {
                continue;
            }
            let image = self
                .images
                .load(&url.url, &base, browser, &mut self.warnings);
            if let Some(image) = image {
                self.images.keep(&url.url, &base);
                self.renderer.set_style_image(url, image);
            }
        }
        has_changed |= self.renderer.render()?.did_work();
        Ok(has_changed)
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
    fn answer(&mut self, image: Option<&RasterImage>) -> Result<(), IpcError> {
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
            navigations: std::mem::take(&mut self.navigations),
            text_field: text_field_of(&self.renderer),
            choices: self.context.take_open_select().and_then(|select| {
                self.open_select = Some(select);
                choices_of(&self.renderer, select)
            }),
            copied: self.copied.take(),
        };
        let mut warnings = self.context.take_errors();
        warnings.append(&mut self.warnings);
        let channel = &mut self.browser.borrow_mut().channel;
        for message in self.context.take_console_messages() {
            let line = format!("{:?}: {}", message.level, message.text);
            channel.send(&PageToBrowser::Console(shorten(&line)), &[])?;
        }
        for line in &warnings {
            channel.send(&PageToBrowser::Warning(shorten(line)), &[])?;
        }
        let Some(image) = image else {
            return channel.send(&PageToBrowser::Unchanged(wishes), &[]);
        };
        let message = PageToBrowser::Rendered {
            width: image.width(),
            height: image.height(),
            view: view_of(&self.renderer),
            wishes,
        };
        channel.send(&message, &image.to_rgba8())
    }
}

/// A file of an element, which scripts can wait for.
enum LoadedFile {
    /// The size, unless it failed.
    Image(NodeId, Option<(u32, u32)>),
    Link(NodeId, bool),
}

fn shorten_url(url: &str) -> String {
    url.chars().take(MAX_QUOTED_URL_CHARS).collect()
}

/// Run the page's scripts, the events that follow them, and timers due within
/// [`SETTLE_MS`] of virtual time.
fn run_scripts(context: &mut WebContext, loader: &RefCell<Browser>) -> Result<(), WebError> {
    run_pending_scripts(context)?;
    context.set_ready_state(ReadyState::Interactive);
    run_pending_scripts(context)?;
    context.set_ready_state(ReadyState::Complete);
    for _ in 0..SETTLE_MS / SETTLE_STEP_MS {
        if context.has_new_scripts() {
            run_pending_scripts(context)?;
        }
        answer_fetches(context, loader);
        context.advance_time(SETTLE_STEP_MS, MAX_TIMER_CALLBACKS_PER_STEP)?;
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
    browser: &mut Browser,
) -> Result<(), DomError> {
    let media = media_context(viewport);
    for node in document.descendants(document.root())? {
        let (href, kind) = if let Some(link) = stylesheet_link(document, node, &media) {
            (link.href, FileKind::Stylesheet)
        } else if let Some(href) = module_href(document, node) {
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

fn media_context(viewport: Viewport) -> MediaContext {
    MediaContext {
        width: viewport.width,
        height: viewport.height,
        ..MediaContext::default()
    }
}

/// Images by their addresses, so that each one is loaded and decoded once.
struct ImageCache {
    pixels_left: u64,
    loaded: HashMap<Url, CachedImage>,
}

struct CachedImage {
    /// `None` if it failed.
    image: Option<LoadedImage>,
    pixels: u64,
    /// The renderer has it as long as the page lives.
    is_kept: bool,
}

impl Default for ImageCache {
    fn default() -> Self {
        Self {
            pixels_left: MAX_IMAGE_PIXELS,
            loaded: HashMap::new(),
        }
    }
}

impl ImageCache {
    /// Start to load an image, unless that happened already. Returns whether
    /// [`Self::load`] can be called now.
    fn request(&self, address: &str, base: &Url, browser: &mut Browser) -> bool {
        match base.join(address) {
            Ok(url) if !self.loaded.contains_key(&url) => browser.request(&url, FileKind::Image),
            // It is there, or never will be.
            _ => true,
        }
    }

    /// Load the image at `address`, which can be relative to `base`. The first
    /// attempt that fails leaves a warning, later ones nothing.
    fn load(
        &mut self,
        address: &str,
        base: &Url,
        browser: &mut Browser,
        warnings: &mut Vec<String>,
    ) -> Option<LoadedImage> {
        let mut warn = |error: &dyn std::fmt::Display| {
            let quoted = shorten_url(address);
            warnings.push(format!("failed to load image {quoted}: {error}"));
        };
        let url = base.join(address).map_err(|error| warn(&error)).ok()?;
        if let Some(known) = self.loaded.get(&url) {
            return known.image.clone();
        }
        let image = browser
            .image(url.clone())
            .and_then(|bytes| load_image(&bytes, self.pixels_left).map_err(LoadError::new));
        let pixels = match &image {
            Ok(LoadedImage::Bitmap(bitmap)) => {
                u64::from(bitmap.width()) * u64::from(bitmap.height())
            }
            _ => 0,
        };
        self.pixels_left -= pixels;
        let image = match image {
            Ok(image) => Some(image),
            Err(error) => {
                warn(&error);
                // Trackers count visitors with invisible images. A placeholder
                // would make them visible.
                error
                    .is_tracker
                    .then(|| load_image(EMPTY_IMAGE, 1).ok())
                    .flatten()
            }
        };
        let cached = CachedImage {
            image: image.clone(),
            pixels,
            is_kept: false,
        };
        self.loaded.insert(url, cached);
        image
    }

    /// The renderer keeps this image from now on.
    fn keep(&mut self, address: &str, base: &Url) {
        let url = base.join(address).ok();
        if let Some(image) = url.and_then(|url| self.loaded.get_mut(&url)) {
            image.is_kept = true;
        }
    }

    /// Forget images that are not in use anymore if there is little place left. A
    /// page can show others for hours.
    fn make_room(&mut self, used: impl FnOnce() -> HashSet<Url>) {
        if self.pixels_left >= MAX_IMAGE_PIXELS / 4 {
            return;
        }
        let used = used();
        self.loaded
            .retain(|url, image| image.is_kept || used.contains(url));
        let pixels: u64 = self.loaded.values().map(|image| image.pixels).sum();
        self.pixels_left = MAX_IMAGE_PIXELS.saturating_sub(pixels);
    }
}

fn image_source(document: &Document, node: NodeId) -> Option<&str> {
    let NodeKind::Element(element) = document.node(node).ok()?.kind() else {
        return None;
    };
    element
        .attribute("src")
        .map(str::trim)
        .filter(|src| element.name() == "img" && !src.is_empty())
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

/// A `<link>` element that names a stylesheet.
struct StylesheetLink {
    href: String,
    /// Otherwise, only its `load` event matters. Pages use that to replace the
    /// `media` or `rel` attribute once the file is there.
    applies: bool,
}

fn stylesheet_link(
    document: &Document,
    node: NodeId,
    media: &MediaContext,
) -> Option<StylesheetLink> {
    let NodeKind::Element(element) = document.node(node).ok()?.kind() else {
        return None;
    };
    if element.name() != "link" || element.attribute("disabled").is_some() {
        return None;
    }
    let rel = element.attribute("rel")?.to_ascii_lowercase();
    let has_rel = |name| rel.split_ascii_whitespace().any(|token| token == name);
    let is_preload = has_rel("preload")
        && element
            .attribute("as")
            .is_some_and(|kind| kind.eq_ignore_ascii_case("style"));
    let is_stylesheet = has_rel("stylesheet") && !has_rel("alternate");
    let matches = element
        .attribute("media")
        .filter(|query| !query.trim().is_empty())
        .is_none_or(|query| {
            MediaQueryList::parse_str(query).is_some_and(|query| query.matches(media))
        });
    let applies = is_stylesheet && matches;
    let is_awaited = (is_stylesheet || is_preload) && element.attribute("onload").is_some();
    let href = element.attribute("href")?.trim();
    (!href.is_empty() && (applies || is_awaited)).then(|| StylesheetLink {
        href: href.to_owned(),
        applies,
    })
}

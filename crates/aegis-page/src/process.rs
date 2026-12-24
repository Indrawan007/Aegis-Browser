//! The process of a page. It renders in a sandbox, and asks the browser for
//! everything that it needs.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{StdinLock, StdoutLock};
use std::rc::Rc;

use aegis_compositor::{MAX_RASTER_DIMENSION, RasterImage};
use aegis_core::{FetchRequest, FetchResponse, Url};
use aegis_css::{MediaContext, MediaQueryList};
use aegis_dom::{Document, DomError, NodeId, NodeKind};
use aegis_html::{HtmlError, parse_document};
use aegis_ipc::page::{
    BrowserToPage, FileKind, LoadError, MAX_UPLOAD_BYTES, PageToBrowser, PageView, RenderPage,
    ViewChange,
};
use aegis_ipc::{Channel, IpcError, PROTOCOL_VERSION};
use aegis_layout::Viewport;
use aegis_renderer::{LoadedImage, RenderError, Renderer, load_image};
use aegis_security::{LinuxSandbox, SandboxEnforcer, SandboxProfile};
use aegis_webapi::{ModuleSource, ReadyState, ScriptFile, ScriptLoader, WebContext, WebError};

use crate::data_url;
use crate::view::{find_link, scroll_to_fragment, view_of};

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
    let result = render(&page, &html, &browser);
    let channel = &mut browser.borrow_mut().channel;
    let mut renderer = match result {
        Ok(output) => {
            for line in &output.console {
                channel.send(&PageToBrowser::Console(shorten(line)), &[])?;
            }
            for line in &output.warnings {
                channel.send(&PageToBrowser::Warning(shorten(line)), &[])?;
            }
            send_picture(channel, &output.image, view_of(&output.renderer))?;
            output.renderer
        }
        Err(error) => return send_failure(channel, &error),
    };
    // The browser closes a page by leaving.
    while let Ok((message, _)) = channel.receive(|_| 0) {
        match message {
            BrowserToPage::View(change) => match change_view(&mut renderer, change) {
                Ok(image) => send_picture(channel, &image, view_of(&renderer))?,
                Err(error) => return send_failure(channel, &error),
            },
            BrowserToPage::FindLink { x, y } => {
                let link = find_link(&renderer, &page.url, x as f32, y as f32);
                // One that is extremely long.
                let link = link.filter(|link| link.as_str().len() <= MAX_LINK_BYTES);
                channel.send(&PageToBrowser::Link(link), &[])?;
            }
            // The page did not ask for anything.
            _ => break,
        }
    }
    Ok(())
}

type BrowserChannel = Channel<StdinLock<'static>, StdoutLock<'static>>;

fn send_picture(
    channel: &mut BrowserChannel,
    image: &RasterImage,
    view: PageView,
) -> Result<(), IpcError> {
    let message = PageToBrowser::Rendered {
        width: image.width(),
        height: image.height(),
        view,
    };
    channel.send(&message, &image.to_rgba8())
}

fn send_failure(channel: &mut BrowserChannel, error: &RenderFailure) -> Result<(), IpcError> {
    channel.send(&PageToBrowser::Failed(shorten(&error.to_string())), &[])
}

/// Draw another part of the page, or the page at another size.
fn change_view(renderer: &mut Renderer, change: ViewChange) -> Result<RasterImage, RenderFailure> {
    match change {
        ViewChange::Resize { width, height } => {
            renderer.set_viewport(Viewport::new(width as f32, height as f32));
        }
        ViewChange::ScrollTo { x, y } => {
            renderer.scroll_viewport_to(x as f32, y as f32);
        }
        ViewChange::ScrollAt { x, y, dx, dy } => {
            renderer.scroll_at(x as f32, y as f32, dx as f32, dy as f32);
        }
        ViewChange::ScrollToFragment(fragment) => scroll_to_fragment(renderer, &fragment),
    }
    renderer.render()?;
    {
        let d = renderer.document().unwrap(); let l = renderer.layout().unwrap(); let st = renderer.styles().unwrap();
        eprintln!("SCROLL {:?}", l.viewport_scroll());
        for b in l.boxes() { if let Some(n) = b.node { if let Some(s) = st.get(n) {
            let depth = d.ancestors(n).unwrap().count();
            if s.overflow_y != aegis_style::Overflow::Visible && b.rect.height > 300.0 || depth < 4 && b.kind != aegis_layout::BoxKind::Text {
                let anc: Vec<String> = d.ancestors(n).unwrap().take(5).filter_map(|a| Some(format!("{}.{}", d.tag_name(a).ok()?, d.attribute(a,"class").ok()?.unwrap_or("")))).collect();
                eprintln!("BOX {} id {:?} class {:?} {:?} {:?} {:?} pos {:?} vis {} op {} scroll {} {} < {:?}", d.tag_name(n).unwrap(), d.attribute(n,"id").unwrap(), d.attribute(n,"class").unwrap(), b.rect, s.overflow_x, s.overflow_y, s.position, s.visible, s.opacity, b.scroll_height, l.scroll_offset(n).y, anc);
            }
        }}}
    }
    Ok(renderer.rasterize()?)
}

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
}

impl Browser {
    fn new(channel: BrowserChannel) -> Self {
        Self {
            channel,
            next_id: 0,
            prepared: HashMap::new(),
            modules: HashSet::new(),
        }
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

    fn wait(&mut self, id: u32) -> Result<(BrowserToPage, Vec<u8>), LoadError> {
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

struct Output {
    image: RasterImage,
    renderer: Renderer,
    console: Vec<String>,
    warnings: Vec<String>,
}

/// Run the scripts of a page and draw it.
fn render(
    page: &RenderPage,
    html: &[u8],
    browser: &Rc<RefCell<Browser>>,
) -> Result<Output, RenderFailure> {
    let page_url = &page.url;
    let document = parse_document(&decode_text(html))?;
    let viewport = Viewport::new(page.width as f32, page.height as f32);
    prepare_links(&document, page_url, viewport, &mut browser.borrow_mut())?;

    let mut context = WebContext::new(document)?;
    context.set_page(page_url, viewport.width, viewport.height);
    let script_loader = Rc::clone(browser);
    context.set_script_loader(script_loader);
    run_scripts(&mut context, browser)?;
    let mut warnings = context.take_errors();
    let console = context
        .console_messages()
        .into_iter()
        .map(|message| format!("{:?}: {}", message.level, message.text))
        .collect();
    let mut document = std::mem::replace(&mut *context.document_mut(), Document::new());
    drop(context);
    let loader = &mut *browser.borrow_mut();

    let stylesheets = inline_stylesheets(&mut document, page_url, viewport, loader, &mut warnings)?;

    let mut images = ImageLoader::new(loader);
    let content = load_images(&document, page_url, &mut images, &mut warnings)?;

    let mut renderer = Renderer::new(viewport);
    // Scripts ran, so fallback content must not be shown.
    renderer.add_author_css("noscript { display: none; }");
    renderer.load_document(document);
    for (style, url) in stylesheets {
        renderer.set_stylesheet_url(style, url);
    }
    for (node, image) in content {
        renderer.set_image(node, image);
    }
    renderer.render()?;
    if page.full_page {
        let content = renderer
            .layout()
            .map_or(0.0, |layout| layout.document_height())
            .ceil();
        let limit = MAX_RASTER_DIMENSION as f32;
        if content > limit {
            warnings.push(format!(
                "the page is {content} px tall; the image stops at {MAX_RASTER_DIMENSION} px"
            ));
        }
        renderer.set_viewport(Viewport::new(
            viewport.width,
            content.clamp(viewport.height, limit),
        ));
        renderer.render()?;
    }
    // Only now it is known which of the images in stylesheets are needed. They
    // do not change the layout.
    let missing: Vec<_> = renderer
        .missing_style_images()
        .into_iter()
        .map(|url| {
            let base = url.base.as_deref().and_then(|base| Url::parse(base).ok());
            (url, base.unwrap_or_else(|| page_url.clone()))
        })
        .collect();
    for (url, base) in &missing {
        images.prepare(&url.url, base);
    }
    for (url, base) in missing {
        if let Some(image) = images.load(&url.url, &base, &mut warnings) {
            renderer.set_style_image(url, image);
        }
    }
    renderer.render()?;

    Ok(Output {
        image: renderer.rasterize()?,
        renderer,
        console,
        warnings,
    })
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
            let url: String = request
                .url
                .as_str()
                .chars()
                .take(MAX_QUOTED_URL_CHARS)
                .collect();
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
        let (href, kind) = if let Some(href) = stylesheet_href(document, node, &media) {
            (href, FileKind::Stylesheet)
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

/// Replace each applicable `<link rel="stylesheet">` with a `<style>` element
/// holding the fetched text. Substituting in place keeps the cascade order
/// between external and embedded stylesheets. Returns the new elements with the
/// addresses that their content came from.
fn inline_stylesheets(
    document: &mut Document,
    page_url: &Url,
    viewport: Viewport,
    loader: &mut Browser,
    warnings: &mut Vec<String>,
) -> Result<Vec<(NodeId, Url)>, DomError> {
    let media = media_context(viewport);
    let links: Vec<(NodeId, String)> = document
        .descendants(document.root())?
        .filter_map(|node| Some((node, stylesheet_href(document, node, &media)?)))
        .collect();
    // Scripts can have added some.
    for (_, href) in &links {
        if let Ok(url) = page_url.join(href) {
            loader.prepare(url, FileKind::Stylesheet);
        }
    }
    let mut stylesheets = Vec::new();
    for (link, href) in links {
        let file = page_url
            .join(&href)
            .map_err(LoadError::new)
            .and_then(|url| loader.load(url, FileKind::Stylesheet));
        let (address, text) = match file {
            Ok(file) => file,
            Err(error) => {
                warnings.push(format!("failed to load stylesheet {href}: {error}"));
                continue;
            }
        };
        let Some(parent) = document.node(link)?.parent() else {
            continue;
        };
        let style = document.create_element("style")?;
        document.append_text(style, &String::from_utf8_lossy(&text))?;
        document.insert_before(parent, style, Some(link))?;
        document.remove_child(parent, link)?;
        stylesheets.push((style, address));
    }
    Ok(stylesheets)
}

/// Fetches and decodes images, each address once.
struct ImageLoader<'a> {
    loader: &'a mut Browser,
    pixels_left: u64,
    loaded: HashMap<Url, Option<LoadedImage>>,
}

impl<'a> ImageLoader<'a> {
    fn new(loader: &'a mut Browser) -> Self {
        Self {
            loader,
            pixels_left: MAX_IMAGE_PIXELS,
            loaded: HashMap::new(),
        }
    }

    /// Start to load an image that will be needed.
    fn prepare(&mut self, address: &str, base: &Url) {
        if let Ok(url) = base.join(address)
            && !self.loaded.contains_key(&url)
        {
            self.loader.prepare(url, FileKind::Image);
        }
    }

    /// Load the image at `address`, which can be relative to `base`. The first
    /// attempt that fails leaves a warning, later ones nothing.
    fn load(
        &mut self,
        address: &str,
        base: &Url,
        warnings: &mut Vec<String>,
    ) -> Option<LoadedImage> {
        let mut warn = |error: &dyn std::fmt::Display| {
            let quoted: String = address.chars().take(MAX_QUOTED_URL_CHARS).collect();
            warnings.push(format!("failed to load image {quoted}: {error}"));
        };
        let url = base.join(address).map_err(|error| warn(&error)).ok()?;
        if let Some(image) = self.loaded.get(&url) {
            return image.clone();
        }
        let image = self
            .loader
            .image(url.clone())
            .and_then(|bytes| load_image(&bytes, self.pixels_left).map_err(LoadError::new));
        if let Ok(LoadedImage::Bitmap(bitmap)) = &image {
            self.pixels_left -= u64::from(bitmap.width()) * u64::from(bitmap.height());
        }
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
        self.loaded.insert(url, image.clone());
        image
    }
}

/// Load the images of `<img src>` elements. One that fails leaves a warning and a
/// placeholder.
fn load_images(
    document: &Document,
    page_url: &Url,
    loader: &mut ImageLoader<'_>,
    warnings: &mut Vec<String>,
) -> Result<Vec<(NodeId, LoadedImage)>, DomError> {
    for node in document.descendants(document.root())? {
        if let Some(src) = image_source(document, node) {
            loader.prepare(src, page_url);
        }
    }
    let mut images = Vec::new();
    for node in document.descendants(document.root())? {
        let Some(src) = image_source(document, node) else {
            continue;
        };
        if let Some(image) = loader.load(src, page_url, warnings) {
            images.push((node, image));
        }
    }
    Ok(images)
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

fn stylesheet_href(document: &Document, node: NodeId, media: &MediaContext) -> Option<String> {
    let NodeKind::Element(element) = document.node(node).ok()?.kind() else {
        return None;
    };
    if element.name() != "link" || element.attribute("disabled").is_some() {
        return None;
    }
    let rel = element.attribute("rel")?.to_ascii_lowercase();
    let mut is_stylesheet = false;
    for token in rel.split_ascii_whitespace() {
        match token {
            "stylesheet" => is_stylesheet = true,
            "alternate" => return None,
            _ => {}
        }
    }
    let applies = element
        .attribute("media")
        .filter(|query| !query.trim().is_empty())
        .is_none_or(|query| {
            MediaQueryList::parse_str(query).is_some_and(|query| query.matches(media))
        });
    element
        .attribute("href")
        .map(str::trim)
        .filter(|href| is_stylesheet && applies && !href.is_empty())
        .map(str::to_owned)
}

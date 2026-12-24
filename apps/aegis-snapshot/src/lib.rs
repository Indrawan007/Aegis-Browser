#![forbid(unsafe_code)]
//! Load one web page and render it to an image.
//!
//! This is the first end-to-end path through the engine: the document and its
//! subresources are fetched through the browser-side privacy policy
//! (`aegis-browser`), scripts run against the DOM (`aegis-webapi`), and
//! the result is styled, laid out, and rasterized (`aegis-renderer`).
//!
//! Everything runs in one process **without an OS sandbox**. Callers must gate
//! untrusted content accordingly; see `src/main.rs`.

mod data_url;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aegis_browser::{BrowserError, BrowserNetwork, BrowserRequest};
use aegis_compositor::{MAX_RASTER_DIMENSION, RasterImage};
use aegis_core::{
    BlockReason, CredentialMode, FetchMode, FetchRequest, FetchResponse, Origin, RedirectMode,
    RequestMethod, ResourceType, Site, Url,
};
use aegis_css::{MediaContext, MediaQueryList};
use aegis_dom::{Document, DomError, NodeId, NodeKind};
use aegis_html::{HtmlError, parse_document};
use aegis_layout::Viewport;
use aegis_network::{NetworkConfig, NetworkError, NetworkResponse};
use aegis_privacy::PrivacyConfig;
use aegis_renderer::{LoadedImage, RenderError, Renderer, load_image};
use aegis_storage::{StorageConfig, StorageError, StorageService};
use aegis_webapi::{ModuleSource, ReadyState, ScriptLoader, WebContext, WebError};

/// Maximum number of scripts and stylesheets fetched for one page.
const MAX_SUBRESOURCES: usize = 64;
/// Maximum number of modules fetched for one page.
const MAX_MODULES: usize = 256;
/// Maximum number of different images fetched for one page.
const MAX_IMAGES: usize = 128;
/// Pixels of all decoded images of a page together. Each one takes about 5.3
/// bytes of memory.
const MAX_IMAGE_PIXELS: u64 = 32 * 1024 * 1024;
/// Requests that scripts of one page can make with `fetch` and
/// `XMLHttpRequest`.
const MAX_FETCHES: usize = 64;
/// Bytes of all responses to them together.
const MAX_FETCH_BYTES: usize = 64 * 1024 * 1024;
/// Time for all of them together, so that a server that never answers leaves
/// some for the stylesheets and images.
const MAX_FETCH_TIME: Duration = Duration::from_secs(15);
/// Stands for an image of a tracker.
const EMPTY_IMAGE: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>";
/// Longest part of a page-supplied URL quoted in a warning.
const MAX_QUOTED_URL_CHARS: usize = 200;
/// Scripts may insert further scripts; bound how often the document is rescanned.
const MAX_SCRIPT_ROUNDS: usize = 8;
/// Virtual time granted to timers before the page is painted.
const SETTLE_MS: u64 = 1_000;
const SETTLE_STEP_MS: u64 = 10;
const MAX_TIMER_CALLBACKS_PER_STEP: usize = 256;

/// What to render and under which limits.
#[derive(Clone, Debug)]
pub struct SnapshotOptions {
    /// Viewport width in CSS pixels.
    pub width: u32,
    /// Viewport height in CSS pixels.
    pub height: u32,
    /// Grow the image to the document height, up to the rasterizer limit.
    pub full_page: bool,
    /// Domains (including their subdomains) treated as trackers, besides the
    /// bundled list.
    pub blocked_domains: Vec<String>,
    /// Domains (including their subdomains) never treated as trackers.
    pub allowed_domains: Vec<String>,
    /// Wall-clock budget for all network requests together.
    pub network_budget: Duration,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 768,
            full_page: false,
            blocked_domains: Vec::new(),
            allowed_domains: Vec::new(),
            network_budget: Duration::from_secs(60),
        }
    }
}

/// A rendered page.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub image: RasterImage,
    /// Address of the document after redirects.
    pub url: Url,
    pub status: u16,
    /// Console output of the page. Untrusted text.
    pub console: Vec<String>,
    /// Problems that did not prevent rendering. May contain untrusted text.
    pub warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("only http and https URLs are supported, got `{0}`")]
    UnsupportedUrl(String),
    #[error("viewport must be between 1 and {MAX_RASTER_DIMENSION} pixels per side")]
    InvalidViewport,
    #[error("the network budget was used up before the document loaded")]
    Timeout,
    #[error("cannot render content type `{0}`")]
    UnsupportedContentType(String),
    #[error("could not start the network runtime: {0}")]
    Runtime(#[from] std::io::Error),
    #[error(transparent)]
    Browser(#[from] BrowserError),
    #[error(transparent)]
    Network(#[from] NetworkError),
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Html(#[from] HtmlError),
    #[error(transparent)]
    Web(#[from] WebError),
    #[error(transparent)]
    Dom(#[from] DomError),
    #[error(transparent)]
    Render(#[from] RenderError),
}

/// Fetch, script, and render the page at `url`.
///
/// Nothing is persisted: cookies and privacy events live in an in-memory
/// profile that is dropped when this function returns. Must not be called from
/// within an async runtime.
pub fn snapshot(url: &Url, options: &SnapshotOptions) -> Result<Snapshot, SnapshotError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(SnapshotError::UnsupportedUrl(url.scheme().to_owned()));
    }
    let sides = 1..=MAX_RASTER_DIMENSION;
    if !sides.contains(&options.width) || !sides.contains(&options.height) {
        return Err(SnapshotError::InvalidViewport);
    }

    let mut loader = PageLoader::new(url, options)?;
    let response = loader.navigate(url)?;
    let mut warnings = Vec::new();
    if !(200..300).contains(&response.status) {
        warnings.push(format!("the server answered with HTTP {}", response.status));
    }
    check_content_type(&response, &mut warnings)?;

    let page_url = response.url.clone();
    let text = response.body_text();
    let document = parse_document(text.strip_prefix('\u{feff}').unwrap_or(&text))?;

    let mut context = WebContext::new(document)?;
    context.set_page(&page_url, options.width as f32, options.height as f32);
    let loader = Rc::new(RefCell::new(loader));
    let script_loader = Rc::clone(&loader);
    context.set_script_loader(script_loader);
    run_scripts(&mut context, &loader)?;
    warnings.extend(context.take_errors());
    let console = context
        .console_messages()
        .into_iter()
        .map(|message| format!("{:?}: {}", message.level, message.text))
        .collect();
    let mut document = std::mem::replace(&mut *context.document_mut(), Document::new());
    drop(context);
    let loader = &mut *loader.borrow_mut();

    let viewport = Viewport::new(options.width as f32, options.height as f32);
    let stylesheets =
        inline_stylesheets(&mut document, &page_url, viewport, loader, &mut warnings)?;

    let mut images = ImageLoader::new(loader);
    let content = load_images(&document, &page_url, &mut images, &mut warnings)?;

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
    if options.full_page {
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
    for url in renderer.missing_style_images() {
        let base = url.base.as_deref().and_then(|base| Url::parse(base).ok());
        let base = base.as_ref().unwrap_or(&page_url);
        if let Some(image) = images.load(&url.url, base, &mut warnings) {
            renderer.set_style_image(url, image);
        }
    }
    renderer.render()?;

    Ok(Snapshot {
        image: renderer.rasterize()?,
        url: page_url,
        status: response.status,
        console,
        warnings,
    })
}

/// Encode an image as an RGBA8 PNG.
pub fn encode_png(image: &RasterImage) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.to_rgba8())?;
    writer.finish()?;
    Ok(out)
}

/// Why a subresource is missing. The texts are for the user.
#[derive(Debug, thiserror::Error)]
enum LoadError {
    #[error("{0}")]
    Tracker(String),
    #[error("{0}")]
    Other(String),
}

/// Blocking loader that sends every request through the browser policy layer.
struct PageLoader {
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
    fn new(url: &Url, options: &SnapshotOptions) -> Result<Self, SnapshotError> {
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
    fn navigate(&mut self, url: &Url) -> Result<NetworkResponse, SnapshotError> {
        let request = BrowserRequest::document_get(self.top_level_site.clone(), url.clone());
        let response = self.fetch(request)?;
        self.top_level_site = site_of(&response.url)?;
        self.origin = Origin::from_url(&response.url);
        Ok(response)
    }

    /// Load a script or stylesheet.
    fn subresource(
        &mut self,
        url: Url,
        resource_type: ResourceType,
    ) -> Result<NetworkResponse, String> {
        if self.subresources_left == 0 {
            return Err(format!("page exceeds {MAX_SUBRESOURCES} subresources"));
        }
        self.subresources_left -= 1;
        self.fetch_subresource(url, resource_type)
            .map_err(|error| error.to_string())
    }

    fn image(&mut self, url: Url) -> Result<Vec<u8>, LoadError> {
        if url.scheme() == "data" {
            return data_url::decode(url.as_str()).map_err(LoadError::Other);
        }
        if self.images_left == 0 {
            let message = format!("page exceeds {MAX_IMAGES} images");
            return Err(LoadError::Other(message));
        }
        self.images_left -= 1;
        Ok(self.fetch_subresource(url, ResourceType::Image)?.body)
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
            .map_err(|error| match error {
                SnapshotError::Browser(BrowserError::Blocked(BlockReason::Tracker)) => {
                    LoadError::Tracker(error.to_string())
                }
                _ => LoadError::Other(error.to_string()),
            })?;
        if !(200..300).contains(&response.status) {
            return Err(LoadError::Other(format!("HTTP {}", response.status)));
        }
        Ok(response)
    }
}

impl ScriptLoader for PageLoader {
    fn load(&mut self, url: &str) -> Result<String, String> {
        let url = Url::parse(url).map_err(|error| error.to_string())?;
        let response = self.subresource(url, ResourceType::Script)?;
        Ok(response.body_text())
    }

    /// Scripts can read what a module exports, and with JSON the whole file. So
    /// other origins must agree.
    fn load_module(&mut self, url: &str, is_json: bool) -> Result<ModuleSource, String> {
        if self.modules_left == 0 {
            return Err(format!("page exceeds {MAX_MODULES} modules"));
        }
        self.modules_left -= 1;
        let request = FetchRequest {
            url: Url::parse(url).map_err(|error| error.to_string())?,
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
        let text = String::from_utf8_lossy(&response.body);
        Ok(ModuleSource {
            url: response.url.map_or_else(|| url.to_owned(), Into::into),
            text: text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned(),
        })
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

fn site_of(url: &Url) -> Result<Site, SnapshotError> {
    Site::from_url(url).ok_or_else(|| SnapshotError::UnsupportedUrl(url.scheme().to_owned()))
}

fn check_content_type(
    response: &NetworkResponse,
    warnings: &mut Vec<String>,
) -> Result<(), SnapshotError> {
    let Some(value) = response.header("content-type") else {
        return Ok(());
    };
    let value = value.to_ascii_lowercase();
    let mut parts = value.split(';').map(str::trim);
    let mime = parts.next().unwrap_or_default();
    if !matches!(mime, "" | "text/html" | "application/xhtml+xml") {
        return Err(SnapshotError::UnsupportedContentType(mime.to_owned()));
    }
    let charset = parts
        .find_map(|part| part.strip_prefix("charset="))
        .map(|charset| charset.trim_matches('"'));
    if let Some(charset) = charset
        && !matches!(charset, "utf-8" | "utf8" | "us-ascii")
    {
        warnings.push(format!(
            "charset `{charset}` is not supported; the page was decoded as UTF-8"
        ));
    }
    Ok(())
}

/// Run the page's scripts, the events that follow them, and timers due within
/// [`SETTLE_MS`] of virtual time.
fn run_scripts(context: &mut WebContext, loader: &RefCell<PageLoader>) -> Result<(), WebError> {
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

/// Send the requests that scripts made so far.
fn answer_fetches(context: &mut WebContext, loader: &RefCell<PageLoader>) {
    for (id, request) in context.take_fetches() {
        let url: String = request
            .url
            .as_str()
            .chars()
            .take(MAX_QUOTED_URL_CHARS)
            .collect();
        // The answer can make the page import modules, which needs the loader.
        let result = loader
            .borrow_mut()
            .script_fetch(request)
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

/// Replace each applicable `<link rel="stylesheet">` with a `<style>` element
/// holding the fetched text. Substituting in place keeps the cascade order
/// between external and embedded stylesheets. Returns the new elements with the
/// addresses that their content came from.
fn inline_stylesheets(
    document: &mut Document,
    page_url: &Url,
    viewport: Viewport,
    loader: &mut PageLoader,
    warnings: &mut Vec<String>,
) -> Result<Vec<(NodeId, Url)>, DomError> {
    let media = MediaContext {
        width: viewport.width,
        height: viewport.height,
        ..MediaContext::default()
    };
    let links: Vec<(NodeId, String)> = document
        .descendants(document.root())?
        .filter_map(|node| Some((node, stylesheet_href(document, node, &media)?)))
        .collect();
    let mut stylesheets = Vec::new();
    for (link, href) in links {
        let response = page_url
            .join(&href)
            .map_err(|error| error.to_string())
            .and_then(|url| loader.subresource(url, ResourceType::Stylesheet));
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                warnings.push(format!("failed to load stylesheet {href}: {error}"));
                continue;
            }
        };
        let Some(parent) = document.node(link)?.parent() else {
            continue;
        };
        let style = document.create_element("style")?;
        document.append_text(style, &response.body_text())?;
        document.insert_before(parent, style, Some(link))?;
        document.remove_child(parent, link)?;
        stylesheets.push((style, response.url));
    }
    Ok(stylesheets)
}

/// Fetches and decodes images, each address once.
struct ImageLoader<'a> {
    loader: &'a mut PageLoader,
    pixels_left: u64,
    loaded: HashMap<Url, Option<LoadedImage>>,
}

impl<'a> ImageLoader<'a> {
    fn new(loader: &'a mut PageLoader) -> Self {
        Self {
            loader,
            pixels_left: MAX_IMAGE_PIXELS,
            loaded: HashMap::new(),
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
        let image = self.loader.image(url.clone()).and_then(|bytes| {
            load_image(&bytes, self.pixels_left)
                .map_err(|error| LoadError::Other(error.to_string()))
        });
        if let Ok(LoadedImage::Bitmap(bitmap)) = &image {
            self.pixels_left -= u64::from(bitmap.width()) * u64::from(bitmap.height());
        }
        let image = match image {
            Ok(image) => Some(image),
            Err(error) => {
                warn(&error);
                // Trackers count visitors with invisible images. A placeholder
                // would make them visible.
                matches!(error, LoadError::Tracker(_))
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

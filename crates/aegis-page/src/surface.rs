//! How a page looks: its renderer, with the files that it shows.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use aegis_compositor::ImageBitmap;
use aegis_core::{Point, Rect, Size, Url};
use aegis_css::{MediaContext, MediaQueryList};
use aegis_dom::{Document, NodeId, NodeKind};
use aegis_ipc::page::{FileKind, LoadError};
use aegis_layout::Viewport;
use aegis_renderer::{
    Animation, AnimationFrame, LinkedStylesheet, LoadedImage, Renderer, load_image,
};
use aegis_webapi::{ElementBox, PageLayout, ScrollRequest};

use crate::measure;
use crate::process::{Browser, RenderFailure};
use crate::view::{scroll_to_fragment, scroll_to_node};

/// Pixels of all decoded images of a page together. Each one takes about 5.3
/// bytes of memory.
const MAX_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;
const BYTES_PER_PIXEL: u64 = 5;
/// Shortest time between two pictures only because an image moves. A faster one skips
/// frames.
const MIN_FRAME_MS: u64 = 40;
/// Frames that a late image skips, at most. Otherwise it goes on as if it was not late.
const MAX_SKIPPED_FRAMES: usize = 3;
/// Stands for an image of a tracker.
const EMPTY_IMAGE: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>";
/// Longest part of a page-supplied URL quoted in a warning.
const MAX_QUOTED_URL_CHARS: usize = 200;
/// Scripts that change the page and ask for a size in turns make the whole layout
/// run each time. This bounds the nodes of all those layouts together, until the
/// browser hears from the page again.
const MAX_LAYOUT_NODES: usize = 1_000_000;

/// Everything that determines the picture of a page, except for the document while
/// scripts run.
pub(crate) struct Surface {
    /// The address that relative ones refer to.
    url: Url,
    browser: Rc<RefCell<Browser>>,
    /// Has the document while no scripts run.
    pub(crate) renderer: Renderer,
    stylesheets: HashMap<Url, Option<Arc<LinkedStylesheet>>>,
    images: ImageCache,
    /// The addresses in `<img>` elements whose images are shown, or failed.
    shown_images: HashMap<NodeId, String>,
    /// Links whose files are there.
    told_links: HashSet<(NodeId, String)>,
    /// Files arrived, or others can be necessary now.
    needs_stylesheets: bool,
    needs_images: bool,
    /// The first scripts do not wait for images.
    has_images: bool,
    /// What scripts have to know, in turn.
    loaded: Vec<LoadedFile>,
    /// How far elements were scrolled when scripts heard of it.
    told_scrolls: BTreeMap<NodeId, Point>,
    /// A script needed the picture before the browser did.
    is_painted: bool,
    /// The time that moving images know.
    clock_ms: u64,
    /// What is left of [`MAX_LAYOUT_NODES`].
    layout_nodes_left: usize,
    pub(crate) warnings: Vec<String>,
}

impl Surface {
    pub(crate) fn new(
        url: &Url,
        viewport: Viewport,
        runs_scripts: bool,
        browser: &Rc<RefCell<Browser>>,
    ) -> Self {
        let mut renderer = Renderer::new(viewport);
        if runs_scripts {
            // What is there instead of them must not be shown.
            renderer.add_author_css("noscript { display: none; }");
        }
        renderer.load_document(Document::new());
        Self {
            url: url.clone(),
            browser: Rc::clone(browser),
            renderer,
            stylesheets: HashMap::new(),
            images: ImageCache::default(),
            shown_images: HashMap::new(),
            told_links: HashSet::new(),
            needs_stylesheets: true,
            needs_images: true,
            has_images: false,
            loaded: Vec::new(),
            told_scrolls: BTreeMap::new(),
            is_painted: false,
            clock_ms: 0,
            layout_nodes_left: MAX_LAYOUT_NODES,
            warnings: Vec::new(),
        }
    }

    /// Exchange the document with another one.
    pub(crate) fn swap_document(&mut self, document: &mut Document) {
        if let Some(own) = self.renderer.document_mut() {
            std::mem::swap(own, document);
        }
    }

    /// Look for files again. Some arrived, or the document can refer to others.
    pub(crate) fn expect_files(&mut self) {
        self.needs_stylesheets = true;
        self.needs_images = true;
    }

    /// Load images too from now on.
    pub(crate) fn show_images(&mut self) {
        self.has_images = true;
    }

    /// Let scripts ask for the layout as often as at the start.
    pub(crate) fn allow_layouts(&mut self) {
        self.layout_nodes_left = MAX_LAYOUT_NODES;
    }

    pub(crate) fn pass_time(&mut self, elapsed_ms: u64) {
        self.clock_ms += elapsed_ms;
    }

    /// Let the visible images show the frames that are due. Returns where they are.
    /// Nothing else of the picture changes.
    pub(crate) fn animate(&mut self) -> Option<Rect> {
        self.images.animate(self.clock_ms, &mut self.renderer)
    }

    /// Time until a visible image shows its next frame.
    pub(crate) fn next_frame_ms(&self) -> Option<u64> {
        let due = self.images.next_frame()?;
        Some(due.saturating_sub(self.clock_ms).max(MIN_FRAME_MS))
    }

    /// Whether there is something to draw, or to tell scripts.
    pub(crate) fn has_work(&self) -> bool {
        self.renderer.needs_render() || self.is_painted || !self.loaded.is_empty()
    }

    /// Remove and return the files that arrived.
    pub(crate) fn take_loaded(&mut self) -> Vec<LoadedFile> {
        std::mem::take(&mut self.loaded)
    }

    /// The elements whose content was scrolled since the last time.
    pub(crate) fn take_scrolled(&mut self) -> Vec<NodeId> {
        let Some(layout) = self.renderer.layout() else {
            return Vec::new();
        };
        let now: BTreeMap<_, _> = layout.scroll_offsets().collect();
        let before = std::mem::replace(&mut self.told_scrolls, now);
        let place =
            |scrolls: &BTreeMap<_, _>, node| scrolls.get(&node).copied().unwrap_or_default();
        self.told_scrolls
            .keys()
            .copied()
            .filter(|&node| place(&before, node) != place(&self.told_scrolls, node))
            .collect()
    }

    /// Use the files that the document refers to and that are there, and request
    /// the others.
    pub(crate) fn load_files(&mut self) -> Result<(), RenderFailure> {
        let is_new = self.renderer.needs_layout();
        self.needs_images |= is_new;
        if self.needs_stylesheets || is_new {
            self.needs_stylesheets = false;
            self.load_stylesheets()?;
        }
        if self.needs_images && self.has_images {
            self.needs_images = false;
            self.load_images()?;
        }
        Ok(())
    }

    fn load_stylesheets(&mut self) -> Result<(), RenderFailure> {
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
                        self.loaded.push(LoadedFile::Link(node, false));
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
                self.loaded.push(LoadedFile::Link(node, sheet.is_some()));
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
    fn load_images(&mut self) -> Result<(), RenderFailure> {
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
            self.loaded.push(LoadedFile::NoImage(node));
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
            self.loaded.push(LoadedFile::Image(node, size));
        }
        Ok(())
    }

    /// Render what changed, and scroll. Returns whether the picture is another one.
    pub(crate) fn draw(&mut self, scroll: Option<ScrollRequest>) -> Result<bool, RenderFailure> {
        let mut has_changed = std::mem::take(&mut self.is_painted);
        has_changed |= self.renderer.render()?.did_work();
        if let Some(request) = scroll {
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
}

impl PageLayout for Surface {
    fn update(&mut self, document: &mut Document) {
        self.swap_document(document);
        if self.needs_stylesheets || self.renderer.needs_layout() {
            let nodes = self
                .renderer
                .document()
                .map_or(0, Document::live_node_count);
            if self.layout_nodes_left > 0 {
                self.layout_nodes_left = self.layout_nodes_left.saturating_sub(nodes);
                if self.layout_nodes_left == 0 {
                    let warning = "scripts ask for sizes too often; they get old ones";
                    self.warnings.push(warning.into());
                }
                // After an error, everything remains to be done, and the page fails
                // when it is drawn.
                if self.load_files().is_ok() {
                    let _ = self.renderer.update_layout();
                }
            }
        }
        self.swap_document(document);
    }

    fn version(&self) -> u64 {
        self.renderer.layout_version()
    }

    fn viewport(&self) -> Size {
        let viewport = self.renderer.viewport();
        Size {
            width: viewport.width,
            height: viewport.height,
        }
    }

    fn page_scroll(&self) -> Point {
        let layout = self.renderer.layout();
        layout.map_or(Point::default(), |layout| layout.viewport_scroll())
    }

    fn scroll_page(&mut self, x: f32, y: f32) {
        self.renderer.scroll_viewport_to(x, y);
    }

    fn scroll_element(&mut self, node: NodeId, x: f32, y: f32) {
        self.renderer.scroll_to(node, x, y);
    }

    fn element_box(&self, node: NodeId) -> Option<ElementBox> {
        measure::element_box(&self.renderer, node)
    }

    fn visible_area(&self, node: NodeId, container: Option<NodeId>) -> Option<Rect> {
        measure::visible_area(&self.renderer, node, container)
    }

    fn elements_at(&mut self, document: &mut Document, x: f32, y: f32) -> Vec<NodeId> {
        self.swap_document(document);
        if !self.renderer.needs_layout()
            && let Ok(update) = self.renderer.render()
        {
            self.is_painted |= update.did_work();
        }
        self.swap_document(document);
        self.renderer.elements_at(x, y)
    }

    fn style_value(&self, node: NodeId, pseudo: Option<&str>, property: &str) -> Option<String> {
        measure::style_value(&self.renderer, node, property, pseudo)
    }
}

/// A file of an element, which scripts can wait for.
pub(crate) enum LoadedFile {
    /// The size, unless it failed.
    Image(NodeId, Option<(u32, u32)>),
    /// It is not there anymore.
    NoImage(NodeId),
    Link(NodeId, bool),
}

pub(crate) fn shorten_url(url: &str) -> String {
    url.chars().take(MAX_QUOTED_URL_CHARS).collect()
}

pub(crate) fn media_context(viewport: Viewport) -> MediaContext {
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
    /// What `image` shows next.
    motion: Option<Motion>,
}

/// An image that moves while somebody can see it.
struct Motion {
    animation: Animation,
    /// How long the current frame is shown. `None` before the first one was visible.
    wait: Option<u64>,
    /// When to show the next frame. `None` while nobody sees the image.
    due: Option<u64>,
    is_over: bool,
}

impl Motion {
    /// The frame to show now if it is another one than before.
    fn advance(&mut self, now: u64) -> Option<ImageBitmap> {
        // The first frame is there already.
        if self.wait.is_none() {
            self.next();
        }
        let wait = self.wait.unwrap_or_default();
        let mut due = self.due.unwrap_or(now + wait);
        let mut frame = None;
        for _ in 0..=MAX_SKIPPED_FRAMES {
            if due > now || self.is_over {
                break;
            }
            if let Some(next) = self.next() {
                due += self.wait.unwrap_or_default();
                frame = Some(next);
            }
        }
        if due <= now {
            due = now + self.wait.unwrap_or_default();
        }
        self.due = (!self.is_over).then_some(due);
        frame?.into_bitmap()
    }

    fn next(&mut self) -> Option<AnimationFrame> {
        let frame = self.animation.next();
        match &frame {
            Some(frame) => self.wait = Some(frame.duration.as_millis() as u64),
            None => self.is_over = true,
        }
        frame
    }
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
        let image = browser.image(url.clone()).and_then(|bytes| {
            let image = load_image(&bytes, self.pixels_left).map_err(LoadError::new)?;
            Ok((image, bytes))
        });
        let (image, file) = match image {
            Ok((image, file)) => (Ok(image), file),
            Err(error) => (Err(error), Vec::new()),
        };
        let mut pixels = match &image {
            Ok(LoadedImage::Bitmap(bitmap)) => {
                u64::from(bitmap.width()) * u64::from(bitmap.height())
            }
            _ => 0,
        };
        let motion = Animation::new(file).and_then(|animation| {
            let all = pixels + animation.size() / BYTES_PER_PIXEL;
            if all > self.pixels_left {
                return None;
            }
            pixels = all;
            Some(Motion {
                animation,
                wait: None,
                due: None,
                is_over: false,
            })
        });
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
            motion,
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

    /// See [`Surface::animate`].
    fn animate(&mut self, now: u64, renderer: &mut Renderer) -> Option<Rect> {
        if self.loaded.values().all(|cached| cached.motion.is_none()) {
            return None;
        }
        let mut visible = HashMap::new();
        for (bitmap, area) in renderer.visible_bitmaps() {
            let all = visible.entry(Arc::as_ptr(bitmap)).or_insert(area);
            *all = around(*all, area);
        }
        let mut changed: Option<Rect> = None;
        for cached in self.loaded.values_mut() {
            let (Some(LoadedImage::Bitmap(bitmap)), Some(motion)) =
                (&mut cached.image, &mut cached.motion)
            else {
                continue;
            };
            let Some(&area) = visible.get(&Arc::as_ptr(bitmap)) else {
                motion.due = None;
                continue;
            };
            if let Some(next) = motion.advance(now) {
                let next = Arc::new(next);
                renderer.replace_bitmap(bitmap, &next);
                *bitmap = next;
                changed = Some(changed.map_or(area, |all| around(all, area)));
            }
            if motion.is_over {
                cached.motion = None;
            }
        }
        changed
    }

    /// When a visible image shows its next frame.
    fn next_frame(&self) -> Option<u64> {
        let motions = self.loaded.values().filter_map(|it| it.motion.as_ref());
        motions.filter_map(|motion| motion.due).min()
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

/// The smallest rectangle with both others inside.
fn around(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let (right, bottom) = (a.right().max(b.right()), a.bottom().max(b.bottom()));
    Rect::new(x, y, right - x, bottom - y)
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

/// A `<link>` element that names a stylesheet.
pub(crate) struct StylesheetLink {
    pub(crate) href: String,
    /// Otherwise, only its `load` event matters. Pages use that to replace the
    /// `media` or `rel` attribute once the file is there.
    applies: bool,
}

pub(crate) fn stylesheet_link(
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

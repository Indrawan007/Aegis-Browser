#![forbid(unsafe_code)]
//! Rendering pipeline orchestration for Aegis.
//!
//! The renderer owns the staged pipeline from an in-memory DOM to pixels:
//! style computation (`aegis-style`), layout (`aegis-layout`), display-list
//! generation and compositing (`aegis-compositor`), and software
//! rasterization. It performs no network or filesystem access: the caller
//! fetches images and external stylesheets, and hands images over through
//! [`load_image`] and [`Renderer::set_image`].
//!
//! DOM mutations mark dirty bits on the document. [`Renderer::render`]
//! consumes those bits and only restyles, relayouts, or repaints the stages
//! that are invalidated. Scroll offsets are preserved across relayout and
//! scrolling only invalidates paint.

mod animation;
mod decode;
mod error;
mod field;
pub mod paint;
mod svg;
mod text;

pub use aegis_style::ImageUrl;
pub use animation::{Animation, AnimationFrame};
pub use decode::{ImageError, LoadedImage, decode_image, load_image};
pub use error::RenderError;
pub use field::CursorMove;
pub use paint::{build_display_list, build_frame};
pub use svg::SvgImage;
pub use text::FontShaper;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use aegis_compositor::{
    CompositorFrame, ImageBitmap, ImageStore, RasterImage, RasterPart, Rgba, SoftwareRasterizer,
    visible_images,
};
use aegis_core::{Point, Rect};
use aegis_css::MediaContext;
use aegis_dom::{DirtyFlags, Document, NodeId};
use aegis_html::parse_document;
use aegis_layout::{BoxKind, ImageSizes, LayoutEngine, LayoutTree, Viewport};
use aegis_style::{Overflow, StyleEngine, StyledDocument};

use field::FieldText;
use paint::{Hits, StyleImages, Tile, Tiles};

/// Pixels of all rasterized drawings of a page together.
const MAX_SVG_PIXELS: u64 = 16 * 1024 * 1024;

/// Which pipeline stages ran during a call to [`Renderer::render`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderUpdate {
    /// Style computation ran.
    pub restyled: bool,
    /// The layout tree was rebuilt.
    pub relaid_out: bool,
    /// A new compositor frame was painted.
    pub repainted: bool,
}

impl RenderUpdate {
    #[must_use]
    pub const fn did_work(self) -> bool {
        self.restyled || self.relaid_out || self.repainted
    }
}

/// Stateful staged renderer with incremental invalidation.
pub struct Renderer {
    viewport: Viewport,
    background: Rgba,
    author_css: Vec<String>,
    document: Option<Document>,
    styles: Option<StyledDocument>,
    layout: Option<LayoutTree>,
    frame: Option<CompositorFrame>,
    /// Where the elements in `frame` are.
    hits: Hits,
    images: ImageStore,
    image_sizes: ImageSizes,
    /// SVG files shown in `<img>` elements.
    drawings: HashMap<NodeId, Arc<SvgImage>>,
    /// What the drawings in `images` were rasterized from.
    rasterized: HashMap<NodeId, Drawing>,
    /// The files that `<link>` elements stand for.
    linked_stylesheets: HashMap<NodeId, Arc<LinkedStylesheet>>,
    /// All stylesheets of the last time, parsed.
    style_engine: Option<(Vec<StyleSource>, StyleEngine)>,
    /// Images that stylesheets refer to.
    style_images: StyleImages,
    /// Rasterized drawings among them.
    style_drawings: HashMap<Tile, Arc<ImageBitmap>>,
    /// Identifiers of the style images in `images`.
    tile_ids: Vec<u64>,
    pending_dirty: DirtyFlags,
    /// Counts how often something moved.
    layout_version: u64,
}

impl Renderer {
    #[must_use]
    pub fn new(viewport: Viewport) -> Self {
        Self {
            viewport,
            background: Rgba::WHITE,
            author_css: Vec::new(),
            document: None,
            styles: None,
            layout: None,
            frame: None,
            hits: Hits::default(),
            images: ImageStore::new(),
            image_sizes: ImageSizes::new(),
            drawings: HashMap::new(),
            rasterized: HashMap::new(),
            linked_stylesheets: HashMap::new(),
            style_engine: None,
            style_images: StyleImages::new(),
            style_drawings: HashMap::new(),
            tile_ids: Vec::new(),
            pending_dirty: DirtyFlags::CLEAN,
            layout_version: 0,
        }
    }

    #[must_use]
    pub fn with_background(viewport: Viewport, background: Rgba) -> Self {
        let mut renderer = Self::new(viewport);
        renderer.background = background;
        renderer
    }

    #[must_use]
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    pub fn set_viewport(&mut self, viewport: Viewport) {
        if self.viewport != viewport {
            self.viewport = viewport;
            self.pending_dirty = self.pending_dirty.union(DirtyFlags::ALL);
        }
    }

    pub fn set_background(&mut self, background: Rgba) {
        if self.background != background {
            self.background = background;
            self.pending_dirty = self.pending_dirty.union(DirtyFlags::PAINT);
        }
    }

    #[must_use]
    pub fn background(&self) -> Rgba {
        self.background
    }

    /// Append an author stylesheet. Stylesheets are reapplied in order on the
    /// next render.
    pub fn add_author_css(&mut self, css: &str) {
        self.author_css.push(css.to_owned());
        self.pending_dirty = self.pending_dirty.union(DirtyFlags::ALL);
    }

    pub fn clear_author_css(&mut self) {
        if !self.author_css.is_empty() {
            self.author_css.clear();
            self.pending_dirty = self.pending_dirty.union(DirtyFlags::ALL);
        }
    }

    #[must_use]
    pub fn author_css(&self) -> &[String] {
        &self.author_css
    }

    /// Parse an HTML document. The previous rendering state is discarded; the
    /// next render starts at the style stage.
    pub fn load_html(&mut self, html: &str) -> Result<(), RenderError> {
        let document = parse_document(html)?;
        self.load_document(document);
        Ok(())
    }

    /// Adopt a caller-provided DOM document. This lets higher layers build or
    /// mutate a document through `aegis-dom` and then render it through the
    /// same staged pipeline. Previous rendering state is discarded.
    pub fn load_document(&mut self, document: Document) {
        self.document = Some(document);
        self.styles = None;
        self.layout = None;
        self.frame = None;
        self.images.clear();
        self.image_sizes.clear();
        self.drawings.clear();
        self.rasterized.clear();
        self.linked_stylesheets.clear();
        self.style_images.clear();
        self.style_drawings.clear();
        self.tile_ids.clear();
        self.pending_dirty = DirtyFlags::ALL;
    }

    #[must_use]
    pub fn document(&self) -> Option<&Document> {
        self.document.as_ref()
    }

    /// Mutable access to the loaded document. DOM mutation methods record
    /// dirty flags that [`Renderer::render`] consumes on the next frame.
    pub fn document_mut(&mut self) -> Option<&mut Document> {
        self.document.as_mut()
    }

    /// Show `image` in an `<img>` element of the loaded document. Images are
    /// dropped when another document is loaded.
    pub fn set_image(&mut self, node: NodeId, image: impl Into<LoadedImage>) {
        self.images.remove(&paint::image_id(node));
        self.drawings.remove(&node);
        self.rasterized.remove(&node);
        let image = image.into();
        self.image_sizes.insert(node, image.size());
        match image {
            LoadedImage::Bitmap(image) => {
                self.images.insert(paint::image_id(node), image);
            }
            LoadedImage::Svg(image) => {
                self.drawings.insert(node, image);
            }
        }
        self.pending_dirty = self.pending_dirty.union(DirtyFlags::LAYOUT);
    }

    /// Go back to the state before [`Self::set_image`].
    pub fn remove_image(&mut self, node: NodeId) {
        if self.image_sizes.remove(&node).is_some() {
            self.images.remove(&paint::image_id(node));
            self.drawings.remove(&node);
            self.rasterized.remove(&node);
            self.pending_dirty = self.pending_dirty.union(DirtyFlags::LAYOUT);
        }
    }

    /// The bitmaps that can be seen in the last frame, and where. One can be in several
    /// places.
    pub fn visible_bitmaps(&self) -> impl Iterator<Item = (&Arc<ImageBitmap>, Rect)> {
        let visible = self.frame.as_ref().map(visible_images).unwrap_or_default();
        visible
            .into_iter()
            .filter_map(|(id, area)| Some((self.images.get(&id)?, area)))
    }

    /// Show `new` in all places where `old` is. It must have the same size, so that
    /// nothing moves. The next [`Self::rasterize`] shows it.
    pub fn replace_bitmap(&mut self, old: &Arc<ImageBitmap>, new: &Arc<ImageBitmap>) {
        debug_assert_eq!((old.width(), old.height()), (new.width(), new.height()));
        let style_images = self.style_images.values_mut().filter_map(|it| match it {
            LoadedImage::Bitmap(bitmap) => Some(bitmap),
            LoadedImage::Svg(_) => None,
        });
        for bitmap in self.images.values_mut().chain(style_images) {
            if Arc::ptr_eq(bitmap, old) {
                *bitmap = Arc::clone(new);
            }
        }
    }

    /// Apply these stylesheets where the `<link>` elements of the loaded document
    /// are, and no others.
    pub fn set_linked_stylesheets(&mut self, sheets: HashMap<NodeId, Arc<LinkedStylesheet>>) {
        if self.linked_stylesheets != sheets {
            self.linked_stylesheets = sheets;
            self.pending_dirty = self.pending_dirty.union(DirtyFlags::ALL);
        }
    }

    /// Whether [`Self::render`] has something to do.
    #[must_use]
    pub fn needs_render(&self) -> bool {
        let document_dirty = self.document.as_ref().map(Document::dirty);
        self.frame.is_none()
            || !self.pending_dirty.is_empty()
            || document_dirty.is_some_and(|dirty| !dirty.is_empty())
    }

    /// Whether [`Self::update_layout`] has something to do.
    #[must_use]
    pub fn needs_layout(&self) -> bool {
        let document_dirty = self.document.as_ref().map(Document::dirty);
        let dirty = document_dirty.unwrap_or_default().union(self.pending_dirty);
        self.layout.is_none()
            || dirty.contains(DirtyFlags::STYLE)
            || dirty.contains(DirtyFlags::LAYOUT)
    }

    /// Changes whenever elements can be in other places than before.
    #[must_use]
    pub const fn layout_version(&self) -> u64 {
        self.layout_version
    }

    /// Images that stylesheets refer to and that the last layout has a use for,
    /// in the order of their elements. Those that are set already are left out.
    #[must_use]
    pub fn missing_style_images(&self) -> Vec<ImageUrl> {
        let (Some(styles), Some(layout)) = (&self.styles, &self.layout) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut urls = Vec::new();
        for style in layout
            .boxes()
            .iter()
            .filter(|layout_box| layout_box.kind != BoxKind::Text)
            .filter_map(|layout_box| match layout_box.pseudo {
                Some(kind) => styles.pseudo_style(layout_box.node?, kind),
                None => styles.get(layout_box.node?),
            })
            .filter(|style| style.visible || style.mask.has_images())
        {
            for url in [&style.background, &style.mask]
                .into_iter()
                .flat_map(|layers| layers.iter())
                .filter_map(|layer| layer.image?.url())
            {
                if !self.style_images.contains_key(url) && seen.insert(url) {
                    urls.push(url.clone());
                }
            }
        }
        urls
    }

    /// Show `image` wherever stylesheets of the loaded document refer to `url`.
    pub fn set_style_image(&mut self, url: ImageUrl, image: impl Into<LoadedImage>) {
        self.style_drawings.retain(|tile, _| tile.url != url);
        self.style_images.insert(url, image.into());
        self.pending_dirty = self.pending_dirty.union(DirtyFlags::PAINT);
    }

    #[must_use]
    pub fn styles(&self) -> Option<&StyledDocument> {
        self.styles.as_ref()
    }

    #[must_use]
    pub fn layout(&self) -> Option<&LayoutTree> {
        self.layout.as_ref()
    }

    #[must_use]
    pub fn frame(&self) -> Option<&CompositorFrame> {
        self.frame.as_ref()
    }

    /// Run the invalidated stages up to the layout. [`Self::render`] does the rest.
    pub fn update_layout(&mut self) -> Result<RenderUpdate, RenderError> {
        if self.document.is_none() {
            return Err(RenderError::NoDocument);
        }
        if !self.viewport.width.is_finite()
            || !self.viewport.height.is_finite()
            || self.viewport.width <= 0.0
            || self.viewport.height <= 0.0
        {
            return Err(RenderError::InvalidViewport);
        }

        let document_dirty = self
            .document
            .as_mut()
            .map_or(DirtyFlags::CLEAN, Document::take_dirty);
        let dirty = document_dirty.union(self.pending_dirty);
        // After an error, everything remains to be done.
        self.pending_dirty = dirty;

        let mut update = RenderUpdate::default();

        if self.styles.is_none() || dirty.contains(DirtyFlags::STYLE) {
            self.styles = Some(self.compute_styles()?);
            update.restyled = true;
        }

        if update.restyled || self.layout.is_none() || dirty.contains(DirtyFlags::LAYOUT) {
            let previous_scroll = self.layout.as_ref().map(|layout| {
                (
                    layout.viewport_scroll(),
                    layout.scroll_offsets().collect::<Vec<_>>(),
                )
            });
            let new_layout = {
                let document = self.document.as_ref().ok_or(RenderError::NoDocument)?;
                let styles = self.styles.as_ref().ok_or(RenderError::NoDocument)?;
                LayoutEngine::new(self.viewport).layout_with_images(
                    document,
                    styles,
                    &FontShaper,
                    &self.image_sizes,
                )?
            };
            self.layout = Some(restore_scroll(new_layout, previous_scroll));
            self.layout_version += 1;
            update.relaid_out = true;
        }

        self.pending_dirty = if update.did_work() || !dirty.is_empty() {
            DirtyFlags::PAINT
        } else {
            DirtyFlags::CLEAN
        };
        Ok(update)
    }

    /// Run the invalidated pipeline stages.
    pub fn render(&mut self) -> Result<RenderUpdate, RenderError> {
        let mut update = self.update_layout()?;
        if self.frame.is_none() || !self.pending_dirty.is_empty() {
            self.pending_dirty = DirtyFlags::CLEAN;
            self.show_text_cursor();
            let (frame, tiles, hits) = {
                let document = self.document.as_ref().ok_or(RenderError::NoDocument)?;
                let styles = self.styles.as_ref().ok_or(RenderError::NoDocument)?;
                let layout = self.layout.as_ref().ok_or(RenderError::NoDocument)?;
                paint::build_frame_with_images(
                    document,
                    styles,
                    layout,
                    self.background,
                    &self.style_images,
                    &self.image_sizes,
                )?
            };
            self.frame = Some(frame);
            self.hits = hits;
            let pixels_left = self.rasterize_drawings();
            self.prepare_tiles(tiles, pixels_left);
            update.repainted = true;
        }

        Ok(update)
    }

    /// Turn SVG images and `<svg>` elements into bitmaps of the size they are
    /// shown at. Unchanged ones are kept. Returns how many of `MAX_SVG_PIXELS`
    /// are left.
    fn rasterize_drawings(&mut self) -> u64 {
        let mut pixels_left = MAX_SVG_PIXELS;
        let (Some(document), Some(styles), Some(layout)) =
            (&self.document, &self.styles, &self.layout)
        else {
            return pixels_left;
        };
        let mut previous = std::mem::take(&mut self.rasterized);
        let mut shared: HashMap<(*const SvgImage, u32, u32), Arc<ImageBitmap>> = HashMap::new();
        for layout_box in layout.boxes() {
            let Some(node) = layout_box
                .node
                .filter(|_| layout_box.kind == BoxKind::Replaced)
            else {
                continue;
            };
            let area = layout_box.content_rect;
            let rect = styles.get(node).map_or(area, |style| {
                paint::object_rect(area, self.image_sizes.get(&node).copied(), style)
            });
            // Like the compositor, which snaps the edges to whole pixels.
            let width = (rect.right().round() - rect.x.round()) as u32;
            let height = (rect.bottom().round() - rect.y.round()) as u32;
            let pixels = u64::from(width) * u64::from(height);
            if pixels == 0 || pixels > pixels_left {
                continue;
            }
            let source = match self.drawings.get(&node) {
                Some(image) => DrawingSource::File(Arc::clone(image)),
                None if document.tag_name(node) == Ok("svg") => {
                    match svg::element_source(document, styles, node, width, height) {
                        Some(source) => DrawingSource::Element(source),
                        None => continue,
                    }
                }
                None => continue,
            };
            pixels_left -= pixels;
            let drawing = Drawing {
                source,
                width,
                height,
            };
            let id = paint::image_id(node);
            if previous.remove(&node).as_ref() != Some(&drawing) {
                let bitmap = match &drawing.source {
                    DrawingSource::File(image) => {
                        let key = (Arc::as_ptr(image), width, height);
                        shared.get(&key).cloned().or_else(|| {
                            let bitmap = Arc::new(image.rasterize(width, height)?);
                            shared.insert(key, Arc::clone(&bitmap));
                            Some(bitmap)
                        })
                    }
                    DrawingSource::Element(source) => SvgImage::parse(source.as_bytes())
                        .ok()
                        .and_then(|image| image.rasterize(width, height))
                        .map(Arc::new),
                };
                match bitmap {
                    Some(bitmap) => self.images.insert(id, bitmap),
                    None => self.images.remove(&id),
                };
            }
            self.rasterized.insert(node, drawing);
        }
        for node in previous.into_keys() {
            self.images.remove(&paint::image_id(node));
        }
        pixels_left
    }

    /// Provide the style images that the current frame refers to.
    fn prepare_tiles(&mut self, tiles: Tiles, mut pixels_left: u64) {
        for id in self.tile_ids.drain(..) {
            self.images.remove(&id);
        }
        let mut previous = std::mem::take(&mut self.style_drawings);
        for (id, tile) in tiles.into_sorted() {
            let bitmap = match self.style_images.get(&tile.url) {
                Some(LoadedImage::Bitmap(bitmap)) => Arc::clone(bitmap),
                Some(LoadedImage::Svg(image)) => {
                    let pixels = u64::from(tile.width) * u64::from(tile.height);
                    if pixels > pixels_left {
                        continue;
                    }
                    pixels_left -= pixels;
                    let bitmap = previous.remove(&tile).or_else(|| {
                        let bitmap = image.rasterize(tile.width, tile.height)?;
                        Some(Arc::new(bitmap))
                    });
                    let Some(bitmap) = bitmap else {
                        continue;
                    };
                    self.style_drawings.insert(tile, Arc::clone(&bitmap));
                    bitmap
                }
                None => continue,
            };
            self.images.insert(id, bitmap);
            self.tile_ids.push(id);
        }
    }

    /// Rasterize the current compositor frame with the deterministic software
    /// rasterizer.
    pub fn rasterize(&self) -> Result<RasterImage, RenderError> {
        let frame = self.frame.as_ref().ok_or(RenderError::NoFrame)?;
        Ok(SoftwareRasterizer::new().rasterize_with_images(frame, &self.images)?)
    }

    /// Rasterize only the pixels that `area` touches.
    pub fn rasterize_part(&self, area: Rect) -> Result<RasterPart, RenderError> {
        let frame = self.frame.as_ref().ok_or(RenderError::NoFrame)?;
        Ok(SoftwareRasterizer::new().rasterize_part(frame, &self.images, area)?)
    }

    /// Scroll a scroll container identified by its DOM element. Returns false
    /// if the element is not scrollable in the current layout.
    pub fn scroll_to(&mut self, node: NodeId, x: f32, y: f32) -> bool {
        let Some(layout) = self.layout.as_mut() else {
            return false;
        };
        let before = layout.scroll_offset(node);
        if !layout.scroll_to(node, x, y) {
            return false;
        }
        if layout.scroll_offset(node) != before {
            self.note_scroll();
        }
        true
    }

    fn note_scroll(&mut self) {
        self.layout_version += 1;
        self.pending_dirty = self.pending_dirty.union(DirtyFlags::PAINT);
    }

    pub fn scroll_by(&mut self, node: NodeId, dx: f32, dy: f32) -> bool {
        let Some(layout) = self.layout.as_mut() else {
            return false;
        };
        let before = layout.scroll_offset(node);
        if !layout.scroll_by(node, dx, dy) {
            return false;
        }
        if layout.scroll_offset(node) != before {
            self.note_scroll();
        }
        true
    }

    /// Scroll the root viewport without relayout.
    pub fn scroll_viewport_to(&mut self, x: f32, y: f32) -> bool {
        let Some(layout) = self.layout.as_mut() else {
            return false;
        };
        let before = layout.viewport_scroll();
        if !layout.scroll_viewport_to(x, y) {
            return false;
        }
        if layout.viewport_scroll() != before {
            self.note_scroll();
        }
        true
    }

    pub fn scroll_viewport_by(&mut self, dx: f32, dy: f32) -> bool {
        let Some(layout) = self.layout.as_mut() else {
            return false;
        };
        let before = layout.viewport_scroll();
        if !layout.scroll_viewport_by(dx, dy) {
            return false;
        }
        if layout.viewport_scroll() != before {
            self.note_scroll();
        }
        true
    }

    /// The topmost element at a point of the viewport, as of the last frame.
    #[must_use]
    pub fn element_at(&self, x: f32, y: f32) -> Option<NodeId> {
        let list = &self.frame.as_ref()?.layers.first()?.display_list;
        self.hits.find(list, Point { x, y }).pop()
    }

    /// The elements at a point of the viewport, as of the last frame, starting
    /// with the topmost one.
    #[must_use]
    pub fn elements_at(&self, x: f32, y: f32) -> Vec<NodeId> {
        let list = self.frame.as_ref().and_then(|frame| frame.layers.first());
        let found = list.map(|layer| self.hits.find(&layer.display_list, Point { x, y }));
        let mut seen = HashSet::new();
        let found = found.into_iter().flatten().rev();
        found.filter(|&node| seen.insert(node)).collect()
    }

    /// Where the first box of an element is in the viewport, as of the last frame.
    #[must_use]
    pub fn element_area(&self, node: NodeId) -> Option<Rect> {
        let list = &self.frame.as_ref()?.layers.first()?.display_list;
        let (transform, rect) = self.hits.place(list, node)?;
        Some(transform.apply_rect(rect))
    }

    fn field(&self, node: NodeId) -> Option<FieldText> {
        let document = self.document.as_ref()?;
        document.control_kind(node).filter(|it| it.has_text())?;
        let layout_box = self.layout.as_ref()?.box_for_node(node)?;
        FieldText::new(document, self.styles.as_ref()?.get(node)?, layout_box, node)
    }

    /// The place in the text of a form control that is next to a point of the
    /// viewport.
    #[must_use]
    pub fn text_place_at(&self, node: NodeId, x: f32, y: f32) -> Option<usize> {
        let list = &self.frame.as_ref()?.layers.first()?.display_list;
        let (transform, _) = self.hits.place(list, node)?;
        let origin = transform.apply_rect(Rect::default());
        let point = Point {
            x: (x - origin.x) / transform.scale_x,
            y: (y - origin.y) / transform.scale_y,
        };
        Some(self.field(node)?.place_at(point))
    }

    /// Where a key moves the text cursor of a form control from `place`.
    #[must_use]
    pub fn move_text_cursor(&self, node: NodeId, place: usize, step: CursorMove) -> Option<usize> {
        Some(self.field(node)?.step(place, step))
    }

    /// Scroll the text of the focused form control to the text cursor.
    fn show_text_cursor(&mut self) {
        let focus = self.document.as_ref().and_then(Document::focus);
        let Some(node) = focus.map(|focus| focus.node) else {
            return;
        };
        let scroll = self.field(node).map(|field| field.scroll_to_cursor());
        if let (Some(scroll), Some(document)) = (scroll, self.document.as_mut()) {
            document.set_control_scroll(node, scroll);
        }
    }

    /// Scroll what is at a point of the viewport: the innermost element there that
    /// the user can scroll and that is not at its end yet, or else the page.
    pub fn scroll_at(&mut self, x: f32, y: f32, dx: f32, dy: f32) {
        let mut node = self.element_at(x, y);
        while let Some(current) = node {
            let can_scroll = |overflow| matches!(overflow, Overflow::Auto | Overflow::Scroll);
            let (x_moves, y_moves) = self
                .styles
                .as_ref()
                .and_then(|styles| styles.get(current))
                .map_or((false, false), |style| {
                    (can_scroll(style.overflow_x), can_scroll(style.overflow_y))
                });
            if x_moves || y_moves {
                let offset =
                    |renderer: &Self| renderer.layout.as_ref().map(|it| it.scroll_offset(current));
                let before = offset(self);
                let dx = if x_moves { dx } else { 0.0 };
                let dy = if y_moves { dy } else { 0.0 };
                self.scroll_by(current, dx, dy);
                if offset(self) != before {
                    return;
                }
            }
            node = self
                .document
                .as_ref()
                .and_then(|document| document.node(current).ok()?.parent());
        }
        self.scroll_viewport_by(dx, dy);
    }

    fn compute_styles(&mut self) -> Result<StyledDocument, RenderError> {
        let document = self.document.as_ref().ok_or(RenderError::NoDocument)?;
        let author_css = self.author_css.iter().cloned().map(StyleSource::Embedded);
        let sources: Vec<StyleSource> = author_css
            .chain(document_styles(document, &self.linked_stylesheets))
            .collect();
        // Scripts often change a page, but rarely its stylesheets.
        let (_, engine) = match &mut self.style_engine {
            Some(known) if known.0 == sources => known,
            place => {
                let mut engine = StyleEngine::new();
                for source in &sources {
                    match source {
                        StyleSource::Embedded(css) => engine.add_author_css(css),
                        StyleSource::Linked(sheet) => {
                            engine.add_author_css_from(&sheet.css, &sheet.url);
                        }
                    }
                }
                place.insert((sources, engine))
            }
        };
        engine.set_media(MediaContext {
            width: self.viewport.width,
            height: self.viewport.height,
            ..MediaContext::default()
        });
        Ok(engine.compute_styles(document)?)
    }
}

/// The content of a stylesheet that has a file of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedStylesheet {
    pub css: String,
    /// What relative addresses in it refer to.
    pub url: String,
}

/// A stylesheet of a page.
#[derive(PartialEq)]
enum StyleSource {
    Embedded(String),
    Linked(Arc<LinkedStylesheet>),
}

/// Everything that determines the pixels of a drawing.
#[derive(PartialEq)]
struct Drawing {
    source: DrawingSource,
    width: u32,
    height: u32,
}

enum DrawingSource {
    File(Arc<SvgImage>),
    Element(String),
}

impl PartialEq for DrawingSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(a), Self::File(b)) => Arc::ptr_eq(a, b),
            (Self::Element(a), Self::Element(b)) => a == b,
            _ => false,
        }
    }
}

/// Parse, style, lay out, and paint an HTML document in one call.
pub fn render_html(html: &str, css: &str, viewport: Viewport) -> Result<Renderer, RenderError> {
    let mut renderer = Renderer::new(viewport);
    if !css.is_empty() {
        renderer.add_author_css(css);
    }
    renderer.load_html(html)?;
    renderer.render()?;
    Ok(renderer)
}

/// The stylesheets of a document in the order of their elements.
fn document_styles(
    document: &Document,
    linked: &HashMap<NodeId, Arc<LinkedStylesheet>>,
) -> Vec<StyleSource> {
    let nodes = document.descendants(document.root()).into_iter().flatten();
    nodes
        .filter_map(|node| match document.tag_name(node).ok()? {
            "style" => {
                let css = document.text_content(node).ok()?;
                (!css.is_empty()).then_some(StyleSource::Embedded(css))
            }
            "link" => Some(StyleSource::Linked(Arc::clone(linked.get(&node)?))),
            _ => None,
        })
        .collect()
}

fn restore_scroll(
    mut layout: LayoutTree,
    previous: Option<(Point, Vec<(NodeId, Point)>)>,
) -> LayoutTree {
    if let Some((viewport_scroll, offsets)) = previous {
        layout.scroll_viewport_to(viewport_scroll.x, viewport_scroll.y);
        for (node, offset) in offsets {
            layout.scroll_to(node, offset.x, offset.y);
        }
    }
    layout
}

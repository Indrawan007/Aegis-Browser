//! Placement of the images behind elements and of masks.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use aegis_compositor::{ImagePattern, PatternSource};
use aegis_core::{Rect, Size};
use aegis_layout::{ImageSizes, LayoutBox};
use aegis_style::{
    BoxArea, ComputedStyle, ImageLayer, ImageLayers, ImagePosition, ImageRepeat, ImageSize,
    ImageUrl, LayerImage, MarginValue, ObjectFit, Size as StyleSize,
};

use super::gradients;
use crate::LoadedImage;

/// Images that stylesheets refer to.
pub(crate) type StyleImages = HashMap<ImageUrl, LoadedImage>;

/// Shortest side of a visible image. Smaller ones only take time.
const MIN_SIDE: f32 = 0.01;
/// Tells the images of tiles apart from those of elements.
const TILE_FLAG: u64 = 1 << 63;

/// An image at the size it is shown at. Bitmaps have a size of zero because they
/// are scaled later.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Tile {
    pub url: ImageUrl,
    pub width: u32,
    pub height: u32,
}

/// The images that a display list refers to, apart from those of elements.
#[derive(Debug, Default)]
pub(crate) struct Tiles(HashMap<Tile, u64>);

impl Tiles {
    fn id(&mut self, tile: Tile) -> u64 {
        let next = TILE_FLAG | self.0.len() as u64;
        *self.0.entry(tile).or_insert(next)
    }

    /// The tiles with their identifiers in display lists, oldest first.
    pub(crate) fn into_sorted(self) -> Vec<(u64, Tile)> {
        let mut tiles: Vec<_> = self.0.into_iter().map(|(tile, id)| (id, tile)).collect();
        tiles.sort_unstable_by_key(|(id, _)| *id);
        tiles
    }
}

/// Turns image layers into patterns.
#[derive(Default)]
pub(super) struct ImagePlacer<'a> {
    pub images: Option<&'a StyleImages>,
    /// Natural sizes of the images that elements show.
    pub sizes: Option<&'a ImageSizes>,
    pub tiles: RefCell<Tiles>,
}

impl ImagePlacer<'_> {
    /// Patterns for the images of `layers`, starting with the bottom one. Those
    /// that are not loaded are left out.
    pub(super) fn patterns(
        &self,
        layers: &ImageLayers,
        layout_box: &LayoutBox,
    ) -> Vec<ImagePattern> {
        let place = |layer: ImageLayer<'_>| {
            let origin = box_area(layout_box, layer.origin);
            self.pattern(layer, origin, box_area(layout_box, layer.clip))
        };
        layers.iter().rev().filter_map(place).collect()
    }

    /// Place one image in relation to `origin` and show it in `rect`.
    pub(super) fn pattern(
        &self,
        layer: ImageLayer<'_>,
        origin: Rect,
        rect: Rect,
    ) -> Option<ImagePattern> {
        let image = layer.image?;
        let loaded = match image {
            LayerImage::Url(url) => Some(self.images?.get(url)?),
            LayerImage::Gradient(_) => None,
        };
        if rect.is_empty() {
            return None;
        }
        let area = [origin.width, origin.height];
        let mut size = tile_size(layer.size, loaded, area);
        for axis in 0..2 {
            if layer.repeat[axis] == ImageRepeat::Round && size[axis] > 0.0 && area[axis] > 0.0 {
                let rounded = area[axis] / (area[axis] / size[axis]).round().max(1.0);
                let other = 1 - axis;
                if loaded.is_some()
                    && is_auto(layer.size, other)
                    && layer.repeat[other] != ImageRepeat::Round
                {
                    size[other] *= rounded / size[axis];
                }
                size[axis] = rounded;
            }
        }

        let mut start = [origin.x, origin.y];
        let mut step = [0.0; 2];
        for axis in 0..2 {
            let free = area[axis] - size[axis];
            let copies = (area[axis] / size[axis]).floor();
            if layer.repeat[axis] == ImageRepeat::Space && copies >= 2.0 {
                step[axis] = (free / (copies - 1.0)).max(size[axis]);
                continue;
            }
            start[axis] += resolve_position(layer.position[axis], free);
            if matches!(layer.repeat[axis], ImageRepeat::Repeat | ImageRepeat::Round) {
                step[axis] = size[axis];
            }
        }
        let is_valid = start.iter().chain(&step).all(|value| value.is_finite())
            && size
                .iter()
                .all(|side| side.is_finite() && *side >= MIN_SIDE);
        if !is_valid {
            return None;
        }

        let source = match (image, loaded) {
            (LayerImage::Url(url), Some(image)) => {
                let side = |axis: usize| match image {
                    LoadedImage::Bitmap(_) => 0,
                    // Like the compositor, which rounds the size to whole pixels.
                    LoadedImage::Svg(_) => size[axis].round().max(1.0) as u32,
                };
                let tile = Tile {
                    url: url.clone(),
                    width: side(0),
                    height: side(1),
                };
                PatternSource::Image(self.tiles.borrow_mut().id(tile))
            }
            (LayerImage::Gradient(gradient), _) => {
                let [width, height] = size;
                let gradient = gradients::place(gradient, Size { width, height })?;
                PatternSource::Gradient(Arc::new(gradient))
            }
            (LayerImage::Url(_), None) => return None,
        };
        Some(ImagePattern {
            rect,
            tile: Rect::new(start[0], start[1], size[0], size[1]),
            step: Size {
                width: step[0],
                height: step[1],
            },
            source,
        })
    }
}

pub(super) fn box_area(layout_box: &LayoutBox, area: BoxArea) -> Rect {
    match area {
        BoxArea::Border => layout_box.rect,
        BoxArea::Padding => layout_box.padding_box(),
        BoxArea::Content => layout_box.content_rect,
    }
}

fn is_auto(size: &ImageSize, axis: usize) -> bool {
    match size {
        ImageSize::Explicit(width, height) => [width, height][axis] == &StyleSize::Auto,
        ImageSize::Cover | ImageSize::Contain => false,
    }
}

/// Width and height of an image in an area of the given size. Gradients, which are
/// not loaded, fill the area.
fn tile_size(size: &ImageSize, image: Option<&LoadedImage>, area: [f32; 2]) -> [f32; 2] {
    let Some(image) = image else {
        let ImageSize::Explicit(width, height) = size else {
            return area;
        };
        return [
            resolve_size(width, area[0]).unwrap_or(area[0]),
            resolve_size(height, area[1]).unwrap_or(area[1]),
        ];
    };
    let natural = image.size();
    let natural = [natural.width, natural.height];
    let scales = [area[0] / natural[0], area[1] / natural[1]];
    let scaled = |scale: f32| natural.map(|side| side * scale);
    let contained = || scaled(scales[0].min(scales[1]));
    let ratio = natural[0] / natural[1];
    match size {
        ImageSize::Contain => contained(),
        ImageSize::Cover => scaled(scales[0].max(scales[1])),
        ImageSize::Explicit(width, height) => {
            match (resolve_size(width, area[0]), resolve_size(height, area[1])) {
                (Some(width), Some(height)) => [width, height],
                (Some(width), None) => [width, width / ratio],
                (None, Some(height)) => [height * ratio, height],
                (None, None) if image.has_natural_size() => natural,
                (None, None) => contained(),
            }
        }
    }
}

fn resolve_size(size: &StyleSize, basis: f32) -> Option<f32> {
    match size {
        StyleSize::Auto | StyleSize::Content(_) => None,
        StyleSize::Px(value) => Some(*value),
        StyleSize::Percent(percent) => Some(basis * percent / 100.0),
        StyleSize::Calc(calc) => Some(calc.resolve(basis).max(0.0)),
    }
}

/// Where an element shows its image of the given natural size. The image can be
/// larger than `area`, the content of the element.
pub(crate) fn object_rect(area: Rect, natural: Option<Size>, style: &ComputedStyle) -> Rect {
    let Some(natural) = natural.filter(|size| size.width > 0.0 && size.height > 0.0) else {
        return area;
    };
    let scales = [area.width / natural.width, area.height / natural.height];
    let contain = scales[0].min(scales[1]);
    let scale = match style.object_fit {
        ObjectFit::Fill => None,
        ObjectFit::Contain => Some(contain),
        ObjectFit::Cover => Some(scales[0].max(scales[1])),
        ObjectFit::None => Some(1.0),
        ObjectFit::ScaleDown => Some(contain.min(1.0)),
    };
    let (width, height) = scale.map_or((area.width, area.height), |scale| {
        (natural.width * scale, natural.height * scale)
    });
    let [x, y] = &style.object_position;
    let rect = Rect::new(
        area.x + resolve_position(x, area.width - width),
        area.y + resolve_position(y, area.height - height),
        width,
        height,
    );
    let sides = [rect.x, rect.y, rect.width, rect.height];
    if sides.iter().all(|side| side.is_finite()) {
        rect
    } else {
        area
    }
}

/// Offset of an image from the start of an area in which it leaves `free` pixels.
pub(super) fn resolve_position(position: &ImagePosition, free: f32) -> f32 {
    let offset = match &position.offset {
        MarginValue::Auto => 0.0,
        MarginValue::Px(value) => *value,
        MarginValue::Percent(percent) => free * percent / 100.0,
        MarginValue::Calc(calc) => calc.resolve(free),
    };
    if position.from_end {
        free - offset
    } else {
        offset
    }
}

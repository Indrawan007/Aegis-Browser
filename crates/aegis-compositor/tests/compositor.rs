use std::sync::Arc;

use aegis_compositor::{
    BorderStyle, CompositorError, CompositorFrame, DisplayItem, DisplayList, Gradient,
    GradientShape, ImageBitmap, ImagePattern, ImageStore, Layer, LayerId, PaintBorder, PaintShadow,
    PatternSource, RasterImage, Rgba, RoundRect, SoftwareRasterizer, TextPaint, Transform,
    decode_frame, encode_frame,
};
use aegis_core::{Point, Rect, Size};

const SQUARE: [Size; 4] = [Size {
    width: 0.0,
    height: 0.0,
}; 4];

fn solid_red_frame(width: f32, height: f32) -> CompositorFrame {
    let mut list = DisplayList::new();
    list.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Rgba::new(255, 0, 0, 255));
    let mut frame = CompositorFrame::new(Size { width, height });
    frame.background = Rgba::WHITE;
    frame.add_layer(Layer::new(
        LayerId(0),
        Rect::new(0.0, 0.0, width, height),
        list,
    ));
    frame
}

#[test]
fn rgba_source_over_and_coverage_blending() {
    let red = Rgba::new(255, 0, 0, 255);
    let white = Rgba::WHITE;
    assert_eq!(red.over(white), red);
    let transparent = Rgba::new(0, 0, 0, 0);
    assert_eq!(transparent.over(white), white);
    let half_red = Rgba::new(255, 0, 0, 128);
    let blended = half_red.over(Rgba::new(0, 0, 255, 255));
    assert_eq!(blended.a, 255);
    assert!(blended.r > 120 && blended.r < 140);
    assert!(blended.b > 120 && blended.b < 140);
    let covered = red.over_with_coverage(white, 0.5);
    let (r, g, b) = (covered.r, covered.g, covered.b);
    assert!(r > 250 && g > 120 && g < 140 && b > 120 && b < 140);
}

#[test]
fn display_list_validation_checks_stack_balance_and_bounds() {
    let mut list = DisplayList::new();
    list.push_clip(Rect::new(0.0, 0.0, 10.0, 10.0));
    list.push_transform(Transform::translation(2.0, 3.0));
    list.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), Rgba::new(0, 0, 0, 255));
    list.pop_transform();
    list.pop_clip();
    assert!(list.validate().is_ok());
    assert_eq!(list.items().len(), 5);

    let mut unbalanced = DisplayList::new();
    unbalanced.push_clip(Rect::new(0.0, 0.0, 1.0, 1.0));
    assert!(matches!(
        unbalanced.validate(),
        Err(CompositorError::InvalidFrame(_))
    ));

    let mut empty_clip = DisplayList::new();
    empty_clip.pop_clip();
    assert!(empty_clip.validate().is_err());

    let mut nan_rect = DisplayList::new();
    nan_rect.fill_rect(Rect::new(f32::NAN, 0.0, 1.0, 1.0), Rgba::new(0, 0, 0, 255));
    assert!(nan_rect.validate().is_err());

    let mut negative_border = DisplayList::new();
    negative_border.border(PaintBorder {
        rect: Rect::new(0.0, 0.0, 10.0, 10.0),
        radii: SQUARE,
        widths: [1.0, -1.0, 1.0, 1.0],
        colors: [Rgba::BLACK; 4],
        styles: [BorderStyle::Solid; 4],
    });
    assert!(negative_border.validate().is_err());

    let mut transparent = DisplayList::new();
    transparent.fill_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Rgba::TRANSPARENT);
    assert!(transparent.is_empty());
}

#[test]
fn frame_roundtrip_preserves_items_and_colors() {
    let mut list = DisplayList::new();
    list.fill_rect(Rect::new(1.0, 2.0, 30.0, 40.0), Rgba::new(10, 20, 30, 255));
    list.border(PaintBorder {
        rect: Rect::new(1.0, 2.0, 30.0, 40.0),
        radii: SQUARE,
        widths: [1.0, 2.0, 3.0, 4.0],
        colors: [Rgba::new(1, 2, 3, 4); 4],
        styles: [
            BorderStyle::Solid,
            BorderStyle::Dashed,
            BorderStyle::Dotted,
            BorderStyle::Double,
        ],
    });
    list.push_clip(Rect::new(0.0, 0.0, 64.0, 64.0));
    list.push_transform(Transform::translation(5.0, 6.0));
    list.text(TextPaint {
        origin: Point { x: 2.0, y: 12.0 },
        text: "Hi".to_owned(),
        rtl: false,
        font_family: "serif".to_owned(),
        font_size: 14.0,
        font_weight: 700,
        italic: true,
        color: Rgba::BLACK,
    });
    list.image(
        Rect::new(4.0, 4.0, 8.0, 8.0),
        99,
        Rgba::new(100, 100, 100, 255),
    );
    list.pop_transform();
    list.pop_clip();

    let mut frame = CompositorFrame::new(Size {
        width: 64.0,
        height: 48.0,
    });
    frame.background = Rgba::new(240, 241, 242, 255);
    let mut layer = Layer::new(LayerId(3), Rect::new(0.0, 0.0, 64.0, 48.0), list);
    layer.offset = Point { x: 1.5, y: -2.0 };
    frame.add_layer(layer);
    frame.set_damage(vec![Rect::new(0.0, 0.0, 64.0, 48.0)]);

    let encoded = encode_frame(&frame).expect("encode");
    assert!(encoded.starts_with(b"AEGISFR1"));
    let decoded = decode_frame(&encoded).expect("decode");
    assert_eq!(decoded, frame);
    assert_eq!(decoded.layers[0].display_list.items().len(), 8);
}

#[test]
fn malformed_encoded_frames_return_errors_without_panicking() {
    let frame = solid_red_frame(16.0, 16.0);
    let encoded = encode_frame(&frame).expect("encode");
    assert!(decode_frame(b"").is_err());
    assert!(decode_frame(b"not a frame").is_err());
    assert!(decode_frame(&encoded[..encoded.len() - 1]).is_err());
    assert!(decode_frame(b"AEGISFR1").is_err());

    // Deterministic mutation smoke: every single-byte corruption must return
    // either Ok or Err, never panic.
    for index in 0..encoded.len().min(128) {
        for mask in [0x01_u8, 0x80, 0xff] {
            let mut mutated = encoded.clone();
            mutated[index] ^= mask;
            let _ = decode_frame(&mutated);
        }
    }

    let mut huge = encoded.clone();
    huge.truncate(16);
    huge.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode_frame(&huge).is_err());
}

#[test]
fn rasterizer_paints_background_rects_clips_and_offsets() {
    let mut list = DisplayList::new();
    list.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), Rgba::new(255, 0, 0, 255));
    list.push_clip(Rect::new(0.0, 0.0, 4.0, 10.0));
    list.fill_rect(Rect::new(6.0, 0.0, 10.0, 10.0), Rgba::new(0, 255, 0, 255));
    list.pop_clip();

    let mut frame = CompositorFrame::new(Size {
        width: 20.0,
        height: 12.0,
    });
    frame.background = Rgba::WHITE;
    frame.add_layer(Layer::new(
        LayerId(0),
        Rect::new(0.0, 0.0, 20.0, 12.0),
        list,
    ));
    let image = SoftwareRasterizer::new()
        .rasterize(&frame)
        .expect("rasterize");
    assert_eq!(image.width(), 20);
    assert_eq!(image.height(), 12);
    assert_eq!(image.pixel(2, 2), Some(Rgba::new(255, 0, 0, 255)));
    // The green rect is clipped entirely (x=6 is outside x < 4); red underneath.
    assert_eq!(image.pixel(7, 2), Some(Rgba::new(255, 0, 0, 255)));
    assert_eq!(image.pixel(19, 11), Some(Rgba::WHITE));
    assert_eq!(image.pixel(20, 0), None);
    assert_eq!(image.to_rgba8().len(), 20 * 12 * 4);

    let mut shifted = CompositorFrame::new(Size {
        width: 20.0,
        height: 12.0,
    });
    let mut list = DisplayList::new();
    list.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), Rgba::new(0, 0, 255, 255));
    shifted.add_layer(
        Layer::new(LayerId(1), Rect::new(0.0, 0.0, 20.0, 12.0), list)
            .with_offset(Point { x: 4.0, y: 3.0 }),
    );
    let image = SoftwareRasterizer::with_background(Rgba::new(255, 255, 0, 255))
        .rasterize(&shifted)
        .expect("rasterize shifted");
    assert_eq!(image.pixel(3, 3), Some(Rgba::new(255, 255, 0, 255)));
    assert_eq!(image.pixel(4, 3), Some(Rgba::new(0, 0, 255, 255)));
    assert_eq!(image.pixel(8, 7), Some(Rgba::new(0, 0, 255, 255)));
    assert_eq!(image.pixel(9, 8), Some(Rgba::new(255, 255, 0, 255)));
}

#[test]
fn rasterizer_antialiases_fractional_rect_edges() {
    let mut list = DisplayList::new();
    list.fill_rect(Rect::new(0.5, 0.0, 1.0, 1.0), Rgba::new(0, 0, 0, 255));
    let mut frame = CompositorFrame::new(Size {
        width: 2.0,
        height: 1.0,
    });
    frame.background = Rgba::WHITE;
    frame.add_layer(Layer::new(LayerId(0), Rect::new(0.0, 0.0, 2.0, 1.0), list));
    let image = SoftwareRasterizer::new().rasterize(&frame).expect("raster");
    let left = image.pixel(0, 0).expect("left pixel");
    let right = image.pixel(1, 0).expect("right pixel");
    assert!(left.r >= 127 && left.r <= 128);
    assert!(right.r >= 127 && right.r <= 128);
    assert_eq!(left.a, 255);
}

#[test]
fn rasterizer_paints_borders_text_and_images() {
    let mut list = DisplayList::new();
    list.border(PaintBorder {
        rect: Rect::new(2.0, 2.0, 20.0, 12.0),
        radii: SQUARE,
        widths: [2.0, 2.0, 2.0, 2.0],
        colors: [Rgba::new(255, 0, 0, 255); 4],
        styles: [
            BorderStyle::Solid,
            BorderStyle::Dashed,
            BorderStyle::Dotted,
            BorderStyle::Double,
        ],
    });
    list.text(TextPaint {
        origin: Point { x: 4.0, y: 12.0 },
        text: "A".to_owned(),
        rtl: false,
        font_family: "serif".to_owned(),
        font_size: 12.0,
        font_weight: 400,
        italic: false,
        color: Rgba::BLACK,
    });
    list.image(
        Rect::new(30.0, 2.0, 8.0, 8.0),
        7,
        Rgba::new(120, 120, 120, 255),
    );
    let mut frame = CompositorFrame::new(Size {
        width: 48.0,
        height: 24.0,
    });
    frame.background = Rgba::WHITE;
    frame.add_layer(Layer::new(
        LayerId(0),
        Rect::new(0.0, 0.0, 48.0, 24.0),
        list,
    ));
    let image = SoftwareRasterizer::new().rasterize(&frame).expect("raster");
    assert_eq!(image.pixel(2, 2), Some(Rgba::new(255, 0, 0, 255)));
    // Image placeholder has a black top outline and gray interior.
    assert_eq!(image.pixel(30, 2), Some(Rgba::BLACK));
    assert_eq!(image.pixel(30, 3), Some(Rgba::new(120, 120, 120, 255)));
    // The glyph paints at least one non-background pixel.
    let glyph_pixels = (0..24)
        .flat_map(|y| (0..24).map(move |x| (x, y)))
        .filter(|&(x, y)| image.pixel(x, y).is_some_and(|pixel| pixel != Rgba::WHITE))
        .count();
    assert!(glyph_pixels > 10);
}

#[test]
fn rasterizer_rejects_oversized_and_invalid_frames() {
    let too_wide = solid_red_frame(16_385.0, 10.0);
    assert!(matches!(
        SoftwareRasterizer::new().rasterize(&too_wide),
        Err(CompositorError::LimitExceeded(_))
    ));
    assert!(too_wide.validate().is_err());

    let invalid = CompositorFrame::new(Size {
        width: 0.0,
        height: 10.0,
    });
    assert!(invalid.validate().is_err());
}

#[test]
fn display_list_bounds_account_for_clip_and_transforms() {
    let mut list = DisplayList::new();
    list.push_transform(Transform::translation(10.0, 20.0));
    list.fill_rect(Rect::new(1.0, 2.0, 4.0, 5.0), Rgba::BLACK);
    list.pop_transform();
    let bounds = list.bounds().expect("bounds");
    assert_eq!(bounds, Rect::new(11.0, 22.0, 4.0, 5.0));
    assert!(matches!(list.items()[0], DisplayItem::PushTransform { .. }));
}

fn draw_text(text: TextPaint, clip: Option<Rect>) -> RasterImage {
    let mut list = DisplayList::new();
    if let Some(clip) = clip {
        list.push_clip(clip);
    }
    list.text(text);
    if clip.is_some() {
        list.pop_clip();
    }
    let mut frame = CompositorFrame::new(Size {
        width: 120.0,
        height: 40.0,
    });
    frame.background = Rgba::WHITE;
    frame.add_layer(Layer::new(
        LayerId(0),
        Rect::new(0.0, 0.0, 120.0, 40.0),
        list,
    ));
    SoftwareRasterizer::new().rasterize(&frame).expect("raster")
}

fn text_paint(text: &str) -> TextPaint {
    TextPaint {
        origin: Point { x: 10.0, y: 30.0 },
        text: text.to_owned(),
        rtl: false,
        font_family: "sans-serif".to_owned(),
        font_size: 24.0,
        font_weight: 400,
        italic: false,
        color: Rgba::BLACK,
    }
}

/// Smallest rectangle `(left, top, right, bottom)` around non-white pixels.
fn ink_bounds(image: &RasterImage) -> Option<(u32, u32, u32, u32)> {
    (0..image.height())
        .flat_map(|y| (0..image.width()).map(move |x| (x, y)))
        .filter(|&(x, y)| image.pixel(x, y) != Some(Rgba::WHITE))
        .fold(None, |bounds, (x, y)| {
            let (left, top, right, bottom) = bounds.unwrap_or((x, y, x, y));
            Some((left.min(x), top.min(y), right.max(x), bottom.max(y)))
        })
}

#[test]
fn right_to_left_text_starts_on_the_right() {
    let draw = |text: &str, rtl| {
        let paint = TextPaint {
            rtl,
            ..text_paint(text)
        };
        draw_text(paint, None)
    };
    // Brackets are mirrored, so the reversed text looks the same.
    assert_eq!(draw("(a.", true), draw(".a)", false));
    assert_ne!(draw("(a.", true), draw("(a.", false));
    assert!(ink_bounds(&draw("بيت", true)).is_some());
}

#[test]
fn text_uses_real_glyph_shapes_on_the_baseline() {
    let lower = draw_text(text_paint("x"), None);
    let upper = draw_text(text_paint("X"), None);
    let (left, lower_top, _, lower_bottom) = ink_bounds(&lower).expect("ink");
    let (_, upper_top, _, upper_bottom) = ink_bounds(&upper).expect("ink");
    assert!((9..=12).contains(&left));
    assert_eq!((lower_bottom, upper_bottom), (29, 29));
    assert!(lower_top > upper_top + 2);

    let bold = TextPaint {
        font_weight: 700,
        ..text_paint("x")
    };
    let italic = TextPaint {
        italic: true,
        ..text_paint("x")
    };
    let serif = TextPaint {
        font_family: "serif".to_owned(),
        ..text_paint("x")
    };
    for variant in [bold, italic, serif] {
        assert_ne!(draw_text(variant, None), lower);
    }
    assert!(ink_bounds(&draw_text(text_paint(" \u{200b}\n"), None)).is_none());
}

#[test]
fn text_is_clipped_and_bounded() {
    let clip = Rect::new(20.0, 15.0, 30.0, 10.0);
    let clipped = draw_text(text_paint("WWWWWWWW"), Some(clip));
    let (left, top, right, bottom) = ink_bounds(&clipped).expect("ink");
    assert!(left >= 20 && top >= 15 && right < 50 && bottom < 25);
    let whole = draw_text(text_paint("WWWWWWWW"), None);
    assert_eq!(clipped.pixel(35, 20), whole.pixel(35, 20));

    // Oversized glyphs and far-away text are skipped instead of exhausting
    // memory or overflowing coordinates.
    for (x, font_size) in [(10.0, 1.0e30), (1.0e30, 24.0), (-1.0e30, 24.0)] {
        let text = TextPaint {
            origin: Point { x, y: 30.0 },
            font_size,
            ..text_paint("Aegis")
        };
        assert!(ink_bounds(&draw_text(text, None)).is_none());
    }
}

#[test]
fn text_bounds_use_font_metrics() {
    let bounds = |text: &str| {
        let mut list = DisplayList::new();
        list.text(text_paint(text));
        list.bounds().expect("bounds")
    };
    assert!(bounds("iiii").width < bounds("WWWW").width / 2.0);
    let (_, top, _, bottom) = ink_bounds(&draw_text(text_paint("Ép"), None)).expect("ink");
    let rect = bounds("Ép");
    assert!(rect.y <= top as f32 && rect.bottom() >= bottom as f32);
}

const RED: Rgba = Rgba::new(255, 0, 0, 255);
const BLUE: Rgba = Rgba::new(0, 0, 255, 255);

/// Draw one bitmap at `rect` on a white 8x8 frame.
fn draw_bitmap(width: u32, height: u32, pixels: &[Rgba], rect: Rect) -> RasterImage {
    let rgba: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b, p.a]).collect();
    let bitmap = ImageBitmap::from_rgba8(width, height, &rgba).expect("valid bitmap");
    let mut list = DisplayList::new();
    list.push_clip(Rect::new(0.0, 0.0, 6.0, 6.0));
    list.image(rect, 7, Rgba::BLACK);
    list.pop_clip();
    let mut frame = CompositorFrame::new(Size {
        width: 8.0,
        height: 8.0,
    });
    frame.add_layer(Layer::new(LayerId(0), Rect::new(0.0, 0.0, 8.0, 8.0), list));
    SoftwareRasterizer::new()
        .rasterize_with_images(&frame, &ImageStore::from([(7, Arc::new(bitmap))]))
        .expect("rasterize")
}

#[test]
fn images_are_drawn_sharp_at_their_natural_size() {
    let pixels = [RED, BLUE, BLUE, RED];
    for offset in [1.0, 1.3, 0.6] {
        let image = draw_bitmap(2, 2, &pixels, Rect::new(offset, offset, 2.0, 2.0));
        assert_eq!(image.pixel(1, 1), Some(RED));
        assert_eq!(image.pixel(2, 1), Some(BLUE));
        assert_eq!(image.pixel(1, 2), Some(BLUE));
        assert_eq!(image.pixel(2, 2), Some(RED));
        assert_eq!(image.pixel(0, 1), Some(Rgba::WHITE));
        assert_eq!(image.pixel(3, 1), Some(Rgba::WHITE));
    }
}

#[test]
fn images_are_scaled_and_clipped() {
    let gray = |value| Rgba::new(value, value, value, 255);
    // Shrinking averages every source pixel instead of picking one.
    let stripes = [Rgba::BLACK, Rgba::BLACK, Rgba::WHITE, Rgba::WHITE];
    let image = draw_bitmap(4, 1, &stripes, Rect::new(0.0, 0.0, 1.0, 1.0));
    assert_eq!(image.pixel(0, 0), Some(gray(128)));
    // Enlarging fills the whole box up to the clip.
    let image = draw_bitmap(1, 1, &[RED], Rect::new(-50.0, 2.0, 1000.0, 1000.0));
    assert_eq!(image.pixel(0, 2), Some(RED));
    assert_eq!(image.pixel(5, 5), Some(RED));
    assert_eq!(image.pixel(6, 5), Some(Rgba::WHITE));
    assert_eq!(image.pixel(0, 1), Some(Rgba::WHITE));
    // The hidden color of transparent pixels does not bleed into neighbors.
    let half = [Rgba::new(255, 0, 0, 0), BLUE];
    let image = draw_bitmap(2, 1, &half, Rect::new(0.0, 0.0, 1.0, 1.0));
    assert_eq!(image.pixel(0, 0), Some(Rgba::new(127, 127, 255, 255)));
}

#[test]
fn bitmaps_need_a_matching_buffer() {
    assert!(ImageBitmap::from_rgba8(2, 1, &[0; 8]).is_some());
    assert!(ImageBitmap::from_rgba8(2, 1, &[0; 7]).is_none());
    assert!(ImageBitmap::from_rgba8(0, 1, &[]).is_none());
    assert!(ImageBitmap::from_rgba8(u32::MAX, u32::MAX, &[0; 4]).is_none());
}

#[test]
fn opacity_groups_blend_their_items_as_a_whole() {
    // Large enough to be painted in several strips.
    let (width, height) = (2048.0, 1200.0);
    let mut list = DisplayList::new();
    list.push_transform(Transform::translation(2.0, 0.0));
    list.push_opacity(0.5);
    let area = Rect::new(0.0, 0.0, width, height);
    list.fill_rect(area, Rgba::new(255, 0, 0, 255));
    list.push_clip(Rect::new(0.0, 0.0, 100.0, height));
    list.fill_rect(area, Rgba::new(0, 0, 255, 255));
    list.push_opacity(0.0);
    list.fill_rect(area, Rgba::BLACK);
    list.pop_opacity();
    list.pop_clip();
    list.pop_opacity();
    list.pop_transform();

    let mut frame = CompositorFrame::new(Size { width, height });
    frame.background = Rgba::WHITE;
    frame.add_layer(Layer::new(LayerId(0), area, list));
    let decoded = decode_frame(&encode_frame(&frame).expect("encode")).expect("decode");
    assert_eq!(decoded, frame);

    let image = SoftwareRasterizer::new().rasterize(&frame).expect("raster");
    for y in [0, 511, 512, 1199] {
        assert_eq!(image.pixel(1, y), Some(Rgba::WHITE));
        assert_eq!(image.pixel(50, y), Some(Rgba::new(127, 127, 255, 255)));
        assert_eq!(image.pixel(150, y), Some(Rgba::new(255, 127, 127, 255)));
    }
}

#[test]
fn opacity_groups_must_be_balanced() {
    type Build = fn(&mut DisplayList);
    let invalid: [Build; 5] = [
        |list| list.push_opacity(0.5),
        |list| list.pop_opacity(),
        |list| {
            list.push_opacity(f32::NAN);
            list.pop_opacity();
        },
        |list| {
            list.push_opacity(0.5);
            list.push_clip(Rect::new(0.0, 0.0, 1.0, 1.0));
            list.pop_opacity();
            list.pop_clip();
        },
        |list| {
            list.push_transform(Transform::IDENTITY);
            list.push_opacity(0.5);
            list.pop_transform();
            list.pop_opacity();
        },
    ];
    for (index, build) in invalid.into_iter().enumerate() {
        let mut list = DisplayList::new();
        build(&mut list);
        assert!(list.validate().is_err(), "list {index}");
    }
}

/// Paint `list` on a white 8x8 frame. Image 7 has a red and a blue column, image
/// 8 an opaque and a transparent one.
fn draw_patterns(list: DisplayList) -> RasterImage {
    let columns = |a: [u8; 4], b: [u8; 4]| {
        let pixels = [a, b, a, b].concat();
        Arc::new(ImageBitmap::from_rgba8(2, 2, &pixels).expect("bitmap"))
    };
    let area = Rect::new(0.0, 0.0, 8.0, 8.0);
    let mut frame = CompositorFrame::new(Size {
        width: 8.0,
        height: 8.0,
    });
    frame.background = Rgba::WHITE;
    frame.add_layer(Layer::new(LayerId(0), area, list));
    let decoded = decode_frame(&encode_frame(&frame).expect("encode")).expect("decode");
    assert_eq!(decoded, frame);
    let images = ImageStore::from([
        (7, columns([255, 0, 0, 255], [0, 0, 255, 255])),
        (8, columns([0, 0, 0, 255], [0; 4])),
    ]);
    SoftwareRasterizer::new()
        .rasterize_with_images(&frame, &images)
        .expect("rasterize")
}

fn pattern(rect: Rect, tile: Rect, step: (f32, f32), image_id: u64) -> ImagePattern {
    ImagePattern {
        rect,
        tile,
        step: Size {
            width: step.0,
            height: step.1,
        },
        source: PatternSource::Image(image_id),
    }
}

fn row(image: &RasterImage, y: u32) -> String {
    (0..image.width())
        .map(|x| match image.pixel(x, y) {
            Some(RED) => 'r',
            Some(BLUE) => 'b',
            Some(Rgba::WHITE) => '.',
            _ => '?',
        })
        .collect()
}

#[test]
fn patterns_repeat_an_image_inside_their_area() {
    let rect = Rect::new(1.0, 1.0, 6.0, 4.0);
    let draw = |tile, step| {
        let mut list = DisplayList::new();
        list.pattern(pattern(rect, tile, step, 7));
        list.pattern(pattern(rect, tile, step, 99));
        let image = draw_patterns(list);
        [0, 1, 3, 4, 5].map(|y| row(&image, y))
    };
    let natural = Rect::new(2.0, 1.0, 2.0, 2.0);
    let blank = "........";
    // The tile starts at the second pixel of the area.
    let full = ".brbrbr.";
    assert_eq!(draw(natural, (2.0, 2.0)), [blank, full, full, full, blank]);
    assert_eq!(
        draw(natural, (0.0, 0.0)),
        [blank, "..rb....", blank, blank, blank]
    );
    assert_eq!(
        draw(natural, (3.0, 3.0)),
        [blank, "..rb.rb.", blank, "..rb.rb.", blank]
    );
    // Copies far outside the area count as well.
    let far = Rect::new(-398.0, -399.0, 2.0, 2.0);
    assert_eq!(draw(far, (2.0, 2.0)), [blank, full, full, full, blank]);
}

#[test]
fn masks_keep_what_lies_behind_opaque_pixels() {
    let area = Rect::new(0.0, 0.0, 8.0, 8.0);
    let tile = Rect::new(0.0, 0.0, 2.0, 2.0);
    let draw = |layers: Vec<ImagePattern>| {
        let mut list = DisplayList::new();
        list.push_opacity(1.0);
        list.push_mask(layers);
        list.fill_rect(area, RED);
        list.pop_mask();
        list.pop_opacity();
        let image = draw_patterns(list);
        [0, 7].map(|y| row(&image, y))
    };
    assert_eq!(
        draw(vec![pattern(area, tile, (2.0, 2.0), 8)]),
        ["r.r.r.r.", "r.r.r.r."]
    );
    // Layers add up.
    let second = pattern(area, Rect::new(1.0, 0.0, 2.0, 2.0), (0.0, 0.0), 8);
    assert_eq!(
        draw(vec![pattern(area, tile, (2.0, 2.0), 8), second]),
        ["rrr.r.r.", "r.r.r.r."]
    );
    // Nothing remains without the image.
    assert_eq!(
        draw(vec![pattern(area, tile, (2.0, 2.0), 99)]),
        ["........", "........"]
    );
}

#[test]
fn invalid_patterns_and_masks_are_rejected() {
    let area = Rect::new(0.0, 0.0, 8.0, 8.0);
    let is_valid = |build: &dyn Fn(&mut DisplayList)| {
        let mut list = DisplayList::new();
        build(&mut list);
        list.validate().is_ok()
    };
    for (tile, step, expected) in [
        (area, (8.0, 8.0), true),
        (area, (0.0, 0.0), true),
        (area, (7.0, 8.0), false),
        (area, (f32::NAN, 8.0), false),
        (area, (-1.0, 8.0), false),
        (Rect::new(0.0, 0.0, 0.0, 8.0), (0.0, 0.0), false),
    ] {
        let pattern = pattern(area, tile, step, 7);
        assert_eq!(
            is_valid(&|list| list.pattern(pattern.clone())),
            expected,
            "{step:?}"
        );
        let mask = |list: &mut DisplayList| {
            list.push_mask(vec![pattern.clone()]);
            list.pop_mask();
        };
        assert_eq!(is_valid(&mask), expected, "{step:?}");
    }
    assert!(!is_valid(&|list| list.push_mask(Vec::new())));
    assert!(!is_valid(&|list| list.pop_mask()));
    assert!(!is_valid(&|list| {
        list.push_mask(Vec::new());
        list.pop_opacity();
    }));
}

fn round(rect: Rect, radius: f32) -> RoundRect {
    let radius = Size {
        width: radius,
        height: radius,
    };
    RoundRect::new(rect, [radius; 4])
}

fn gradient(shape: GradientShape, stops: &[(f32, Rgba)]) -> PatternSource {
    PatternSource::Gradient(Arc::new(Gradient {
        shape,
        repeating: false,
        stops: stops.to_vec(),
    }))
}

/// Paint `list` on a white frame of 40x40 pixels.
fn draw_square(list: DisplayList) -> RasterImage {
    let size = Size {
        width: 40.0,
        height: 40.0,
    };
    let mut frame = CompositorFrame::new(size);
    frame.background = Rgba::WHITE;
    let area = Rect::new(0.0, 0.0, 40.0, 40.0);
    frame.add_layer(Layer::new(LayerId(0), area, list));
    let decoded = decode_frame(&encode_frame(&frame).expect("encode")).expect("decode");
    assert_eq!(decoded, frame);
    SoftwareRasterizer::new().rasterize(&frame).expect("raster")
}

fn pixels(image: &RasterImage, places: &[(u32, u32)]) -> Vec<Rgba> {
    let pixel = |&(x, y): &(u32, u32)| image.pixel(x, y).expect("pixel");
    places.iter().map(pixel).collect()
}

#[test]
fn round_shapes_leave_their_corners_free() {
    let area = Rect::new(0.0, 0.0, 40.0, 40.0);
    let places = [(1, 1), (38, 1), (1, 38), (20, 0), (0, 20), (20, 20)];
    let expected = [Rgba::WHITE, Rgba::WHITE, Rgba::WHITE, RED, RED, RED];

    let mut list = DisplayList::new();
    list.fill_round(round(area, 20.0), RED);
    let image = draw_square(list);
    assert_eq!(pixels(&image, &places), expected);
    // The edge is smooth.
    let mut colors: Vec<u8> = (0..40).filter_map(|x| Some(image.pixel(x, 3)?.g)).collect();
    colors.sort_unstable();
    colors.dedup();
    assert!(colors.len() > 2, "{colors:?}");

    // A clip does the same to everything in it, also in a group.
    for grouped in [false, true] {
        let mut list = DisplayList::new();
        list.push_round_clip(round(area, 20.0));
        if grouped {
            list.push_opacity(1.0);
        }
        list.fill_rect(area, RED);
        if grouped {
            list.pop_opacity();
        }
        list.pop_clip();
        list.fill_rect(Rect::new(0.0, 0.0, 1.0, 1.0), BLUE);
        let image = draw_square(list);
        assert_eq!(pixels(&image, &places), expected, "grouped: {grouped}");
        assert_eq!(image.pixel(0, 0), Some(BLUE));
    }

    // Without a radius, these are plain rectangles.
    let mut list = DisplayList::new();
    list.fill_round(round(area, 0.0), RED);
    assert!(matches!(list.items(), [DisplayItem::FillRect { .. }]));
}

#[test]
fn round_borders_follow_the_corners() {
    let area = Rect::new(0.0, 0.0, 40.0, 40.0);
    let mut list = DisplayList::new();
    list.border(PaintBorder {
        rect: area,
        radii: round(area, 20.0).radii,
        widths: [4.0; 4],
        colors: [RED, BLUE, RED, BLUE],
        styles: [BorderStyle::Solid; 4],
    });
    let image = draw_square(list);
    let places = [
        (1, 1),
        (20, 2),
        (37, 20),
        (20, 37),
        (2, 20),
        (20, 20),
        (20, 6),
    ];
    assert_eq!(
        pixels(&image, &places),
        [Rgba::WHITE, RED, BLUE, RED, BLUE, Rgba::WHITE, Rgba::WHITE]
    );
    // The ring passes through the corner of the inner square.
    assert_ne!(image.pixel(7, 7), Some(Rgba::WHITE));
}

#[test]
fn shadows_show_only_on_one_side_of_the_box() {
    let outline = round(Rect::new(10.0, 10.0, 20.0, 20.0), 0.0);
    let draw = |shape: RoundRect, blur, inset| {
        let mut list = DisplayList::new();
        list.shadow(PaintShadow {
            outline,
            shape,
            blur,
            color: Rgba::BLACK,
            inset,
        });
        draw_square(list)
    };
    let image = draw(outline.moved(4.0, 4.0), 0.0, false);
    assert_eq!(
        pixels(
            &image,
            &[(5, 5), (20, 20), (29, 29), (32, 20), (20, 32), (35, 35)]
        ),
        [
            Rgba::WHITE,
            Rgba::WHITE,
            Rgba::WHITE,
            Rgba::BLACK,
            Rgba::BLACK,
            Rgba::WHITE
        ]
    );
    let image = draw(outline, 3.0, false);
    let shades: Vec<u8> = (30..40)
        .filter_map(|x| Some(image.pixel(x, 20)?.r))
        .collect();
    assert!(
        shades.windows(2).all(|pair| pair[0] <= pair[1]),
        "{shades:?}"
    );
    assert!(
        (120..180).contains(&shades[0]) && shades[9] == 255,
        "{shades:?}"
    );
    assert_eq!(image.pixel(20, 20), Some(Rgba::WHITE));

    let image = draw(outline.inset([4.0; 4]), 0.0, true);
    assert_eq!(
        pixels(&image, &[(9, 20), (11, 20), (20, 28), (20, 20)]),
        [Rgba::WHITE, Rgba::BLACK, Rgba::BLACK, Rgba::WHITE]
    );
}

#[test]
fn gradients_fill_the_tiles_of_patterns() {
    let area = Rect::new(0.0, 0.0, 40.0, 40.0);
    let to_right = GradientShape::Linear {
        from: Point { x: 0.0, y: 0.0 },
        to: Point { x: 20.0, y: 0.0 },
    };
    let steps = [(0.5, RED), (0.5, BLUE)];
    let mut list = DisplayList::new();
    list.pattern(ImagePattern {
        rect: area,
        tile: Rect::new(0.0, 0.0, 20.0, 20.0),
        step: Size {
            width: 20.0,
            height: 0.0,
        },
        source: gradient(to_right, &steps),
    });
    let image = draw_square(list);
    assert_eq!(
        pixels(&image, &[(5, 5), (15, 5), (25, 5), (35, 5), (5, 25)]),
        [RED, BLUE, RED, BLUE, Rgba::WHITE]
    );

    // A tile with parts of pixels leaves no gap at the edges of its area.
    let rect = Rect::new(0.4, 0.4, 20.0, 20.0);
    let mut list = DisplayList::new();
    list.pattern(ImagePattern {
        rect,
        tile: rect,
        step: Size {
            width: 20.0,
            height: 20.0,
        },
        source: gradient(to_right, &[(0.0, RED), (1.0, RED)]),
    });
    let image = draw_square(list);
    assert_eq!(pixels(&image, &[(1, 1), (19, 19)]), [RED, RED]);

    // In a mask, only the opacity counts.
    let mut list = DisplayList::new();
    list.push_mask(vec![ImagePattern {
        rect: area,
        tile: area,
        step: Size {
            width: 0.0,
            height: 0.0,
        },
        source: gradient(to_right, &[(0.5, RED), (0.5, Rgba::TRANSPARENT)]),
    }]);
    list.fill_rect(area, BLUE);
    list.pop_mask();
    let image = draw_square(list);
    assert_eq!(pixels(&image, &[(5, 5), (15, 5)]), [BLUE, Rgba::WHITE]);

    let mut list = DisplayList::new();
    list.pattern(ImagePattern {
        rect: area,
        tile: area,
        step: Size {
            width: 0.0,
            height: 0.0,
        },
        source: gradient(to_right, &[]),
    });
    assert!(list.validate().is_err());
}

#[test]
fn invalid_round_shapes_are_rejected() {
    let area = Rect::new(0.0, 0.0, 10.0, 10.0);
    let mut shape = round(area, 2.0);
    shape.radii[1].height = f32::NAN;
    let mut list = DisplayList::new();
    list.push_round_clip(shape);
    list.pop_clip();
    assert!(list.validate().is_err());

    let mut list = DisplayList::new();
    list.shadow(PaintShadow {
        outline: round(area, 2.0),
        shape: round(area, 2.0),
        blur: -1.0,
        color: RED,
        inset: false,
    });
    assert!(list.validate().is_err());
}

use aegis_text::{FontFamily, Glyph, GlyphMask, MAX_GLYPH_SIZE, ShapedGlyph, Typeface};

const FAMILIES: [FontFamily; 3] = [
    FontFamily::SansSerif,
    FontFamily::Serif,
    FontFamily::Monospace,
];

fn typefaces() -> impl Iterator<Item = Typeface> {
    FAMILIES.into_iter().flat_map(|family| {
        [(400, false), (700, false), (400, true), (700, true)]
            .map(|(weight, italic)| Typeface::new(family, weight, italic))
    })
}

fn sans() -> Typeface {
    Typeface::new(FontFamily::SansSerif, 400, false)
}

fn mask(typeface: Typeface, ch: char, size: f32) -> GlyphMask {
    typeface
        .glyph(ch)
        .and_then(|glyph| glyph.rasterize(size, size, 0.0))
        .unwrap_or_else(|| panic!("{ch:?} should be drawn"))
}

fn draw(ch: char, size_x: f32, size_y: f32, offset_x: f32) -> Option<GlyphMask> {
    sans().glyph(ch)?.rasterize(size_x, size_y, offset_x)
}

fn ink(mask: &GlyphMask) -> f32 {
    mask.coverage.iter().map(|&c| f32::from(c) / 255.0).sum()
}

#[test]
fn resolves_css_family_lists() {
    let resolve = |names: &[&str]| FontFamily::resolve(names);
    assert_eq!(
        resolve(&["Unknown", "Arial", "serif"]),
        FontFamily::SansSerif
    );
    assert_eq!(resolve(&["COURIER NEW"]), FontFamily::Monospace);
    assert_eq!(resolve(&["Unknown"]), FontFamily::Serif);
    assert_eq!(resolve(&[]), FontFamily::Serif);
    for family in FAMILIES {
        assert_eq!(FontFamily::from_name(family.css_name()), Some(family));
    }
}

#[test]
fn advances_match_the_metric_compatible_originals() {
    // Advances in 1/2048 em of Arial, Arial Bold, Times New Roman, Courier New.
    let units = |family, weight, ch| Typeface::new(family, weight, false).advance(ch, 2048.0);
    assert_eq!(units(FontFamily::SansSerif, 400, 'i'), 455.0);
    assert_eq!(units(FontFamily::SansSerif, 700, 'i'), 569.0);
    assert_eq!(units(FontFamily::SansSerif, 400, 'é'), 1139.0);
    assert_eq!(units(FontFamily::Serif, 400, 'H'), 1479.0);
    for ch in ['i', 'W', ' ', 'Ж'] {
        assert_eq!(units(FontFamily::Monospace, 400, ch), 1229.0);
    }
}

#[test]
fn every_face_covers_latin_greek_and_cyrillic() {
    for typeface in typefaces() {
        let missing = mask(typeface, '한', 32.0);
        for ch in "AzéğşñßŵạếΩλЖщї€„”—…→•".chars() {
            assert_ne!(mask(typeface, ch, 32.0), missing, "{ch:?} {typeface:?}");
        }
        let metrics = typeface.metrics(16.0);
        assert!(metrics.ascent > metrics.descent && metrics.descent > 0.0);
    }
}

#[test]
fn letters_have_their_own_shapes_weights_and_slants() {
    assert_ne!(mask(sans(), 'a', 32.0), mask(sans(), 'A', 32.0));
    let bold = Typeface::new(FontFamily::SansSerif, 700, false);
    assert!(ink(&mask(bold, 'l', 32.0)) > 1.2 * ink(&mask(sans(), 'l', 32.0)));
    let italic = Typeface::new(FontFamily::SansSerif, 400, true);
    assert!(mask(italic, 'l', 32.0).width > mask(sans(), 'l', 32.0).width);
    assert_eq!(
        Typeface::new(FontFamily::Serif, 500, false).family(),
        FontFamily::Serif
    );
    assert_eq!(
        Typeface::new(FontFamily::Serif, 500, false),
        Typeface::new(FontFamily::Serif, 400, false)
    );
}

#[test]
fn glyphs_sit_on_the_baseline_and_are_filled() {
    // A full stop is a solid square directly above the baseline.
    let dot = mask(sans(), '.', 100.0);
    assert!(dot.top < 0);
    assert_eq!(dot.top + dot.height as i32, 1);
    assert_eq!(
        dot.coverage[dot.width * (dot.height / 2) + dot.width / 2],
        255
    );
    // The counter of an "o" stays empty.
    let ring = mask(sans(), 'o', 100.0);
    let center = ring.width * (ring.height / 2) + ring.width / 2;
    assert_eq!(ring.coverage[center], 0);
    // Descenders reach below the baseline.
    let descender = mask(sans(), 'p', 100.0);
    assert!(descender.top + descender.height as i32 > 10);
}

#[test]
fn ink_scales_with_size_and_survives_subpixel_offsets() {
    let small = ink(&mask(sans(), 'a', 40.0));
    let large = ink(&mask(sans(), 'a', 80.0));
    assert!((large / small - 4.0).abs() < 0.1, "{small} {large}");
    let shifted = draw('a', 40.0, 40.0, 0.75).expect("glyph");
    assert!((ink(&shifted) - small).abs() < 1.0);
    let wide = draw('a', 80.0, 40.0, 0.0).expect("glyph");
    assert!((ink(&wide) / small - 2.0).abs() < 0.1);
}

#[test]
fn invisible_and_missing_characters() {
    for ch in [
        '\n',
        '\r',
        '\u{ad}',
        '\u{200b}',
        '\u{202e}',
        '\u{fe0f}',
        '\u{feff}',
        '\u{20e3}',
        '\u{1f3fd}',
        '\u{e0067}',
    ] {
        assert_eq!(sans().advance(ch, 16.0), 0.0, "{ch:?}");
        assert!(draw(ch, 16.0, 16.0, 0.0).is_none(), "{ch:?}");
    }
    for ch in [' ', '\u{a0}', '\t'] {
        assert!(sans().advance(ch, 16.0) > 0.0, "{ch:?}");
        assert!(draw(ch, 16.0, 16.0, 0.0).is_none(), "{ch:?}");
    }
    // Unsupported scripts show the missing-glyph box and take up space.
    assert!(sans().advance('한', 16.0) > 0.0);
    assert_eq!(mask(sans(), '한', 16.0), mask(sans(), 'ש', 16.0));
}

#[test]
fn width_is_the_sum_of_advances() {
    let text = "Halo, dunia! ÀÉÎ";
    let sum: f32 = text.chars().map(|ch| sans().advance(ch, 16.0)).sum();
    assert_eq!(sans().text_width(text, 16.0), sum);
    assert_eq!(sans().text_width("", 16.0), 0.0);
}

#[test]
fn rejects_sizes_that_cannot_be_drawn() {
    for size in [0.0, -1.0, f32::NAN, f32::INFINITY, MAX_GLYPH_SIZE + 1.0] {
        assert!(draw('a', size, 16.0, 0.0).is_none(), "{size}");
        assert!(draw('a', 16.0, size, 0.0).is_none(), "{size}");
    }
    assert!(draw('a', 16.0, 16.0, f32::NAN).is_none());
    assert!(draw('.', MAX_GLYPH_SIZE, MAX_GLYPH_SIZE, 1.0).is_some());
}

#[test]
fn every_face_falls_back_for_chinese_japanese_and_emoji() {
    for typeface in typefaces() {
        let missing = mask(typeface, '한', 32.0);
        for ch in "的说說龍気々あア「。，ㄅ㎡😀🇮⚠✅".chars() {
            assert_ne!(mask(typeface, ch, 32.0), missing, "{ch:?} {typeface:?}");
        }
        // Ideographs and full-width punctuation fill a square.
        assert_eq!(typeface.advance('的', 32.0), 32.0);
        assert_eq!(typeface.advance('，', 32.0), 32.0);
    }
}

#[test]
fn bold_ideographs_are_thicker_but_not_wider() {
    let bold = Typeface::new(FontFamily::SansSerif, 700, false);
    let (thin, thick) = (mask(sans(), '国', 48.0), mask(bold, '国', 48.0));
    let ratio = ink(&thick) / ink(&thin);
    assert!((1.1..1.8).contains(&ratio), "{ratio}");
    // The gaps inside stay open.
    assert!(thick.coverage.iter().filter(|&&c| c == 0).count() > thick.coverage.len() / 4);
    assert_eq!(bold.advance('国', 48.0), 48.0);
}

/// Letters of Arabic text from left to right, without their dots and marks.
fn arabic_letters(text: &str) -> Vec<ShapedGlyph> {
    let mut shaped = sans().shape(text, 100.0, true);
    shaped.retain(|glyph| glyph.advance > 0.0);
    shaped
}

#[test]
fn arabic_letters_join() {
    // Each letter takes a different form at the start, middle, and end of a
    // word. The first letter is on the right.
    let word = arabic_letters("ببب");
    assert_eq!(word.len(), 3);
    assert_ne!(word[0].glyph, word[1].glyph);
    assert_ne!(word[1].glyph, word[2].glyph);
    let single = arabic_letters("ب")[0];
    assert!(word.iter().all(|letter| letter.glyph != single.glyph));
    // A zero-width non-joiner separates them; a joiner has the opposite effect.
    assert_eq!(arabic_letters("ب\u{200c}ب"), [single, single]);
    assert_eq!(arabic_letters("ب\u{200d}")[0].glyph, word[2].glyph);
    // Lam and alef have a special form together.
    let width = |text| sans().text_width(text, 100.0);
    assert!(width("لا") < 0.8 * (width("ل") + width("ا")));
}

#[test]
fn arabic_marks_attach_to_letters_without_taking_space() {
    let (plain, marked) = ("كتب", "كَتَبَ");
    assert_eq!(arabic_letters(marked), arabic_letters(plain));
    let shaped = |text| sans().shape(text, 100.0, true);
    assert_eq!(shaped(marked).len(), shaped(plain).len() + 3);
    // The marks are placed individually.
    assert!(shaped(marked).iter().any(|mark| mark.rise > 0.1));
}

#[test]
fn right_to_left_text_is_reversed_except_for_numbers() {
    let glyphs = |text: &str, rtl| -> Vec<Option<Glyph>> {
        let shaped = sans().shape(text, 16.0, rtl);
        shaped.iter().map(|glyph| glyph.glyph).collect()
    };
    assert_eq!(glyphs("a(b", true), glyphs("b)a", false));
    assert_eq!(glyphs("12", false), [sans().glyph('1'), sans().glyph('2')]);
    assert_eq!(glyphs("٣٤", false), [sans().glyph('٣'), sans().glyph('٤')]);
    // Punctuation follows on the left.
    let sentence = glyphs("بيت!", true);
    assert_eq!(sentence[0], sans().glyph('!'));
    assert_eq!(sentence[1..], glyphs("بيت", true));
    // Measured and drawn widths agree.
    for text in ["(بيت)", "سنة٢٠٢٤", "a، b", "\u{200d}", "ﷺ", ""] {
        for rtl in [false, true] {
            let shaped = sans().shape(text, 16.0, rtl);
            let width: f32 = shaped.iter().map(|glyph| glyph.advance).sum();
            assert!(
                (width - sans().text_width(text, 16.0)).abs() < 0.01,
                "{text}"
            );
        }
    }
}

#[test]
fn every_face_covers_arabic_persian_and_urdu() {
    for typeface in typefaces() {
        let missing = mask(typeface, '한', 32.0);
        for ch in "ابجدپچگکیےٹںھ،؟؛ـ٣۴".chars() {
            assert_ne!(mask(typeface, ch, 32.0), missing, "{ch:?} {typeface:?}");
        }
    }
    let bold = Typeface::new(FontFamily::Serif, 700, false);
    assert!(ink(&mask(bold, 'ا', 48.0)) > 1.2 * ink(&mask(sans(), 'ا', 48.0)));
}

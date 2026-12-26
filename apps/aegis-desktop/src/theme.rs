//! The design tokens of `DESIGN.md`: colors, type sizes, and geometry.
//!
//! The window, tabs, and panels take their colors from a [`Palette`] — the
//! light one normally, the deep slate-indigo one for a private window —
//! instead of spreading literal grays through the drawing code. Sizes are
//! egui points at the logical DPI; all interface text uses the fonts from
//! `aegis-text` (see `window::use_own_fonts`).

use eframe::egui::{
    Align2, Color32, Context, CornerRadius, FontId, Painter, Rect, Response, Sense, Stroke, Style,
    TextStyle, Ui, Visuals, vec2,
};

/// One role of a color, in the light palette or in the private one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Tab strip background.
    pub strip: Color32,
    /// Toolbar background, and the active tab (it blends into the toolbar).
    pub toolbar: Color32,
    /// Page canvas, popovers, and the library.
    pub surface: Color32,
    /// Address bar at rest.
    pub input: Color32,
    /// Address bar while it has the focus.
    pub input_focus: Color32,
    /// Hover fill: inactive tab, icon buttons, library rows.
    pub hover: Color32,
    /// Hairlines: toolbar bottom, popover and pill borders.
    pub border_subtle: Color32,
    /// Address bar focus ring.
    pub border_focus: Color32,
    /// Hostnames, active tab titles, headings.
    pub text_primary: Color32,
    /// Inactive tab titles, form labels, lock icons.
    pub text_secondary: Color32,
    /// Schemes, paths, hints, disabled icons.
    pub text_muted: Color32,
    /// Loading indicator and primary actions.
    pub accent: Color32,
    /// Encrypted connection, at rest the lock, green on hover.
    pub safe: Color32,
    /// "Not secure" and destructive actions.
    pub danger: Color32,
    /// Background of the "Not secure" pill.
    pub danger_bg: Color32,
    /// Background of the Private badge (private palette).
    pub badge_bg: Color32,
}

/// Light mode: warm alabaster (DESIGN.md section 2.1).
pub const LIGHT: Palette = Palette {
    strip: Color32::from_rgb(236, 236, 239),
    toolbar: Color32::from_rgb(249, 249, 251),
    surface: Color32::from_rgb(255, 255, 255),
    input: Color32::from_rgb(239, 239, 243),
    input_focus: Color32::from_rgb(255, 255, 255),
    hover: Color32::from_rgb(228, 228, 233),
    border_subtle: Color32::from_rgb(224, 224, 230),
    border_focus: Color32::from_rgb(59, 102, 168),
    text_primary: Color32::from_rgb(24, 24, 27),
    text_secondary: Color32::from_rgb(82, 82, 91),
    text_muted: Color32::from_rgb(138, 138, 150),
    accent: Color32::from_rgb(52, 101, 164),
    safe: Color32::from_rgb(46, 125, 91),
    danger: Color32::from_rgb(184, 50, 50),
    danger_bg: Color32::from_rgb(253, 242, 242),
    badge_bg: Color32::from_rgb(228, 228, 233),
};

/// Private windows: deep slate indigo (DESIGN.md section 2.2).
///
/// The design lists only the chrome tokens for this palette; the rest are
/// derived from them so text stays readable on the dark toolbar: the
/// surface is the strip color, secondary text is the primary private
/// text dimmed to the muted token's role. `safe` and `danger` are the
/// light tokens lightened toward white, and `danger_bg` the light one
/// darkened: at their light values they would sit at about 3:1 on the
/// dark surface, below the 4.5:1 the contrast test requires of text.
pub const PRIVATE: Palette = Palette {
    strip: Color32::from_rgb(30, 30, 46),
    toolbar: Color32::from_rgb(39, 39, 58),
    surface: Color32::from_rgb(30, 30, 46),
    input: Color32::from_rgb(26, 26, 40),
    input_focus: Color32::from_rgb(39, 39, 58),
    hover: Color32::from_rgb(50, 50, 74),
    border_subtle: Color32::from_rgb(63, 63, 84),
    border_focus: Color32::from_rgb(59, 102, 168),
    text_primary: Color32::from_rgb(236, 236, 244),
    text_secondary: Color32::from_rgb(200, 200, 216),
    text_muted: Color32::from_rgb(150, 150, 173),
    accent: Color32::from_rgb(52, 101, 164),
    safe: Color32::from_rgb(109, 164, 140),
    danger: Color32::from_rgb(212, 132, 132),
    danger_bg: Color32::from_rgb(80, 35, 39),
    badge_bg: Color32::from_rgb(59, 54, 92),
};

impl Palette {
    /// The palette for a window kind.
    #[must_use]
    pub const fn for_private(is_private: bool) -> Self {
        if is_private { PRIVATE } else { LIGHT }
    }

    /// This color at a fraction of its opacity (0.0–1.0), for quiet
    /// disabled icons and hairline dividers.
    #[must_use]
    pub fn faded(color: Color32, fraction: f32) -> Color32 {
        let alpha = (color.a() as f32 * fraction.clamp(0.0, 1.0)).round() as u8;
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
    }
}

/// Wordmark on the new-tab page, and error titles (DESIGN.md 3.1).
pub const DISPLAY_SIZE: f32 = 20.0;
/// Site panel and library headings.
pub const HEADING_SIZE: f32 = 15.0;
/// Address bar, menu items, history rows.
pub const BODY_SIZE: f32 = 13.0;
/// Error card title (section 5.2, which overrides the Display role).
pub const ERROR_TITLE_SIZE: f32 = 16.0;
/// Tab titles.
pub const TAB_SIZE: f32 = 12.5;
/// URL status, tracker counts, shortcuts.
pub const CAPTION_SIZE: f32 = 11.5;

/// Corner radius of the active/hovered tab (top corners; it merges with
/// the toolbar) and of icon buttons and menu items.
pub const RADIUS_TAB: u8 = 6;
pub const RADIUS_CONTROL: u8 = 6;
/// Popovers and the address bar pill.
pub const RADIUS_POPOVER: u8 = 8;
/// Stroke of icons: finer than the old 1.8, rounded joins.
pub const ICON_STROKE: f32 = 1.4;

/// Apply the palette to egui's global style and force the matching
/// theme (Light, or Dark for a private window): panel and window fills,
/// widget corner radii, selection and link colors, and text sizes.
/// Explicit fills in the panels still win where a panel draws its own
/// background.
pub fn apply(context: &Context, is_private: bool) {
    let palette = Palette::for_private(is_private);
    let theme = if is_private {
        eframe::egui::Theme::Dark
    } else {
        eframe::egui::Theme::Light
    };
    let mut style = Style::default();
    let mut visuals = if is_private {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.panel_fill = palette.toolbar;
    visuals.window_fill = palette.surface;
    visuals.extreme_bg_color = palette.input;
    visuals.faint_bg_color = palette.toolbar;
    visuals.selection.bg_fill = palette.accent;
    // egui paints selected text in `selection.stroke.color`, so it must
    // be a visible color (white on the accent fill), never Stroke::NONE:
    // with a transparent stroke the selected text itself disappears.
    visuals.selection.stroke = Stroke::new(0.0, Color32::WHITE);
    visuals.hyperlink_color = palette.accent;
    visuals.window_corner_radius = CornerRadius::same(RADIUS_POPOVER);
    visuals.window_stroke = Stroke::new(1.0, palette.border_subtle);
    visuals.override_text_color = Some(palette.text_primary);
    for widgets in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widgets.corner_radius = CornerRadius::same(RADIUS_CONTROL);
    }
    visuals.widgets.inactive.weak_bg_fill = palette.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border_subtle);
    visuals.widgets.hovered.weak_bg_fill = palette.hover;
    visuals.widgets.noninteractive.bg_fill = palette.toolbar;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border_subtle);
    style.visuals = visuals;
    style.spacing.item_spacing = vec2(4.0, 4.0);
    style.spacing.button_padding = vec2(8.0, 4.0);
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(HEADING_SIZE));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(BODY_SIZE));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(BODY_SIZE));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(CAPTION_SIZE));
    context.set_style_of(theme, std::sync::Arc::new(style));
    // Storing a style for a theme does not activate it. Without this,
    // the window follows egui's theme preference — on Linux that is
    // `ThemePreference::System` with no system theme, which falls back
    // to Dark even for a normal window.
    context.set_theme(theme);
}

/// A filled action button (accent or danger) with its own hover and
/// pressed feedback. `Button::fill` would freeze one color for every
/// state, so the fill is painted from the response the button itself
/// allocates: lightened on hover, darkened while pressed.
pub fn filled_button(ui: &mut Ui, label: &str, base: Color32, is_enabled: bool) -> Response {
    let font = FontId::proportional(BODY_SIZE);
    let text_size = {
        let painter = ui.painter();
        painter
            .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
            .size()
    };
    let size = vec2(text_size.x + 16.0, (text_size.y + 10.0).max(26.0));
    let sense = if is_enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let fill = if !is_enabled {
        Palette::faded(base, 0.5)
    } else if response.is_pointer_button_down_on() {
        mix(base, Color32::BLACK, 0.15)
    } else if response.hovered() {
        mix(base, Color32::WHITE, 0.12)
    } else {
        base
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(RADIUS_CONTROL), fill);
    let on = on_color(base);
    let text_color = if is_enabled {
        on
    } else {
        Palette::faded(on, 0.7)
    };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        text_color,
    );
    if is_enabled && response.has_focus() {
        // A keyboard focus ring just inside the fill, in the text
        // color, so it stays visible on any fill.
        stroke_rounded_rect(
            painter,
            rect.shrink(1.0),
            (RADIUS_CONTROL - 1) as f32,
            Stroke::new(1.5, on),
        );
    }
    response
}

/// WCAG relative luminance of an opaque color: 0 for black, 1 for white.
#[must_use]
pub fn relative_luminance(color: Color32) -> f32 {
    let channel = |value: u8| {
        let c = f32::from(value) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
}

/// The WCAG contrast ratio of two colors: 1.0 for identical, up to
/// 21.0 for black on white.
#[must_use]
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (first, second) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if first >= second {
        (first, second)
    } else {
        (second, first)
    };
    (hi + 0.05) / (lo + 0.05)
}

/// The readable text color on a filled button of `base`: white on a
/// dark fill, near-black on a light one (the private palette's
/// lightened danger, for instance). Whichever contrasts more wins.
fn on_color(base: Color32) -> Color32 {
    let dark = Color32::from_rgb(24, 24, 27);
    if contrast_ratio(Color32::WHITE, base) >= contrast_ratio(dark, base) {
        Color32::WHITE
    } else {
        dark
    }
}

/// Blend two colors: `0.0` is `a`, `1.0` is `b`.
fn mix(a: Color32, b: Color32, fraction: f32) -> Color32 {
    let blend = |x: u8, y: u8| -> u8 {
        let t = fraction.clamp(0.0, 1.0);
        (x as f32 * (1.0 - t) + y as f32 * t).round() as u8
    };
    Color32::from_rgb(
        blend(a.r(), b.r()),
        blend(a.g(), b.g()),
        blend(a.b(), b.b()),
    )
}

/// Stroke the outline of a rounded rectangle, inside its bounds.
pub fn stroke_rounded_rect(painter: &Painter, rect: Rect, radius: f32, stroke: Stroke) {
    painter.rect_stroke(rect, radius, stroke, eframe::egui::StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_match_the_design_document() {
        assert_eq!(LIGHT.strip, Color32::from_rgb(236, 236, 239));
        assert_eq!(LIGHT.toolbar, Color32::from_rgb(249, 249, 251));
        assert_eq!(LIGHT.input, Color32::from_rgb(239, 239, 243));
        assert_eq!(LIGHT.border_focus, Color32::from_rgb(59, 102, 168));
        assert_eq!(LIGHT.text_primary, Color32::from_rgb(24, 24, 27));
        assert_eq!(LIGHT.accent, Color32::from_rgb(52, 101, 164));
        assert_eq!(LIGHT.safe, Color32::from_rgb(46, 125, 91));
        assert_eq!(LIGHT.danger, Color32::from_rgb(184, 50, 50));
        assert_eq!(LIGHT.danger_bg, Color32::from_rgb(253, 242, 242));
        assert_eq!(PRIVATE.strip, Color32::from_rgb(30, 30, 46));
        assert_eq!(PRIVATE.toolbar, Color32::from_rgb(39, 39, 58));
        assert_eq!(PRIVATE.input, Color32::from_rgb(26, 26, 40));
        assert_eq!(PRIVATE.hover, Color32::from_rgb(50, 50, 74));
        assert_eq!(PRIVATE.text_primary, Color32::from_rgb(236, 236, 244));
        assert_eq!(PRIVATE.text_muted, Color32::from_rgb(150, 150, 173));
        assert_eq!(PRIVATE.badge_bg, Color32::from_rgb(59, 54, 92));
        assert_eq!(Palette::for_private(true), PRIVATE);
        assert_eq!(Palette::for_private(false), LIGHT);
    }

    #[test]
    fn faded_colors_keep_their_hue() {
        // Color32 stores premultiplied components, so at reduced alpha
        // the read-back components are scaled down with the alpha; the
        // hue is preserved, which blending over a background relies on.
        let faded = Palette::faded(LIGHT.text_muted, 0.45);
        assert!(faded.a() < 128);
        assert!(faded.r() < LIGHT.text_muted.r());
        assert_eq!(Palette::faded(LIGHT.text_muted, 2.0), LIGHT.text_muted);
        assert_eq!(Palette::faded(LIGHT.text_muted, 1.0), LIGHT.text_muted);
    }

    #[test]
    fn apply_forces_the_matching_theme_and_a_visible_selection() {
        for (is_private, theme, palette) in [
            (false, eframe::egui::Theme::Light, LIGHT),
            (true, eframe::egui::Theme::Dark, PRIVATE),
        ] {
            let context = Context::default();
            apply(&context, is_private);
            // Storing the style is not enough: the theme itself must be
            // the active one, or Linux falls back to egui's Dark style.
            assert_eq!(context.theme(), theme, "private={is_private}");
            let style = context.style_of(theme);
            assert_eq!(style.visuals.panel_fill, palette.toolbar);
            assert_eq!(style.visuals.window_fill, palette.surface);
            assert_eq!(
                style.visuals.window_stroke,
                Stroke::new(1.0, palette.border_subtle)
            );
            // Selected text is painted in this color; transparent here
            // would make selected text invisible on the accent block.
            assert_eq!(style.visuals.selection.stroke.color, Color32::WHITE);
            assert_eq!(style.visuals.selection.bg_fill, palette.accent);
        }
    }

    #[test]
    fn text_tokens_keep_their_contrast() {
        // WCAG ratios of the text the palettes actually put on their
        // surfaces: primary and the status words at AAA/AA strength,
        // secondary at AA for normal text. The muted token is hint
        // text by design (scheme, path, captions; DESIGN.md 2.1), so
        // in the light palette it is held to the large-text level —
        // and in the private one it clears AA outright.
        for palette in [LIGHT, PRIVATE] {
            for background in [palette.surface, palette.toolbar] {
                let ratio = |color| contrast_ratio(color, background);
                assert!(ratio(palette.text_primary) >= 7.0, "{palette:?} primary");
                assert!(
                    ratio(palette.text_secondary) >= 4.5,
                    "{palette:?} secondary"
                );
                assert!(ratio(palette.safe) >= 4.5, "{palette:?} safe");
                assert!(ratio(palette.danger) >= 4.5, "{palette:?} danger");
            }
            assert!(contrast_ratio(palette.danger, palette.danger_bg) >= 4.5);
            assert!(contrast_ratio(Color32::WHITE, palette.accent) >= 4.5);
            // The text a filled button picks must read on its fill.
            for base in [palette.accent, palette.danger] {
                assert!(contrast_ratio(on_color(base), base) >= 4.5, "on {base:?}");
            }
        }
        assert!(contrast_ratio(LIGHT.text_muted, LIGHT.surface) >= 3.0);
        assert!(contrast_ratio(PRIVATE.text_muted, PRIVATE.surface) >= 4.5);
        assert_eq!(relative_luminance(Color32::BLACK), 0.0);
        assert!((relative_luminance(Color32::WHITE) - 1.0).abs() < 0.001);
        assert!((contrast_ratio(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.1);
    }

    #[test]
    fn mix_blends_between_endpoints() {
        let black = Color32::from_rgb(0, 0, 0);
        let white = Color32::from_rgb(255, 255, 255);
        assert_eq!(mix(black, white, 0.0), black);
        assert_eq!(mix(black, white, 1.0), white);
        assert_eq!(mix(black, white, 0.5), Color32::from_rgb(128, 128, 128));
        assert_eq!(mix(black, white, 2.0), white);
    }
}

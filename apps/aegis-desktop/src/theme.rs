//! The design tokens of `DESIGN.md`: colors, type sizes, and geometry.
//!
//! The window, tabs, and panels take their colors from a [`Palette`] — the
//! light one normally, the deep slate-indigo one for a private window —
//! instead of spreading literal grays through the drawing code. Sizes are
//! egui points at the logical DPI; all interface text uses the fonts from
//! `aegis-text` (see `window::use_own_fonts`).

use eframe::egui::{
    Color32, Context, CornerRadius, FontId, Painter, Pos2, Rect, Stroke, Style, TextStyle, Visuals,
    vec2,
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
/// text dimmed to the muted token's role.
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
    safe: Color32::from_rgb(46, 125, 91),
    danger: Color32::from_rgb(184, 50, 50),
    danger_bg: Color32::from_rgb(253, 242, 242),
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

/// Apply the palette to egui's global style: panel and window fills,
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
    visuals.selection.stroke = Stroke::NONE;
    visuals.hyperlink_color = palette.accent;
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
}

/// Stroke the outline of a rounded rectangle. `rect_filled` has no
/// stroked counterpart used here, so the outline is sampled as a
/// polyline: straight runs plus quarter arcs at the corners.
pub fn stroke_rounded_rect(painter: &Painter, rect: Rect, radius: f32, stroke: Stroke) {
    let radius = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    // Corner centers with the angle their arc starts at, clockwise from
    // the top-right in screen coordinates (y down). Consecutive arc
    // endpoints sit on the rectangle's edges, so the straight runs
    // between corners are drawn by the polyline itself.
    let corners = [
        (
            Pos2::new(rect.right() - radius, rect.top() + radius),
            -std::f32::consts::FRAC_PI_2,
        ),
        (
            Pos2::new(rect.right() - radius, rect.bottom() - radius),
            0.0,
        ),
        (
            Pos2::new(rect.left() + radius, rect.bottom() - radius),
            std::f32::consts::FRAC_PI_2,
        ),
        (
            Pos2::new(rect.left() + radius, rect.top() + radius),
            std::f32::consts::PI,
        ),
    ];
    let mut points = Vec::with_capacity(20);
    for (center, start) in corners {
        for step in 0..=4 {
            let angle = start + step as f32 * (std::f32::consts::FRAC_PI_2 / 4.0);
            points.push(Pos2::new(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            ));
        }
    }
    if let Some(first) = points.first().copied() {
        points.push(first);
    }
    painter.line(points, stroke);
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
}

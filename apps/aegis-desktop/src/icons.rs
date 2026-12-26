//! Drawings on buttons, as the fonts do not have such characters.
//!
//! Icons are thin vector strokes (1.4 pt, DESIGN.md section 3.2) drawn
//! with the painter; `scale` 1 is a drawing of about 12 points.

use eframe::egui::{Button, Color32, Painter, Pos2, Response, Stroke, Ui, vec2};

use crate::theme::{ICON_STROKE, Palette};

#[derive(Clone, Copy)]
pub enum Icon {
    Back,
    Forward,
    Reload,
    Stop,
    NewTab,
    Menu,
    Lock,
    Info,
    Shield,
}

/// A borderless 30x30 icon button: no box at rest, a soft rounded hover
/// fill (`bg.hover`, 6 pt corners) only while the pointer is over it,
/// and a 1.5 pt focus ring while the keyboard focus is on it.
/// Disabled icons fade to 45% of the muted color.
pub fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    is_enabled: bool,
    name: &str,
    palette: Palette,
) -> Response {
    let button = Button::new("")
        .min_size(vec2(30.0, 30.0))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE);
    let response = ui.add_enabled(is_enabled, button).on_hover_text(name);
    if is_enabled && response.hovered() {
        ui.painter().rect_filled(response.rect, 6.0, palette.hover);
    }
    let color = if is_enabled {
        palette.text_secondary
    } else {
        Palette::faded(palette.text_muted, 0.45)
    };
    draw_icon(
        ui.painter(),
        icon,
        response.rect.center(),
        1.0,
        Stroke::new(ICON_STROKE, color),
    );
    if response.has_focus() {
        // Keyboard focus must be visible, not only pointer hover: the
        // address bar's 1.5 pt focus ring, at the button's corners.
        crate::theme::stroke_rounded_rect(
            ui.painter(),
            response.rect.shrink(0.5),
            5.5,
            Stroke::new(1.5, palette.border_focus),
        );
    }
    response
}

/// A rotating arc for a loading tab (stroke 1.5 pt at radius 4.5 by
/// default). `angle` is where the arc starts, in radians.
pub fn spinner_arc(painter: &Painter, center: Pos2, radius: f32, angle: f32, stroke: Stroke) {
    let steps = 16;
    let sweep = 4.4;
    let points: Vec<Pos2> = (0..=steps)
        .map(|step| {
            let a = angle + sweep * step as f32 / steps as f32;
            Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect();
    painter.line(points, stroke);
}

/// `scale` 1 stands for a drawing of 12 points.
pub fn draw_icon(painter: &Painter, icon: Icon, center: Pos2, scale: f32, stroke: Stroke) {
    let line = |points: &[(f32, f32)]| {
        let points = points
            .iter()
            .map(|&(x, y)| center + vec2(x, y) * scale)
            .collect();
        painter.line(points, stroke);
    };
    match icon {
        Icon::Back => {
            line(&[(6.0, 0.0), (-6.0, 0.0)]);
            line(&[(-1.0, -5.0), (-6.0, 0.0), (-1.0, 5.0)]);
        }
        Icon::Forward => {
            line(&[(-6.0, 0.0), (6.0, 0.0)]);
            line(&[(1.0, -5.0), (6.0, 0.0), (1.0, 5.0)]);
        }
        Icon::Reload => {
            let arc: Vec<_> = (0..=20)
                .map(|step| {
                    let angle = 0.6 + step as f32 * 0.25;
                    (6.0 * angle.cos(), 6.0 * angle.sin())
                })
                .collect();
            let (x, y) = arc[arc.len() - 1];
            line(&arc);
            line(&[(x - 4.5, y + 0.5), (x, y), (x + 0.5, y - 4.5)]);
        }
        Icon::Stop => {
            line(&[(-5.0, -5.0), (5.0, 5.0)]);
            line(&[(-5.0, 5.0), (5.0, -5.0)]);
        }
        Icon::Menu => {
            for y in [-4.5, 0.0, 4.5] {
                line(&[(-6.0, y), (6.0, y)]);
            }
        }
        Icon::Lock => {
            // An outline lock, not a filled one: body then shackle.
            line(&[
                (-5.0, -0.5),
                (5.0, -0.5),
                (5.0, 6.0),
                (-5.0, 6.0),
                (-5.0, -0.5),
            ]);
            let bow: Vec<_> = (0..=12)
                .map(|step| {
                    let angle = std::f32::consts::PI * (1.0 + step as f32 / 12.0);
                    (3.2 * angle.cos(), -0.5 + 3.4 * angle.sin())
                })
                .collect();
            line(&bow);
            // Keyhole.
            painter.circle_filled(center + vec2(0.0, 2.0) * scale, 1.1 * scale, stroke.color);
        }
        Icon::Info => {
            painter.circle_stroke(center, 6.5 * scale, stroke);
            line(&[(0.0, -0.5), (0.0, 3.2)]);
            painter.circle_filled(center + vec2(0.0, -3.0) * scale, 1.1 * scale, stroke.color);
        }
        Icon::Shield => {
            // The error card's broken-shield outline, closed at the top.
            line(&[
                (-5.5, -6.0),
                (5.5, -6.0),
                (5.5, 1.0),
                (0.0, 6.0),
                (-5.5, 1.0),
                (-5.5, -6.0),
            ]);
        }
        Icon::NewTab => {
            line(&[(-6.0, 0.0), (6.0, 0.0)]);
            line(&[(0.0, -6.0), (0.0, 6.0)]);
        }
    }
}

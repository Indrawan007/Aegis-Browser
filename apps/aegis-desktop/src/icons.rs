//! Drawings on buttons, as the fonts do not have such characters.

use eframe::egui::{Button, Color32, Painter, Pos2, Rect, Response, Stroke, Ui, vec2};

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
}

/// A button with a drawing.
pub fn icon_button(ui: &mut Ui, icon: Icon, is_enabled: bool, name: &str) -> Response {
    let button = Button::new("").min_size(vec2(32.0, 30.0));
    let response = ui.add_enabled(is_enabled, button).on_hover_text(name);
    let color = Color32::from_gray(if is_enabled { 50 } else { 185 });
    let center = response.rect.center();
    draw_icon(ui.painter(), icon, center, 1.0, Stroke::new(1.8, color));
    response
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
            let body =
                Rect::from_center_size(center + vec2(0.0, 2.5) * scale, vec2(10.0, 7.0) * scale);
            painter.rect_filled(body, 1.5 * scale, stroke.color);
            let bow: Vec<_> = (0..=12)
                .map(|step| {
                    let angle = std::f32::consts::PI * (1.0 + step as f32 / 12.0);
                    (3.2 * angle.cos(), -2.5 + 3.4 * angle.sin())
                })
                .collect();
            line(&bow);
        }
        Icon::Info => {
            painter.circle_stroke(center, 6.5 * scale, stroke);
            line(&[(0.0, -0.5), (0.0, 3.2)]);
            painter.circle_filled(center + vec2(0.0, -3.0) * scale, 1.1 * scale, stroke.color);
        }
        Icon::NewTab => {
            line(&[(-6.0, 0.0), (6.0, 0.0)]);
            line(&[(0.0, -6.0), (0.0, 6.0)]);
        }
    }
}

//! Drawings on buttons, as the fonts do not have such characters.

use eframe::egui::{Button, Color32, Painter, Pos2, Response, Stroke, Ui, vec2};

#[derive(Clone, Copy)]
pub enum Icon {
    Back,
    Forward,
    Reload,
    Stop,
    NewTab,
    Menu,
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
        Icon::NewTab => {
            line(&[(-6.0, 0.0), (6.0, 0.0)]);
            line(&[(0.0, -6.0), (0.0, 6.0)]);
        }
    }
}

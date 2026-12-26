//! Draws a tab: its address, its page, and what is on top of the page.

use aegis_page::{Area, ClickKind, PageView, ViewChange};
use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, CursorIcon, EventFilter, FontId, Frame,
    IMEPurpose, Id, Key, Layout, Margin, Order, PointerButton, Pos2, Rect, RichText, ScrollArea,
    Sense, Stroke, TextEdit, Ui, Vec2, pos2, vec2,
};

use crate::address::{MAX_ADDRESS_CHARS, short_text};
use crate::history::Step;
use crate::icons::{Icon, draw_icon, icon_button};
use crate::page::Command;
use crate::tab::{Shared, Tab, address_id, page_id};
use crate::theme::{
    BODY_SIZE, CAPTION_SIZE, DISPLAY_SIZE, ERROR_TITLE_SIZE, ICON_STROKE, Palette, RADIUS_POPOVER,
    stroke_rounded_rect,
};

pub const SCROLL_BAR_WIDTH: f32 = 10.0;
/// The height of a list of options.
const MAX_LIST_HEIGHT: f32 = 300.0;

impl Tab {
    pub fn show_toolbar(&mut self, ui: &mut Ui, shared: &Shared) {
        let palette = shared.palette();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (icon, step, name) in [
                (Icon::Back, Step::BACK, "Back (Alt+Left)"),
                (Icon::Forward, Step::FORWARD, "Forward (Alt+Right)"),
            ] {
                let can_go = self.history.target(step).is_some();
                if icon_button(ui, icon, can_go, name, palette).clicked() {
                    self.go(shared, step);
                }
            }
            if self.loading.is_some() {
                if icon_button(ui, Icon::Stop, true, "Stop (Esc)", palette).clicked() {
                    self.stop();
                }
            } else {
                let can_reload = self.history.current().is_some();
                if icon_button(ui, Icon::Reload, can_reload, "Reload (Ctrl+R)", palette).clicked() {
                    self.go(shared, Step::RELOAD);
                }
            }
            self.show_address_bar(ui, shared);
        });
    }

    /// The address bar is one pill (8 pt corners, 30 pt tall): the site
    /// indicator at its left edge, then the editable text. At rest the
    /// pill is `bg.input` and the text is colored by part (scheme and
    /// path muted, host primary); focused it turns `bg.input.focus`
    /// with a 1.5 pt `border.focus` ring and the whole text selected.
    fn show_address_bar(&mut self, ui: &mut Ui, shared: &Shared) {
        let palette = shared.palette();
        let address = address_id(self.id);
        let is_focused = ui.memory(|memory| memory.focused()) == Some(address);
        let fill = if is_focused {
            palette.input_focus
        } else {
            palette.input
        };
        let mut has_focus = false;
        let mut lost_focus = false;
        let frame = Frame::new()
            .fill(fill)
            .corner_radius(CornerRadius::same(RADIUS_POPOVER))
            .inner_margin(Margin {
                left: 6,
                right: 8,
                top: 3,
                bottom: 3,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    self.show_site_indicator(ui, shared);
                    let hint = RichText::new("Type an address, for example example.com")
                        .size(BODY_SIZE)
                        .color(palette.text_muted);
                    let mut layouter =
                        move |ui: &Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
                            ui.painter()
                                .layout_job(address_job(text.as_str(), wrap_width, palette))
                        };
                    let mut output = TextEdit::singleline(&mut self.address)
                        .id(address)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(4, 3))
                        .background_color(Color32::TRANSPARENT)
                        .layouter(&mut layouter)
                        .show(ui);
                    let response = &output.response.response;
                    if response.gained_focus() {
                        let all = egui::text::CCursorRange::select_all_str(&self.address);
                        output.state.cursor.set_char_range(Some(all));
                        output.state.store(&shared.context, address);
                    }
                    if response.changed() {
                        self.notice = None;
                    }
                    has_focus = response.has_focus();
                    lost_focus = response.lost_focus();
                });
            });
        if has_focus {
            stroke_rounded_rect(
                ui.painter(),
                frame.response.rect.shrink(1.0),
                (RADIUS_POPOVER - 1) as f32,
                Stroke::new(1.5, palette.border_focus),
            );
        }
        if lost_focus {
            if ui.input(|input| input.key_pressed(Key::Enter)) {
                self.open_address(shared);
            } else if ui.input(|input| input.key_pressed(Key::Escape)) {
                self.restore_address();
            }
        }
    }

    pub fn show_content(&mut self, ui: &mut Ui, shared: &Shared) {
        let palette = shared.palette();
        let area = ui.max_rect();
        if let Some(error) = self.error.clone() {
            self.show_error(ui, shared, &error, palette);
            return;
        }
        if self.shown.is_none() {
            let painter = ui.painter();
            if self.loading.is_some() {
                painter.text(
                    area.center(),
                    Align2::CENTER_CENTER,
                    "Loading…",
                    FontId::proportional(BODY_SIZE),
                    palette.text_secondary,
                );
            } else {
                // New tab: a quiet wordmark a little above center
                // (the optical center), nothing else. The address bar
                // takes the focus on its own (window.rs).
                let center = pos2(area.center().x, area.center().y - area.height() * 0.08);
                painter.text(
                    center,
                    Align2::CENTER_TOP,
                    "Aegis",
                    FontId::proportional(DISPLAY_SIZE),
                    palette.text_primary,
                );
                painter.text(
                    center + vec2(0.0, 34.0),
                    Align2::CENTER_TOP,
                    "Private by design. Type an address above.",
                    FontId::proportional(BODY_SIZE),
                    palette.text_muted,
                );
            }
            return;
        }
        let bar = Rect::from_min_max(pos2(area.right() - SCROLL_BAR_WIDTH, area.top()), area.max);
        let area = Rect::from_min_max(area.min, pos2(bar.left(), area.bottom()));
        self.show_scroll_bar(ui, bar, palette);
        self.show_page(ui, area);
        self.show_list(ui, area, palette);
    }

    fn show_error(&mut self, ui: &mut Ui, shared: &Shared, error: &str, palette: Palette) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.25);
            let (rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
            // The drawing spans 12 units at scale 1, so scale 28/12
            // makes the shield itself the 28 pt the design asks for.
            draw_icon(
                ui.painter(),
                Icon::Shield,
                rect.center(),
                28.0 / 12.0,
                Stroke::new(ICON_STROKE, palette.text_muted),
            );
            ui.add_space(12.0);
            ui.label(
                RichText::new("This page could not be opened")
                    .size(ERROR_TITLE_SIZE)
                    .color(palette.text_primary),
            );
            ui.add_space(8.0);
            // The explanation stays a centered column at most 440 pt wide.
            ui.set_max_width(440.0);
            ui.label(
                RichText::new(error)
                    .size(BODY_SIZE)
                    .color(palette.text_secondary),
            );
            ui.add_space(16.0);
            let retry = crate::theme::filled_button(
                ui,
                "Try again",
                palette.accent,
                self.loading.is_none(),
            );
            if retry.clicked() {
                self.go(shared, Step::RELOAD);
            }
        });
    }

    fn show_page(&mut self, ui: &mut Ui, area: Rect) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if let Some(texture) = &shown.texture {
            // It has another size while the window changes its own.
            let place = Rect::from_min_size(area.min, texture.resolution_vec2());
            let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            let painter = ui.painter_at(area);
            painter.image(texture.id(), place, whole, Color32::WHITE);
        }
        let mut response = ui.interact(area, page_id(self.id), Sense::click());
        ui.memory_mut(|memory| {
            if memory.focused().is_none() {
                memory.request_focus(page_id(self.id));
            }
            // The page moves its own focus with these keys.
            let filter = EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            };
            memory.set_focus_lock_filter(page_id(self.id), filter);
        });
        if let Some(field) = shown.text_field.filter(|_| response.has_focus()) {
            // Programs for other writing systems show their suggestions there.
            let rect = place_of(field.area, area);
            let purpose = if field.is_password {
                IMEPurpose::Password
            } else {
                IMEPurpose::Normal
            };
            ui.output_mut(|output| {
                output.ime = Some(egui::output::IMEOutput {
                    purpose,
                    rect,
                    cursor_rect: rect,
                    should_interrupt_composition: false,
                });
            });
        }
        let point = |position: Pos2| {
            let position = position - area.min;
            (position.x.max(0.0) as u32, position.y.max(0.0) as u32)
        };
        let pointer = response.hover_pos().map(point);
        if pointer != self.pointer {
            self.pointer = pointer;
            match pointer {
                Some((x, y)) => {
                    shown.page.send(Command::FindLink { x, y });
                }
                None => shown.link = None,
            }
        }
        if let Some((x, y)) = pointer {
            // The wheel moves the content, not the view.
            self.scroll_rest -= ui.input(|input| input.smooth_scroll_delta());
            let whole = self.scroll_rest.round();
            if whole != Vec2::ZERO {
                self.scroll_rest -= whole;
                shown.page.send(scroll_at(x, y, whole));
            }
        }
        if shown.link.is_some() {
            response = response.on_hover_cursor(CursorIcon::PointingHand);
        }
        let kind = if response.clicked_by(PointerButton::Middle) {
            Some(ClickKind::Middle)
        } else if !response.clicked_by(PointerButton::Primary) {
            None
        } else if ui.input(|input| input.modifiers.ctrl) {
            Some(ClickKind::Control)
        } else {
            Some(ClickKind::Main)
        };
        // Egui treats some keys like a click too.
        if let Some(kind) = kind
            && let Some((x, y)) = response.interact_pointer_pos().map(point)
        {
            response.request_focus();
            if self.list.take().is_some() {
                return;
            }
            self.notice = None;
            shown.page.send(Command::Click { x, y, kind });
            self.note_input(kind != ClickKind::Main);
        }
    }

    /// Show the options of a list on top of the page, but never outside of it.
    fn show_list(&mut self, ui: &Ui, page: Rect, palette: Palette) {
        let pressed = ui.input(|input| {
            let is_pressed = input.pointer.any_pressed();
            input.pointer.interact_pos().filter(|_| is_pressed)
        });
        if pressed.is_some_and(|position| !page.contains(position)) {
            self.list = None;
        }
        let Some(list) = &mut self.list else {
            return;
        };
        let field = place_of(list.choices.area, page);
        let has_moved = std::mem::take(&mut list.has_moved);
        let mut chosen = None;
        let area = egui::Area::new(Id::unique("list"))
            .order(Order::Foreground)
            .fixed_pos(field.left_bottom())
            .constrain_to(page);
        let show_options = |ui: &mut Ui| {
            for (index, option) in list.choices.options.iter().enumerate() {
                let label = short_text(&option.label, MAX_ADDRESS_CHARS);
                let is_marked = index == list.marked;
                // The marked option carries the hover fill; unmarked
                // options keep the default frame so they still light
                // up on hover (a TRANSPARENT fill would suppress it).
                let button = if is_marked {
                    Button::selectable(true, label).fill(palette.hover)
                } else {
                    Button::selectable(false, label)
                };
                let response = ui.add_enabled(!option.is_disabled, button);
                if has_moved && index == list.marked {
                    response.scroll_to_me(None);
                }
                if response.clicked_by(PointerButton::Primary) {
                    chosen = Some(index);
                }
            }
        };
        area.show(ui.ctx(), |ui| {
            Frame::popup(ui.style()).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                let max_width = (page.width() - 40.0).max(40.0);
                ui.set_width(field.width().clamp(40.0, max_width));
                let scroll_area = ScrollArea::vertical().max_height(MAX_LIST_HEIGHT);
                scroll_area.show(ui, |ui| {
                    ui.with_layout(Layout::top_down_justified(Align::LEFT), show_options);
                });
            });
        });
        if let Some(option) = chosen {
            self.choose(option);
        }
    }

    fn show_scroll_bar(&mut self, ui: &mut Ui, bar: Rect, palette: Palette) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        // No track: the bar area (10 pt) is transparent, only the thumb
        // is drawn, 4 pt wide and 6 pt while hovered or dragged.
        let painter = ui.painter_at(bar);
        let response = ui.interact(bar, Id::unique("scroll bar"), Sense::click_and_drag());
        let Some(thumb) = Thumb::new(&shown.view, shown.size.1, bar.height()) else {
            return;
        };
        if (response.dragged() || response.clicked())
            && let Some(position) = response.interact_pointer_pos()
        {
            let y = thumb.scroll_for(position.y - bar.top());
            if y != shown.view.scroll_y {
                // Until the page answers.
                shown.view.scroll_y = y;
                let x = shown.view.scroll_x;
                shown
                    .page
                    .send(Command::View(ViewChange::ScrollTo { x, y }));
            }
        }
        let is_active = response.hovered() || response.dragged();
        let width = if is_active { 6.0 } else { 4.0 };
        let color = Palette::faded(palette.text_muted, if is_active { 0.7 } else { 0.4 });
        let top = bar.top() + thumb.top(shown.view.scroll_y);
        let min = pos2(bar.left() + (bar.width() - width) / 2.0, top);
        let size = vec2(width, thumb.length);
        painter.rect_filled(Rect::from_min_size(min, size), width / 2.0, color);
    }

    /// A floating pill at the lower left of the viewport: what happens,
    /// or where the link below the pointer leads. At most 55% of the
    /// viewport width, text cut off with an ellipsis.
    pub fn show_status(&self, ui: &Ui, area: Rect, palette: Palette) {
        let link = || self.shown.as_ref()?.link.as_ref();
        let text = if let Some(notice) = &self.notice {
            notice.clone()
        } else if let Some(loading) = &self.loading {
            let host = loading.url.host_str().unwrap_or_default();
            format!("Loading {}…", short_text(host, MAX_ADDRESS_CHARS))
        } else if let Some(link) = link() {
            short_text(link.as_str(), MAX_ADDRESS_CHARS)
        } else {
            return;
        };
        let painter = ui.painter_at(area);
        let max_width = (area.width() * 0.55).max(40.0);
        let mut job = LayoutJob::simple_singleline(
            text,
            FontId::proportional(CAPTION_SIZE),
            palette.text_secondary,
        );
        job.wrap = TextWrapping::truncate_at_width((max_width - 16.0).max(0.0));
        let text = painter.layout_job(job);
        let place = status_place(area, text.size() + vec2(16.0, 8.0));
        painter.rect_filled(place, 6.0, palette.toolbar);
        stroke_rounded_rect(
            &painter,
            place.shrink(0.5),
            6.0,
            Stroke::new(1.0, palette.border_subtle),
        );
        painter.galley(place.min + vec2(8.0, 4.0), text, palette.text_secondary);
    }
}

/// Where the status pill sits: `size` at the lower left of `area`,
/// 10 pt from the left and bottom edges (DESIGN.md section 5.3).
fn status_place(area: Rect, size: Vec2) -> Rect {
    Rect::from_min_size(
        pos2(area.left() + 10.0, area.bottom() - 10.0 - size.y),
        size,
    )
}

/// The address bar's text layout: scheme and path in the muted color,
/// the host in the primary one, so the eye lands on the domain. Text
/// without a scheme is split at the first `/`, `?`, or `#` the same way.
fn address_job(text: &str, wrap_width: f32, palette: Palette) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = FontId::proportional(BODY_SIZE);
    let host_start = text.find("://").map_or(0, |index| index + 3);
    let host_end = text[host_start..]
        .find(['/', '?', '#'])
        .map_or(text.len(), |index| host_start + index);
    let mut section = |text: &str, color: Color32| {
        job.append(text, 0.0, TextFormat::simple(font.clone(), color));
    };
    if host_start > 0 {
        section(&text[..host_start], palette.text_muted);
    }
    if host_start < host_end {
        section(&text[host_start..host_end], palette.text_primary);
    }
    if host_end < text.len() {
        section(&text[host_end..], palette.text_muted);
    }
    job.wrap = TextWrapping::truncate_at_width(wrap_width);
    job
}

/// Where a part of the viewport is in the window, with `page` the whole page.
fn place_of(area: Area, page: Rect) -> Rect {
    let pixels = |length: u32| length as f32;
    let min = page.min + vec2(pixels(area.x), pixels(area.y));
    let size = vec2(pixels(area.width), pixels(area.height));
    Rect::from_min_size(min, size).intersect(page)
}

fn scroll_at(x: u32, y: u32, by: Vec2) -> Command {
    Command::View(ViewChange::ScrollAt {
        x,
        y,
        dx: by.x as i32,
        dy: by.y as i32,
    })
}

/// The part of the scroll bar that stands for the visible part of the page.
struct Thumb {
    length: f32,
    /// How far it can move, and how far the page can scroll.
    free: f32,
    max_scroll: f32,
}

impl Thumb {
    const MIN_LENGTH: f32 = 24.0;

    /// There is none if the whole page is visible.
    fn new(view: &PageView, viewport: u32, bar: f32) -> Option<Self> {
        let max_scroll = view.height.checked_sub(viewport).filter(|&max| max > 0)?;
        let part = viewport as f32 / view.height as f32;
        let length = (bar * part).max(Self::MIN_LENGTH);
        Some(Self {
            length,
            free: (bar - length).max(1.0),
            max_scroll: max_scroll as f32,
        })
    }

    fn top(&self, scroll: u32) -> f32 {
        (scroll as f32 / self.max_scroll).min(1.0) * self.free
    }

    /// How far the page is scrolled when the middle of the thumb is here.
    fn scroll_for(&self, middle: f32) -> u32 {
        let part = (middle - self.length / 2.0) / self.free;
        (part.clamp(0.0, 1.0) * self.max_scroll).round() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_pill_hugs_the_lower_left_corner() {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let place = status_place(area, vec2(120.0, 24.0));
        assert_eq!(place.min, pos2(10.0, 600.0 - 10.0 - 24.0));
        assert_eq!(place.size(), vec2(120.0, 24.0));
        // Even a tiny viewport keeps its 10 pt margins.
        let tiny = Rect::from_min_size(pos2(5.0, 7.0), vec2(200.0, 100.0));
        let place = status_place(tiny, vec2(50.0, 20.0));
        assert_eq!(place.min, pos2(15.0, 107.0 - 10.0 - 20.0));
    }

    #[test]
    fn scroll_bars_match_the_page() {
        let view = PageView {
            height: 1000,
            ..PageView::default()
        };
        let thumb = Thumb::new(&view, 250, 400.0).unwrap();
        assert_eq!(thumb.length, 100.0);
        assert_eq!((thumb.top(0), thumb.top(750)), (0.0, 300.0));
        assert_eq!(thumb.top(u32::MAX), 300.0);
        assert_eq!(thumb.scroll_for(0.0), 0);
        assert_eq!(thumb.scroll_for(200.0), 375);
        assert_eq!(thumb.scroll_for(1000.0), 750);
        assert!(Thumb::new(&view, 1000, 400.0).is_none());
        assert!(Thumb::new(&PageView::default(), 250, 400.0).is_none());
        // A hostile page can say anything.
        let endless = PageView {
            height: u32::MAX,
            ..PageView::default()
        };
        assert_eq!(Thumb::new(&endless, 1, 400.0).unwrap().length, 24.0);
    }

    #[test]
    fn address_text_is_colored_by_part() {
        use crate::theme::LIGHT;
        fn parts(text: &str) -> Vec<(&str, Color32)> {
            address_job(text, 400.0, LIGHT)
                .sections
                .iter()
                .map(|section| {
                    (
                        &text[section.byte_range.start.0..section.byte_range.end.0],
                        section.format.color,
                    )
                })
                .collect()
        }
        assert_eq!(
            parts("https://example.com/a/b?x=1#frag"),
            [
                ("https://", LIGHT.text_muted),
                ("example.com", LIGHT.text_primary),
                ("/a/b?x=1#frag", LIGHT.text_muted),
            ]
        );
        assert_eq!(
            parts("example.com:8443/a"),
            [
                ("example.com:8443", LIGHT.text_primary),
                ("/a", LIGHT.text_muted),
            ]
        );
        assert_eq!(parts("example.com"), [("example.com", LIGHT.text_primary)]);
        assert!(parts("").is_empty());
        // The whole string is covered, so cursor positions still match.
        for text in ["https://a.example/", "http://127.0.0.1:8000/x?y", "a"] {
            let joined: String = address_job(text, 400.0, LIGHT)
                .sections
                .iter()
                .map(|section| &text[section.byte_range.start.0..section.byte_range.end.0])
                .collect();
            assert_eq!(joined, text);
        }
    }
}

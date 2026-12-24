//! Draws a tab: its address, its page, and what is on top of the page.

use aegis_page::{Area, ClickKind, PageView, ViewChange};
use eframe::egui::{
    self, Align, Align2, Button, Color32, CursorIcon, EventFilter, FontId, Frame, IMEPurpose, Id,
    Key, Layout, Margin, Order, PointerButton, Pos2, Rect, RichText, ScrollArea, Sense, TextEdit,
    Ui, Vec2, pos2, vec2,
};

use crate::address::{MAX_ADDRESS_CHARS, is_insecure, short_text};
use crate::history::Step;
use crate::icons::{Icon, icon_button};
use crate::page::Command;
use crate::tab::{Shared, Tab, address_id, page_id};

pub const SCROLL_BAR_WIDTH: f32 = 12.0;
/// The height of a list of options.
const MAX_LIST_HEIGHT: f32 = 300.0;

impl Tab {
    pub fn show_toolbar(&mut self, ui: &mut Ui, shared: &Shared) {
        ui.horizontal_centered(|ui| {
            for (icon, step, name) in [
                (Icon::Back, Step::BACK, "Back"),
                (Icon::Forward, Step::FORWARD, "Forward"),
            ] {
                let can_go = self.history.target(step).is_some();
                if icon_button(ui, icon, can_go, name).clicked() {
                    self.go(shared, step);
                }
            }
            if self.loading.is_some() {
                if icon_button(ui, Icon::Stop, true, "Stop").clicked() {
                    self.stop();
                }
            } else {
                let can_reload = self.history.current().is_some();
                if icon_button(ui, Icon::Reload, can_reload, "Reload").clicked() {
                    self.go(shared, Step::RELOAD);
                }
            }
            if self.current_url().is_some_and(is_insecure) {
                let warning = RichText::new("Not secure").color(Color32::from_rgb(176, 32, 32));
                ui.label(warning);
            }
            self.show_address_bar(ui, shared);
        });
    }

    fn show_address_bar(&mut self, ui: &mut Ui, shared: &Shared) {
        let mut output = TextEdit::singleline(&mut self.address)
            .id(address_id(self.id))
            .hint_text("Type an address, for example example.com")
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(8, 6))
            .show(ui);
        let response = &output.response.response;
        if response.gained_focus() {
            let all = egui::text::CCursorRange::select_all_str(&self.address);
            output.state.cursor.set_char_range(Some(all));
            output.state.store(&shared.context, address_id(self.id));
        }
        if response.changed() {
            self.notice = None;
        }
        if response.lost_focus() {
            if ui.input(|input| input.key_pressed(Key::Enter)) {
                self.open_address(shared);
            } else if ui.input(|input| input.key_pressed(Key::Escape)) {
                self.restore_address();
            }
        }
    }

    pub fn show_content(&mut self, ui: &mut Ui, shared: &Shared) {
        let area = ui.max_rect();
        if let Some(error) = self.error.clone() {
            self.show_error(ui, shared, &error);
            return;
        }
        if self.shown.is_none() {
            let text = if self.loading.is_some() {
                "Loading…"
            } else {
                "Type an address above to open a page"
            };
            let gray = Color32::from_gray(110);
            ui.painter().text(
                area.center(),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(18.0),
                gray,
            );
            return;
        }
        let bar = Rect::from_min_max(pos2(area.right() - SCROLL_BAR_WIDTH, area.top()), area.max);
        let area = Rect::from_min_max(area.min, pos2(bar.left(), area.bottom()));
        self.show_scroll_bar(ui, bar);
        self.show_page(ui, area);
        self.show_list(ui, area);
    }

    fn show_error(&mut self, ui: &mut Ui, shared: &Shared, error: &str) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.25);
            ui.heading("This page could not be opened");
            ui.add_space(8.0);
            ui.label(error);
            ui.add_space(16.0);
            if ui
                .add_enabled(self.loading.is_none(), Button::new("Try again"))
                .clicked()
            {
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
    fn show_list(&mut self, ui: &Ui, page: Rect) {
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
                let button = Button::selectable(index == list.marked, label);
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

    fn show_scroll_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let painter = ui.painter_at(bar);
        painter.rect_filled(bar, 0.0, Color32::from_gray(240));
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
        let gray = Color32::from_gray(if is_active { 130 } else { 175 });
        let top = bar.top() + thumb.top(shown.view.scroll_y);
        let min = pos2(bar.left() + 2.0, top);
        let size = vec2(bar.width() - 4.0, thumb.length);
        painter.rect_filled(Rect::from_min_size(min, size), 4.0, gray);
    }

    /// Tell what happens, or where the link below the pointer leads.
    pub fn show_status(&self, ui: &Ui, area: Rect) {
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
        let color = Color32::from_gray(40);
        let text = painter.layout_no_wrap(text, FontId::proportional(13.0), color);
        let size = text.size() + vec2(16.0, 8.0);
        let place = Rect::from_min_size(pos2(area.left(), area.bottom() - size.y), size);
        painter.rect_filled(place, 0.0, Color32::from_gray(232));
        painter.galley(place.min + vec2(8.0, 4.0), text, color);
    }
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
}

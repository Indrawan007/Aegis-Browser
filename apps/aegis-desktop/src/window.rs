//! The window of the browser: its tabs, and what surrounds the visible one.

use std::sync::Arc;

use aegis_page::{MAX_VIEWPORT_SIDE, Session, TabStorage};
use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, Align, CentralPanel, Context, CornerRadius, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Id, Key, Layout, Margin, Modifiers, Panel, PointerButton, Popup, Rect, Response,
    ScrollArea, Sense, Stroke, Ui, ViewportCommand, pos2, vec2,
};

use crate::history::{History, Step};
use crate::icons::{Icon, draw_icon, icon_button, spinner_arc};
use crate::library::{Library, LibraryAction, Section};
use crate::tab::{Shared, Tab, WantedTab, address_id, page_id};
use crate::tabs::TabList;
use crate::theme::{ICON_STROKE, Palette, RADIUS_POPOVER, RADIUS_TAB, TAB_SIZE};
use crate::view::SCROLL_BAR_WIDTH;

/// Each page has a process of its own.
const MAX_TABS: usize = 50;
/// Closed tabs that the user can open again.
const MAX_CLOSED_TABS: usize = 20;
/// The tab strip is 36 pt tall (DESIGN.md section 4.1); the active tab
/// fills it and merges with the 44 pt toolbar below.
const TAB_HEIGHT: f32 = 36.0;
const MIN_TAB_WIDTH: f32 = 76.0;
const MAX_TAB_WIDTH: f32 = 220.0;

/// What the window is for.
pub struct WindowOptions {
    /// Nothing is written to the disk, and all is gone when the window closes.
    pub is_private: bool,
    /// Options of the program that another window gets too.
    pub arguments: Vec<String>,
}

/// What the user does with the tabs.
enum TabAction {
    New,
    Select(usize),
    Close(usize),
    Move { from: usize, to: usize },
}

struct ClosedTab {
    history: History,
    storage: TabStorage,
    index: usize,
}

pub struct BrowserWindow {
    shared: Shared,
    tabs: TabList<Tab>,
    closed: Vec<ClosedTab>,
    options: WindowOptions,
    /// The history or the data of sites, in place of the page.
    library: Option<Library>,
    /// Number of the tab that was visible in the last frame.
    visible: Option<u64>,
    /// Whether the visible tab has to move into the visible part of the strip.
    has_moved: bool,
    title: String,
    /// Whether keys are for the page, as of the last frame.
    page_has_keys: bool,
}

impl BrowserWindow {
    pub fn new(
        context: &eframe::CreationContext<'_>,
        session: Session,
        options: WindowOptions,
        addresses: Vec<String>,
    ) -> Self {
        let egui = &context.egui_ctx;
        use_own_fonts(egui);
        crate::theme::apply(egui, options.is_private);
        // It would only change the size of the interface.
        egui.options_mut(|options| options.zoom_with_keyboard = false);
        let shared = Shared {
            session: Arc::new(session),
            context: egui.clone(),
            size: (1024, 768),
            is_private: options.is_private,
        };
        let mut window = Self {
            shared,
            tabs: TabList::new(new_tab),
            closed: Vec::new(),
            options,
            library: None,
            visible: None,
            has_moved: false,
            title: String::new(),
            page_has_keys: false,
        };
        for (index, address) in addresses.into_iter().take(MAX_TABS).enumerate() {
            if index > 0 {
                window.tabs.add(index, new_tab);
            }
            let tab = window.tabs.active_mut();
            tab.address = address;
            tab.open_address(&window.shared);
        }
        window.tabs.select(0);
        if window.shared.session.lost_profile() {
            let notice = "The saved data could not be read, so the browser starts without it";
            window.tabs.active_mut().notice = Some(notice.into());
        }
        window
    }

    /// Whether there can be another tab. Tells the user if not.
    fn has_place(&mut self) -> bool {
        let has_place = self.tabs.len() < MAX_TABS;
        if !has_place {
            let notice = format!("There are {MAX_TABS} tabs already. Close one first");
            self.tabs.active_mut().notice = Some(notice);
        }
        has_place
    }

    fn open_tab(&mut self) {
        if self.has_place() {
            self.tabs.add(self.tabs.len(), new_tab);
        }
    }

    fn close_tab(&mut self, index: usize) {
        if self.tabs.len() == 1 {
            // This closes the window with its last tab.
            self.shared
                .context
                .send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        let Some(tab) = self.tabs.close(index) else {
            return;
        };
        if tab.history.current().is_some() {
            self.closed.push(ClosedTab {
                history: tab.history,
                storage: tab.storage,
                index,
            });
            if self.closed.len() > MAX_CLOSED_TABS {
                self.closed.remove(0);
            }
        }
    }

    /// Open the tab again that was closed last.
    fn reopen_tab(&mut self) {
        if self.closed.is_empty() || !self.has_place() {
            return;
        }
        let Some(closed) = self.closed.pop() else {
            return;
        };
        let ClosedTab {
            history,
            storage,
            index,
        } = closed;
        self.tabs.add(index, |id| Tab::new(id, history, storage));
        let tab = self.tabs.active_mut();
        tab.restore_address();
        tab.go(&self.shared, Step::RELOAD);
    }

    fn receive_events(&mut self) {
        let mut wanted = Vec::new();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.receive_events(&self.shared);
            wanted.extend(tab.wanted_tab.take().map(|it| (index, it)));
        }
        // From the last one on, so that the places of the others stay the same.
        for (index, wanted) in wanted.into_iter().rev() {
            let WantedTab {
                url,
                source,
                is_behind,
            } = wanted;
            if !self.has_place() {
                return;
            }
            // A page that the user left must not get in the way.
            let is_behind = is_behind || index != self.tabs.active_index();
            let shared = &self.shared;
            self.tabs.add_from(index, is_behind, |id| {
                let mut tab = new_tab(id);
                tab.open_first(shared, url, source);
                tab
            });
        }
    }

    /// Show the history or the data of sites, or the page again if it is there.
    fn toggle_library(&mut self, section: Section) {
        let is_shown = self.library.as_ref().map(|it| it.section) == Some(section);
        self.library = (!is_shown).then(|| Library::new(section, self.options.is_private));
    }

    /// Open a window that remembers nothing, in a process of its own.
    fn open_private_window(&mut self) {
        let start = || {
            std::process::Command::new(std::env::current_exe()?)
                .arg("--private")
                .args(&self.options.arguments)
                .spawn()
        };
        match start() {
            // The system keeps something of a process until somebody waits for it.
            Ok(mut window) => drop(std::thread::spawn(move || window.wait())),
            Err(error) => {
                let notice = format!("There is no private window: {error}");
                self.tabs.active_mut().notice = Some(notice);
            }
        }
    }

    fn use_library(&mut self, action: LibraryAction) {
        match action {
            LibraryAction::Close => self.library = None,
            LibraryAction::Open { url, in_new_tab } => {
                self.library = None;
                if in_new_tab {
                    if !self.has_place() {
                        return;
                    }
                    self.tabs.add(self.tabs.len(), new_tab);
                }
                let tab = self.tabs.active_mut();
                tab.open_first(&self.shared, url, None);
            }
            LibraryAction::Deleted(site) => {
                if site.is_none() {
                    self.closed.clear();
                }
                let host = site.as_ref().map(|site| site.host());
                let closed = self.closed.iter().map(|tab| &tab.storage);
                for storage in self.tabs.iter().map(|tab| &tab.storage).chain(closed) {
                    storage.clear(host);
                }
            }
        }
    }

    fn show_menu(&mut self, ui: &mut Ui) {
        let button = icon_button(ui, Icon::Menu, true, "Menu", self.shared.palette());
        let mut opens_private = false;
        let mut section = None;
        Popup::menu(&button).show(|ui| {
            // 220 pt wide (DESIGN.md section 4.2), but never wider
            // than the window itself on a narrow one.
            let width = (ui.ctx().content_rect().width() - 16.0).clamp(120.0, 220.0);
            ui.set_min_width(width);
            let mut item = |name: &str, keys: &str| {
                let button = egui::Button::new(name).shortcut_text(keys);
                ui.add(button).clicked()
            };
            if item("History", "Ctrl+H") {
                section = Some(Section::History);
            }
            if item("Site Data", "Ctrl+Shift+Delete") {
                section = Some(Section::Sites);
            }
            opens_private = item("New Private Window", "Ctrl+Shift+N");
        });
        if let Some(section) = section {
            self.toggle_library(section);
        }
        if opens_private {
            self.open_private_window();
        }
    }

    fn use_shortcuts(&mut self) {
        let context = &self.shared.context;
        let pressed = |modifiers, key| context.input_mut(|it| it.consume_key(modifiers, key));
        let clicked = |button| context.input(|it| it.pointer.button_clicked(button));
        // Those with more keys come first, because the others accept them too.
        let reopens = pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::T);
        let opens = pressed(Modifiers::CTRL, Key::T);
        let closes = pressed(Modifiers::CTRL, Key::W);
        let opens_private = pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::N);
        let shows_sites = pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::Delete);
        let shows_history = pressed(Modifiers::CTRL, Key::H);
        let goes_back = pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab)
            || pressed(Modifiers::CTRL, Key::PageUp);
        let goes_on = pressed(Modifiers::CTRL, Key::Tab) || pressed(Modifiers::CTRL, Key::PageDown);
        let numbers = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
        ];
        let number = numbers
            .iter()
            .position(|&key| pressed(Modifiers::CTRL, key));
        let goes_to_last = pressed(Modifiers::CTRL, Key::Num9);

        let tab = self.tabs.active_mut();
        if pressed(Modifiers::CTRL, Key::L) || pressed(Modifiers::ALT, Key::D) {
            context.memory_mut(|memory| memory.request_focus(address_id(tab.id)));
        }
        if pressed(Modifiers::ALT, Key::ArrowLeft) || clicked(PointerButton::Extra1) {
            tab.go(&self.shared, Step::BACK);
        }
        if pressed(Modifiers::ALT, Key::ArrowRight) || clicked(PointerButton::Extra2) {
            tab.go(&self.shared, Step::FORWARD);
        }
        if pressed(Modifiers::CTRL, Key::R) || pressed(Modifiers::NONE, Key::F5) {
            tab.go(&self.shared, Step::RELOAD);
        }
        if self.page_has_keys && self.library.is_none() {
            tab.use_keys(&self.shared);
        }

        if opens_private {
            self.open_private_window();
        }
        if shows_sites {
            self.toggle_library(Section::Sites);
        }
        if shows_history {
            self.toggle_library(Section::History);
        }
        if reopens {
            self.reopen_tab();
        }
        if opens {
            self.open_tab();
        }
        if closes {
            self.close_tab(self.tabs.active_index());
        }
        if goes_back || goes_on {
            self.tabs.step(goes_back);
        }
        if let Some(index) = number.or(goes_to_last.then(|| self.tabs.len() - 1)) {
            self.tabs.select(index);
        }
    }

    /// Tell the tabs which one the user sees now.
    fn update_visible(&mut self) {
        let id = self.tabs.active().id;
        if self.visible == Some(id) {
            return;
        }
        for tab in self.tabs.iter_mut() {
            if self.visible == Some(tab.id) || tab.id == id {
                tab.set_visible(tab.id == id);
            }
        }
        self.visible = Some(id);
        // The user looks for a page.
        self.library = None;
        self.has_moved = true;
        let is_empty = self.tabs.active().is_empty();
        self.shared.context.memory_mut(|memory| {
            if let Some(focused) = memory.focused() {
                memory.surrender_focus(focused);
            }
            // Otherwise the page takes the focus.
            if is_empty {
                memory.request_focus(address_id(id));
            }
        });
        // The strip can show the tab before.
        self.shared.context.request_repaint();
    }

    fn update_title(&mut self) {
        let title = self.tabs.active().title();
        let program = if self.options.is_private {
            "Aegis (private)"
        } else {
            "Aegis"
        };
        let title = if title.is_empty() {
            program.to_owned()
        } else {
            format!("{title} - {program}")
        };
        if title != self.title {
            let command = ViewportCommand::Title(title.clone());
            self.shared.context.send_viewport_cmd(command);
            self.title = title;
        }
    }

    fn show_strip(&mut self, ui: &mut Ui) {
        let palette = self.shared.palette();
        let mut action = None;
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.horizontal(|ui| {
            if self.options.is_private {
                show_private_badge(ui, palette);
                ui.add_space(8.0);
            }
            let space = (ui.available_width() - 40.0).max(MIN_TAB_WIDTH);
            let width = (space / self.tabs.len() as f32).clamp(MIN_TAB_WIDTH, MAX_TAB_WIDTH);
            let area = ScrollArea::horizontal()
                .max_width(space)
                .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden);
            // The usual wheel turns only up and down.
            ui.style_mut().always_scroll_the_only_direction = true;
            area.show(ui, |ui| {
                ui.horizontal(|ui| action = self.show_tabs(ui, width));
            });
            ui.add_space(4.0);
            if icon_button(ui, Icon::NewTab, true, "New tab (Ctrl+T)", palette).clicked() {
                action = Some(TabAction::New);
            }
        });
        match action {
            Some(TabAction::New) => self.open_tab(),
            Some(TabAction::Select(index)) => self.tabs.select(index),
            Some(TabAction::Close(index)) => self.close_tab(index),
            Some(TabAction::Move { from, to }) => self.tabs.move_to(from, to),
            None => {}
        }
    }

    fn show_tabs(&mut self, ui: &mut Ui, width: f32) -> Option<TabAction> {
        let palette = self.shared.palette();
        let has_moved = std::mem::take(&mut self.has_moved);
        let active = self.tabs.active_index();
        let mut action = None;
        let left = ui.cursor().left();
        // Whether the tab before this one is plain (exists, inactive,
        // not hovered): only then does the hairline divider show
        // between the two (DESIGN.md section 4.1).
        let mut previous_plain = false;
        for (index, tab) in self.tabs.iter().enumerate() {
            let is_active = index == active;
            let (_, rect) = ui.allocate_space(vec2(width, TAB_HEIGHT));
            // The number stays the same while the user moves the tab.
            let id = Id::unique(("tab", tab.id));
            let response = ui.interact(rect, id, Sense::click_and_drag());
            if has_moved && is_active {
                response.scroll_to_me(None);
            }
            let (is_close, is_hovered) =
                show_tab(ui, rect, tab, is_active, &response, palette, previous_plain);
            previous_plain = !is_active && !is_hovered;
            if is_close || response.clicked_by(PointerButton::Middle) {
                action = Some(TabAction::Close(index));
            } else if response.clicked_by(PointerButton::Primary)
                || response.drag_started_by(PointerButton::Primary)
            {
                action = Some(TabAction::Select(index));
            } else if response.dragged_by(PointerButton::Primary)
                && let Some(position) = response.interact_pointer_pos()
            {
                let place = ((position.x - left) / width).max(0.0) as usize;
                let to = place.min(self.tabs.len() - 1);
                if to != index {
                    action = Some(TabAction::Move { from: index, to });
                }
            }
        }
        action
    }

    /// The visible page has the size of its area in the window.
    fn resize(&mut self, area: Rect, max_side: usize) {
        let max = MAX_VIEWPORT_SIDE.min(u32::try_from(max_side).unwrap_or(u32::MAX));
        let pixels = |length: f32| (length as u32).clamp(1, max);
        self.shared.size = (
            pixels(area.width() - SCROLL_BAR_WIDTH),
            pixels(area.height()),
        );
        self.tabs.active_mut().resize(&self.shared);
    }
}

impl eframe::App for BrowserWindow {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.receive_events();
        let place = self.tabs.active().place();
        self.use_shortcuts();
        let palette = self.shared.palette();
        let strip = Frame::new().fill(palette.strip).inner_margin(Margin {
            left: 8,
            right: 4,
            top: 0,
            bottom: 0,
        });
        Panel::top("tabs")
            .exact_size(TAB_HEIGHT)
            .show_separator_line(false)
            .frame(strip)
            .show(ui, |ui| self.show_strip(ui));
        self.update_visible();
        self.update_title();

        let toolbar = Frame::new()
            .fill(palette.toolbar)
            .inner_margin(Margin::symmetric(8, 0));
        Panel::top("toolbar")
            .exact_size(44.0)
            .frame(toolbar)
            .show(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.show_menu(ui);
                    let tab = self.tabs.active_mut();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        tab.show_toolbar(ui, &self.shared);
                    });
                });
            });
        if self.tabs.active().place() != place {
            // The user typed an address, or went back.
            self.library = None;
        }
        CentralPanel::default()
            .frame(Frame::new().fill(palette.surface))
            .show(ui, |ui| {
                let area = ui.max_rect();
                let max_side = ui.input(|input| input.max_texture_side);
                self.resize(area, max_side);
                if let Some(library) = &mut self.library {
                    if let Some(action) = library.show(ui, &self.shared.session) {
                        self.use_library(action);
                    }
                    return;
                }
                let tab = self.tabs.active_mut();
                tab.show_content(ui, &self.shared);
                tab.show_status(ui, area, palette);
            });
        let page = page_id(self.tabs.active().id);
        let focused = ui.memory(|memory| memory.focused());
        self.page_has_keys = focused.is_none_or(|id| id == page);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // This ends their processes.
        for tab in self.tabs.iter_mut() {
            tab.shown = None;
            tab.loading = None;
        }
        // If it fails, this happens before the next start.
        let _ = self.shared.session.end();
    }
}

fn new_tab(id: u64) -> Tab {
    Tab::new(id, History::default(), TabStorage::default())
}

/// The "Private" pill at the left of the strip: 11 pt text on the
/// badge fill, 8x3 pt padding, vertically centered in the strip.
fn show_private_badge(ui: &mut Ui, palette: Palette) {
    let text_size = {
        let painter = ui.painter();
        painter
            .layout_no_wrap(
                "Private".to_owned(),
                FontId::proportional(11.0),
                palette.text_primary,
            )
            .size()
    };
    let size = vec2(text_size.x + 16.0, text_size.y + 6.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let place = rect.translate(vec2(0.0, (TAB_HEIGHT - size.y) / 2.0));
    let painter = ui.painter();
    painter.rect_filled(place, RADIUS_POPOVER as f32, palette.badge_bg);
    let text = painter.layout_no_wrap(
        "Private".to_owned(),
        FontId::proportional(11.0),
        palette.text_primary,
    );
    painter.galley(place.min + vec2(8.0, 3.0), text, palette.text_primary);
}

/// Whether a tab shows its close mark: always on the active tab, and
/// on a hovered one only when it is wider than 88 pt, so a narrow tab
/// stays clickable for selecting (DESIGN.md section 4.1).
fn close_mark_visible(is_active: bool, is_hovered: bool, tab_width: f32) -> bool {
    is_active || (is_hovered && tab_width > 88.0)
}

/// Draw a tab in the strip. Returns whether the user closes it, and
/// whether it is hovered (for the next tab's divider).
fn show_tab(
    ui: &Ui,
    rect: Rect,
    tab: &Tab,
    is_active: bool,
    response: &Response,
    palette: Palette,
    previous_plain: bool,
) -> (bool, bool) {
    let is_hovered = response.contains_pointer();
    let painter = ui.painter();
    if is_active || is_hovered {
        let color = if is_active {
            palette.toolbar
        } else {
            palette.hover
        };
        let corners = CornerRadius {
            nw: RADIUS_TAB,
            ne: RADIUS_TAB,
            ..CornerRadius::ZERO
        };
        painter.rect_filled(rect, corners, color);
    } else if previous_plain {
        // A short, faint divider only between two plain tabs.
        let center = rect.center().y;
        let line = [
            pos2(rect.left(), center - 5.0),
            pos2(rect.left(), center + 5.0),
        ];
        painter.line_segment(
            line,
            Stroke::new(1.0, Palette::faded(palette.text_muted, 0.5)),
        );
    }

    let mut left = rect.left() + 10.0;
    if tab.loading.is_some() {
        let center = pos2(left + 4.5, rect.center().y);
        let angle = (ui.input(|input| input.time) as f32 * 4.0) % std::f32::consts::TAU;
        spinner_arc(
            painter,
            center,
            4.5,
            angle,
            Stroke::new(1.5, palette.accent),
        );
        ui.ctx().request_repaint();
        left += 15.0;
    }
    let mut right = rect.right() - 8.0;
    let mut is_closed = false;
    if close_mark_visible(is_active, is_hovered, rect.width()) {
        let place = Rect::from_center_size(pos2(right - 7.0, rect.center().y), vec2(20.0, 20.0));
        let close = ui.interact(place, Id::unique(("close tab", tab.id)), Sense::click());
        if close.hovered() {
            painter.rect_filled(place, 6.0, palette.hover);
        }
        let stroke = Stroke::new(ICON_STROKE, palette.text_secondary);
        draw_icon(painter, Icon::Stop, place.center(), 0.55, stroke);
        is_closed = close.clicked_by(PointerButton::Primary);
        right = place.left() - 2.0;
    }

    let title = tab.title();
    let title = if title.is_empty() {
        "New tab".to_owned()
    } else {
        title
    };
    let color = if is_active {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    let mut job =
        LayoutJob::simple_singleline(title.clone(), FontId::proportional(TAB_SIZE), color);
    job.wrap = TextWrapping::truncate_at_width((right - left).max(0.0));
    let text = painter.layout_job(job);
    let top = rect.center().y - text.size().y / 2.0;
    painter.galley(pos2(left, top), text, color);
    response.clone().on_hover_text(title);
    (is_closed, is_hovered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_close_mark_follows_the_tab_width_rule() {
        // The active tab always shows it, however narrow.
        assert!(close_mark_visible(true, false, 10.0));
        assert!(close_mark_visible(true, true, 10.0));
        // A hovered tab shows it only past 88 pt.
        assert!(!close_mark_visible(false, true, 88.0));
        assert!(close_mark_visible(false, true, 88.5));
        assert!(close_mark_visible(false, true, 220.0));
        // A plain tab never shows it.
        assert!(!close_mark_visible(false, false, 220.0));
    }
}

/// The interface looks the same on every computer, like the pages.
fn use_own_fonts(context: &Context) {
    let mut fonts = FontDefinitions::empty();
    for (name, data) in aegis_text::interface_fonts() {
        let data = Arc::new(FontData::from_static(data));
        fonts.font_data.insert(name.to_owned(), data);
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            let names = fonts.families.entry(family).or_default();
            names.push(name.to_owned());
        }
    }
    context.set_fonts(fonts);
}

//! What the browser remembers: visited pages, and the data of sites. The user can
//! search it and delete it.

use aegis_core::{Site, UnixMillis, Url};
use aegis_page::{HistoryEntry, PageError, Session, SiteUsage};
use eframe::egui::{
    Align, Color32, CornerRadius, FontId, Frame, Key, Label, Layout, Margin, Modifiers,
    PointerButton, Rect, RichText, ScrollArea, Sense, TextEdit, Ui, vec2,
};

use crate::address::short_text;
use crate::theme::{BODY_SIZE, CAPTION_SIZE, Palette, RADIUS_POPOVER};

/// Entries that the list has at first, and how many more the user gets each time.
const ENTRIES: usize = 200;
const MAX_CHARS: usize = 160;
const MAX_HOST_CHARS: usize = 40;
const ROW_HEIGHT: f32 = 36.0;
/// The centered column of the library (DESIGN.md section 5.5).
const MAX_WIDTH: f32 = 760.0;
/// Width the header row needs to keep the pill, search, and buttons on
/// one line; below it the search drops to a second row.
const SINGLE_ROW_WIDTH: f32 = 540.0;
/// Search width when there is room for it.
const SEARCH_WIDE: f32 = 220.0;

/// The centered column the library is drawn in: at most `MAX_WIDTH`
/// wide with at least 16 pt at the sides, 28 pt at the top,
/// 16 pt at the bottom (DESIGN.md section 5.5). On a window narrower
/// than the column plus its margins, the margins win and the column
/// is whatever is left — never negative.
fn column_rect(full: Rect) -> Rect {
    let margin = ((full.width() - MAX_WIDTH) / 2.0).max(16.0);
    let min = full.min + vec2(margin, 28.0);
    let max = full.max - vec2(margin, 16.0);
    Rect::from_min_max(min.min(max), max.max(min))
}
/// Room reserved for Close and Clear all… beside the search.
const BUTTONS_WIDTH: f32 = 140.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    History,
    Sites,
}

/// What the window has to do for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LibraryAction {
    Close,
    Open {
        url: Url,
        in_new_tab: bool,
    },
    /// The data of a site is gone, or that of all sites. What the tabs know of it
    /// has to go too.
    Deleted(Option<Site>),
}

/// What the user wants to delete, once that is confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Deletion {
    Site(Site),
    Everything,
}

pub struct Library {
    pub section: Section,
    is_private: bool,
    search: String,
    limit: usize,
    entries: Vec<HistoryEntry>,
    sites: Vec<SiteUsage>,
    /// Whether the lists have to be read again.
    is_old: bool,
    /// The deletion that the user has to confirm.
    asks: Option<Deletion>,
    message: Option<String>,
    has_focus: bool,
}

impl Library {
    pub fn new(section: Section, is_private: bool) -> Self {
        Self {
            section,
            is_private,
            search: String::new(),
            limit: ENTRIES,
            entries: Vec::new(),
            sites: Vec::new(),
            is_old: true,
            asks: None,
            message: None,
            has_focus: false,
        }
    }

    fn read(&mut self, session: &Session) -> Result<(), PageError> {
        self.entries = session.history(&self.search, self.limit)?;
        let words = self.search.to_lowercase();
        self.sites = session.sites()?;
        self.sites.retain(|usage| {
            let host = usage.site.host();
            words.split_whitespace().all(|word| host.contains(word))
        });
        Ok(())
    }

    fn delete(&mut self, session: &Session, deletion: Deletion) -> LibraryAction {
        let (result, site) = match deletion {
            Deletion::Site(site) => (session.delete_site(&site), Some(site)),
            Deletion::Everything => (session.delete_everything(), None),
        };
        self.is_old = true;
        self.message = Some(match result {
            Ok(()) => "Deleted. Pages that are still open can store data again".into(),
            Err(error) => format!("Not everything was deleted: {error}"),
        });
        LibraryAction::Deleted(site)
    }

    pub fn show(&mut self, ui: &mut Ui, session: &Session) -> Option<LibraryAction> {
        if std::mem::take(&mut self.is_old)
            && let Err(error) = self.read(session)
        {
            self.message = Some(format!("The data could not be read: {error}"));
        }
        let mut action = None;
        if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            // The first time, this only answers the question.
            if self.asks.take().is_none() {
                action = Some(LibraryAction::Close);
            }
        }
        let area = column_rect(ui.max_rect());
        ui.scope_builder(eframe::egui::UiBuilder::new().max_rect(area), |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            action = self.show_head(ui).or(action.take());
            if let Some(deletion) = self.show_question(ui) {
                action = Some(self.delete(session, deletion));
            }
            if let Some(message) = &self.message {
                let palette = self.palette();
                ui.label(
                    RichText::new(message)
                        .size(BODY_SIZE)
                        .color(palette.text_secondary),
                );
            }
            ui.separator();
            let shown = match self.section {
                Section::History => self.show_history(ui, session),
                Section::Sites => {
                    self.show_sites(ui);
                    None
                }
            };
            action = action.take().or(shown);
        });
        action
    }

    fn palette(&self) -> Palette {
        Palette::for_private(self.is_private)
    }

    fn show_head(&mut self, ui: &mut Ui) -> Option<LibraryAction> {
        let palette = self.palette();
        // The pill, a 220 pt search, and both buttons need over 500 pt
        // on one row, but the window narrows to about 288 pt of
        // content. Below that, the search and the buttons go onto a
        // second row and the search gives up width instead of
        // overflowing the row.
        let mut closes = false;
        if ui.available_width() >= SINGLE_ROW_WIDTH {
            ui.horizontal(|ui| {
                self.show_sections(ui, palette);
                closes = self.show_search_and_buttons(ui, palette, SEARCH_WIDE);
            });
        } else {
            self.show_sections(ui, palette);
            ui.horizontal(|ui| {
                // Reserve room for Close and Clear all… plus spacing.
                let width = (ui.available_width() - BUTTONS_WIDTH).clamp(80.0, SEARCH_WIDE);
                closes = self.show_search_and_buttons(ui, palette, width);
            });
        }
        let text = if self.is_private {
            "This window is private: all of this is gone when it closes."
        } else {
            "Visited pages are kept for 90 days. Nobody else gets this list, but whoever can use \
             your account on this computer can read it, and the data of sites too."
        };
        ui.label(
            RichText::new(text)
                .size(CAPTION_SIZE)
                .color(palette.text_muted),
        );
        closes.then_some(LibraryAction::Close)
    }

    /// The History / Site Data switch as one pill.
    fn show_sections(&mut self, ui: &mut Ui, palette: Palette) {
        Frame::new()
            .fill(palette.input)
            .corner_radius(CornerRadius::same(RADIUS_POPOVER))
            .inner_margin(Margin::symmetric(4, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (section, name) in
                        [(Section::History, "History"), (Section::Sites, "Site Data")]
                    {
                        let selected = self.section == section;
                        let color = if selected {
                            palette.text_primary
                        } else {
                            palette.text_secondary
                        };
                        let label = RichText::new(name).size(BODY_SIZE).color(color);
                        if ui.selectable_label(selected, label).clicked() {
                            self.section = section;
                            self.asks = None;
                        }
                    }
                });
            });
    }

    /// Search, then Close and Clear all… at the right edge. Returns
    /// true when Close was clicked.
    fn show_search_and_buttons(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        search_width: f32,
    ) -> bool {
        let mut closes = false;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Right-to-left: first added is rightmost, so the order
            // on screen is search, Close, Clear all… at the right.
            if ui.button("Clear all…").clicked() {
                self.asks = Some(Deletion::Everything);
            }
            closes = ui.button("Close").clicked();
            let search = TextEdit::singleline(&mut self.search)
                .hint_text(
                    RichText::new("Search…")
                        .size(BODY_SIZE)
                        .color(palette.text_muted),
                )
                .background_color(palette.input)
                .desired_width(search_width);
            let response = ui.add(search);
            if !std::mem::replace(&mut self.has_focus, true) {
                response.request_focus();
            }
            if response.changed() {
                self.limit = ENTRIES;
                self.is_old = true;
            }
        });
        closes
    }

    /// Let the user confirm a deletion. Returns it if so.
    fn show_question(&mut self, ui: &mut Ui) -> Option<Deletion> {
        let question = match self.asks.as_ref()? {
            Deletion::Everything => {
                "Delete the history, all cookies, all data of sites, and what you chose for \
                 them? This signs you out everywhere."
                    .to_owned()
            }
            Deletion::Site(site) => format!(
                "Delete the cookies, data, history, and settings of {}? This signs you out there.",
                name_of(site)
            ),
        };
        let palette = self.palette();
        let mut answer = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(question)
                    .size(BODY_SIZE)
                    .color(palette.danger)
                    .strong(),
            );
            if ui.button("Cancel").clicked() {
                answer = Some(false);
            }
            if crate::theme::filled_button(ui, "Delete", palette.danger, true).clicked() {
                answer = Some(true);
            }
        });
        let deletion = answer.and_then(|_| self.asks.take());
        deletion.filter(|_| answer == Some(true))
    }

    fn show_history(&mut self, ui: &mut Ui, session: &Session) -> Option<LibraryAction> {
        if self.entries.is_empty() {
            self.show_nothing(ui, "No visited pages");
            return None;
        }
        let now = UnixMillis::now();
        let has_more = self.entries.len() >= self.limit;
        let rows = self.entries.len() + usize::from(has_more);
        let mut action = None;
        let mut deleted = None;
        let area = ScrollArea::vertical().auto_shrink(false);
        area.show_rows(ui, ROW_HEIGHT, rows, |ui, range| {
            for index in range {
                let Some(entry) = self.entries.get(index) else {
                    if ui.button("Show more").clicked() {
                        self.limit += ENTRIES;
                        self.is_old = true;
                    }
                    continue;
                };
                let palette = self.palette();
                show_row(ui, palette, |ui, _is_hovered| {
                    if ui.button("Delete").clicked() {
                        deleted = Some(entry.id);
                    }
                    ui.label(
                        RichText::new(age(entry.visited_at, now))
                            .size(CAPTION_SIZE)
                            .color(palette.text_muted),
                    );
                    let host = entry.url.host_str().unwrap_or_default();
                    ui.label(
                        RichText::new(short_text(host, MAX_HOST_CHARS))
                            .size(CAPTION_SIZE)
                            .color(palette.text_muted),
                    );
                    ui.add_space(8.0);
                    let address = short_text(entry.url.as_str(), MAX_CHARS);
                    let title = short_text(entry.title.trim(), MAX_CHARS);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let title = if title.is_empty() { &address } else { &title };
                        let link = RichText::new(title)
                            .size(BODY_SIZE)
                            .color(palette.text_primary);
                        let link = Label::new(link).truncate().sense(Sense::click());
                        let response = ui.add(link).on_hover_text(&address);
                        let is_middle = response.clicked_by(PointerButton::Middle);
                        if is_middle || response.clicked() {
                            action = Some(LibraryAction::Open {
                                url: entry.url.clone(),
                                in_new_tab: is_middle || ui.input(|it| it.modifiers.ctrl),
                            });
                        }
                    });
                });
            }
        });
        if let Some(id) = deleted {
            if let Err(error) = session.delete_visit(id) {
                self.message = Some(format!("The page is still in the list: {error}"));
            }
            self.is_old = true;
        }
        action
    }

    fn show_sites(&mut self, ui: &mut Ui) {
        if self.sites.is_empty() {
            self.show_nothing(ui, "No data of sites");
            return;
        }
        let area = ScrollArea::vertical().auto_shrink(false);
        area.show_rows(ui, ROW_HEIGHT, self.sites.len(), |ui, range| {
            for usage in &self.sites[range] {
                let palette = self.palette();
                show_row(ui, palette, |ui, is_hovered| {
                    // The per-site delete owns a fixed slot at the right
                    // of every row and is only painted while the row is
                    // hovered, so appearing never shifts the rest of
                    // the row.
                    let delete_width = ui
                        .painter()
                        .layout_no_wrap(
                            "Delete…".to_owned(),
                            FontId::proportional(BODY_SIZE),
                            Color32::WHITE,
                        )
                        .size()
                        .x
                        + 16.0;
                    let (slot, _) =
                        ui.allocate_exact_size(vec2(delete_width, ROW_HEIGHT), Sense::hover());
                    if is_hovered {
                        ui.scope_builder(
                            eframe::egui::UiBuilder::new()
                                .max_rect(slot)
                                .layout(Layout::left_to_right(Align::Center)),
                            |ui| {
                                if ui.button("Delete…").clicked() {
                                    self.asks = Some(Deletion::Site(usage.site.clone()));
                                }
                            },
                        );
                    }
                    ui.label(
                        RichText::new(amounts(usage))
                            .size(CAPTION_SIZE)
                            .color(palette.text_muted),
                    );
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let name = RichText::new(name_of(&usage.site))
                            .size(BODY_SIZE)
                            .color(palette.text_primary);
                        ui.add(Label::new(name).truncate());
                    });
                });
            }
        });
    }

    fn show_nothing(&self, ui: &mut Ui, text: &str) {
        let text = if self.search.trim().is_empty() {
            text
        } else {
            "Nothing was found"
        };
        ui.add_space(24.0);
        let palette = self.palette();
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(text)
                    .color(palette.text_muted)
                    .size(BODY_SIZE),
            )
        });
    }
}

/// A row of a list, 36 pt tall with a soft hover highlight. The
/// contents start at the right side; the closure also learns whether
/// the row is hovered (for a delete button that only then appears).
fn show_row(ui: &mut Ui, palette: Palette, add_contents: impl FnOnce(&mut Ui, bool)) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let is_hovered = response.hovered();
    if is_hovered {
        ui.painter()
            .rect_filled(rect, 6.0, Palette::faded(palette.hover, 0.6));
    }
    ui.scope_builder(
        eframe::egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::right_to_left(Align::Center)),
        |ui| add_contents(ui, is_hovered),
    );
}

/// The host of a site. Most have a secure connection, so the others are marked.
fn name_of(site: &Site) -> String {
    let host = short_text(site.host(), MAX_CHARS);
    if site.is_secure() {
        host
    } else {
        format!("{host} (not secure)")
    }
}

pub fn count(number: u64, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}

/// How long ago something was, in words.
fn age(time: UnixMillis, now: UnixMillis) -> String {
    let minutes = now.0.saturating_sub(time.0) / 60_000;
    let (number, one, many) = match minutes {
        0 => return "just now".to_owned(),
        1..60 => (minutes, "minute ago", "minutes ago"),
        60..1_440 => (minutes / 60, "hour ago", "hours ago"),
        _ => (minutes / 1_440, "day ago", "days ago"),
    };
    count(number, one, many)
}

/// What the browser has of a site, in words.
pub fn amounts(usage: &SiteUsage) -> String {
    let mut parts = Vec::new();
    if usage.visits > 0 {
        parts.push(count(usage.visits, "page", "pages"));
    }
    if usage.cookies > 0 {
        parts.push(count(usage.cookies, "cookie", "cookies"));
    }
    if usage.bytes > 0 {
        let kilobytes = usage.bytes.div_ceil(1_000);
        parts.push(if kilobytes < 1_000 {
            format!("{kilobytes} KB stored")
        } else {
            format!("{:.1} MB stored", kilobytes as f64 / 1_000.0)
        });
    }
    if usage.choices > 0 {
        parts.push("own settings".to_owned());
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_page::SessionOptions;

    #[test]
    fn the_library_column_is_centered_and_bounded() {
        // A wide window: the column is MAX_WIDTH, centered, 28 pt down.
        let full = Rect::from_min_size(eframe::egui::Pos2::ZERO, vec2(1200.0, 800.0));
        let column = column_rect(full);
        assert_eq!(column.width(), MAX_WIDTH);
        assert_eq!(column.left(), (1200.0 - MAX_WIDTH) / 2.0);
        assert_eq!((column.top(), column.bottom()), (28.0, 800.0 - 16.0));
        // A narrow window: the 16 pt margins win over the column width.
        let full = Rect::from_min_size(eframe::egui::Pos2::ZERO, vec2(320.0, 240.0));
        let column = column_rect(full);
        assert_eq!((column.left(), column.right()), (16.0, 320.0 - 16.0));
        // And never negative, however small the window claims to be.
        let full = Rect::from_min_size(eframe::egui::Pos2::ZERO, vec2(20.0, 20.0));
        let column = column_rect(full);
        assert!(column.width() >= 0.0 && column.height() >= 0.0);
        assert!(column.min.x <= column.max.x && column.min.y <= column.max.y);
    }

    #[test]
    fn amounts_and_times_are_words() {
        let minute = 60_000;
        let at = |minutes: u64| age(UnixMillis(0), UnixMillis(minutes * minute));
        assert_eq!(at(0), "just now");
        assert_eq!(at(1), "1 minute ago");
        assert_eq!(at(119), "1 hour ago");
        assert_eq!(at(3 * 1_440), "3 days ago");
        // The clock was changed.
        assert_eq!(age(UnixMillis(9), UnixMillis(0)), "just now");

        let mut usage = SiteUsage {
            site: Site::parse("https://a.example").unwrap(),
            cookies: 1,
            bytes: 1_001,
            visits: 2,
            choices: 0,
        };
        assert_eq!(amounts(&usage), "2 pages, 1 cookie, 2 KB stored");
        assert_eq!(name_of(&usage.site), "a.example");
        (usage.visits, usage.cookies, usage.bytes) = (1, 0, 1_260_000);
        assert_eq!(amounts(&usage), "1 page, 1.3 MB stored");
        (usage.visits, usage.bytes, usage.choices) = (0, 0, 2);
        assert_eq!(amounts(&usage), "own settings");
        usage.site = Site::parse("http://a.example").unwrap();
        assert_eq!(name_of(&usage.site), "a.example (not secure)");
    }

    #[test]
    fn deletion_reads_the_lists_again() {
        let session = Session::new(SessionOptions::default()).unwrap();
        for url in ["https://a.example/", "https://b.example/"] {
            session.record_visit(&Url::parse(url).unwrap());
        }
        let mut library = Library::new(Section::History, false);
        library.search = "B.EX".into();
        library.read(&session).unwrap();
        assert_eq!((library.entries.len(), library.sites.len()), (1, 1));
        let site = library.sites[0].site.clone();
        library.is_old = false;
        let action = library.delete(&session, Deletion::Site(site.clone()));
        assert_eq!(action, LibraryAction::Deleted(Some(site)));
        assert!(library.is_old);
        library.search.clear();
        library.read(&session).unwrap();
        assert_eq!((library.entries.len(), library.sites.len()), (1, 1));
        assert_eq!(library.entries[0].url.as_str(), "https://a.example/");
        library.delete(&session, Deletion::Everything);
        library.read(&session).unwrap();
        assert!(library.entries.is_empty() && library.sites.is_empty());
    }
}

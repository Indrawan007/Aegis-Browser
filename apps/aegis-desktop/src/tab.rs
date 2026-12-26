//! A tab: a page, the one that it loads next, and those before.
//!
//! `view.rs` draws it.

use std::sync::Arc;

use aegis_core::{Origin, Url};
use aegis_page::{
    BlockedTrackers, Choices, FormData, KeyPress, Navigation, PageView, PermissionType, Session,
    TabStorage, TextField, ViewChange,
};
use eframe::egui::{ColorImage, Context, Id, Key, Modifiers, TextureHandle, TextureOptions, Vec2};

use crate::address::{MAX_ADDRESS_CHARS, is_insecure, is_web, parse_address, short_text};
use crate::history::{History, Step};
use crate::keys::commands_for;
use crate::page::{Command, Event, OpenPage, Picture, Start, Target};

const MAX_TITLE_CHARS: usize = 80;
const MAX_ERROR_CHARS: usize = 500;
/// How often pages can go somewhere else before the user does something.
const MAX_AUTOMATIC_STEPS: u32 = 20;

/// What all tabs need.
pub struct Shared {
    pub session: Arc<Session>,
    pub context: Context,
    /// Size of the area for the page.
    pub size: (u32, u32),
    /// Whether this window keeps nothing on the disk.
    pub is_private: bool,
}

impl Shared {
    /// The design palette of this window (DESIGN.md section 2).
    #[must_use]
    pub fn palette(&self) -> crate::theme::Palette {
        crate::theme::Palette::for_private(self.is_private)
    }
}

/// A page that is not there yet. The one before stays visible, with its address.
pub struct Loading {
    page: OpenPage,
    pub url: Url,
    step: Step,
    /// Number of the document in the history.
    document: u64,
    size: (u32, u32),
}

/// The page in the window.
pub struct Shown {
    pub page: OpenPage,
    pub view: PageView,
    pub texture: Option<TextureHandle>,
    /// The size that the page has or is about to have.
    pub size: (u32, u32),
    /// The link below the mouse pointer.
    pub link: Option<Url>,
    /// The form control that the user types into.
    pub text_field: Option<TextField>,
    pub blocked: BlockedTrackers,
    /// What the page asked for and did not get.
    pub refused: Vec<PermissionType>,
}

/// The options of a list that the user opened.
pub struct OpenList {
    pub choices: Choices,
    /// The option that Enter selects.
    pub marked: usize,
    /// Whether the marked option has to become visible.
    pub has_moved: bool,
}

impl OpenList {
    fn new(choices: Choices) -> Self {
        let selected = choices.options.iter().position(|it| it.is_selected);
        Self {
            marked: selected.unwrap_or_default(),
            choices,
            has_moved: true,
        }
    }

    /// Mark the next option in one direction.
    fn mark(&mut self, step: isize) {
        let options = &self.choices.options;
        let mut next = self.marked;
        while let Some(index) = next.checked_add_signed(step) {
            let Some(option) = options.get(index) else {
                return;
            };
            next = index;
            if !option.is_disabled {
                self.marked = index;
                self.has_moved = true;
                return;
            }
        }
    }
}

/// A page that the user opens from another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WantedTab {
    pub url: Url,
    /// The page that opens it.
    pub source: Option<Origin>,
    /// Whether the user still looks at the page before.
    pub is_behind: bool,
}

pub struct Tab {
    pub id: u64,
    pub history: History,
    pub storage: TabStorage,
    /// What is in the address bar. The user can be changing it.
    pub address: String,
    pub shown: Option<Shown>,
    pub loading: Option<Loading>,
    /// Why there is no page.
    pub error: Option<String>,
    /// A short message at the bottom until the user does something else.
    pub notice: Option<String>,
    pub list: Option<OpenList>,
    pub pointer: Option<(u32, u32)>,
    /// What is left of small movements of the mouse wheel.
    pub scroll_rest: Vec2,
    pub wanted_tab: Option<WantedTab>,
    /// Whether the user has to confirm that the data of the site goes.
    pub asks_deletion: bool,
    /// The address of the page in the list of visited pages.
    visited: Option<Url>,
    is_visible: bool,
    /// Whether the last click asks for a tab that is not shown at once.
    opens_behind: bool,
    last_document: u64,
    /// Whether the user clicked or pressed a key since the page went somewhere the last time.
    has_clicked: bool,
    /// Steps that pages made without the user.
    automatic_steps: u32,
}

pub fn address_id(tab: u64) -> Id {
    Id::unique(("address", tab))
}

pub fn page_id(tab: u64) -> Id {
    Id::unique(("page", tab))
}

impl Tab {
    /// A tab that is not visible yet. Pages of `history` load when the user goes to
    /// them.
    pub fn new(id: u64, history: History, storage: TabStorage) -> Self {
        Self {
            id,
            // Documents of a tab that opens again must not look like the old ones.
            last_document: history.last_document(),
            history,
            storage,
            address: String::new(),
            shown: None,
            loading: None,
            error: None,
            notice: None,
            list: None,
            pointer: None,
            scroll_rest: Vec2::ZERO,
            wanted_tab: None,
            asks_deletion: false,
            visited: None,
            is_visible: false,
            opens_behind: false,
            has_clicked: false,
            automatic_steps: 0,
        }
    }

    /// Whether nothing was opened yet.
    pub fn is_empty(&self) -> bool {
        self.loading.is_none() && self.history.current().is_none()
    }

    /// The title of the page, or its host if it has none. Pages choose both.
    pub fn title(&self) -> String {
        let title = self.shown.as_ref().map(|it| it.view.title.trim());
        let host = |url: &Url| url.host_str().unwrap_or_default().to_owned();
        let title = match (title, &self.loading) {
            (Some(title), _) if !title.is_empty() => title.to_owned(),
            (None, Some(loading)) if self.error.is_none() => host(&loading.url),
            _ => self.current_url().map(host).unwrap_or_default(),
        };
        short_text(&title, MAX_TITLE_CHARS)
    }

    /// The user looks at this tab now, or at another one.
    pub fn set_visible(&mut self, is_visible: bool) {
        self.is_visible = is_visible;
        self.list = None;
        self.pointer = None;
        if let Some(shown) = &mut self.shown {
            shown.link = None;
            shown.page.send(Command::SetVisible(is_visible));
        }
        if let Some(loading) = &self.loading {
            loading.page.send(Command::SetVisible(is_visible));
        }
    }

    /// The user clicked or pressed a key, so the page can go somewhere else.
    pub fn note_input(&mut self, opens_behind: bool) {
        self.has_clicked = true;
        self.automatic_steps = 0;
        self.opens_behind = opens_behind;
    }

    /// Open an address in place of what is there, for example from another tab.
    pub fn open_first(&mut self, shared: &Shared, url: Url, source: Option<Origin>) {
        self.address = url.to_string();
        let target = Target {
            source,
            ..Target::new(url)
        };
        self.open(shared, Step::New, target);
    }

    /// Go to what the user typed.
    pub fn open_address(&mut self, shared: &Shared) {
        match parse_address(&self.address) {
            Ok(url) => {
                let is_current = self.current_url() == Some(&url);
                let step = if is_current { Step::RELOAD } else { Step::New };
                self.automatic_steps = 0;
                self.open(shared, step, Target::new(url));
            }
            Err(reason) => self.notice = Some(short_text(&reason, MAX_ADDRESS_CHARS)),
        }
    }

    pub fn current_url(&self) -> Option<&Url> {
        self.history.current().map(|entry| &entry.url)
    }

    /// Changes when the tab starts to load a page or goes to another address.
    pub fn place(&self) -> (u64, Option<Url>) {
        (self.last_document, self.current_url().cloned())
    }

    /// Start to load a page.
    pub fn open(&mut self, shared: &Shared, step: Step, target: Target) {
        self.notice = None;
        self.list = None;
        let url = target.url.clone();
        self.last_document += 1;
        let wake = shared.context.clone();
        let session = Arc::clone(&shared.session);
        let (storage, is_visible) = (self.storage.clone(), self.is_visible);
        let page = OpenPage::start(
            session,
            target,
            storage,
            shared.size,
            is_visible,
            move || {
                wake.request_repaint();
            },
        );
        // This ends the page that was loading until now.
        self.loading = Some(Loading {
            page,
            url,
            step,
            document: self.last_document,
            size: shared.size,
        });
    }

    /// The page went to another address, or wants to.
    fn navigate(&mut self, shared: &Shared, navigations: Vec<Navigation>) {
        // Pages could fill the history, so that the user cannot go back.
        let is_wanted = self.has_clicked;
        let mut leaves = None;
        let mut other_tabs = Vec::new();
        for navigation in navigations {
            if !matches!(navigation, Navigation::Show { replace: true, .. }) {
                self.has_clicked = false;
            }
            match navigation {
                Navigation::Show { url, replace } => {
                    self.change_address(shared, url, replace || !is_wanted);
                }
                Navigation::OpenTab { url } => other_tabs.push(url),
                navigation => leaves = Some(navigation),
            }
        }
        for (index, url) in other_tabs.into_iter().enumerate() {
            // One click opens one tab.
            self.ask_for_tab(url, is_wanted && index == 0);
        }
        let Some(navigation) = leaves else {
            return;
        };
        let mut steps = 0;
        if !is_wanted {
            // It must not get in the way of what the user wants.
            if self.loading.is_some() {
                return;
            }
            steps = self.automatic_steps + 1;
            if steps > MAX_AUTOMATIC_STEPS {
                self.notice =
                    Some("The page was stopped from loading others again and again".into());
                return;
            }
        }
        match navigation {
            Navigation::Open { url, .. } | Navigation::Submit { url, .. } if !is_web(&url) => {
                self.refuse_scheme(&url);
            }
            Navigation::Open { url, replace } => {
                let replaces = replace || !is_wanted;
                let step = if replaces { Step::RELOAD } else { Step::New };
                let target = Target {
                    source: self.current_url().map(Origin::from_url),
                    ..Target::new(url)
                };
                self.open(shared, step, target);
            }
            Navigation::Submit {
                url,
                content_type,
                body,
            } => {
                let Some(source) = self.current_url() else {
                    return;
                };
                if is_insecure(&url) && !is_insecure(source) {
                    let reason = "The form was not sent, because others could read it on its way";
                    self.notice = Some(reason.into());
                    return;
                }
                let form = FormData {
                    source: Origin::from_url(source),
                    content_type,
                    body,
                };
                let step = if is_wanted { Step::New } else { Step::RELOAD };
                let target = Target {
                    form: Some(form),
                    ..Target::new(url)
                };
                self.open(shared, step, target);
            }
            Navigation::Go(steps) => self.go(shared, Step::By(steps)),
            Navigation::Reload => self.go(shared, Step::RELOAD),
            Navigation::Show { .. } | Navigation::OpenTab { .. } => {}
        }
        self.automatic_steps = steps;
    }

    /// The page wants to open another tab, which the window does. Pages could open
    /// very many without the user.
    fn ask_for_tab(&mut self, url: Url, is_wanted: bool) {
        if !is_wanted {
            self.notice = Some("The page was kept from opening another tab".into());
        } else if is_web(&url) {
            let is_behind = self.opens_behind;
            let source = self.current_url().map(Origin::from_url);
            self.wanted_tab = Some(WantedTab {
                url,
                source,
                is_behind,
            });
        } else {
            self.refuse_scheme(&url);
        }
    }

    fn refuse_scheme(&mut self, url: &Url) {
        let scheme = short_text(url.scheme(), 40);
        self.notice = Some(format!("Links with `{scheme}:` do not work here"));
    }

    /// The page has another address, but is still the same document.
    fn change_address(&mut self, shared: &Shared, url: Url, replaces: bool) {
        let Some(document) = self.history.current().map(|entry| entry.document) else {
            return;
        };
        let is_typing = shared
            .context
            .memory(|memory| memory.has_focus(address_id(self.id)));
        if self.loading.is_none() && !is_typing {
            self.address = url.to_string();
        }
        let step = if replaces { Step::RELOAD } else { Step::New };
        // Pages could fill the list of visited pages with addresses of their own.
        if !replaces {
            shared.session.record_visit(&url);
            shared.session.name_visit(&url, &self.title());
            self.visited = Some(url.clone());
        }
        self.history.take(step, url, document);
    }

    /// Go back or forward, or load the page again.
    pub fn go(&mut self, shared: &Shared, step: Step) {
        let Some(entry) = self.history.target(step).cloned() else {
            return;
        };
        self.automatic_steps = 0;
        let document = self.history.current().map(|current| current.document);
        let is_here = step != Step::RELOAD && document == Some(entry.document);
        let (x, y) = entry.scroll;
        if let (true, Some(shown)) = (is_here, &self.shown) {
            let url = entry.url.clone();
            let change = ViewChange::Return { url, x, y };
            shown.page.send(Command::View(change));
            self.loading = None;
            self.address = entry.url.to_string();
            self.history.take(step, entry.url, entry.document);
            return;
        }
        let target = Target {
            start: Start::At(x, y),
            ..Target::new(entry.url)
        };
        self.open(shared, step, target);
    }

    pub fn stop(&mut self) {
        if self.loading.take().is_some() {
            self.restore_address();
        }
    }

    /// Show the address of the page again.
    pub fn restore_address(&mut self) {
        if let Some(url) = self.current_url() {
            self.address = url.to_string();
        }
    }

    pub fn receive_events(&mut self, shared: &Shared) {
        while let Some(event) = self.loading.as_ref().and_then(|it| it.page.next_event()) {
            match event {
                Event::Opened { url, blocked } => self.replace_page(shared, url, blocked),
                Event::Failed(reason) => {
                    if let Some(loading) = self.loading.take() {
                        self.address = loading.url.to_string();
                        self.history
                            .take(loading.step, loading.url, loading.document);
                    }
                    self.fail(&reason);
                }
                // They only come after the page is there.
                _ => {}
            }
        }
        while let Some(event) = self.shown.as_ref().and_then(|it| it.page.next_event()) {
            match event {
                Event::Shown(picture) => self.show_picture(shared, picture),
                Event::Navigate(navigations) => self.navigate(shared, navigations),
                Event::Link(url) => {
                    if let Some(shown) = &mut self.shown {
                        shown.link = url;
                    }
                }
                Event::TextField(text_field) => {
                    if let Some(shown) = &mut self.shown {
                        shown.text_field = text_field;
                    }
                }
                Event::Choices(choices) => self.list = Some(OpenList::new(choices)),
                // The clipboard is for the page that the user looks at.
                Event::Copied(text) if self.is_visible => shared.context.copy_text(text),
                Event::Failed(reason) => self.fail(&reason),
                Event::Refused(refused) => {
                    if let Some(shown) = &mut self.shown {
                        shown.refused = refused;
                    }
                }
                Event::Opened { .. } | Event::Copied(_) => {}
            }
        }
    }

    /// The page that was loading takes the place of the one before.
    fn replace_page(&mut self, shared: &Shared, url: Url, blocked: BlockedTrackers) {
        let Some(loading) = self.loading.take() else {
            return;
        };
        // The user can be typing the next address already.
        if !shared
            .context
            .memory(|memory| memory.has_focus(address_id(self.id)))
        {
            self.address = url.to_string();
        }
        // Its title comes with the first picture.
        shared.session.record_visit(&url);
        self.visited = Some(url.clone());
        self.history.take(loading.step, url, loading.document);
        self.has_clicked = false;
        self.error = None;
        self.shown = Some(Shown {
            page: loading.page,
            view: PageView::default(),
            texture: None,
            size: loading.size,
            link: None,
            text_field: None,
            blocked,
            refused: Vec::new(),
        });
        self.list = None;
        self.scroll_rest = Vec2::ZERO;
    }

    fn fail(&mut self, reason: &str) {
        self.shown = None;
        self.list = None;
        self.error = Some(short_text(reason, MAX_ERROR_CHARS));
    }

    fn show_picture(&mut self, shared: &Shared, picture: Picture) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let size = [picture.width as usize, picture.height as usize];
        let image = ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
        match &mut shown.texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => {
                let texture = shared
                    .context
                    .load_texture("page", image, TextureOptions::LINEAR);
                shown.texture = Some(texture);
            }
        }
        if let Some(entry) = self.history.current_mut() {
            entry.scroll = (picture.view.scroll_x, picture.view.scroll_y);
        }
        let scroll = |view: &PageView| (view.scroll_x, view.scroll_y);
        if scroll(&picture.view) != scroll(&shown.view) {
            // It would be in the wrong place.
            self.list = None;
        }
        let has_title = shown.view.title != picture.view.title;
        shown.view = picture.view;
        if has_title && let Some(url) = &self.visited {
            let title = short_text(&shown.view.title, MAX_TITLE_CHARS);
            shared.session.name_visit(url, &title);
        }
        // Something else can be below the pointer now.
        if let Some((x, y)) = self.pointer {
            shown.page.send(Command::FindLink { x, y });
        }
    }

    /// The keys belong to the list that is open.
    pub fn use_list(&mut self, shared: &Shared) {
        let Some(list) = &mut self.list else {
            return;
        };
        let pressed = |key| {
            shared
                .context
                .input_mut(|it| it.consume_key(Modifiers::NONE, key))
        };
        if pressed(Key::Escape) || pressed(Key::Tab) {
            self.list = None;
            return;
        }
        if pressed(Key::ArrowDown) {
            list.mark(1);
        }
        if pressed(Key::ArrowUp) {
            list.mark(-1);
        }
        if pressed(Key::Enter) || pressed(Key::Space) {
            let marked = list.marked;
            self.choose(marked);
        }
    }

    /// Select an option of the open list.
    pub fn choose(&mut self, option: usize) {
        self.list = None;
        if let (Some(shown), Ok(option)) = (&self.shown, u32::try_from(option)) {
            shown.page.send(Command::Choose(option));
            self.note_input(false);
        }
    }

    /// The page has the size of its area in the window.
    pub fn resize(&mut self, shared: &Shared) {
        let (width, height) = shared.size;
        let shown = self.shown.as_mut().map(|it| (&it.page, &mut it.size));
        let loading = self.loading.as_mut().map(|it| (&it.page, &mut it.size));
        for (page, size) in shown.into_iter().chain(loading) {
            if *size != shared.size {
                *size = shared.size;
                page.send(Command::View(ViewChange::Resize { width, height }));
            }
        }
    }

    /// Pass the keys on to the page.
    pub fn use_keys(&mut self, shared: &Shared) {
        let context = &shared.context;
        let is_escape =
            |it: &mut eframe::egui::InputState| it.consume_key(Modifiers::NONE, Key::Escape);
        if self.loading.is_some() && context.input_mut(is_escape) {
            self.stop();
        }
        if self.list.is_some() {
            self.use_list(shared);
            return;
        }
        if self.shown.is_none() {
            return;
        }
        for command in context.input(|input| commands_for(&input.events)) {
            if command != Command::Press(vec![KeyPress::new(aegis_page::Key::Escape)]) {
                // This is as good as a click.
                self.note_input(false);
            }
            if let Some(shown) = &self.shown {
                shown.page.send(command);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis_page::SessionOptions;

    fn shared() -> Shared {
        let session = Session::new(SessionOptions::default()).unwrap();
        Shared {
            session: Arc::new(session),
            context: Context::default(),
            size: (100, 100),
            is_private: false,
        }
    }

    fn open_tab(url: &str) -> Navigation {
        let url = Url::parse(url).unwrap();
        Navigation::OpenTab { url }
    }

    /// A tab whose page has this address.
    fn tab(url: &str) -> Tab {
        let mut history = History::default();
        history.take(Step::New, Url::parse(url).unwrap(), 7);
        Tab::new(1, history, TabStorage::default())
    }

    #[test]
    fn pages_open_one_tab_for_each_click() {
        let shared = shared();
        let mut tab = tab("https://a.example/");
        tab.navigate(&shared, vec![open_tab("https://b.example/")]);
        assert_eq!(tab.wanted_tab, None);
        assert!(tab.notice.take().is_some());

        tab.note_input(true);
        let both = vec![
            open_tab("https://b.example/"),
            open_tab("https://c.example/"),
        ];
        tab.navigate(&shared, both);
        let wanted = tab.wanted_tab.take().unwrap();
        assert_eq!(wanted.url.as_str(), "https://b.example/");
        let source = Origin::parse("https://a.example").unwrap();
        assert_eq!(wanted.source, Some(source));
        assert!(wanted.is_behind);
        assert!(tab.notice.take().is_some());
        tab.navigate(&shared, vec![open_tab("https://b.example/")]);
        assert_eq!(tab.wanted_tab, None);

        tab.note_input(false);
        tab.navigate(&shared, vec![open_tab("https://b.example/")]);
        assert!(!tab.wanted_tab.take().unwrap().is_behind);
        for url in ["file:///etc/passwd", "mailto:a@b.example", "about:blank"] {
            tab.note_input(false);
            tab.navigate(&shared, vec![open_tab(url)]);
            assert_eq!(tab.wanted_tab, None, "{url}");
            assert!(tab.notice.take().is_some(), "{url}");
        }
    }

    #[test]
    fn tabs_have_a_title() {
        let empty = Tab::new(1, History::default(), TabStorage::default());
        assert_eq!(empty.title(), "");
        assert!(empty.is_empty());
        let tab = tab("https://a.example/page");
        assert_eq!(tab.title(), "a.example");
        assert!(!tab.is_empty());
        // Numbers of documents go on where the closed tab ended.
        assert_eq!(tab.last_document, 7);
    }
}

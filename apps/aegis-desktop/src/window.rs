//! The window of the browser.

use std::sync::Arc;

use aegis_core::{Origin, Url};
use aegis_page::{
    Area, Choices, FormData, KeyPress, MAX_VIEWPORT_SIDE, Navigation, PageView, Session, TextField,
    ViewChange,
};
use eframe::egui::{
    self, Align, Align2, Button, CentralPanel, Color32, ColorImage, Context, CursorIcon,
    EventFilter, FontData, FontDefinitions, FontFamily, FontId, Frame, IMEPurpose, Id, Key, Layout,
    Margin, Modifiers, Order, Panel, PointerButton, Pos2, Rect, Response, RichText, ScrollArea,
    Sense, Stroke, TextEdit, TextureHandle, TextureOptions, Ui, Vec2, ViewportCommand, pos2, vec2,
};

use crate::address::{is_insecure, is_web, parse_address, short_text};
use crate::history::{History, Step};
use crate::keys::commands_for;
use crate::tab::{Command, Event, Picture, Start, Tab, Target};

const SCROLL_BAR_WIDTH: f32 = 12.0;
/// The height of a list of options.
const MAX_LIST_HEIGHT: f32 = 300.0;
const MAX_ADDRESS_CHARS: usize = 110;
const MAX_TITLE_CHARS: usize = 80;
const MAX_ERROR_CHARS: usize = 500;
/// How often pages can go somewhere else before the user does something.
const MAX_AUTOMATIC_STEPS: u32 = 20;

/// A page that is not there yet. The one before stays visible, with its address.
struct Loading {
    tab: Tab,
    url: Url,
    step: Step,
    /// Number of the document in the history.
    document: u64,
    size: (u32, u32),
}

/// The page in the window.
struct Shown {
    tab: Tab,
    view: PageView,
    texture: Option<TextureHandle>,
    /// The size that the page has or is about to have.
    size: (u32, u32),
    /// The link below the mouse pointer.
    link: Option<Url>,
    /// The form control that the user types into.
    text_field: Option<TextField>,
}

/// The options of a list that the user opened.
struct OpenList {
    choices: Choices,
    /// The option that Enter selects.
    marked: usize,
    /// Whether the marked option has to become visible.
    has_moved: bool,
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

pub struct BrowserWindow {
    session: Arc<Session>,
    history: History,
    /// What is in the address bar. The user can be changing it.
    address: String,
    shown: Option<Shown>,
    loading: Option<Loading>,
    /// Why there is no page.
    error: Option<String>,
    /// A short message at the bottom until the user does something else.
    notice: Option<String>,
    /// Size of the area for the page.
    size: (u32, u32),
    pointer: Option<(u32, u32)>,
    list: Option<OpenList>,
    /// Whether keys are for the page, as of the last frame.
    page_has_keys: bool,
    last_document: u64,
    /// Whether the user clicked or pressed a key since the page went somewhere the last time.
    has_clicked: bool,
    /// Steps that pages made without the user.
    automatic_steps: u32,
    /// What is left of small movements of the mouse wheel.
    scroll_rest: Vec2,
}

impl BrowserWindow {
    pub fn new(
        context: &eframe::CreationContext<'_>,
        session: Session,
        address: Option<String>,
    ) -> Self {
        let egui = &context.egui_ctx;
        use_own_fonts(egui);
        egui.set_theme(egui::Theme::Light);
        // It would only change the size of the interface.
        egui.options_mut(|options| options.zoom_with_keyboard = false);
        let mut window = Self {
            session: Arc::new(session),
            history: History::default(),
            address: address.clone().unwrap_or_default(),
            shown: None,
            loading: None,
            error: None,
            notice: None,
            size: (1024, 768),
            pointer: None,
            list: None,
            page_has_keys: false,
            last_document: 0,
            has_clicked: false,
            automatic_steps: 0,
            scroll_rest: Vec2::ZERO,
        };
        if address.is_some() {
            window.open_address(egui);
        } else {
            egui.memory_mut(|memory| memory.request_focus(address_id()));
        }
        window
    }

    /// Go to what the user typed.
    fn open_address(&mut self, context: &Context) {
        match parse_address(&self.address) {
            Ok(url) => {
                let is_current = self.current_url() == Some(&url);
                let step = if is_current { Step::RELOAD } else { Step::New };
                self.automatic_steps = 0;
                self.open(context, step, Target::new(url));
            }
            Err(reason) => self.notice = Some(short_text(&reason, MAX_ADDRESS_CHARS)),
        }
    }

    fn current_url(&self) -> Option<&Url> {
        self.history.current().map(|entry| &entry.url)
    }

    /// Start to load a page.
    fn open(&mut self, context: &Context, step: Step, target: Target) {
        self.notice = None;
        self.list = None;
        let url = target.url.clone();
        self.last_document += 1;
        let wake = context.clone();
        let tab = Tab::open(Arc::clone(&self.session), target, self.size, move || {
            wake.request_repaint()
        });
        // This ends the page that was loading until now.
        self.loading = Some(Loading {
            tab,
            url,
            step,
            document: self.last_document,
            size: self.size,
        });
    }

    /// The page went to another address, or wants to.
    fn navigate(&mut self, context: &Context, navigations: Vec<Navigation>) {
        // Pages could fill the history, so that the user cannot go back.
        let is_wanted = self.has_clicked;
        let mut leaves = None;
        for navigation in navigations {
            if !matches!(navigation, Navigation::Show { replace: true, .. }) {
                self.has_clicked = false;
            }
            match navigation {
                Navigation::Show { url, replace } => {
                    self.change_address(context, url, replace || !is_wanted);
                }
                navigation => leaves = Some(navigation),
            }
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
                let scheme = short_text(url.scheme(), 40);
                self.notice = Some(format!("Links with `{scheme}:` do not work here"));
            }
            Navigation::Open { url, replace } => {
                let replaces = replace || !is_wanted;
                let step = if replaces { Step::RELOAD } else { Step::New };
                self.open(context, step, Target::new(url));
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
                self.open(context, step, target);
            }
            Navigation::Go(steps) => self.go(context, Step::By(steps)),
            Navigation::Reload | Navigation::Show { .. } => self.go(context, Step::RELOAD),
        }
        self.automatic_steps = steps;
    }

    /// The page has another address, but is still the same document.
    fn change_address(&mut self, context: &Context, url: Url, replaces: bool) {
        let Some(document) = self.history.current().map(|entry| entry.document) else {
            return;
        };
        let is_typing = context.memory(|memory| memory.has_focus(address_id()));
        if self.loading.is_none() && !is_typing {
            self.address = url.to_string();
        }
        let step = if replaces { Step::RELOAD } else { Step::New };
        self.history.take(step, url, document);
    }

    /// Go back or forward, or load the page again.
    fn go(&mut self, context: &Context, step: Step) {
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
            shown.tab.send(Command::View(change));
            self.loading = None;
            self.address = entry.url.to_string();
            self.history.take(step, entry.url, entry.document);
            return;
        }
        let target = Target {
            start: Start::At(x, y),
            ..Target::new(entry.url)
        };
        self.open(context, step, target);
    }

    fn stop(&mut self) {
        if self.loading.take().is_some() {
            self.restore_address();
        }
    }

    /// Show the address of the page again.
    fn restore_address(&mut self) {
        if let Some(url) = self.current_url() {
            self.address = url.to_string();
        }
    }

    fn receive_events(&mut self, context: &Context) {
        while let Some(event) = self.loading.as_ref().and_then(|it| it.tab.next_event()) {
            match event {
                Event::Opened(url) => self.replace_page(context, url),
                Event::Failed(reason) => {
                    if let Some(loading) = self.loading.take() {
                        self.address = loading.url.to_string();
                        self.history
                            .take(loading.step, loading.url, loading.document);
                    }
                    self.fail(context, &reason);
                }
                // They only come after the page is there.
                _ => {}
            }
        }
        while let Some(event) = self.shown.as_ref().and_then(|it| it.tab.next_event()) {
            match event {
                Event::Shown(picture) => self.show_picture(context, picture),
                Event::Navigate(navigations) => self.navigate(context, navigations),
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
                Event::Copied(text) => context.copy_text(text),
                Event::Failed(reason) => self.fail(context, &reason),
                Event::Opened(_) => {}
            }
        }
    }

    /// The page that was loading takes the place of the one before.
    fn replace_page(&mut self, context: &Context, url: Url) {
        let Some(loading) = self.loading.take() else {
            return;
        };
        // The user can be typing the next address already.
        if !context.memory(|memory| memory.has_focus(address_id())) {
            self.address = url.to_string();
        }
        self.history.take(loading.step, url, loading.document);
        self.has_clicked = false;
        self.error = None;
        // The page may have no title.
        context.send_viewport_cmd(ViewportCommand::Title("Aegis".into()));
        self.shown = Some(Shown {
            tab: loading.tab,
            view: PageView::default(),
            texture: None,
            size: loading.size,
            link: None,
            text_field: None,
        });
        self.list = None;
        self.scroll_rest = Vec2::ZERO;
    }

    fn fail(&mut self, context: &Context, reason: &str) {
        self.shown = None;
        self.list = None;
        self.error = Some(short_text(reason, MAX_ERROR_CHARS));
        context.send_viewport_cmd(ViewportCommand::Title("Aegis".into()));
    }

    fn show_picture(&mut self, context: &Context, picture: Picture) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let size = [picture.width as usize, picture.height as usize];
        let image = ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
        match &mut shown.texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => {
                let texture = context.load_texture("page", image, TextureOptions::LINEAR);
                shown.texture = Some(texture);
            }
        }
        if picture.view.title != shown.view.title {
            let title = short_text(&picture.view.title, MAX_TITLE_CHARS);
            let title = if title.is_empty() {
                "Aegis".to_owned()
            } else {
                format!("{title} - Aegis")
            };
            context.send_viewport_cmd(ViewportCommand::Title(title));
        }
        if let Some(entry) = self.history.current_mut() {
            entry.scroll = (picture.view.scroll_x, picture.view.scroll_y);
        }
        let scroll = |view: &PageView| (view.scroll_x, view.scroll_y);
        if scroll(&picture.view) != scroll(&shown.view) {
            // It would be in the wrong place.
            self.list = None;
        }
        shown.view = picture.view;
        // Something else can be below the pointer now.
        if let Some((x, y)) = self.pointer {
            shown.tab.send(Command::FindLink { x, y });
        }
    }

    fn use_shortcuts(&mut self, context: &Context) {
        let pressed = |modifiers, key| context.input_mut(|it| it.consume_key(modifiers, key));
        let clicked = |button| context.input(|it| it.pointer.button_clicked(button));
        if pressed(Modifiers::CTRL, Key::L) || pressed(Modifiers::ALT, Key::D) {
            context.memory_mut(|memory| memory.request_focus(address_id()));
        }
        if pressed(Modifiers::ALT, Key::ArrowLeft) || clicked(PointerButton::Extra1) {
            self.go(context, Step::BACK);
        }
        if pressed(Modifiers::ALT, Key::ArrowRight) || clicked(PointerButton::Extra2) {
            self.go(context, Step::FORWARD);
        }
        if pressed(Modifiers::CTRL, Key::R) || pressed(Modifiers::NONE, Key::F5) {
            self.go(context, Step::RELOAD);
        }
        if !self.page_has_keys {
            return;
        }
        if self.loading.is_some() && pressed(Modifiers::NONE, Key::Escape) {
            self.stop();
        }
        if self.list.is_some() {
            self.use_list(context);
            return;
        }
        let Some(shown) = &self.shown else {
            return;
        };
        for command in context.input(|input| commands_for(&input.events)) {
            if command != Command::Press(vec![KeyPress::new(aegis_page::Key::Escape)]) {
                // This is as good as a click.
                self.has_clicked = true;
                self.automatic_steps = 0;
            }
            shown.tab.send(command);
        }
    }

    /// The keys belong to the list that is open.
    fn use_list(&mut self, context: &Context) {
        let Some(list) = &mut self.list else {
            return;
        };
        let pressed = |key| context.input_mut(|it| it.consume_key(Modifiers::NONE, key));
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
    fn choose(&mut self, option: usize) {
        self.list = None;
        if let (Some(shown), Ok(option)) = (&self.shown, u32::try_from(option)) {
            self.has_clicked = true;
            self.automatic_steps = 0;
            shown.tab.send(Command::Choose(option));
        }
    }

    fn show_toolbar(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        ui.horizontal_centered(|ui| {
            for (icon, step, name) in [
                (Icon::Back, Step::BACK, "Back"),
                (Icon::Forward, Step::FORWARD, "Forward"),
            ] {
                let can_go = self.history.target(step).is_some();
                if icon_button(ui, icon, can_go, name).clicked() {
                    self.go(&context, step);
                }
            }
            if self.loading.is_some() {
                if icon_button(ui, Icon::Stop, true, "Stop").clicked() {
                    self.stop();
                }
            } else {
                let can_reload = self.history.current().is_some();
                if icon_button(ui, Icon::Reload, can_reload, "Reload").clicked() {
                    self.go(&context, Step::RELOAD);
                }
            }
            if self.current_url().is_some_and(is_insecure) {
                let warning = RichText::new("Not secure").color(Color32::from_rgb(176, 32, 32));
                ui.label(warning);
            }
            self.show_address_bar(ui);
        });
    }

    fn show_address_bar(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        let mut output = TextEdit::singleline(&mut self.address)
            .id(address_id())
            .hint_text("Type an address, for example example.com")
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(8, 6))
            .show(ui);
        let response = &output.response.response;
        if response.gained_focus() {
            let all = egui::text::CCursorRange::select_all_str(&self.address);
            output.state.cursor.set_char_range(Some(all));
            output.state.store(&context, address_id());
        }
        if response.changed() {
            self.notice = None;
        }
        if response.lost_focus() {
            if ui.input(|input| input.key_pressed(Key::Enter)) {
                self.open_address(&context);
            } else if ui.input(|input| input.key_pressed(Key::Escape)) {
                self.restore_address();
            }
        }
    }

    fn show_content(&mut self, ui: &mut Ui) {
        let area = ui.max_rect();
        if let Some(error) = self.error.clone() {
            self.show_error(ui, &error);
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

    fn show_error(&mut self, ui: &mut Ui, error: &str) {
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
                let context = ui.ctx().clone();
                self.go(&context, Step::RELOAD);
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
        let mut response = ui.interact(area, page_id(), Sense::click());
        ui.memory_mut(|memory| {
            if memory.focused().is_none() {
                memory.request_focus(page_id());
            }
            // The page moves its own focus with these keys.
            let filter = EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            };
            memory.set_focus_lock_filter(page_id(), filter);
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
                    shown.tab.send(Command::FindLink { x, y });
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
                shown.tab.send(scroll_at(x, y, whole));
            }
        }
        if shown.link.is_some() {
            response = response.on_hover_cursor(CursorIcon::PointingHand);
        }
        // Egui treats some keys like a click too.
        if response.clicked_by(PointerButton::Primary)
            && let Some((x, y)) = response.interact_pointer_pos().map(point)
        {
            response.request_focus();
            if self.list.take().is_some() {
                return;
            }
            self.notice = None;
            self.has_clicked = true;
            self.automatic_steps = 0;
            shown.tab.send(Command::Click { x, y });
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
                shown.tab.send(Command::View(ViewChange::ScrollTo { x, y }));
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
    fn show_status(&self, ui: &Ui, area: Rect) {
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

    /// Pages have the size of their area in the window.
    fn resize_pages(&mut self, area: Rect, max_side: usize) {
        let max = MAX_VIEWPORT_SIDE.min(u32::try_from(max_side).unwrap_or(u32::MAX));
        let pixels = |length: f32| (length as u32).clamp(1, max);
        let (width, height) = (
            pixels(area.width() - SCROLL_BAR_WIDTH),
            pixels(area.height()),
        );
        self.size = (width, height);
        let shown = self.shown.as_mut().map(|it| (&it.tab, &mut it.size));
        let loading = self.loading.as_mut().map(|it| (&it.tab, &mut it.size));
        for (tab, size) in shown.into_iter().chain(loading) {
            if *size != self.size {
                *size = self.size;
                tab.send(Command::View(ViewChange::Resize { width, height }));
            }
        }
    }
}

impl eframe::App for BrowserWindow {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        self.receive_events(&context);
        self.use_shortcuts(&context);
        let gray = Color32::from_gray(248);
        let toolbar = Frame::new()
            .fill(gray)
            .inner_margin(Margin::symmetric(8, 0));
        Panel::top("toolbar")
            .exact_size(44.0)
            .frame(toolbar)
            .show(ui, |ui| self.show_toolbar(ui));
        CentralPanel::default()
            .frame(Frame::new().fill(Color32::WHITE))
            .show(ui, |ui| {
                let area = ui.max_rect();
                let max_side = ui.input(|input| input.max_texture_side);
                self.resize_pages(area, max_side);
                self.show_content(ui);
                self.show_status(ui, area);
            });
        let focused = context.memory(|memory| memory.focused());
        self.page_has_keys = focused.is_none_or(|id| id == page_id());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // This ends their processes.
        self.shown = None;
        self.loading = None;
    }
}

fn address_id() -> Id {
    Id::unique("address")
}

fn page_id() -> Id {
    Id::unique("page")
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

#[derive(Clone, Copy)]
enum Icon {
    Back,
    Forward,
    Reload,
    Stop,
}

/// A button with a drawing, as the fonts do not have such characters.
fn icon_button(ui: &mut Ui, icon: Icon, is_enabled: bool, name: &str) -> Response {
    let button = Button::new("").min_size(vec2(32.0, 30.0));
    let response = ui.add_enabled(is_enabled, button).on_hover_text(name);
    let color = Color32::from_gray(if is_enabled { 50 } else { 185 });
    let stroke = Stroke::new(1.8, color);
    let center = response.rect.center();
    let line = |points: &[(f32, f32)]| {
        let points = points.iter().map(|&(x, y)| center + vec2(x, y)).collect();
        ui.painter().line(points, stroke);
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
    }
    response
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

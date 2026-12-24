//! A page with a thread of its own, so that the window never waits for it.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use aegis_core::{Origin, Url};
use aegis_page::{
    BlockedTrackers, Choices, ClickKind, FormData, KeyPress, Navigation, Page, PageError, PageSize,
    PageView, PermissionType, Session, Stopper, TabStorage, TextField, ViewChange, Visit,
};

/// What the window wants from a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    View(ViewChange),
    /// Click at a point of the viewport.
    Click {
        x: u32,
        y: u32,
        kind: ClickKind,
    },
    /// Find the link at a point of the viewport.
    FindLink {
        x: u32,
        y: u32,
    },
    Press(Vec<KeyPress>),
    Type(String),
    Paste(String),
    /// Copy the selected text, and with `cut` remove it.
    Copy {
        cut: bool,
    },
    /// Select an option of a list.
    Choose(u32),
    /// Whether the user sees the page. Others get less work done.
    SetVisible(bool),
}

/// The pixels of a page, four bytes (RGBA) each.
#[derive(Debug)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub view: PageView,
}

/// What a page tells the window. All of it is untrusted.
#[derive(Debug)]
pub enum Event {
    /// The page is there. The address is the one after redirects.
    Opened {
        url: Url,
        blocked: BlockedTrackers,
    },
    Shown(Picture),
    /// Where the page wants to go, or went already. This comes before the picture.
    Navigate(Vec<Navigation>),
    Link(Option<Url>),
    /// The user is in another form control, or it moved.
    TextField(Option<TextField>),
    /// The user opened a list.
    Choices(Choices),
    /// What the page asked for so far and did not get.
    Refused(Vec<PermissionType>),
    /// The user copied this text.
    Copied(String),
    /// The last event.
    Failed(String),
}

/// The part of a new page that is shown first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Where the address points to: the top, or a place inside of the page.
    Address,
    At(u32, u32),
}

/// How often a page that nobody sees does what is due.
const HIDDEN_REST: Duration = Duration::from_secs(1);

/// The page that a tab opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub url: Url,
    /// The page that leads there, if it was not the user.
    pub source: Option<Origin>,
    /// What the page before sends there.
    pub form: Option<FormData>,
    pub start: Start,
}

impl Target {
    pub const fn new(url: Url) -> Self {
        Self {
            url,
            source: None,
            form: None,
            start: Start::Address,
        }
    }
}

/// A page that is open or about to be. It ends with this value.
pub struct OpenPage {
    stopper: Stopper,
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl Drop for OpenPage {
    fn drop(&mut self) {
        self.stopper.stop();
    }
}

impl OpenPage {
    /// Start to load a page. `wake` runs after each event.
    pub fn start(
        session: Arc<Session>,
        target: Target,
        storage: TabStorage,
        size: (u32, u32),
        is_visible: bool,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let stopper = Stopper::default();
        let (commands, received) = channel();
        let (sender, events) = channel();
        let page_stopper = stopper.clone();
        std::thread::spawn(move || {
            let mut send = |event| {
                // The window can be gone.
                let _ = sender.send(event);
                wake();
            };
            let start = (size, is_visible);
            let result = run(
                &session,
                target,
                storage,
                start,
                &page_stopper,
                &received,
                &mut send,
            );
            if let Err(error) = result {
                send(Event::Failed(error.to_string()));
            }
        });
        Self {
            stopper,
            commands,
            events,
        }
    }

    pub fn send(&self, command: Command) {
        // Its thread ends after an error, which the window learns separately.
        let _ = self.commands.send(command);
    }

    pub fn next_event(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

fn run(
    session: &Session,
    target: Target,
    storage: TabStorage,
    ((width, height), mut is_visible): ((u32, u32), bool),
    stopper: &Stopper,
    commands: &Receiver<Command>,
    send: &mut impl FnMut(Event),
) -> Result<(), PageError> {
    let size = PageSize {
        width,
        height,
        full_page: false,
    };
    let visit = Visit {
        url: target.url,
        source: target.source,
        form: target.form,
        tab: storage,
    };
    let mut page = session.visit(&visit, size, stopper)?;
    let mut address = page.url.clone();
    // Redirects keep the place inside of the page.
    if address.fragment().is_none() {
        address.set_fragment(visit.url.fragment());
    }
    match (target.start, address.fragment()) {
        (Start::At(x, y), _) => {
            page.change_view(ViewChange::ScrollTo { x, y })?;
        }
        (Start::Address, Some(fragment)) => {
            page.change_view(ViewChange::ScrollToFragment(fragment.to_owned()))?;
        }
        (Start::Address, None) => {}
    }
    send(Event::Opened {
        url: address,
        blocked: page.blocked_trackers().clone(),
    });
    let mut text_field = None;
    let mut refused = 0;
    show(&mut page, true, send);
    loop {
        if page.text_field() != text_field {
            text_field = page.text_field();
            send(Event::TextField(text_field));
        }
        if page.refused().len() != refused {
            refused = page.refused().len();
            send(Event::Refused(page.refused().to_vec()));
        }
        let wait = if is_visible {
            page.next_run().into_iter().chain(page.next_frame()).min()
        } else {
            page.next_run().map(|wait| wait.max(HIDDEN_REST))
        };
        let command = match wait {
            Some(wait) => commands.recv_timeout(wait),
            // Only the user can change something.
            None => commands.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let command = match command {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout) => {
                let has_changed = page.run()?;
                show(&mut page, has_changed, send);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let mut waiting = vec![command];
        waiting.extend(commands.try_iter());
        for command in merge(waiting) {
            let has_changed = match command {
                Command::View(change) => page.change_view(change)?,
                Command::Click { x, y, kind } => page.click_with(x, y, kind)?,
                Command::FindLink { x, y } => {
                    send(Event::Link(page.link_at(x, y)?));
                    continue;
                }
                Command::SetVisible(is_shown) => {
                    is_visible = is_shown;
                    continue;
                }
                Command::Press(keys) => page.press(&keys)?,
                Command::Type(text) => page.type_text(&text)?,
                Command::Paste(text) => page.paste(&text)?,
                Command::Choose(option) => page.choose(option)?,
                Command::Copy { cut } => {
                    let (text, has_changed) = page.copy(cut)?;
                    if let Some(text) = text {
                        send(Event::Copied(text));
                    }
                    has_changed
                }
            };
            show(&mut page, has_changed, send);
        }
    }
}

/// Tell the window what happened to a page.
fn show(page: &mut Page, has_changed: bool, send: &mut impl FnMut(Event)) {
    let navigations = page.take_navigations();
    if !navigations.is_empty() {
        send(Event::Navigate(navigations));
    }
    if has_changed {
        send(Event::Shown(picture(page)));
    }
    if let Some(choices) = page.take_choices() {
        send(Event::Choices(choices));
    }
}

fn picture(page: &Page) -> Picture {
    Picture {
        width: page.image.width(),
        height: page.image.height(),
        rgba: page.image.to_rgba8(),
        view: page.view.clone(),
    }
}

/// Drawing a page takes longer than turning the mouse wheel or pressing a key. Do
/// at once what the user did in the meantime.
fn merge(commands: Vec<Command>) -> Vec<Command> {
    let mut merged: Vec<Command> = Vec::new();
    for command in commands {
        let Some(last) = merged.last_mut() else {
            merged.push(command);
            continue;
        };
        match (last, command) {
            (
                Command::View(ViewChange::ScrollAt { x, y, dx, dy }),
                Command::View(ViewChange::ScrollAt {
                    x: new_x,
                    y: new_y,
                    dx: more_x,
                    dy: more_y,
                }),
            ) => {
                (*x, *y) = (new_x, new_y);
                *dx = dx.saturating_add(more_x);
                *dy = dy.saturating_add(more_y);
            }
            (Command::Press(keys), Command::Press(more)) => keys.extend(more),
            (Command::Type(text), Command::Type(more)) => text.push_str(&more),
            (
                last @ Command::View(ViewChange::Resize { .. }),
                command @ Command::View(ViewChange::Resize { .. }),
            )
            | (
                last @ Command::View(ViewChange::ScrollTo { .. }),
                command @ Command::View(ViewChange::ScrollTo { .. }),
            )
            | (last @ Command::FindLink { .. }, command @ Command::FindLink { .. }) => {
                *last = command;
            }
            (_, command) => merged.push(command),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use aegis_page::Key;

    use super::*;

    #[test]
    fn waiting_commands_are_merged() {
        let scroll = |x, dy| Command::View(ViewChange::ScrollAt { x, y: 0, dx: 0, dy });
        let resize = |width| Command::View(ViewChange::Resize { width, height: 9 });
        let find = |x| Command::FindLink { x, y: 0 };
        let click = |x| Command::Click {
            x,
            y: 0,
            kind: ClickKind::Main,
        };
        assert_eq!(merge(vec![scroll(1, 5), scroll(2, 7)]), [scroll(2, 12)]);
        assert_eq!(merge(vec![resize(1), resize(2)]), [resize(2)]);
        assert_eq!(
            merge(vec![scroll(1, 5), resize(1), scroll(1, 5)]),
            [scroll(1, 5), resize(1), scroll(1, 5)]
        );
        // A click is never lost.
        assert_eq!(
            merge(vec![find(1), find(2), click(2), click(2), find(3)]),
            [find(2), click(2), click(2), find(3)]
        );
        // Neither is a key.
        let press =
            |keys: &[Key]| Command::Press(keys.iter().copied().map(KeyPress::new).collect());
        let write = |text: &str| Command::Type(text.into());
        assert_eq!(
            merge(vec![
                write("a"),
                write("b"),
                press(&[Key::Space]),
                press(&[Key::Left]),
                write("c"),
                Command::Paste("d".into()),
                Command::Paste("d".into()),
            ]),
            [
                write("ab"),
                press(&[Key::Space, Key::Left]),
                write("c"),
                Command::Paste("d".into()),
                Command::Paste("d".into()),
            ]
        );
    }
}

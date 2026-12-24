//! A page with a thread of its own, so that the window never waits for it.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};

use aegis_core::Url;
use aegis_page::{
    Navigation, Page, PageError, PageSize, PageView, Session, Stopper, ViewChange,
};

/// What the window wants from a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    View(ViewChange),
    /// Click at a point of the viewport.
    Click {
        x: u32,
        y: u32,
    },
    /// Find the link at a point of the viewport.
    FindLink {
        x: u32,
        y: u32,
    },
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
    Opened(Url),
    Shown(Picture),
    /// Where the page wants to go, or went already. This comes before the picture.
    Navigate(Vec<Navigation>),
    Link(Option<Url>),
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

/// A page that is open or about to be. It ends with this value.
pub struct Tab {
    stopper: Stopper,
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.stopper.stop();
    }
}

impl Tab {
    /// Start to load a page. `wake` runs after each event.
    pub fn open(
        session: Arc<Session>,
        url: Url,
        size: (u32, u32),
        start: Start,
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
            if let Err(error) = run(
                &session,
                &url,
                size,
                start,
                &page_stopper,
                &received,
                &mut send,
            ) {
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
    url: &Url,
    (width, height): (u32, u32),
    start: Start,
    stopper: &Stopper,
    commands: &Receiver<Command>,
    send: &mut impl FnMut(Event),
) -> Result<(), PageError> {
    let size = PageSize {
        width,
        height,
        full_page: false,
    };
    let mut page = session.open(url, size, stopper)?;
    let mut address = page.url.clone();
    // Redirects keep the place inside of the page.
    if address.fragment().is_none() {
        address.set_fragment(url.fragment());
    }
    match (start, address.fragment()) {
        (Start::At(x, y), _) => {
            page.change_view(ViewChange::ScrollTo { x, y })?;
        }
        (Start::Address, Some(fragment)) => {
            page.change_view(ViewChange::ScrollToFragment(fragment.to_owned()))?;
        }
        (Start::Address, None) => {}
    }
    send(Event::Opened(address));
    show(&mut page, true, send);
    loop {
        let command = match page.next_run() {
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
                Command::Click { x, y } => page.click(x, y)?,
                Command::FindLink { x, y } => {
                    send(Event::Link(page.link_at(x, y)?));
                    continue;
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
}

fn picture(page: &Page) -> Picture {
    Picture {
        width: page.image.width(),
        height: page.image.height(),
        rgba: page.image.to_rgba8(),
        view: page.view.clone(),
    }
}

/// Drawing a page takes longer than turning the mouse wheel. Do at once what the
/// user did in the meantime.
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
            (
                last @ Command::View(ViewChange::Resize { .. }),
                command @ Command::View(ViewChange::Resize { .. }),
            )
            | (
                last @ Command::View(ViewChange::ScrollTo { .. }),
                command @ Command::View(ViewChange::ScrollTo { .. }),
            )
            | (
                last @ Command::FindLink { .. },
                command @ Command::FindLink { .. },
            ) => {
                *last = command;
            }
            (_, command) => merged.push(command),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_commands_are_merged() {
        let scroll = |x, dy| Command::View(ViewChange::ScrollAt { x, y: 0, dx: 0, dy });
        let resize = |width| Command::View(ViewChange::Resize { width, height: 9 });
        let find = |x| Command::FindLink { x, y: 0 };
        let click = |x| Command::Click { x, y: 0 };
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
    }
}

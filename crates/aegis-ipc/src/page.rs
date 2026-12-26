//! Messages between the browser and the process that renders one page.
//!
//! The process of the page asks for files, and later waits for them one by one.
//! It has no other way to reach the network, and the browser must check
//! everything that it says: after an attack, it is the page that talks.
//!
//! The browser only talks when the page waits, so that neither of them writes
//! while nobody reads. A page that is rendered waits for the browser to say what the
//! user did, that time passed, or that files arrived. It cannot say anything by
//! itself, but its answers tell when it wants to continue.

use std::fmt;

use aegis_core::{FetchRequest, FetchResponse, SiteSettings, Url};
use serde::{Deserialize, Serialize};

use crate::PermissionType;

/// Most bytes that a script can send with one request.
pub const MAX_UPLOAD_BYTES: u64 = 16 * 1024 * 1024;

/// Most bytes of a cookie with its attributes that a script can write.
pub const MAX_COOKIE_TEXT_BYTES: u64 = 16 * 1024;
/// Most bytes of a [`StorageChange`].
pub const MAX_STORAGE_CHANGE_BYTES: u64 = 16 * 1024 * 1024;

/// What the process of the page has to do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderPage {
    /// Address of the document after redirects.
    pub url: Url,
    /// Size of the viewport in CSS pixels.
    pub width: u32,
    pub height: u32,
    /// Grow the image to the height of the document.
    pub full_page: bool,
    /// What the user chose for the site.
    pub settings: SiteSettings,
    /// Permissions the user granted this origin, decided when the page
    /// loaded. Revoking one takes effect on the next load.
    pub granted: Vec<PermissionType>,
}

/// How the user clicked. All but the first open links in another tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClickKind {
    /// With the main button of the mouse.
    #[default]
    Main,
    /// Like that, while the control key was held.
    Control,
    /// With the button in the middle.
    Middle,
}

/// What the user does with a page that is rendered. Everything is in CSS pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewChange {
    Resize {
        width: u32,
        height: u32,
    },
    /// Show this part of the document.
    ScrollTo {
        x: u32,
        y: u32,
    },
    /// Scroll whatever is at a point of the viewport.
    ScrollAt {
        x: u32,
        y: u32,
        dx: i32,
        dy: i32,
    },
    /// Show the element that the part of an address after `#` names.
    ScrollToFragment(String),
    /// The user went back or forward to an address that the same document had.
    Return {
        url: Url,
        x: u32,
        y: u32,
    },
}

/// What a page that is rendered has to do, besides everything that is due.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// Nothing else.
    None,
    View(ViewChange),
    /// The user clicked at a point of the viewport.
    Click {
        x: u32,
        y: u32,
        kind: ClickKind,
    },
    /// The user pressed and released keys, one after another.
    Press(Vec<KeyPress>),
    /// The user typed this text.
    Type(String),
    Paste(String),
    /// Hand over the selected text, and with `cut` remove it.
    Copy {
        cut: bool,
    },
    /// The user selected one of the [`Choices`], by its position.
    Choose(u32),
}

/// Keys that do something other than typing a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Key {
    Enter,
    Tab,
    Space,
    Backspace,
    Delete,
    Escape,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// A letter from `a` to `z`, together with Control or Alt.
    Letter(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPress {
    pub key: Key,
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    /// The user holds the key down.
    pub is_repeated: bool,
}

impl KeyPress {
    /// A key without any others.
    #[must_use]
    pub const fn new(key: Key) -> Self {
        Self {
            key,
            shift: false,
            control: false,
            alt: false,
            is_repeated: false,
        }
    }
}

/// A part of the viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The form control that the user types into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextField {
    pub area: Area,
    pub is_password: bool,
}

/// The options of a list that the user opened. The browser shows them, because they
/// can be larger than the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    pub area: Area,
    pub options: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub is_selected: bool,
    pub is_disabled: bool,
}

/// Where scripts or links of a page lead. The page can name any address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Navigation {
    /// Open an address, `replace` instead of adding it to the history.
    Open {
        url: Url,
        replace: bool,
    },
    /// Open an address in another tab.
    OpenTab {
        url: Url,
    },
    /// The page has another address now, which has the same origin.
    Show {
        url: Url,
        replace: bool,
    },
    Reload,
    /// Go this many steps through the history.
    Go(i32),
    /// Send the content of a form with `POST`, and open the answer.
    Submit {
        url: Url,
        content_type: String,
        body: String,
    },
}

/// What a page wants after it did what it had to do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageWishes {
    /// When to continue, if nothing happens before. `None` means never.
    pub continue_ms: Option<u32>,
    /// When an image that moves shows its next frame. That does not matter while
    /// nobody sees the page.
    pub next_frame_ms: Option<u32>,
    pub navigations: Vec<Navigation>,
    pub text_field: Option<TextField>,
    /// The list that the user opened just now.
    pub choices: Option<Choices>,
    /// The answer to [`Action::Copy`].
    pub copied: Option<String>,
    /// What the page asked for and did not get since the last answer.
    pub refused: Vec<PermissionType>,
}

/// The state of a page that is shown together with its pixels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageView {
    pub title: String,
    /// The part of the document at the top left corner of the viewport.
    pub scroll_x: u32,
    pub scroll_y: u32,
    /// Size of the document.
    pub width: u32,
    pub height: u32,
}

/// Where scripts store data by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StorageArea {
    /// `localStorage`: all pages of an origin share it.
    Local,
    /// `sessionStorage`: the same, but only within a tab, as long as that is open.
    Session,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageChange {
    Set { key: String, value: String },
    Remove { key: String },
    Clear,
}

/// What a page wants to do with a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileKind {
    Script,
    Stylesheet,
    Image,
    /// Scripts can read what modules export, so other servers must agree.
    Module,
    /// A JSON file that a module imports.
    JsonModule,
}

/// Why there is no response. The reason is for the user, not for scripts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadError {
    pub reason: String,
    pub is_tracker: bool,
}

impl LoadError {
    #[must_use]
    pub fn new(reason: impl fmt::Display) -> Self {
        Self {
            reason: reason.to_string(),
            is_tracker: false,
        }
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.reason)
    }
}

/// From the browser to the process of the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserToPage {
    /// The first message. The payload is the document.
    Render(RenderPage),
    /// Let a rendered page continue.
    Continue {
        action: Action,
        /// Time that passed since the last answer.
        elapsed_ms: u32,
        /// Requests that ended since then. The page can wait for them now, without
        /// losing time.
        finished: Vec<u32>,
        /// Permissions the user grants this origin, re-read before the
        /// page continues: revoking one takes effect at the next
        /// interaction, without a reload.
        granted: Vec<PermissionType>,
    },
    /// Ask a rendered page where the link at a point of the viewport leads.
    FindLink {
        x: u32,
        y: u32,
    },
    /// The payload is the file, `url` its address after redirects.
    Loaded {
        url: Url,
    },
    /// The payload is the body; the one in the response is empty.
    Fetched(FetchResponse),
    /// The payload is the text for `document.cookie`.
    Cookies,
    /// The payload are the names and values, as pairs. There is none if the page
    /// has this version already.
    Stored {
        version: u64,
    },
    Failed(LoadError),
}

/// From the process of the page to the browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageToBrowser {
    /// The first message: the sandbox is closed.
    Ready { version: u16 },
    /// Instead of `Ready`: there is no sandbox, for this reason.
    NoSandbox(String),
    /// Start to load a file. The page chooses a number that is not in use.
    Load { id: u32, url: Url, kind: FileKind },
    /// Start a request of a script. The payload is the body; the one in the
    /// request is empty.
    Fetch { id: u32, request: FetchRequest },
    /// The browser answers with the result of the request with this number.
    /// The number is free again afterwards.
    Wait(u32),
    /// Ask for the cookies that scripts can read.
    ReadCookies,
    /// The payload is a cookie that a script wrote. There is no answer.
    WriteCookie,
    /// Ask for everything in an area, unless `version` is the current one.
    ReadStorage {
        area: StorageArea,
        version: Option<u64>,
    },
    /// The payload is a [`StorageChange`]. There is no answer. Each change adds one
    /// to the version.
    ChangeStorage(StorageArea),
    /// Output of scripts.
    Console(String),
    /// A problem that did not prevent rendering.
    Warning(String),
    /// The answer to `Render` and `Continue`. The payload are the pixels, four
    /// bytes (RGBA) each.
    Rendered {
        width: u32,
        height: u32,
        view: PageView,
        wishes: PageWishes,
    },
    /// The answer to `Continue` if only these pixels are other ones, because an image
    /// moves. The payload is like that of `Rendered`.
    Moved {
        left: u32,
        top: u32,
        width: u32,
        height: u32,
        wishes: PageWishes,
    },
    /// The answer to `Continue` if the page still looks the same.
    Unchanged(PageWishes),
    /// The answer to `FindLink`. The address can have any scheme.
    Link(Option<Url>),
    /// Instead of `Rendered`. The page is of no use anymore.
    Failed(String),
}

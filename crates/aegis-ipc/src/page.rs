//! Messages between the browser and the process that renders one page.
//!
//! The process of the page asks, and waits for the answer before it asks again.
//! It has no other way to reach the network, and the browser must check
//! everything that it says: after an attack, it is the page that talks.

use std::fmt;

use aegis_core::{FetchRequest, FetchResponse, Url};
use serde::{Deserialize, Serialize};

/// Most bytes that a script can send with one request.
pub const MAX_UPLOAD_BYTES: u64 = 16 * 1024 * 1024;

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
}

/// Files that a page can use from everywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubresourceKind {
    Script,
    Stylesheet,
    Image,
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
    /// The only message that is not an answer. The payload is the document.
    Render(RenderPage),
    /// The payload is the file, `url` its address after redirects.
    Loaded {
        url: Url,
    },
    /// The payload is the body; the one in the response is empty.
    Fetched(FetchResponse),
    Failed(LoadError),
}

/// From the process of the page to the browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageToBrowser {
    /// The first message: the sandbox is closed.
    Ready {
        version: u16,
    },
    /// Instead of `Ready`: there is no sandbox, for this reason.
    NoSandbox(String),
    Load {
        url: Url,
        kind: SubresourceKind,
    },
    LoadModule {
        url: Url,
        is_json: bool,
    },
    /// The payload is the body; the one in the request is empty.
    Fetch(FetchRequest),
    /// Output of scripts. Has no answer.
    Console(String),
    /// A problem that did not prevent rendering. Has no answer.
    Warning(String),
    /// The payload are the pixels, four bytes (RGBA) each. The last message.
    Rendered {
        width: u32,
        height: u32,
    },
    /// Instead of `Rendered`.
    Failed(String),
}

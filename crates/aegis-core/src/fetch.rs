//! Requests that scripts make, and what they may see of the responses.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::CredentialMode;

/// What happens when a request goes to another origin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FetchMode {
    /// The other origin must agree.
    #[default]
    Cors,
    /// The request is sent, but the script learns nothing about the response.
    NoCors,
    /// The request fails.
    SameOrigin,
}

/// What happens when a server answers with a redirect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RedirectMode {
    #[default]
    Follow,
    Error,
    /// The script learns that there was a redirect, but not where to.
    Manual,
}

/// A request as a script asked for it. Nothing in it can be trusted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchRequest {
    pub url: Url,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub mode: FetchMode,
    pub credentials: CredentialMode,
    pub redirect: RedirectMode,
}

/// How much of a response a script may see.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResponseKind {
    /// From the origin of the page.
    Basic,
    /// From an origin that agreed.
    Cors,
    /// Nothing at all.
    Opaque,
    /// Only that there was a redirect.
    OpaqueRedirect,
}

/// A response without the parts that the script must not see.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchResponse {
    pub kind: ResponseKind,
    /// The address after all redirects, unless it is hidden.
    pub url: Option<Url>,
    pub is_redirected: bool,
    /// Zero if it is hidden.
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

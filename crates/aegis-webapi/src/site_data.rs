//! Cookies and the data that scripts store. The host keeps both.

pub use aegis_ipc::page::{StorageArea, StorageChange};

/// What a site can store with the help of the host.
pub trait SiteData {
    /// Whether the user lets the site keep data. Otherwise there are no cookies, and
    /// the storage ends with the page.
    fn keeps_data(&self) -> bool {
        true
    }

    /// The cookies that scripts can read, in the form of `document.cookie`.
    fn cookies(&mut self) -> String;

    /// A script wrote this cookie. The host decides whether it accepts it.
    fn set_cookie(&mut self, text: String);

    /// All names and values in an area. `None` if nobody changed them since the
    /// last call, other than with [`Self::change_storage`].
    fn stored(&mut self, area: StorageArea) -> Option<Vec<(String, String)>>;

    fn change_storage(&mut self, area: StorageArea, change: StorageChange);
}

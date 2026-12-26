use serde::{Deserialize, Serialize};

/// What the user chose for one site. The pages of a site cannot change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SiteSettings {
    /// Whether scripts run.
    pub scripts: bool,
    /// Whether the site can keep cookies and other data.
    pub cookies: bool,
    /// Whether requests of its pages to known trackers, and requests
    /// matching the filter list, are blocked. One switch for both: it is
    /// the per-site escape hatch when blocking breaks the site.
    pub blocks_trackers: bool,
}

/// What applies to sites for which the user did not choose anything.
impl Default for SiteSettings {
    fn default() -> Self {
        Self {
            scripts: true,
            cookies: true,
            blocks_trackers: true,
        }
    }
}

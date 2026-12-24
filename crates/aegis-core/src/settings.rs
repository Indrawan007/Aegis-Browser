use serde::{Deserialize, Serialize};

/// What the user chose for one site. The pages of a site cannot change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SiteSettings {
    /// Whether scripts run.
    pub scripts: bool,
    /// Whether the site can keep cookies and other data.
    pub cookies: bool,
    /// Whether requests of its pages to known trackers are blocked.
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

use aegis_core::{RendererId, Site, SiteInstanceId, UnixMillis};
use serde::{Deserialize, Serialize};

/// A set of explicit, browser-issued capabilities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CapabilitySet(u32);

impl CapabilitySet {
    pub const NONE: Self = Self(0);
    pub const RESOURCE_LOAD: Self = Self(1 << 0);
    pub const STORAGE: Self = Self(1 << 1);
    pub const CLIPBOARD_READ: Self = Self(1 << 2);
    pub const CLIPBOARD_WRITE: Self = Self(1 << 3);
    pub const NOTIFICATIONS: Self = Self(1 << 4);

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub const fn contains(self, required: Self) -> bool {
        !required.is_empty() && (self.0 & required.0) == required.0
    }

    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }
}

/// Capability grant bound to one renderer and one site instance.
///
/// The browser process is the only issuer. Renderers present an opaque
/// capability through IPC; the browser validates identity, site binding, and
/// expiry before performing the operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RendererCapability {
    pub renderer_id: RendererId,
    pub site_instance: SiteInstanceId,
    pub site: Site,
    pub grants: CapabilitySet,
    pub expires_at: UnixMillis,
}

impl RendererCapability {
    #[must_use]
    pub fn is_active_at(&self, now: UnixMillis) -> bool {
        !self.expires_at.is_expired_at(now)
    }

    #[must_use]
    pub fn allows(&self, capability: CapabilitySet, now: UnixMillis) -> bool {
        self.is_active_at(now) && self.grants.contains(capability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capability(grants: CapabilitySet) -> RendererCapability {
        RendererCapability {
            renderer_id: RendererId::new(1),
            site_instance: SiteInstanceId::new(2),
            site: Site::parse("https://example.com").expect("valid site"),
            grants,
            expires_at: UnixMillis(10_000),
        }
    }

    #[test]
    fn capability_set_requires_all_requested_bits() {
        let grants = CapabilitySet::RESOURCE_LOAD.union(CapabilitySet::STORAGE);

        assert!(grants.contains(CapabilitySet::RESOURCE_LOAD));
        assert!(grants.contains(CapabilitySet::STORAGE));
        assert!(!grants.contains(CapabilitySet::NOTIFICATIONS));
        assert!(!grants.contains(CapabilitySet::NONE));
    }

    #[test]
    fn expired_grant_allows_nothing() {
        let grant = capability(CapabilitySet::RESOURCE_LOAD);

        assert!(grant.allows(CapabilitySet::RESOURCE_LOAD, UnixMillis(9_999)));
        assert!(!grant.allows(CapabilitySet::RESOURCE_LOAD, UnixMillis(10_000)));
    }
}

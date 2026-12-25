use serde::{Deserialize, Serialize};

/// Resource bounds enforced at process boundaries.
///
/// Only limits that are actually enforced belong here. Today that is the
/// renderer address-space cap, which [`crate::LinuxSandbox`] applies as
/// `RLIMIT_AS` and refuses to run without. Bounds that nothing enforces yet
/// must not be added: a declared limit that is never applied reads as a
/// protection that does not exist. Other boundaries enforce their own
/// constants until they are wired through this type (the IPC frame cap in
/// `aegis-ipc`, the loader budgets in `aegis-page`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceLimits {
    /// Maximum address space (`RLIMIT_AS`, in bytes) of a sandboxed
    /// renderer process. Beyond this the renderer ends.
    pub max_address_space_bytes: u64,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_address_space_bytes: 4 * 1024 * 1024 * 1024,
        }
    }
}

impl ResourceLimits {
    /// Returns false if any hard limit is zero, which would disable a guard.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.max_address_space_bytes > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_non_zero_and_valid() {
        let limits = ResourceLimits::default();

        assert!(limits.is_valid());
        assert_eq!(limits.max_address_space_bytes, 4 * 1024 * 1024 * 1024);
    }

    #[test]
    fn zero_limits_are_invalid() {
        let limits = ResourceLimits {
            max_address_space_bytes: 0,
        };

        assert!(!limits.is_valid());
    }
}

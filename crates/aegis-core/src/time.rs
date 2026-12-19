use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Milliseconds since the Unix epoch.
///
/// Wall-clock time is used only for serializable authorization deadlines.
/// Monotonic deadlines for local scheduling should use `std::time::Instant`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct UnixMillis(pub u64);

impl UnixMillis {
    #[must_use]
    pub fn now() -> Self {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis());
        Self(u64::try_from(millis).unwrap_or(u64::MAX))
    }

    #[must_use]
    pub const fn saturating_add_secs(self, seconds: u64) -> Self {
        Self(self.0.saturating_add(seconds.saturating_mul(1_000)))
    }

    #[must_use]
    pub const fn is_expired_at(self, now: Self) -> bool {
        now.0 >= self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_arithmetic_saturates() {
        let start = UnixMillis(1_000);
        assert_eq!(start.saturating_add_secs(2), UnixMillis(3_000));
        assert!(UnixMillis(1_000).is_expired_at(UnixMillis(1_000)));
        assert!(!UnixMillis(1_001).is_expired_at(UnixMillis(1_000)));
    }
}

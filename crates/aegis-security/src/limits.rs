use serde::{Deserialize, Serialize};

/// Default resource bounds applied at process and IPC boundaries.
///
/// Values are starting points for validation and benchmarking, not performance
/// claims. Platform enforcement (cgroups, job objects, rlimits) is layered on
/// top of these application-level limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceLimits {
    pub max_ipc_frame_bytes: u64,
    pub max_dom_nodes: u64,
    pub max_renderers: u32,
    pub max_tabs: u32,
    pub max_js_execution_ms: u64,
    pub max_image_dimension: u32,
    pub max_response_body_bytes: u64,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_ipc_frame_bytes: 1024 * 1024,
            max_dom_nodes: 500_000,
            max_renderers: 16,
            max_tabs: 64,
            max_js_execution_ms: 5_000,
            max_image_dimension: 16_384,
            max_response_body_bytes: 16 * 1024 * 1024,
        }
    }
}

impl ResourceLimits {
    /// Returns false if any hard limit is zero, which would disable a guard.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.max_ipc_frame_bytes > 0
            && self.max_dom_nodes > 0
            && self.max_renderers > 0
            && self.max_tabs > 0
            && self.max_js_execution_ms > 0
            && self.max_image_dimension > 0
            && self.max_response_body_bytes > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_non_zero_and_valid() {
        let limits = ResourceLimits::default();

        assert!(limits.is_valid());
        assert_eq!(limits.max_ipc_frame_bytes, 1024 * 1024);
    }

    #[test]
    fn zero_limits_are_invalid() {
        let limits = ResourceLimits {
            max_tabs: 0,
            ..ResourceLimits::default()
        };

        assert!(!limits.is_valid());
    }
}

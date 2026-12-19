use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The kind of sandbox profile required for a child process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SandboxProfile {
    Renderer,
    Network,
    Gpu,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SandboxError {
    #[error("sandbox profile {profile:?} is not supported on this platform")]
    Unsupported { profile: SandboxProfile },

    #[error("sandbox setup failed for {profile:?}: {reason}")]
    SetupFailed {
        profile: SandboxProfile,
        reason: String,
    },
}

/// Platform sandbox boundary.
///
/// Implementations live in platform-specific modules and must never report
/// success if the intended restrictions were not actually applied.
pub trait SandboxEnforcer {
    fn apply(&self, profile: SandboxProfile) -> Result<(), SandboxError>;
}

/// Placeholder used until platform sandboxes are implemented.
///
/// Applying any profile fails, so callers stay fail-closed by default.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnsupportedSandbox;

impl SandboxEnforcer for UnsupportedSandbox {
    fn apply(&self, profile: SandboxProfile) -> Result<(), SandboxError> {
        Err(SandboxError::Unsupported { profile })
    }
}

/// Apply a sandbox profile and propagate failure so the caller can refuse to
/// load untrusted content.
pub fn fail_closed_if_unavailable(
    enforcer: &impl SandboxEnforcer,
    profile: SandboxProfile,
) -> Result<(), SandboxError> {
    enforcer.apply(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AcceptingSandbox;

    impl SandboxEnforcer for AcceptingSandbox {
        fn apply(&self, _profile: SandboxProfile) -> Result<(), SandboxError> {
            Ok(())
        }
    }

    #[test]
    fn unsupported_sandbox_fails_closed() {
        let result = fail_closed_if_unavailable(&UnsupportedSandbox, SandboxProfile::Renderer);

        assert_eq!(
            result,
            Err(SandboxError::Unsupported {
                profile: SandboxProfile::Renderer
            })
        );
    }

    #[test]
    fn available_sandbox_passes_through() {
        let result = fail_closed_if_unavailable(&AcceptingSandbox, SandboxProfile::Network);
        assert!(result.is_ok());
    }
}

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
    #[error("there is no sandbox profile {profile:?} yet")]
    Unsupported { profile: SandboxProfile },

    #[error("sandbox setup failed for {profile:?}: {reason}")]
    SetupFailed {
        profile: SandboxProfile,
        reason: String,
    },
}

/// Platform sandbox boundary.
///
/// Implementations must never report success if the intended restrictions were
/// not actually applied. A process whose sandbox failed must not touch content of
/// the web.
pub trait SandboxEnforcer {
    fn apply(&self, profile: SandboxProfile) -> Result<(), SandboxError>;
}

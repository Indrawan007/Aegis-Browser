#![deny(unsafe_code)]
//! Security contracts for Aegis.
//!
//! This crate owns capability grants, resource-limit configuration, and the
//! platform sandbox boundary. It must not depend on DOM, network, storage, or
//! UI crates. Real OS sandbox implementations are introduced behind
//! [`sandbox::SandboxEnforcer`] and must fail closed when unavailable.

pub mod capability;
pub mod limits;
pub mod sandbox;

pub use capability::{CapabilitySet, RendererCapability};
pub use limits::ResourceLimits;
pub use sandbox::{
    SandboxEnforcer, SandboxError, SandboxProfile, UnsupportedSandbox, fail_closed_if_unavailable,
};

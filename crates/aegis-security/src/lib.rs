#![deny(unsafe_code)]
//! Security contracts for Aegis.
//!
//! This crate owns capability grants, resource-limit configuration, and the
//! platform sandbox boundary. It must not depend on DOM, network, storage, or
//! UI crates. The sandbox is behind [`sandbox::SandboxEnforcer`] and must fail
//! closed when unavailable.

pub mod capability;
pub mod limits;
mod linux;
pub mod sandbox;

pub use capability::{CapabilitySet, RendererCapability};
pub use limits::ResourceLimits;
pub use linux::LinuxSandbox;
pub use sandbox::{SandboxEnforcer, SandboxError, SandboxProfile};

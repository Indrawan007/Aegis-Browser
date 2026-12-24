#![forbid(unsafe_code)]
//! Boa-backed JavaScript runtime wrapper for Aegis.
//!
//! This crate isolates the external JavaScript engine behind a small,
//! DOM-agnostic API. It provides script evaluation, resource limits, retained
//! callback handles, and safe host functions. It does not know about the DOM,
//! Web APIs, networking, storage, or privileged browser interfaces; those are
//! provided by `aegis-webapi` and host orchestration.
//!
//! Script exceptions and runtime-limit violations are returned as
//! [`JsError`] values rather than panicking.

mod error;
mod host;
mod jobs;
mod modules;
mod runtime;

pub use error::JsError;
pub use host::{FunctionId, HostFn, HostValue};
pub use modules::{ModuleHost, ModuleSource};
pub use runtime::{JsEvaluation, JsLimits, JsModule, JsRuntime};

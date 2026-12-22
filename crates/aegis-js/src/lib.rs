#![forbid(unsafe_code)]
//! Boa-backed JavaScript runtime wrapper for Aegis.
//!
//! This crate isolates the external JavaScript engine behind a small,
//! DOM-agnostic API. It provides script evaluation, resource limits, retained
//! callback handles, and a safe host-function/host-object bridge. It does not
//! know about the DOM, Web APIs, networking, storage, or privileged browser
//! interfaces; those are provided by `aegis-webapi` and host orchestration.
//!
//! Script exceptions and runtime-limit violations are returned as
//! [`JsError`] values rather than panicking. The wrapper contains no unsafe
//! code; Boa native closures only capture integer tokens resolved through a
//! thread-local host registry.

mod error;
mod host;
mod runtime;

pub use error::JsError;
pub use host::{
    FunctionId, HostFn, HostGetter, HostMethod, HostObjectRef, HostObjectType, HostProperty,
    HostSetter, HostValue,
};
pub use runtime::{HostCall, JsConfig, JsEvaluation, JsLimits, JsRuntime, host_method};

#![forbid(unsafe_code)]
//! Typed, bounded IPC contracts for Aegis processes.
//!
//! Processes are launched from the same build, so the protocol is versioned
//! with a handshake rather than promising cross-version compatibility. Frame
//! decoding is bounded by [`codec::MAX_FRAME_BYTES`] before any allocation of
//! the payload.

pub mod channel;
pub mod codec;
pub mod message;
pub mod page;

pub use channel::Channel;
pub use codec::{
    MAX_FRAME_BYTES, decode_frame, decode_payload, encode_frame, encode_payload,
    validate_frame_envelope,
};
pub use message::{
    BeginFrame, BrowserToRenderer, CommitNavigation, CompositorFrameMeta, ConsoleLevel,
    ConsoleMessage, IpcError, PROTOCOL_VERSION, PermissionRequest, PermissionState, PermissionType,
    ProcessKind, ProtocolHello, RendererToBrowser, ResourceRequest, StorageOp, StorageRequest,
};

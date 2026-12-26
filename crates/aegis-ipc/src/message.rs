use aegis_core::{
    CompositorFrameId, FrameId, NavigationId, Origin, RendererId, RequestId, RequestMethod,
    ResourceType, Site, SiteInstanceId, UnixMillis, Url,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Version of the IPC contract. Processes from the same build must match.
pub const PROTOCOL_VERSION: u16 = 3;

/// Errors produced while framing, encoding, or validating IPC messages.
#[derive(Debug, Error)]
pub enum IpcError {
    #[error("frame exceeds maximum size: {actual} > {max}")]
    FrameTooLarge { actual: usize, max: usize },

    #[error("truncated frame")]
    Truncated,

    #[error("invalid frame length: declared {declared} bytes, got {actual} bytes")]
    InvalidLength { declared: usize, actual: usize },

    #[error("codec error: {0}")]
    Codec(#[from] postcard::Error),

    #[error("payload exceeds maximum size: {actual} > {max}")]
    PayloadTooLarge { actual: u64, max: u64 },

    /// The other process ended or closed its side.
    #[error("connection lost: {0}")]
    Closed(#[from] std::io::Error),

    #[error("invalid protocol hello: {reason}")]
    InvalidHello { reason: &'static str },
}

/// Which process is on the other side of an IPC channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProcessKind {
    Browser,
    Renderer,
    Network,
    Gpu,
}

/// First message on every channel. It binds the sender identity and version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolHello {
    pub version: u16,
    pub process: ProcessKind,
    pub renderer_id: Option<RendererId>,
    pub site_instance: Option<SiteInstanceId>,
}

impl ProtocolHello {
    #[must_use]
    pub fn is_compatible(&self) -> bool {
        self.version == PROTOCOL_VERSION
    }

    /// Validate version and the identity required for renderer channels.
    pub fn validate(&self) -> Result<(), IpcError> {
        if !self.is_compatible() {
            return Err(IpcError::InvalidHello {
                reason: "unsupported protocol version",
            });
        }
        if self.process == ProcessKind::Renderer
            && (self.renderer_id.is_none() || self.site_instance.is_none())
        {
            return Err(IpcError::InvalidHello {
                reason: "renderer hello requires renderer_id and site_instance",
            });
        }
        Ok(())
    }
}

/// Browser instructs a renderer to commit a navigation into a new document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitNavigation {
    pub navigation_id: NavigationId,
    pub url: Url,
    pub origin: Origin,
    pub site: Site,
    pub response_headers: Vec<(String, String)>,
}

/// Renderer asks the browser to load a resource or fetch a URL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceRequest {
    pub frame_id: FrameId,
    pub url: Url,
    pub method: RequestMethod,
    pub resource_type: ResourceType,
    pub is_user_initiated: bool,
}

/// Renderer-originated persistent storage operations.
///
/// The browser never trusts `frame_id` as an origin claim: it resolves the
/// frame to its committed origin/site before choosing a partition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageOp {
    GetLocalStorage {
        frame_id: FrameId,
        key: String,
    },
    SetLocalStorage {
        frame_id: FrameId,
        key: String,
        value: Vec<u8>,
    },
    RemoveLocalStorage {
        frame_id: FrameId,
        key: String,
    },
    GetCookies {
        frame_id: FrameId,
        url: Url,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageRequest {
    pub request_id: RequestId,
    pub op: StorageOp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionType {
    Camera,
    Microphone,
    Geolocation,
    Notifications,
    ClipboardRead,
    ClipboardWrite,
}

impl PermissionType {
    /// Every permission a page can ask for.
    pub const ALL: [Self; 6] = [
        Self::Camera,
        Self::Microphone,
        Self::Geolocation,
        Self::Notifications,
        Self::ClipboardRead,
        Self::ClipboardWrite,
    ];

    /// The name pages and the storage layer use for this permission.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Geolocation => "geolocation",
            Self::Notifications => "notifications",
            Self::ClipboardRead => "clipboard-read",
            Self::ClipboardWrite => "clipboard-write",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionState {
    Ask,
    Granted,
    Denied,
}

impl PermissionState {
    /// The name the storage layer uses for this state.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Granted => "granted",
            Self::Denied => "denied",
        }
    }

    /// The state a stored name stands for. Unknown names count as
    /// undecided, so a future or corrupt value never grants anything.
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        match name {
            "granted" => Self::Granted,
            "denied" => Self::Denied,
            _ => Self::Ask,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub frame_id: FrameId,
    pub permission: PermissionType,
    pub user_gesture: bool,
}

/// Renderer presents a frame for GPU rasterization and browser composition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompositorFrameMeta {
    pub frame_id: CompositorFrameId,
    pub width: u32,
    pub height: u32,
    pub layer_count: u32,
    pub shared_memory_id: u64,
    pub byte_len: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConsoleLevel {
    Debug,
    Log,
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleMessage {
    pub level: ConsoleLevel,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeginFrame {
    pub frame_id: CompositorFrameId,
    pub deadline: UnixMillis,
}

/// Messages from the browser process to a renderer process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserToRenderer {
    CommitNavigation(CommitNavigation),
    ResourceChunk {
        request_id: RequestId,
        data: Vec<u8>,
        end: bool,
    },
    PermissionChanged {
        permission: PermissionType,
        state: PermissionState,
    },
    BeginFrame(BeginFrame),
    Shutdown,
}

/// Messages from a renderer process to the browser process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RendererToBrowser {
    RequestResource(ResourceRequest),
    StorageOp(StorageRequest),
    RequestPermission(PermissionRequest),
    CommitFrame(CompositorFrameMeta),
    ConsoleMessage(ConsoleMessage),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_requires_identity_for_renderer() {
        let hello = ProtocolHello {
            version: PROTOCOL_VERSION,
            process: ProcessKind::Renderer,
            renderer_id: None,
            site_instance: None,
        };

        assert!(matches!(
            hello.validate(),
            Err(IpcError::InvalidHello { .. })
        ));
    }

    #[test]
    fn hello_rejects_unknown_version() {
        let hello = ProtocolHello {
            version: PROTOCOL_VERSION + 1,
            process: ProcessKind::Network,
            renderer_id: None,
            site_instance: None,
        };

        assert!(!hello.is_compatible());
        assert!(matches!(
            hello.validate(),
            Err(IpcError::InvalidHello { .. })
        ));
    }
}

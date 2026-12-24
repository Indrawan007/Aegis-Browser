#![forbid(unsafe_code)]
//! Shared domain types and contracts for Aegis.
//!
//! This crate must not depend on any other Aegis crate. It contains the
//! vocabulary shared by the browser, renderer, network, storage, privacy, and
//! security layers: identities, sites, origins, storage partitions, policy
//! decisions, and basic geometry.

pub mod error;
pub mod fetch;
pub mod geometry;
pub mod id;
pub mod origin;
pub mod partition;
pub mod policy;
pub mod settings;
pub mod site;
pub mod time;

pub use error::CoreError;
pub use fetch::{FetchMode, FetchRequest, FetchResponse, RedirectMode, ResponseKind};
pub use geometry::{Point, Rect, Size};
pub use id::{
    CompositorFrameId, FrameId, NavigationId, RendererId, RequestId, SiteInstanceId, StorageHandle,
};
pub use origin::Origin;
pub use partition::{CachePartitionKey, StoragePartitionKey};
pub use policy::{
    BlockReason, CredentialMode, HeaderPolicy, ModifiedRequest, PolicyDecision, ReferrerPolicy,
    RequestAuthorization, RequestContext, RequestMethod, ResourceType,
};
pub use settings::SiteSettings;
pub use site::{Site, is_public_suffix};
pub use time::UnixMillis;
pub use url::Url;

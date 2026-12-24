#![forbid(unsafe_code)]
//! Arena-backed DOM for Aegis.
//!
//! The DOM is a tree of nodes stored in a single generational arena. Nodes are
//! addressed by [`NodeId`] handles; a handle becomes permanently invalid when
//! its slot is reused for a different node. The [`Document`] is intentionally
//! thread-affine (`!Send`, `!Sync`): all access happens on the renderer main
//! thread.
//!
//! Mutation APIs maintain parent/child links and mark [`DirtyFlags`] so that
//! style, layout, and paint can be invalidated incrementally. Event listeners
//! and capture/bubble dispatch are provided by [`Event`] and the listener
//! methods on [`Document`].

mod controls;
mod dirty;
mod document;
mod error;
mod event;
mod events;
mod id;
mod node;

pub use controls::{ControlKind, Focus, TextSelection};
pub use dirty::DirtyFlags;
pub use document::{Ancestors, Descendants, Document, DocumentLifecycle};
pub use error::DomError;
pub use event::{AddEventListenerOptions, Event, EventListener, EventPhase};
pub use id::NodeId;
pub use node::{Attribute, DoctypeData, ElementData, Node, NodeKind};

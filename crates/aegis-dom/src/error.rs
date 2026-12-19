use thiserror::Error;

use crate::{DocumentLifecycle, NodeId};

/// Errors produced by DOM operations.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum DomError {
    #[error("node {0} does not exist or has been removed")]
    NotFound(NodeId),

    #[error("node {node} is not a {expected}")]
    WrongNodeType {
        node: NodeId,
        expected: &'static str,
    },

    #[error("invalid name: {0:?}")]
    InvalidName(String),

    #[error("node {node} is not a child of {parent}")]
    NotAChild { node: NodeId, parent: NodeId },

    #[error("invalid tree operation: {0}")]
    HierarchyRequest(&'static str),

    #[error("invalid document lifecycle transition: {from:?} -> {to:?}")]
    InvalidLifecycleTransition {
        from: DocumentLifecycle,
        to: DocumentLifecycle,
    },

    #[error("document invariant violated: {0}")]
    InvariantViolation(String),
}

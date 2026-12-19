use crate::NodeId;

/// Data of a `<!DOCTYPE>` node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoctypeData {
    pub name: String,
    pub public_id: String,
    pub system_id: String,
}

/// A single element attribute.
///
/// Attribute names are stored in ASCII lowercase. Values are stored verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub value: String,
}

impl Attribute {
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

/// Data specific to an element node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementData {
    pub(crate) name: String,
    pub(crate) attributes: Vec<Attribute>,
}

impl ElementData {
    /// ASCII-lowercased local name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Attributes in insertion order. Names are unique and ASCII lowercase.
    #[must_use]
    pub fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }

    /// Look up an attribute by case-insensitive name.
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| attribute.name.eq_ignore_ascii_case(name))
            .map(|attribute| attribute.value.as_str())
    }
}

/// The payload of a DOM node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    Doctype(DoctypeData),
    Element(ElementData),
    Text(String),
    Comment(String),
}

impl NodeKind {
    #[must_use]
    pub const fn is_element(&self) -> bool {
        matches!(self, Self::Element(_))
    }

    #[must_use]
    pub const fn is_text(&self) -> bool {
        matches!(self, Self::Text(_))
    }

    #[must_use]
    pub const fn is_document(&self) -> bool {
        matches!(self, Self::Document)
    }
}

/// A node stored in the [`crate::Document`] arena.
///
/// Links are read-only from outside the crate; all mutation goes through
/// `Document` methods so that invariants and dirty flags can be maintained.
#[derive(Debug)]
pub struct Node {
    pub(crate) id: NodeId,
    pub(crate) kind: NodeKind,
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: Vec<NodeId>,
    pub(crate) listeners: Vec<crate::event::ListenerEntry>,
}

impl Node {
    pub(crate) fn new(id: NodeId, kind: NodeKind) -> Self {
        Self {
            id,
            kind,
            parent: None,
            children: Vec::new(),
            listeners: Vec::new(),
        }
    }

    #[must_use]
    pub const fn id(&self) -> NodeId {
        self.id
    }

    #[must_use]
    pub const fn kind(&self) -> &NodeKind {
        &self.kind
    }

    /// Parent node, or `None` for the document root and detached nodes.
    #[must_use]
    pub const fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    #[must_use]
    pub fn children(&self) -> &[NodeId] {
        &self.children
    }

    #[must_use]
    pub fn first_child(&self) -> Option<NodeId> {
        self.children.first().copied()
    }

    #[must_use]
    pub fn last_child(&self) -> Option<NodeId> {
        self.children.last().copied()
    }

    #[must_use]
    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    #[must_use]
    pub const fn is_element(&self) -> bool {
        self.kind.is_element()
    }
}

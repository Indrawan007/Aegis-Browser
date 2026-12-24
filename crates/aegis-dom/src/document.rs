use std::collections::HashMap;
use std::marker::PhantomData;
use std::rc::Rc;

use crate::controls::{ControlState, Focus};
use crate::dirty::DirtyFlags;
use crate::error::DomError;
use crate::id::NodeId;
use crate::node::{Attribute, DoctypeData, ElementData, Node, NodeKind};

/// Loading state of a document.
///
/// Transitions are strictly ordered: `Loading -> Interactive -> Complete`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DocumentLifecycle {
    Loading,
    Interactive,
    Complete,
}

/// An owned DOM tree backed by a generational arena.
///
/// A `Document` is thread-affine: the `PhantomData<Rc<()>>` field makes it
/// neither `Send` nor `Sync`, so it cannot accidentally cross threads.
#[derive(Debug)]
pub struct Document {
    slots: Vec<Slot>,
    free: Vec<u32>,
    root: NodeId,
    lifecycle: DocumentLifecycle,
    dirty: DirtyFlags,
    pub(crate) next_listener_id: u64,
    pub(crate) controls: HashMap<NodeId, ControlState>,
    pub(crate) focus: Option<Focus>,
    _not_send: PhantomData<Rc<()>>,
}

#[derive(Debug)]
struct Slot {
    generation: u32,
    node: Option<Node>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// Create a document with a single root document node.
    #[must_use]
    pub fn new() -> Self {
        let root = NodeId::new(0, 1);
        Self {
            slots: vec![Slot {
                generation: 1,
                node: Some(Node::new(root, NodeKind::Document)),
            }],
            free: Vec::new(),
            root,
            lifecycle: DocumentLifecycle::Loading,
            dirty: DirtyFlags::CLEAN,
            next_listener_id: 1,
            controls: HashMap::new(),
            focus: None,
            _not_send: PhantomData,
        }
    }

    /// Id of the root document node.
    #[must_use]
    pub const fn root(&self) -> NodeId {
        self.root
    }

    /// Number of live nodes in the arena.
    #[must_use]
    pub fn live_node_count(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    /// Number of slots allocated in the arena, including reusable free slots.
    #[must_use]
    pub fn arena_len(&self) -> usize {
        self.slots.len()
    }

    /// Borrow a node, failing if the handle is stale or invalid.
    pub fn node(&self, id: NodeId) -> Result<&Node, DomError> {
        let slot = self
            .slots
            .get(id.index as usize)
            .ok_or(DomError::NotFound(id))?;
        if slot.generation != id.generation {
            return Err(DomError::NotFound(id));
        }
        slot.node.as_ref().ok_or(DomError::NotFound(id))
    }

    pub(crate) fn node_mut(&mut self, id: NodeId) -> Result<&mut Node, DomError> {
        let slot = self
            .slots
            .get_mut(id.index as usize)
            .ok_or(DomError::NotFound(id))?;
        if slot.generation != id.generation {
            return Err(DomError::NotFound(id));
        }
        slot.node.as_mut().ok_or(DomError::NotFound(id))
    }

    fn alloc(&mut self, kind: NodeKind) -> NodeId {
        let index = if let Some(index) = self.free.pop() {
            index
        } else {
            let index = u32::try_from(self.slots.len()).expect("DOM arena exceeds u32::MAX slots");
            self.slots.push(Slot {
                generation: 0,
                node: None,
            });
            index
        };
        let slot = &mut self.slots[index as usize];
        let next = slot.generation.wrapping_add(1);
        slot.generation = if next == 0 { 1 } else { next };
        let id = NodeId::new(index, slot.generation);
        slot.node = Some(Node::new(id, kind));
        id
    }

    // ---------------------------------------------------------------- creation

    /// Create a detached element node. The name is ASCII-lowercased.
    pub fn create_element(&mut self, name: &str) -> Result<NodeId, DomError> {
        let name = normalize_element_name(name)?;
        Ok(self.alloc(NodeKind::Element(ElementData {
            name,
            attributes: Vec::new(),
        })))
    }

    /// Create a detached text node.
    #[must_use]
    pub fn create_text(&mut self, data: impl Into<String>) -> NodeId {
        self.alloc(NodeKind::Text(data.into()))
    }

    /// Create a detached comment node.
    #[must_use]
    pub fn create_comment(&mut self, data: impl Into<String>) -> NodeId {
        self.alloc(NodeKind::Comment(data.into()))
    }

    /// Create a detached doctype node.
    #[must_use]
    pub fn create_doctype(&mut self, data: DoctypeData) -> NodeId {
        self.alloc(NodeKind::Doctype(data))
    }

    // ---------------------------------------------------------------- tree mutation

    /// Append `child` as the last child of `parent`.
    ///
    /// If `child` already has a parent it is moved. Returns the inserted node.
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) -> Result<NodeId, DomError> {
        self.insert_before(parent, child, None)
    }

    /// Insert `child` into `parent` before `reference`, or append if `None`.
    ///
    /// The operation fails without modifying the tree if it would create a
    /// cycle or violate document/element child constraints.
    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: Option<NodeId>,
    ) -> Result<NodeId, DomError> {
        self.node(parent)?;
        self.node(child)?;
        if let Some(reference) = reference {
            let reference_node = self.node(reference)?;
            if reference_node.parent != Some(parent) {
                return Err(DomError::NotAChild {
                    node: reference,
                    parent,
                });
            }
            if reference == child {
                return Ok(child);
            }
        }

        self.validate_insertion(parent, child, reference)?;

        if let Some(old_parent) = self.node(child)?.parent {
            self.detach_from_parent(old_parent, child)?;
        }

        let index = match reference {
            Some(reference) => {
                let parent_node = self.node(parent)?;
                parent_node
                    .children
                    .iter()
                    .position(|&candidate| candidate == reference)
                    .ok_or(DomError::NotAChild {
                        node: reference,
                        parent,
                    })?
            }
            None => self.node(parent)?.children.len(),
        };

        self.node_mut(parent)?.children.insert(index, child);
        self.node_mut(child)?.parent = Some(parent);
        self.mark_changed(parent);
        Ok(child)
    }

    /// Detach `child` from `parent`. The child subtree stays alive and can be
    /// reinserted; use [`Document::destroy_subtree`] to reclaim it.
    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> Result<NodeId, DomError> {
        let node = self.node(child)?;
        if node.parent != Some(parent) {
            return Err(DomError::NotAChild {
                node: child,
                parent,
            });
        }
        self.detach_from_parent(parent, child)?;
        Ok(child)
    }

    /// Append `text` to `parent`, merging with a trailing text node when
    /// possible so adjacent text is normalized to a single node.
    pub fn append_text(&mut self, parent: NodeId, text: &str) -> Result<NodeId, DomError> {
        if let Some(last) = self.node(parent)?.last_child() {
            let last_is_text = self.node(last)?.kind.is_text();
            if last_is_text {
                if !text.is_empty() {
                    if let NodeKind::Text(existing) = &mut self.node_mut(last)?.kind {
                        existing.push_str(text);
                    }
                    self.mark_changed(parent);
                }
                return Ok(last);
            }
        }
        let node = self.create_text(text);
        self.append_child(parent, node)
    }

    /// Detach a subtree from its parent and free every node in it.
    ///
    /// All handles into the subtree become stale. The document root cannot be
    /// destroyed.
    pub fn destroy_subtree(&mut self, node: NodeId) -> Result<(), DomError> {
        self.node(node)?;
        if node == self.root {
            return Err(DomError::HierarchyRequest(
                "the document root cannot be destroyed",
            ));
        }

        if let Some(parent) = self.node(node)?.parent {
            self.detach_from_parent(parent, node)?;
        }

        let mut stack = vec![node];
        let mut victims = Vec::new();
        while let Some(current) = stack.pop() {
            victims.push(current);
            let children = self.node(current)?.children.clone();
            stack.extend(children);
        }

        for id in victims.into_iter().rev() {
            let slot = &mut self.slots[id.index as usize];
            if slot.generation == id.generation && slot.node.take().is_some() {
                self.free.push(id.index);
                self.controls.remove(&id);
            }
        }
        Ok(())
    }

    /// Remember that the page looks different when `node` belongs to it. Nobody
    /// sees changes to trees that are not in the document.
    fn mark_changed(&mut self, node: NodeId) {
        self.mark_dirty(node, DirtyFlags::ALL);
    }

    pub(crate) fn mark_dirty(&mut self, node: NodeId, flags: DirtyFlags) {
        if self.dirty.contains(flags) {
            return;
        }
        let mut current = node;
        while let Some(parent) = self.node(current).ok().and_then(|node| node.parent) {
            current = parent;
        }
        if current == self.root {
            self.dirty.insert(flags);
        }
    }

    fn detach_from_parent(&mut self, parent: NodeId, child: NodeId) -> Result<(), DomError> {
        let parent_node = self.node_mut(parent)?;
        let Some(position) = parent_node
            .children
            .iter()
            .position(|&candidate| candidate == child)
        else {
            return Err(DomError::NotAChild {
                node: child,
                parent,
            });
        };
        parent_node.children.remove(position);
        self.node_mut(child)?.parent = None;
        self.mark_changed(parent);
        Ok(())
    }

    fn validate_insertion(
        &self,
        parent: NodeId,
        child: NodeId,
        reference: Option<NodeId>,
    ) -> Result<(), DomError> {
        let parent_node = self.node(parent)?;
        let child_node = self.node(child)?;

        if child == parent {
            return Err(DomError::HierarchyRequest(
                "a node cannot be inserted into itself",
            ));
        }
        if child == self.root {
            return Err(DomError::HierarchyRequest(
                "the document root cannot be inserted into a tree",
            ));
        }

        let mut ancestor = parent_node.parent;
        while let Some(candidate) = ancestor {
            if candidate == child {
                return Err(DomError::HierarchyRequest(
                    "the operation would create a cycle",
                ));
            }
            ancestor = self.node(candidate)?.parent;
        }

        if let Some(reference) = reference {
            let reference_node = self.node(reference)?;
            if reference_node.parent != Some(parent) {
                return Err(DomError::NotAChild {
                    node: reference,
                    parent,
                });
            }
        }

        match &parent_node.kind {
            NodeKind::Document | NodeKind::Element(_) => {}
            _ => {
                return Err(DomError::HierarchyRequest(
                    "this node type cannot have children",
                ));
            }
        }

        match &child_node.kind {
            NodeKind::Document => {
                return Err(DomError::HierarchyRequest(
                    "the document node cannot be inserted into a tree",
                ));
            }
            NodeKind::Doctype(_) if !matches!(parent_node.kind, NodeKind::Document) => {
                return Err(DomError::HierarchyRequest(
                    "a doctype can only be a child of the document",
                ));
            }
            _ => {}
        }

        if matches!(parent_node.kind, NodeKind::Document) {
            self.validate_document_children(parent_node, child, reference)?;
        } else if matches!(child_node.kind, NodeKind::Doctype(_)) {
            return Err(DomError::HierarchyRequest(
                "a doctype can only be a child of the document",
            ));
        }

        Ok(())
    }

    fn validate_document_children(
        &self,
        document: &Node,
        child: NodeId,
        reference: Option<NodeId>,
    ) -> Result<(), DomError> {
        let child_kind = &self.node(child)?.kind;
        if child_kind.is_text() {
            return Err(DomError::HierarchyRequest(
                "text cannot be a direct child of the document",
            ));
        }

        let remaining: Vec<NodeId> = document
            .children
            .iter()
            .copied()
            .filter(|&existing| existing != child)
            .collect();
        let insertion_index = match reference {
            Some(reference) => remaining
                .iter()
                .position(|&existing| existing == reference)
                .ok_or(DomError::NotAChild {
                    node: reference,
                    parent: document.id,
                })?,
            None => remaining.len(),
        };

        let mut element_count = 0usize;
        let mut doctype_count = 0usize;
        for &existing in &remaining {
            match &self.node(existing)?.kind {
                NodeKind::Element(_) => element_count += 1,
                NodeKind::Doctype(_) => doctype_count += 1,
                _ => {}
            }
        }

        if child_kind.is_element() {
            if element_count > 0 {
                return Err(DomError::HierarchyRequest(
                    "the document already has a document element",
                ));
            }
            for &existing in remaining.iter().skip(insertion_index) {
                if matches!(self.node(existing)?.kind, NodeKind::Doctype(_)) {
                    return Err(DomError::HierarchyRequest(
                        "the document element must come after the doctype",
                    ));
                }
            }
        }

        if matches!(child_kind, NodeKind::Doctype(_)) {
            if doctype_count > 0 {
                return Err(DomError::HierarchyRequest(
                    "the document already has a doctype",
                ));
            }
            for &existing in remaining.iter().take(insertion_index) {
                if self.node(existing)?.kind.is_element() {
                    return Err(DomError::HierarchyRequest(
                        "the doctype must come before the document element",
                    ));
                }
            }
        }

        Ok(())
    }

    // ---------------------------------------------------------------- attributes

    /// ASCII-lowercased local name of an element.
    pub fn tag_name(&self, element: NodeId) -> Result<&str, DomError> {
        Ok(self.element_data(element)?.name())
    }

    /// Set or replace an attribute on an element. The name is ASCII-lowercased.
    pub fn set_attribute(
        &mut self,
        element: NodeId,
        name: &str,
        value: &str,
    ) -> Result<(), DomError> {
        let normalized = normalize_attribute_name(name)?;
        let data = self.element_data_mut(element)?;
        if let Some(existing) = data
            .attributes
            .iter_mut()
            .find(|attribute| attribute.name == normalized)
        {
            if existing.value == value {
                return Ok(());
            }
            existing.value = value.to_owned();
        } else {
            data.attributes.push(Attribute {
                name: normalized,
                value: value.to_owned(),
            });
        }
        self.mark_changed(element);
        Ok(())
    }

    /// Look up an attribute value by case-insensitive name.
    pub fn attribute(&self, element: NodeId, name: &str) -> Result<Option<&str>, DomError> {
        Ok(self.element_data(element)?.attribute(name))
    }

    /// All attributes of an element in insertion order.
    pub fn attributes(&self, element: NodeId) -> Result<&[Attribute], DomError> {
        Ok(self.element_data(element)?.attributes())
    }

    /// Remove an attribute if present.
    pub fn remove_attribute(&mut self, element: NodeId, name: &str) -> Result<bool, DomError> {
        let data = self.element_data_mut(element)?;
        let Some(position) = data
            .attributes
            .iter()
            .position(|attribute| attribute.name.eq_ignore_ascii_case(name))
        else {
            return Ok(false);
        };
        data.attributes.remove(position);
        self.mark_changed(element);
        Ok(true)
    }

    fn element_data(&self, element: NodeId) -> Result<&ElementData, DomError> {
        match &self.node(element)?.kind {
            NodeKind::Element(data) => Ok(data),
            _ => Err(DomError::WrongNodeType {
                node: element,
                expected: "element",
            }),
        }
    }

    fn element_data_mut(&mut self, element: NodeId) -> Result<&mut ElementData, DomError> {
        match &mut self.node_mut(element)?.kind {
            NodeKind::Element(data) => Ok(data),
            _ => Err(DomError::WrongNodeType {
                node: element,
                expected: "element",
            }),
        }
    }

    // ---------------------------------------------------------------- text content

    /// Read text content.
    ///
    /// For elements and documents this concatenates descendant text nodes. For
    /// text and comment nodes it returns their data.
    pub fn text_content(&self, node: NodeId) -> Result<String, DomError> {
        match &self.node(node)?.kind {
            NodeKind::Text(text) | NodeKind::Comment(text) => Ok(text.clone()),
            NodeKind::Doctype(_) => Ok(String::new()),
            NodeKind::Element(_) | NodeKind::Document => {
                let mut output = String::new();
                let mut stack: Vec<NodeId> =
                    self.node(node)?.children.iter().rev().copied().collect();
                while let Some(current) = stack.pop() {
                    let current_node = self.node(current)?;
                    match &current_node.kind {
                        NodeKind::Text(text) => output.push_str(text),
                        _ => {
                            for &child in current_node.children.iter().rev() {
                                stack.push(child);
                            }
                        }
                    }
                }
                Ok(output)
            }
        }
    }

    /// Replace the contents of an element with a single text node.
    ///
    /// Replaced children are detached but stay alive for handles that still
    /// reference them. On text/comment nodes this replaces their data.
    pub fn set_text_content(&mut self, node: NodeId, text: &str) -> Result<(), DomError> {
        match &self.node(node)?.kind {
            NodeKind::Text(data) | NodeKind::Comment(data) => {
                if data == text {
                    return Ok(());
                }
                match &mut self.node_mut(node)?.kind {
                    NodeKind::Text(data) | NodeKind::Comment(data) => text.clone_into(data),
                    NodeKind::Document | NodeKind::Doctype(_) | NodeKind::Element(_) => {
                        unreachable!("node kind checked above");
                    }
                }
                self.mark_changed(node);
                Ok(())
            }
            NodeKind::Element(_) => {
                let children = self.node(node)?.children.clone();
                for child in children {
                    self.detach_from_parent(node, child)?;
                }
                if !text.is_empty() {
                    let text_node = self.create_text(text);
                    self.append_child(node, text_node)?;
                }
                Ok(())
            }
            NodeKind::Document | NodeKind::Doctype(_) => Err(DomError::WrongNodeType {
                node,
                expected: "element, text, or comment",
            }),
        }
    }

    // ---------------------------------------------------------------- lifecycle and dirty state

    #[must_use]
    pub const fn lifecycle(&self) -> DocumentLifecycle {
        self.lifecycle
    }

    /// Advance lifecycle state. Only `Loading -> Interactive -> Complete` is
    /// accepted; setting the current state again is a no-op.
    pub fn set_lifecycle(&mut self, to: DocumentLifecycle) -> Result<(), DomError> {
        use DocumentLifecycle::{Complete, Interactive, Loading};

        let from = self.lifecycle;
        if from == to {
            return Ok(());
        }
        if !matches!((from, to), (Loading, Interactive) | (Interactive, Complete)) {
            return Err(DomError::InvalidLifecycleTransition { from, to });
        }
        self.lifecycle = to;
        self.dirty.insert(DirtyFlags::ALL);
        Ok(())
    }

    /// Pending invalidation flags.
    #[must_use]
    pub const fn dirty(&self) -> DirtyFlags {
        self.dirty
    }

    /// Take and clear pending invalidation flags.
    pub fn take_dirty(&mut self) -> DirtyFlags {
        std::mem::replace(&mut self.dirty, DirtyFlags::CLEAN)
    }

    /// Clear pending invalidation flags without reading them.
    pub fn mark_clean(&mut self) {
        self.dirty = DirtyFlags::CLEAN;
    }

    // ---------------------------------------------------------------- traversal

    /// The first element child of the document node, if any.
    #[must_use]
    pub fn document_element(&self) -> Option<NodeId> {
        let root = self.node(self.root).ok()?;
        root.children
            .iter()
            .copied()
            .find(|&child| self.node(child).is_ok_and(|node| node.kind.is_element()))
    }

    /// Preorder iterator over `root` and all of its descendants.
    pub fn descendants(&self, root: NodeId) -> Result<Descendants<'_>, DomError> {
        self.node(root)?;
        Ok(Descendants {
            document: self,
            stack: vec![root],
        })
    }

    /// Iterator over the ancestors of `node`, starting with its parent.
    pub fn ancestors(&self, node: NodeId) -> Result<Ancestors<'_>, DomError> {
        Ok(Ancestors {
            document: self,
            next: self.node(node)?.parent,
        })
    }

    /// Previous sibling of `node`, if any.
    pub fn previous_sibling(&self, node: NodeId) -> Result<Option<NodeId>, DomError> {
        let node = self.node(node)?;
        let Some(parent) = node.parent else {
            return Ok(None);
        };
        let siblings = &self.node(parent)?.children;
        let Some(position) = siblings.iter().position(|&sibling| sibling == node.id) else {
            return Err(DomError::InvariantViolation(format!(
                "node {} is missing from its parent's children",
                node.id
            )));
        };
        Ok(position.checked_sub(1).map(|previous| siblings[previous]))
    }

    /// Next sibling of `node`, if any.
    pub fn next_sibling(&self, node: NodeId) -> Result<Option<NodeId>, DomError> {
        let node = self.node(node)?;
        let Some(parent) = node.parent else {
            return Ok(None);
        };
        let siblings = &self.node(parent)?.children;
        let Some(position) = siblings.iter().position(|&sibling| sibling == node.id) else {
            return Err(DomError::InvariantViolation(format!(
                "node {} is missing from its parent's children",
                node.id
            )));
        };
        Ok(siblings.get(position + 1).copied())
    }

    /// Find the first element in the document with the given `id` attribute.
    #[must_use]
    pub fn get_element_by_id(&self, id: &str) -> Option<NodeId> {
        let root = self.document_element()?;
        self.descendants(root).ok()?.find(|&candidate| {
            self.node(candidate).is_ok_and(|node| match &node.kind {
                NodeKind::Element(element) => element.attribute("id") == Some(id),
                _ => false,
            })
        })
    }

    // ---------------------------------------------------------------- invariants

    /// Check structural invariants of the arena and every live tree.
    ///
    /// Returns the first violation found. This is intended for tests, fuzz
    /// targets, and debug assertions, not for hot paths.
    pub fn check_invariants(&self) -> Result<(), DomError> {
        let live: Vec<NodeId> = self
            .slots
            .iter()
            .filter_map(|slot| slot.node.as_ref().map(Node::id))
            .collect();
        let mut state = vec![0u8; self.slots.len()];

        for &id in &live {
            let node = self.node(id)?;
            if node.id != id {
                return Err(DomError::InvariantViolation(format!(
                    "node handle {id} does not match stored id {}",
                    node.id
                )));
            }
            if let Some(parent) = node.parent {
                self.node(parent).map_err(|_| {
                    DomError::InvariantViolation(format!(
                        "node {id} has a parent {parent} that is not live"
                    ))
                })?;
            }
            match &node.kind {
                NodeKind::Document => {
                    if id != self.root {
                        return Err(DomError::InvariantViolation(format!(
                            "unexpected second document node {id}"
                        )));
                    }
                    if node.parent.is_some() {
                        return Err(DomError::InvariantViolation(
                            "document node has a parent".to_owned(),
                        ));
                    }
                    self.check_document_children(node)?;
                }
                NodeKind::Text(_) | NodeKind::Comment(_) | NodeKind::Doctype(_) => {
                    if !node.children.is_empty() {
                        return Err(DomError::InvariantViolation(format!(
                            "leaf node {id} has children"
                        )));
                    }
                    if matches!(node.kind, NodeKind::Doctype(_)) {
                        match node.parent {
                            Some(parent)
                                if !matches!(self.node(parent)?.kind, NodeKind::Document) =>
                            {
                                return Err(DomError::InvariantViolation(format!(
                                    "doctype {id} has a non-document parent"
                                )));
                            }
                            Some(_) => {}
                            None => {}
                        }
                    }
                }
                NodeKind::Element(_) => {
                    if let Some(parent) = node.parent {
                        if !matches!(
                            self.node(parent)?.kind,
                            NodeKind::Element(_) | NodeKind::Document
                        ) {
                            return Err(DomError::InvariantViolation(format!(
                                "element {id} has an invalid parent {parent}"
                            )));
                        }
                    }
                    for &child in &node.children {
                        let child_node = self.node(child)?;
                        if child_node.parent != Some(id) {
                            return Err(DomError::InvariantViolation(format!(
                                "child {child} of {id} has a mismatched parent link"
                            )));
                        }
                        if matches!(child_node.kind, NodeKind::Document | NodeKind::Doctype(_)) {
                            return Err(DomError::InvariantViolation(format!(
                                "element {id} has invalid child {child}"
                            )));
                        }
                    }
                }
            }
        }

        let roots: Vec<NodeId> = live
            .iter()
            .copied()
            .filter(|&id| self.node(id).is_ok_and(|node| node.parent.is_none()))
            .collect();
        for root in roots {
            if state[root.index as usize] != 0 {
                continue;
            }
            state[root.index as usize] = 1;
            let mut stack = vec![(root, 0usize)];
            while let Some(&(current, child_index)) = stack.last() {
                let node = self.node(current)?;
                if child_index < node.children.len() {
                    let child = node.children[child_index];
                    if let Some(frame) = stack.last_mut() {
                        frame.1 += 1;
                    }
                    let child_node = self.node(child)?;
                    if child_node.parent != Some(current) {
                        return Err(DomError::InvariantViolation(format!(
                            "child {child} of {current} has a mismatched parent link"
                        )));
                    }
                    match state[child.index as usize] {
                        0 => {
                            state[child.index as usize] = 1;
                            stack.push((child, 0));
                        }
                        1 => {
                            return Err(DomError::InvariantViolation(format!(
                                "cycle or shared child detected at {child}"
                            )));
                        }
                        _ => {
                            return Err(DomError::InvariantViolation(format!(
                                "node {child} is referenced more than once"
                            )));
                        }
                    }
                } else {
                    state[current.index as usize] = 2;
                    stack.pop();
                }
            }
        }

        for &id in &live {
            if state[id.index as usize] != 2 {
                return Err(DomError::InvariantViolation(format!(
                    "node {id} is not reachable from any detached root; it is part of a cycle"
                )));
            }
        }
        Ok(())
    }

    fn check_document_children(&self, document: &Node) -> Result<(), DomError> {
        let mut element_count = 0usize;
        let mut doctype_count = 0usize;
        let mut seen_element = false;
        for &child in &document.children {
            let child_node = self.node(child)?;
            if child_node.parent != Some(document.id) {
                return Err(DomError::InvariantViolation(format!(
                    "document child {child} has a mismatched parent link"
                )));
            }
            match child_node.kind {
                NodeKind::Element(_) => {
                    element_count += 1;
                    seen_element = true;
                }
                NodeKind::Doctype(_) => {
                    doctype_count += 1;
                    if seen_element {
                        return Err(DomError::InvariantViolation(
                            "doctype appears after the document element".to_owned(),
                        ));
                    }
                }
                NodeKind::Comment(_) => {}
                NodeKind::Document | NodeKind::Text(_) => {
                    return Err(DomError::InvariantViolation(format!(
                        "document has invalid child {child}"
                    )));
                }
            }
        }
        if element_count > 1 {
            return Err(DomError::InvariantViolation(
                "document has more than one document element".to_owned(),
            ));
        }
        if doctype_count > 1 {
            return Err(DomError::InvariantViolation(
                "document has more than one doctype".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Preorder iterator over a node and its descendants.
#[derive(Debug)]
pub struct Descendants<'a> {
    document: &'a Document,
    stack: Vec<NodeId>,
}

impl Iterator for Descendants<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        let id = self.stack.pop()?;
        if let Ok(node) = self.document.node(id) {
            self.stack.extend(node.children.iter().rev().copied());
        }
        Some(id)
    }
}

/// Parent-to-root iterator over a node's ancestors.
#[derive(Debug)]
pub struct Ancestors<'a> {
    document: &'a Document,
    next: Option<NodeId>,
}

impl Iterator for Ancestors<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        let id = self.next?;
        self.next = self.document.node(id).ok().and_then(|node| node.parent);
        Some(id)
    }
}

fn normalize_element_name(name: &str) -> Result<String, DomError> {
    if name.is_empty()
        || name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '>' | '\0'))
    {
        return Err(DomError::InvalidName(name.to_owned()));
    }
    Ok(name.chars().map(|c| c.to_ascii_lowercase()).collect())
}

fn normalize_attribute_name(name: &str) -> Result<String, DomError> {
    if name.is_empty()
        || name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '>' | '\0'))
    {
        return Err(DomError::InvalidName(name.to_owned()));
    }
    Ok(name.chars().map(|c| c.to_ascii_lowercase()).collect())
}

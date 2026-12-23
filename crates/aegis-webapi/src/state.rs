use std::collections::{HashMap, HashSet};

use aegis_core::FetchRequest;
use aegis_css::MediaContext;
use aegis_dom::{Document, DomError, NodeId};
use aegis_ipc::ConsoleMessage;
use aegis_js::{FunctionId, JsError};

const MAX_ERRORS: usize = 4_096;

/// Per-document state owned by the scripting layer.
///
/// Host functions borrow it while they run. They never call JavaScript.
pub(crate) struct WebState {
    pub(crate) document: Document,
    /// Scripts know nodes by their position in this list. The document itself
    /// is the first one.
    nodes: Vec<NodeId>,
    handles: HashMap<NodeId, u32>,
    /// Elements that stand for the root of a tree outside of the document.
    pub(crate) roots: HashMap<NodeId, RootKind>,
    /// `<template>` elements with the fragments that hold their content. The
    /// elements themselves have no children, so that scripts and selectors do
    /// not find what is inside.
    templates: HashMap<NodeId, NodeId>,
    /// Prelude functions that the host calls, in the order of [`Hook`].
    pub(crate) hooks: Vec<FunctionId>,
    pub(crate) timers: Vec<TimerEntry>,
    pub(crate) next_timer_id: u32,
    pub(crate) max_timers: usize,
    pub(crate) now_ms: u64,
    pub(crate) media: MediaContext,
    pub(crate) console: Vec<ConsoleMessage>,
    pub(crate) errors: Vec<String>,
    pub(crate) executed_scripts: HashSet<NodeId>,
    /// A script that must be fetched was inserted since the last look.
    pub(crate) has_new_scripts: bool,
    /// Requests that the host has not taken yet.
    pub(crate) fetches: Vec<(FetchId, FetchRequest)>,
    pub(crate) next_fetch_id: u32,
    /// The content of responses. Scripts know them by their position.
    pub(crate) bodies: Vec<Vec<u8>>,
}

/// Stands for a request of a script until the host has the response.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FetchId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RootKind {
    Document,
    Fragment,
}

/// Functions that the prelude passes to `host.setHooks`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Hook {
    DispatchEvent,
    RunTimer,
    SetUrl,
    SetCurrentScript,
    SetReadyState,
    FinishFetch,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TimerEntry {
    pub(crate) id: u32,
    pub(crate) due_ms: u64,
    pub(crate) interval_ms: Option<u64>,
}

impl WebState {
    pub(crate) fn new(document: Document, max_timers: usize) -> Self {
        let root = document.root();
        Self {
            document,
            nodes: vec![root],
            handles: HashMap::from([(root, 0)]),
            roots: HashMap::new(),
            templates: HashMap::new(),
            hooks: Vec::new(),
            timers: Vec::new(),
            next_timer_id: 1,
            max_timers,
            now_ms: 0,
            media: MediaContext::default(),
            console: Vec::new(),
            errors: Vec::new(),
            executed_scripts: HashSet::new(),
            has_new_scripts: false,
            fetches: Vec::new(),
            next_fetch_id: 0,
            bodies: Vec::new(),
        }
    }

    pub(crate) fn handle(&mut self, node: NodeId) -> u32 {
        *self.handles.entry(node).or_insert_with(|| {
            self.nodes.push(node);
            u32::try_from(self.nodes.len() - 1).expect("the DOM has at most u32::MAX nodes")
        })
    }

    pub(crate) fn node(&self, handle: f64) -> Option<NodeId> {
        self.nodes.get(handle as usize).copied()
    }

    /// Create the root of a tree outside of the document.
    pub(crate) fn create_root(&mut self, kind: RootKind) -> Result<NodeId, JsError> {
        let root = self
            .document
            .create_element("aegis-root")
            .map_err(|error| JsError::host(error.to_string()))?;
        self.roots.insert(root, kind);
        Ok(root)
    }

    /// The node that holds what is written inside of `node`.
    pub(crate) fn container(&self, node: NodeId) -> NodeId {
        self.templates.get(&node).copied().unwrap_or(node)
    }

    /// Like [`Self::container`], but gives a new `<template>` its fragment.
    pub(crate) fn container_mut(&mut self, node: NodeId) -> Result<NodeId, JsError> {
        if self.document.tag_name(node) != Ok("template") {
            return Ok(node);
        }
        if let Some(&content) = self.templates.get(&node) {
            return Ok(content);
        }
        let content = self.create_root(RootKind::Fragment)?;
        self.templates.insert(node, content);
        Ok(content)
    }

    /// Take the content of all templates out of the parsed document.
    pub(crate) fn separate_templates(&mut self) -> Result<(), JsError> {
        let error = |error: DomError| JsError::host(error.to_string());
        let nodes = self.document.descendants(self.document.root());
        let templates: Vec<NodeId> = nodes
            .map_err(error)?
            .filter(|&node| self.document.tag_name(node) == Ok("template"))
            .collect();
        for template in templates {
            let content = self.container_mut(template)?;
            let template = self.document.node(template).map_err(error)?;
            let children = template.children().to_vec();
            for child in children {
                self.document.append_child(content, child).map_err(error)?;
            }
        }
        Ok(())
    }

    pub(crate) fn record_error(&mut self, message: String) {
        if self.errors.len() < MAX_ERRORS {
            self.errors.push(message);
        }
    }

    /// Whether a node belongs to the page, not to a tree outside of it.
    pub(crate) fn is_connected(&self, node: NodeId) -> bool {
        let last =
            std::iter::successors(Some(node), |&node| self.document.node(node).ok()?.parent())
                .last();
        last == Some(self.document.root())
    }

    /// Whether a node is a script that could run now or once it is fetched.
    pub(crate) fn is_runnable_script(&self, node: NodeId) -> bool {
        self.document.tag_name(node) == Ok("script")
            && !self.executed_scripts.contains(&node)
            && is_classic_script_type(self.document.attribute(node, "type").ok().flatten())
    }
}

fn is_classic_script_type(value: Option<&str>) -> bool {
    let mime = value
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "" | "text/javascript"
            | "application/javascript"
            | "application/ecmascript"
            | "text/ecmascript"
            | "text/jscript"
            | "application/x-javascript"
    )
}

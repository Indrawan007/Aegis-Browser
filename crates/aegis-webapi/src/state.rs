use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use aegis_core::FetchRequest;
use aegis_css::MediaContext;
use aegis_dom::{Document, DomError, NodeId};
use aegis_ipc::page::Navigation;
use aegis_ipc::{ConsoleMessage, PermissionType};
use aegis_js::{FunctionId, JsError};
use url::Url;

use crate::layout::PageLayout;
use crate::modules::ImportMap;
use crate::site_data::SiteData;

const MAX_ERRORS: usize = 4_096;
/// Bytes of responses that scripts can still read.
const MAX_BODY_BYTES: usize = 128 * 1024 * 1024;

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
    /// The address of the page as it was loaded.
    pub(crate) page_url: Option<Url>,
    pub(crate) import_map: ImportMap,
    /// A script that cannot run at once was inserted since the last look.
    pub(crate) has_new_scripts: bool,
    /// Requests that the host has not taken yet.
    pub(crate) fetches: Vec<(FetchId, FetchRequest)>,
    pub(crate) next_fetch_id: u32,
    /// The content of responses. Scripts know them by their position.
    bodies: HashMap<u32, Vec<u8>>,
    body_bytes: usize,
    oldest_body: u32,
    next_body: u32,
    /// Where scripts want to go since the host last asked.
    pub(crate) navigations: Vec<Navigation>,
    /// The part of the page that is visible, as far as scripts know.
    pub(crate) scroll: (f32, f32),
    pub(crate) scroll_request: Option<ScrollRequest>,
    pub(crate) layout: Option<Rc<RefCell<dyn PageLayout>>>,
    pub(crate) site_data: Option<Rc<RefCell<dyn SiteData>>>,
    /// Sizes of the images that are there. Those that failed have none.
    pub(crate) image_sizes: HashMap<NodeId, (u32, u32)>,
    /// A list whose options the user wants to see.
    pub(crate) open_select: Option<NodeId>,
    /// Whether the scripts of the page run. Those of this crate always do.
    pub(crate) runs_scripts: bool,
    /// What the page asked for and did not get since the host last asked.
    pub(crate) refused: Vec<PermissionType>,
    /// Permissions the user granted this page's origin (a snapshot from
    /// load time, set by the host).
    pub(crate) granted: Vec<PermissionType>,
}

/// What scripts want to show of the page.
#[derive(Clone, Debug, PartialEq)]
pub enum ScrollRequest {
    To(f32, f32),
    Node(NodeId),
    /// The element that the part of an address after `#` names.
    Fragment(String),
}

/// Stands for a request of a script until the host has the response.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FetchId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScriptKind {
    Classic,
    Module,
    ImportMap,
}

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
    Click,
    Resize,
    Scroll,
    ReturnTo,
    PressKey,
    EditText,
    Focus,
    ChooseOption,
    CheckObservers,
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
            page_url: None,
            import_map: ImportMap::default(),
            has_new_scripts: false,
            fetches: Vec::new(),
            next_fetch_id: 0,
            bodies: HashMap::new(),
            body_bytes: 0,
            oldest_body: 0,
            next_body: 0,
            navigations: Vec::new(),
            scroll: (0.0, 0.0),
            scroll_request: None,
            layout: None,
            site_data: None,
            image_sizes: HashMap::new(),
            open_select: None,
            runs_scripts: true,
            refused: Vec::new(),
            granted: Vec::new(),
        }
    }

    /// How the page looks after all changes so far. `None` if the host does not
    /// know it.
    pub(crate) fn current_layout(&mut self) -> Option<Rc<RefCell<dyn PageLayout>>> {
        let layout = self.layout.clone()?;
        layout.borrow_mut().update(&mut self.document);
        Some(layout)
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

    /// Keep the content of a response. A page that is open for long gets many, so
    /// the oldest ones are forgotten.
    pub(crate) fn add_body(&mut self, body: Vec<u8>) -> u32 {
        self.body_bytes += body.len();
        let id = self.next_body;
        self.next_body = id.wrapping_add(1);
        self.bodies.insert(id, body);
        while self.body_bytes > MAX_BODY_BYTES && self.oldest_body != id {
            if let Some(old) = self.bodies.remove(&self.oldest_body) {
                self.body_bytes -= old.len();
            }
            self.oldest_body = self.oldest_body.wrapping_add(1);
        }
        id
    }

    pub(crate) fn body(&self, id: f64) -> Option<&[u8]> {
        self.bodies.get(&(id as u32)).map(Vec::as_slice)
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

    /// What to do with a script that did not run yet. `None` for everything
    /// else.
    pub(crate) fn script_kind(&self, node: NodeId) -> Option<ScriptKind> {
        if !self.runs_scripts
            || self.document.tag_name(node) != Ok("script")
            || self.executed_scripts.contains(&node)
        {
            return None;
        }
        let attribute = |name| self.document.attribute(node, name).ok().flatten();
        let mime = attribute("type")
            .and_then(|value| value.split(';').next())
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match mime.as_str() {
            "module" => Some(ScriptKind::Module),
            "importmap" => Some(ScriptKind::ImportMap),
            "" | "text/javascript"
            | "application/javascript"
            | "application/ecmascript"
            | "text/ecmascript"
            | "text/jscript"
            | "application/x-javascript"
                // Such a script is for browsers without modules.
                if attribute("nomodule").is_none() =>
            {
                Some(ScriptKind::Classic)
            }
            _ => None,
        }
    }
}

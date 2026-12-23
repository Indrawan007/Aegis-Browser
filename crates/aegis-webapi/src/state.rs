use std::collections::{HashMap, HashSet};

use aegis_dom::{Document, NodeId};
use aegis_ipc::ConsoleMessage;
use aegis_js::{FunctionId, HostObjectRef, HostValue, JsError};

pub(crate) const DOCUMENT_KEY: &str = "document";

/// Per-document state owned by the scripting layer.
///
/// The state is shared with host callbacks through `Rc<RefCell<..>>`. Host
/// callbacks only borrow it for short bookkeeping operations and never hold a
/// borrow across a nested JavaScript call, because scripts may re-enter any
/// host function.
pub(crate) struct WebState {
    pub(crate) document: Document,
    pub(crate) nodes: HashMap<String, NodeId>,
    pub(crate) listeners: Vec<ListenerEntry>,
    pub(crate) next_listener_id: u64,
    pub(crate) events: HashMap<u64, EventState>,
    pub(crate) next_event_id: u64,
    pub(crate) timers: Vec<TimerEntry>,
    pub(crate) next_timer_id: u64,
    pub(crate) now_ms: u64,
    pub(crate) console: Vec<ConsoleMessage>,
    pub(crate) errors: Vec<String>,
    pub(crate) executed_scripts: HashSet<NodeId>,
    pub(crate) max_timers: usize,
}

impl WebState {
    pub(crate) fn new(document: Document, max_timers: usize) -> Self {
        Self {
            document,
            nodes: HashMap::new(),
            listeners: Vec::new(),
            next_listener_id: 1,
            events: HashMap::new(),
            next_event_id: 1,
            timers: Vec::new(),
            next_timer_id: 1,
            now_ms: 0,
            console: Vec::new(),
            errors: Vec::new(),
            executed_scripts: HashSet::new(),
            max_timers,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ListenerEntry {
    pub(crate) id: u64,
    pub(crate) target: NodeId,
    pub(crate) event_type: String,
    pub(crate) capture: bool,
    pub(crate) once: bool,
    pub(crate) callback: FunctionId,
}

#[derive(Clone, Debug)]
pub(crate) struct EventState {
    pub(crate) event_type: String,
    pub(crate) bubbles: bool,
    pub(crate) cancelable: bool,
    pub(crate) target: Option<NodeId>,
    pub(crate) current_target: Option<NodeId>,
    /// 0 = NONE, 1 = CAPTURING, 2 = AT_TARGET, 3 = BUBBLING.
    pub(crate) phase: u8,
    pub(crate) default_prevented: bool,
    pub(crate) propagation_stopped: bool,
    pub(crate) immediate_stopped: bool,
}

impl EventState {
    pub(crate) fn new(event_type: String, bubbles: bool, cancelable: bool) -> Self {
        Self {
            event_type,
            bubbles,
            cancelable,
            target: None,
            current_target: None,
            phase: 0,
            default_prevented: false,
            propagation_stopped: false,
            immediate_stopped: false,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TimerEntry {
    pub(crate) id: u64,
    pub(crate) callback: FunctionId,
    pub(crate) args: Vec<HostValue>,
    pub(crate) due_ms: u64,
    pub(crate) interval_ms: Option<u64>,
}

pub(crate) fn document_value() -> HostValue {
    HostValue::Object(HostObjectRef::new("Document", DOCUMENT_KEY))
}

pub(crate) fn create_event(
    state: &mut WebState,
    event_type: String,
    bubbles: bool,
    cancelable: bool,
) -> (u64, HostValue) {
    let id = state.next_event_id;
    state.next_event_id = state.next_event_id.saturating_add(1).max(1);
    state
        .events
        .insert(id, EventState::new(event_type, bubbles, cancelable));
    (id, event_value(id))
}

pub(crate) fn event_value(event_id: u64) -> HostValue {
    HostValue::Object(HostObjectRef::new("Event", format!("e{event_id}")))
}

pub(crate) fn node_key(node: NodeId) -> String {
    format!("{}:{}", node.index(), node.generation())
}

/// Expose a DOM node to JavaScript, assigning it a stable host-object key.
pub(crate) fn expose_node(state: &mut WebState, node: NodeId) -> HostValue {
    if node == state.document.root() {
        return document_value();
    }
    let key = node_key(node);
    state.nodes.insert(key.clone(), node);
    HostValue::Object(HostObjectRef::new("Node", key))
}

/// Resolve a host object reference that points at a node or the document.
pub(crate) fn resolve_node_ref(
    state: &WebState,
    reference: &HostObjectRef,
) -> Result<NodeId, JsError> {
    match reference.type_name.as_str() {
        "Document" if reference.key == DOCUMENT_KEY => Ok(state.document.root()),
        "Node" => state
            .nodes
            .get(&reference.key)
            .copied()
            .ok_or_else(|| JsError::host("unknown DOM node")),
        _ => Err(JsError::host("value is not a DOM node")),
    }
}

pub(crate) fn resolve_event_ref(
    state: &WebState,
    reference: &HostObjectRef,
) -> Result<u64, JsError> {
    if reference.type_name != "Event" {
        return Err(JsError::host("value is not an Event"));
    }
    let id = reference
        .key
        .strip_prefix('e')
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| JsError::host("invalid Event handle"))?;
    if state.events.contains_key(&id) {
        Ok(id)
    } else {
        Err(JsError::host("unknown Event"))
    }
}

/// Convert a host value to a string using JavaScript-like coercion for the
/// primitives supported by the host bridge.
pub(crate) fn stringify(value: &HostValue) -> String {
    match value {
        HostValue::Undefined => "undefined".into(),
        HostValue::Null => "null".into(),
        HostValue::Bool(value) => value.to_string(),
        HostValue::Number(value) => format_number(*value),
        HostValue::String(value) => value.clone(),
        HostValue::Function(_) => "function () { [native code] }".into(),
        HostValue::Object(reference) => format!("[object {}]", reference.type_name),
        HostValue::List(values) => values.iter().map(stringify).collect::<Vec<_>>().join(","),
    }
}

fn format_number(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value.is_sign_positive() {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if value.fract() == 0.0 && value.abs() < 1e21 {
        return format!("{value:.0}");
    }
    value.to_string()
}

pub(crate) fn arg_string(args: &[HostValue], index: usize, what: &str) -> Result<String, JsError> {
    match args.get(index) {
        Some(HostValue::String(value)) => Ok(value.clone()),
        Some(value) => Err(JsError::host(format!(
            "{what} must be a string, got {value:?}"
        ))),
        None => Err(JsError::host(format!("missing {what} argument"))),
    }
}

pub(crate) fn arg_bool(args: &[HostValue], index: usize) -> bool {
    matches!(args.get(index), Some(HostValue::Bool(true)))
}

pub(crate) fn arg_function(
    args: &[HostValue],
    index: usize,
    what: &str,
) -> Result<FunctionId, JsError> {
    match args.get(index) {
        Some(HostValue::Function(id)) => Ok(*id),
        Some(_) => Err(JsError::host(format!("{what} must be a function"))),
        None => Err(JsError::host(format!("missing {what} argument"))),
    }
}

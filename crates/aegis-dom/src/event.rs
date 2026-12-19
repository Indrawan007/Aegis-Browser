use std::rc::Rc;

use crate::NodeId;

/// Callback invoked when an event reaches the node it is registered on.
///
/// Listeners receive only the event, not the document, so they cannot mutate
/// or re-enter document traversal while dispatch is in progress. Sharing
/// state with a listener requires interior mutability such as `RefCell`.
pub type EventListener = Rc<dyn Fn(&mut Event)>;

/// Optional flags for event listener registration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AddEventListenerOptions {
    /// Invoke the listener during the capture phase on ancestor nodes.
    pub capture: bool,
    /// Remove the listener before invoking it for the first time.
    pub once: bool,
}

/// The phase of an event currently being dispatched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EventPhase {
    #[default]
    None,
    Capturing,
    AtTarget,
    Bubbling,
}

/// A DOM event.
///
/// Create one with [`Event::new`], then pass it to
/// [`Document::dispatch_event`](crate::Document::dispatch_event). Dispatch
/// resets transient state (`default_prevented`, propagation flags, `target`,
/// `current_target`, and `event_phase`) before running listeners and fills in
/// the target and phase fields as it proceeds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    event_type: String,
    target: Option<NodeId>,
    current_target: Option<NodeId>,
    event_phase: EventPhase,
    bubbles: bool,
    cancelable: bool,
    default_prevented: bool,
    propagation_stopped: bool,
    immediate_propagation_stopped: bool,
}

impl Event {
    #[must_use]
    pub fn new(event_type: impl Into<String>, bubbles: bool, cancelable: bool) -> Self {
        Self {
            event_type: event_type.into(),
            target: None,
            current_target: None,
            event_phase: EventPhase::None,
            bubbles,
            cancelable,
            default_prevented: false,
            propagation_stopped: false,
            immediate_propagation_stopped: false,
        }
    }

    #[must_use]
    pub fn event_type(&self) -> &str {
        &self.event_type
    }

    /// The node the event was dispatched to, while dispatch is in progress.
    #[must_use]
    pub const fn target(&self) -> Option<NodeId> {
        self.target
    }

    /// The node whose listeners are currently running.
    #[must_use]
    pub const fn current_target(&self) -> Option<NodeId> {
        self.current_target
    }

    #[must_use]
    pub const fn event_phase(&self) -> EventPhase {
        self.event_phase
    }

    #[must_use]
    pub const fn bubbles(&self) -> bool {
        self.bubbles
    }

    #[must_use]
    pub const fn cancelable(&self) -> bool {
        self.cancelable
    }

    /// Whether `prevent_default` was called on a cancelable event.
    #[must_use]
    pub const fn default_prevented(&self) -> bool {
        self.default_prevented
    }

    #[must_use]
    pub const fn propagation_stopped(&self) -> bool {
        self.propagation_stopped
    }

    #[must_use]
    pub const fn immediate_propagation_stopped(&self) -> bool {
        self.immediate_propagation_stopped
    }

    /// Cancel the event's default action, if the event is cancelable.
    pub fn prevent_default(&mut self) {
        if self.cancelable {
            self.default_prevented = true;
        }
    }

    /// Prevent the event from reaching nodes further along the event path.
    ///
    /// Other listeners on the current node still run unless
    /// [`Event::stop_immediate_propagation`] is also called.
    pub fn stop_propagation(&mut self) {
        self.propagation_stopped = true;
    }

    /// Prevent any further listeners from running, including on this node.
    pub fn stop_immediate_propagation(&mut self) {
        self.propagation_stopped = true;
        self.immediate_propagation_stopped = true;
    }

    pub(crate) fn reset_for_dispatch(&mut self, target: NodeId) {
        self.target = Some(target);
        self.current_target = None;
        self.event_phase = EventPhase::None;
        self.default_prevented = false;
        self.propagation_stopped = false;
        self.immediate_propagation_stopped = false;
    }

    pub(crate) fn set_current_target(&mut self, node: NodeId, phase: EventPhase) {
        self.current_target = Some(node);
        self.event_phase = phase;
    }

    pub(crate) fn finish_dispatch(&mut self) {
        self.current_target = None;
        self.event_phase = EventPhase::None;
    }
}

/// A registered listener entry owned by a node.
#[derive(Clone)]
pub(crate) struct ListenerEntry {
    pub(crate) id: u64,
    pub(crate) event_type: String,
    pub(crate) capture: bool,
    pub(crate) once: bool,
    pub(crate) callback: EventListener,
}

impl std::fmt::Debug for ListenerEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListenerEntry")
            .field("id", &self.id)
            .field("event_type", &self.event_type)
            .field("capture", &self.capture)
            .field("once", &self.once)
            .field("callback", &"<callback>")
            .finish()
    }
}

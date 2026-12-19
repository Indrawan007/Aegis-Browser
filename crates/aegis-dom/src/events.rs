use std::rc::Rc;

use crate::event::ListenerEntry;
use crate::{
    AddEventListenerOptions, Document, DomError, Event, EventListener, EventPhase, NodeId,
};

impl Document {
    /// Number of listeners currently registered on `target`.
    pub fn listener_count(&self, target: NodeId) -> Result<usize, DomError> {
        Ok(self.node(target)?.listeners.len())
    }

    /// Register an event listener on `target`.
    ///
    /// Registering the same callback again for the same event type and capture
    /// setting is a no-op, matching DOM semantics.
    pub fn add_event_listener(
        &mut self,
        target: NodeId,
        event_type: &str,
        listener: EventListener,
        options: AddEventListenerOptions,
    ) -> Result<(), DomError> {
        let duplicate = self.node(target)?.listeners.iter().any(|entry| {
            entry.event_type == event_type
                && entry.capture == options.capture
                && Rc::ptr_eq(&entry.callback, &listener)
        });
        if duplicate {
            return Ok(());
        }

        let id = self.next_listener_id;
        self.next_listener_id = self.next_listener_id.wrapping_add(1).max(1);
        self.node_mut(target)?.listeners.push(ListenerEntry {
            id,
            event_type: event_type.to_owned(),
            capture: options.capture,
            once: options.once,
            callback: listener,
        });
        Ok(())
    }

    /// Remove a previously registered listener. Removing a listener that is
    /// not registered is not an error.
    pub fn remove_event_listener(
        &mut self,
        target: NodeId,
        event_type: &str,
        listener: &EventListener,
        capture: bool,
    ) -> Result<(), DomError> {
        let node = self.node_mut(target)?;
        node.listeners.retain(|entry| {
            !(entry.event_type == event_type
                && entry.capture == capture
                && Rc::ptr_eq(&entry.callback, listener))
        });
        Ok(())
    }

    /// Dispatch `event` at `target` with capture and bubble phases.
    ///
    /// The propagation path is `target -> parent -> ... -> root`. Ancestors
    /// receive capture listeners first (root to parent), then all listeners on
    /// the target run in registration order, then ancestors receive bubble
    /// listeners (parent to root) if `event.bubbles()` is true.
    ///
    /// Listener callbacks receive only `&mut Event`, so they cannot mutate the
    /// document during dispatch. A listener removed by an earlier listener
    /// during the same dispatch is skipped; `once` listeners are removed before
    /// being invoked.
    pub fn dispatch_event(&mut self, target: NodeId, event: &mut Event) -> Result<(), DomError> {
        self.node(target)?;
        let mut path = Vec::new();
        let mut cursor = Some(target);
        while let Some(current) = cursor {
            path.push(current);
            cursor = self.node(current)?.parent;
        }

        event.reset_for_dispatch(target);

        for &ancestor in path.iter().skip(1).rev() {
            if event.propagation_stopped() {
                break;
            }
            self.invoke_listeners(ancestor, event, EventPhase::Capturing, Some(true))?;
        }

        if !event.propagation_stopped() {
            self.invoke_listeners(target, event, EventPhase::AtTarget, None)?;
        }

        if event.bubbles() && !event.propagation_stopped() {
            for &ancestor in path.iter().skip(1) {
                if event.propagation_stopped() {
                    break;
                }
                self.invoke_listeners(ancestor, event, EventPhase::Bubbling, Some(false))?;
            }
        }

        event.finish_dispatch();
        Ok(())
    }

    fn invoke_listeners(
        &mut self,
        node: NodeId,
        event: &mut Event,
        phase: EventPhase,
        capture_filter: Option<bool>,
    ) -> Result<(), DomError> {
        let snapshot: Vec<ListenerEntry> = self
            .node(node)?
            .listeners
            .iter()
            .filter(|entry| {
                entry.event_type == event.event_type()
                    && capture_filter.is_none_or(|capture| entry.capture == capture)
            })
            .cloned()
            .collect();

        for entry in snapshot {
            if event.immediate_propagation_stopped() {
                break;
            }
            let still_registered = self.node(node).is_ok_and(|current| {
                current
                    .listeners
                    .iter()
                    .any(|candidate| candidate.id == entry.id)
            });
            if !still_registered {
                continue;
            }
            if entry.once {
                self.remove_listener_by_id(node, entry.id);
            }
            event.set_current_target(node, phase);
            (entry.callback)(event);
        }
        Ok(())
    }

    fn remove_listener_by_id(&mut self, node: NodeId, listener_id: u64) {
        if let Ok(current) = self.node_mut(node) {
            current.listeners.retain(|entry| entry.id != listener_id);
        }
    }
}

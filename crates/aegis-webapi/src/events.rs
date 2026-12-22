use std::cell::RefCell;
use std::rc::Rc;

use aegis_dom::{EventPhase, NodeId};
use aegis_js::{FunctionId, HostValue, JsError};

use crate::state::{WebState, event_value, expose_node};

/// Dispatch an event through the JS listener registry.
///
/// The callback invoker is generic so the same dispatch code works both when
/// called from Rust (through `JsRuntime`) and when called re-entrantly from a
/// JavaScript `dispatchEvent` host method (through `HostCall`). State borrows
/// are always released before invoking a listener.
pub(crate) fn dispatch_event_with<F>(
    state: &Rc<RefCell<WebState>>,
    target: NodeId,
    event_id: u64,
    mut invoke: F,
) -> Result<(), JsError>
where
    F: FnMut(FunctionId, Option<HostValue>, &[HostValue]) -> Result<HostValue, JsError>,
{
    let mut path = Vec::new();
    {
        let mut state_ref = state.borrow_mut();
        let WebState {
            document, events, ..
        } = &mut *state_ref;
        document
            .node(target)
            .map_err(|_| JsError::host("event target is not a live node"))?;
        let Some(event) = events.get_mut(&event_id) else {
            return Err(JsError::host("unknown Event"));
        };
        event.target = Some(target);
        event.current_target = None;
        event.phase = 0;
        event.default_prevented = false;
        event.propagation_stopped = false;
        event.immediate_stopped = false;

        let mut cursor = Some(target);
        while let Some(node) = cursor {
            path.push(node);
            cursor = document.node(node).ok().and_then(|node| node.parent());
        }
    }

    // Capture phase: root down to the target's parent.
    for &node in path.iter().skip(1).rev() {
        if stopped(state, event_id) {
            break;
        }
        if dispatch_on_node(
            state,
            node,
            event_id,
            EventPhase::Capturing,
            Some(true),
            &mut invoke,
        )? {
            break;
        }
    }

    // At-target phase: all listeners in registration order.
    if !stopped(state, event_id) {
        let _ = dispatch_on_node(
            state,
            target,
            event_id,
            EventPhase::AtTarget,
            None,
            &mut invoke,
        )?;
    }

    // Bubble phase: target's parent up to the root.
    if !stopped(state, event_id) {
        let bubbles = {
            let state_ref = state.borrow();
            state_ref
                .events
                .get(&event_id)
                .is_some_and(|event| event.bubbles)
        };
        if bubbles {
            for &node in path.iter().skip(1) {
                if stopped(state, event_id) {
                    break;
                }
                if dispatch_on_node(
                    state,
                    node,
                    event_id,
                    EventPhase::Bubbling,
                    Some(false),
                    &mut invoke,
                )? {
                    break;
                }
            }
        }
    }

    let mut state_ref = state.borrow_mut();
    if let Some(event) = state_ref.events.get_mut(&event_id) {
        event.current_target = None;
        event.phase = 0;
    }
    Ok(())
}

/// Returns true if dispatch on this node should stop because propagation was
/// stopped from a listener.
fn dispatch_on_node<F>(
    state: &Rc<RefCell<WebState>>,
    node: NodeId,
    event_id: u64,
    phase: EventPhase,
    capture_filter: Option<bool>,
    invoke: &mut F,
) -> Result<bool, JsError>
where
    F: FnMut(FunctionId, Option<HostValue>, &[HostValue]) -> Result<HostValue, JsError>,
{
    let listener_ids: Vec<u64> = {
        let state_ref = state.borrow();
        let Some(event) = state_ref.events.get(&event_id) else {
            return Err(JsError::host("unknown Event"));
        };
        state_ref
            .listeners
            .iter()
            .filter(|entry| {
                entry.target == node
                    && entry.event_type == event.event_type
                    && capture_filter.is_none_or(|capture| entry.capture == capture)
            })
            .map(|entry| entry.id)
            .collect()
    };

    for listener_id in listener_ids {
        let immediate = state
            .borrow()
            .events
            .get(&event_id)
            .is_none_or(|event| event.immediate_stopped);
        if immediate {
            return Ok(true);
        }
        let prepared = {
            let mut state_ref = state.borrow_mut();
            match state_ref.events.get(&event_id) {
                Some(event) if event.immediate_stopped => return Ok(true),
                Some(_) => {}
                None => return Err(JsError::host("unknown Event")),
            }
            let Some(position) = state_ref
                .listeners
                .iter()
                .position(|entry| entry.id == listener_id)
            else {
                continue;
            };
            let entry = state_ref.listeners[position].clone();
            if entry.once {
                state_ref.listeners.remove(position);
            }
            let this_value = expose_node(&mut state_ref, node);
            if let Some(event) = state_ref.events.get_mut(&event_id) {
                event.current_target = Some(node);
                event.phase = phase_number(phase);
            }
            (entry.callback, this_value)
        };

        let (callback, this_value) = prepared;
        let event_arg = event_value(event_id);
        if let Err(error) = invoke(callback, Some(this_value), &[event_arg]) {
            let mut state_ref = state.borrow_mut();
            state_ref
                .errors
                .push(format!("uncaught exception in event listener: {error}"));
        }
    }
    Ok(false)
}

fn stopped(state: &Rc<RefCell<WebState>>, event_id: u64) -> bool {
    state
        .borrow()
        .events
        .get(&event_id)
        .is_none_or(|event| event.propagation_stopped)
}

fn phase_number(phase: EventPhase) -> u8 {
    match phase {
        EventPhase::None => 0,
        EventPhase::Capturing => 1,
        EventPhase::AtTarget => 2,
        EventPhase::Bubbling => 3,
    }
}

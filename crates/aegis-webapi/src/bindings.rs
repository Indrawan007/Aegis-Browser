use std::cell::RefCell;
use std::rc::Rc;

use aegis_dom::{NodeId, NodeKind};
use aegis_ipc::ConsoleLevel;
use aegis_js::{
    FunctionId, HostCall, HostMethod, HostObjectRef, HostObjectType, HostProperty, HostValue,
    JsError,
};

use crate::events::dispatch_event_with;
use crate::markup::{insert_adjacent_html, set_inner_html, to_html};
use crate::query;
use crate::state::{
    WebState, arg_bool, arg_function, arg_string, expose_node, resolve_event_ref, resolve_node_ref,
    stringify,
};

const MAX_LISTENERS: usize = 65_536;
const MAX_CONSOLE_MESSAGES: usize = 4_096;

fn getter(
    handler: impl Fn(&HostObjectRef) -> Result<HostValue, JsError> + 'static,
) -> HostProperty {
    HostProperty::getter(Rc::new(handler))
}

fn accessor(
    get: impl Fn(&HostObjectRef) -> Result<HostValue, JsError> + 'static,
    set: impl Fn(&HostObjectRef, &HostValue) -> Result<(), JsError> + 'static,
) -> HostProperty {
    HostProperty::accessor(Rc::new(get), Rc::new(set))
}

fn method(
    name: &str,
    arity: usize,
    handler: impl Fn(&HostObjectRef, &mut HostCall<'_>, &[HostValue]) -> Result<HostValue, JsError>
    + 'static,
) -> HostMethod {
    HostMethod::new(name, arity, Rc::new(handler))
}

fn host_error(error: impl std::fmt::Display) -> JsError {
    JsError::host(error.to_string())
}

fn resolve_this(
    state: &Rc<RefCell<WebState>>,
    reference: &HostObjectRef,
) -> Result<NodeId, JsError> {
    let state_ref = state.borrow();
    resolve_node_ref(&state_ref, reference)
}

fn find_element_by_tag(state: &WebState, tag: &str) -> Option<NodeId> {
    let root = state.document.document_element()?;
    state.document.descendants(root).ok()?.find(|&candidate| {
        state
            .document
            .node(candidate)
            .ok()
            .is_some_and(|node| match node.kind() {
                NodeKind::Element(element) => element.name().eq_ignore_ascii_case(tag),
                _ => false,
            })
    })
}

fn node_type(node: &aegis_dom::Node) -> f64 {
    match node.kind() {
        NodeKind::Document => 9.0,
        NodeKind::Doctype(_) => 10.0,
        NodeKind::Element(_) => 1.0,
        NodeKind::Text(_) => 3.0,
        NodeKind::Comment(_) => 8.0,
    }
}

fn node_name(node: &aegis_dom::Node) -> String {
    match node.kind() {
        NodeKind::Document => "#document".into(),
        NodeKind::Doctype(data) => data.name.to_ascii_uppercase(),
        NodeKind::Element(data) => data.name().to_ascii_uppercase(),
        NodeKind::Text(_) => "#text".into(),
        NodeKind::Comment(_) => "#comment".into(),
    }
}

fn append_child(
    state: &Rc<RefCell<WebState>>,
    reference: &HostObjectRef,
    args: &[HostValue],
) -> Result<HostValue, JsError> {
    let mut state_ref = state.borrow_mut();
    let parent = resolve_node_ref(&state_ref, reference)?;
    let child = match args.first() {
        Some(HostValue::Object(child_ref)) => resolve_node_ref(&state_ref, child_ref)?,
        Some(_) => return Err(JsError::host("appendChild expects a DOM node")),
        None => return Err(JsError::host("missing child argument")),
    };
    state_ref
        .document
        .append_child(parent, child)
        .map_err(host_error)?;
    Ok(expose_node(&mut state_ref, child))
}

fn remove_child(
    state: &Rc<RefCell<WebState>>,
    reference: &HostObjectRef,
    args: &[HostValue],
) -> Result<HostValue, JsError> {
    let mut state_ref = state.borrow_mut();
    let parent = resolve_node_ref(&state_ref, reference)?;
    let child = match args.first() {
        Some(HostValue::Object(child_ref)) => resolve_node_ref(&state_ref, child_ref)?,
        Some(_) => return Err(JsError::host("removeChild expects a DOM node")),
        None => return Err(JsError::host("missing child argument")),
    };
    state_ref
        .document
        .remove_child(parent, child)
        .map_err(host_error)?;
    Ok(expose_node(&mut state_ref, child))
}

fn insert_before(
    state: &Rc<RefCell<WebState>>,
    reference: &HostObjectRef,
    args: &[HostValue],
) -> Result<HostValue, JsError> {
    let mut state_ref = state.borrow_mut();
    let parent = resolve_node_ref(&state_ref, reference)?;
    let child = match args.first() {
        Some(HostValue::Object(child_ref)) => resolve_node_ref(&state_ref, child_ref)?,
        Some(_) => return Err(JsError::host("insertBefore expects a DOM node")),
        None => return Err(JsError::host("missing new child argument")),
    };
    let before = match args.get(1) {
        Some(HostValue::Object(before_ref)) => Some(resolve_node_ref(&state_ref, before_ref)?),
        Some(HostValue::Null | HostValue::Undefined) | None => None,
        Some(_) => return Err(JsError::host("reference node must be a DOM node or null")),
    };
    state_ref
        .document
        .insert_before(parent, child, before)
        .map_err(host_error)?;
    Ok(expose_node(&mut state_ref, child))
}

fn add_event_listener(
    state: &Rc<RefCell<WebState>>,
    reference: &HostObjectRef,
    args: &[HostValue],
) -> Result<HostValue, JsError> {
    let event_type = arg_string(args, 0, "event type")?;
    let callback = arg_function(args, 1, "event listener")?;
    let capture = arg_bool(args, 2);
    let mut state_ref = state.borrow_mut();
    let target = resolve_node_ref(&state_ref, reference)?;
    state_ref.document.node(target).map_err(host_error)?;
    let duplicate = state_ref.listeners.iter().any(|entry| {
        entry.target == target
            && entry.event_type == event_type
            && entry.capture == capture
            && entry.callback == callback
    });
    if !duplicate {
        if state_ref.listeners.len() >= MAX_LISTENERS {
            return Err(JsError::host("too many event listeners"));
        }
        let id = state_ref.next_listener_id;
        state_ref.next_listener_id = state_ref.next_listener_id.saturating_add(1).max(1);
        state_ref.listeners.push(crate::state::ListenerEntry {
            id,
            target,
            event_type,
            capture,
            once: false,
            callback,
        });
    }
    Ok(HostValue::Undefined)
}

fn remove_event_listener(
    state: &Rc<RefCell<WebState>>,
    reference: &HostObjectRef,
    args: &[HostValue],
) -> Result<HostValue, JsError> {
    let event_type = arg_string(args, 0, "event type")?;
    let callback = arg_function(args, 1, "event listener")?;
    let capture = arg_bool(args, 2);
    let mut state_ref = state.borrow_mut();
    let target = resolve_node_ref(&state_ref, reference)?;
    state_ref.listeners.retain(|entry| {
        !(entry.target == target
            && entry.event_type == event_type
            && entry.capture == capture
            && entry.callback == callback)
    });
    Ok(HostValue::Undefined)
}

fn dispatch_js_event(
    state: &Rc<RefCell<WebState>>,
    reference: &HostObjectRef,
    args: &[HostValue],
    call: &mut HostCall<'_>,
) -> Result<HostValue, JsError> {
    let target = resolve_this(state, reference)?;
    let event_id = match args.first() {
        Some(HostValue::Object(event_ref)) => {
            let state_ref = state.borrow();
            resolve_event_ref(&state_ref, event_ref)?
        }
        Some(_) => return Err(JsError::host("dispatchEvent expects an Event")),
        None => return Err(JsError::host("missing event argument")),
    };

    dispatch_event_with(state, target, event_id, |callback, this, args| {
        call.call_function_with_this(callback, this.as_ref(), args)
    })?;

    let default_prevented = state
        .borrow()
        .events
        .get(&event_id)
        .is_some_and(|event| event.default_prevented);
    Ok(HostValue::Bool(!default_prevented))
}

fn node_spec(state: &Rc<RefCell<WebState>>) -> HostObjectType {
    let getter_state = Rc::clone(state);
    let name_state = Rc::clone(state);
    let tag_state = Rc::clone(state);
    let local_name_state = Rc::clone(state);
    let id_state = Rc::clone(state);
    let id_set_state = Rc::clone(state);
    let class_state = Rc::clone(state);
    let class_set_state = Rc::clone(state);
    let text_state = Rc::clone(state);
    let text_set_state = Rc::clone(state);
    let parent_state = Rc::clone(state);
    let parent_el_state = Rc::clone(state);
    let first_state = Rc::clone(state);
    let last_state = Rc::clone(state);
    let next_state = Rc::clone(state);
    let prev_state = Rc::clone(state);

    let mut spec = HostObjectType::new("Node")
        .property(
            "nodeType",
            getter(move |reference| {
                let state_ref = getter_state.borrow();
                let id = resolve_node_ref(&state_ref, reference)?;
                let node = state_ref.document.node(id).map_err(host_error)?;
                Ok(HostValue::Number(node_type(node)))
            }),
        )
        .property(
            "nodeName",
            getter(move |reference| {
                let state_ref = name_state.borrow();
                let id = resolve_node_ref(&state_ref, reference)?;
                let node = state_ref.document.node(id).map_err(host_error)?;
                Ok(HostValue::String(node_name(node)))
            }),
        )
        .property(
            "tagName",
            getter(move |reference| {
                let state_ref = tag_state.borrow();
                let id = resolve_node_ref(&state_ref, reference)?;
                let node = state_ref.document.node(id).map_err(host_error)?;
                match node.kind() {
                    NodeKind::Element(data) => {
                        Ok(HostValue::String(data.name().to_ascii_uppercase()))
                    }
                    _ => Ok(HostValue::Null),
                }
            }),
        )
        .property(
            "localName",
            getter(move |reference| {
                let state_ref = local_name_state.borrow();
                let id = resolve_node_ref(&state_ref, reference)?;
                let node = state_ref.document.node(id).map_err(host_error)?;
                match node.kind() {
                    NodeKind::Element(data) => Ok(HostValue::String(data.name().to_owned())),
                    _ => Ok(HostValue::Null),
                }
            }),
        )
        .property(
            "id",
            accessor(
                move |reference| {
                    let state_ref = id_state.borrow();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    let value = state_ref
                        .document
                        .attribute(id, "id")
                        .map_err(host_error)?
                        .unwrap_or("")
                        .to_owned();
                    Ok(HostValue::String(value))
                },
                move |reference, value| {
                    let mut state_ref = id_set_state.borrow_mut();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    state_ref
                        .document
                        .set_attribute(id, "id", &stringify(value))
                        .map_err(host_error)
                },
            ),
        )
        .property(
            "className",
            accessor(
                move |reference| {
                    let state_ref = class_state.borrow();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    let value = state_ref
                        .document
                        .attribute(id, "class")
                        .map_err(host_error)?
                        .unwrap_or("")
                        .to_owned();
                    Ok(HostValue::String(value))
                },
                move |reference, value| {
                    let mut state_ref = class_set_state.borrow_mut();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    state_ref
                        .document
                        .set_attribute(id, "class", &stringify(value))
                        .map_err(host_error)
                },
            ),
        )
        .property(
            "textContent",
            accessor(
                move |reference| {
                    let state_ref = text_state.borrow();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    let text = state_ref.document.text_content(id).map_err(host_error)?;
                    Ok(HostValue::String(text))
                },
                move |reference, value| {
                    let mut state_ref = text_set_state.borrow_mut();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    state_ref
                        .document
                        .set_text_content(id, &stringify(value))
                        .map_err(host_error)
                },
            ),
        )
        .property(
            "parentNode",
            getter(move |reference| {
                let mut state_ref = parent_state.borrow_mut();
                let id = resolve_node_ref(&state_ref, reference)?;
                let parent = state_ref.document.node(id).map_err(host_error)?.parent();
                Ok(match parent {
                    Some(parent) => expose_node(&mut state_ref, parent),
                    None => HostValue::Null,
                })
            }),
        )
        .property(
            "parentElement",
            getter(move |reference| {
                let mut state_ref = parent_el_state.borrow_mut();
                let id = resolve_node_ref(&state_ref, reference)?;
                let parent = state_ref.document.node(id).map_err(host_error)?.parent();
                match parent {
                    Some(parent)
                        if state_ref
                            .document
                            .node(parent)
                            .is_ok_and(|node| node.kind().is_element()) =>
                    {
                        Ok(expose_node(&mut state_ref, parent))
                    }
                    _ => Ok(HostValue::Null),
                }
            }),
        )
        .property(
            "firstChild",
            getter(move |reference| {
                let mut state_ref = first_state.borrow_mut();
                let id = resolve_node_ref(&state_ref, reference)?;
                let child = state_ref
                    .document
                    .node(id)
                    .map_err(host_error)?
                    .first_child();
                Ok(match child {
                    Some(child) => expose_node(&mut state_ref, child),
                    None => HostValue::Null,
                })
            }),
        )
        .property(
            "lastChild",
            getter(move |reference| {
                let mut state_ref = last_state.borrow_mut();
                let id = resolve_node_ref(&state_ref, reference)?;
                let child = state_ref
                    .document
                    .node(id)
                    .map_err(host_error)?
                    .last_child();
                Ok(match child {
                    Some(child) => expose_node(&mut state_ref, child),
                    None => HostValue::Null,
                })
            }),
        )
        .property(
            "nextSibling",
            getter(move |reference| {
                let mut state_ref = next_state.borrow_mut();
                let id = resolve_node_ref(&state_ref, reference)?;
                let sibling = state_ref.document.next_sibling(id).map_err(host_error)?;
                Ok(match sibling {
                    Some(sibling) => expose_node(&mut state_ref, sibling),
                    None => HostValue::Null,
                })
            }),
        )
        .property(
            "previousSibling",
            getter(move |reference| {
                let mut state_ref = prev_state.borrow_mut();
                let id = resolve_node_ref(&state_ref, reference)?;
                let sibling = state_ref
                    .document
                    .previous_sibling(id)
                    .map_err(host_error)?;
                Ok(match sibling {
                    Some(sibling) => expose_node(&mut state_ref, sibling),
                    None => HostValue::Null,
                })
            }),
        );

    spec = add_query_methods(spec, state);
    spec = add_element_api(spec, state);

    let state_append = Rc::clone(state);
    spec = spec.method(method("appendChild", 1, move |reference, _call, args| {
        append_child(&state_append, reference, args)
    }));
    let state_remove = Rc::clone(state);
    spec = spec.method(method("removeChild", 1, move |reference, _call, args| {
        remove_child(&state_remove, reference, args)
    }));
    let state_insert = Rc::clone(state);
    spec = spec.method(method("insertBefore", 2, move |reference, _call, args| {
        insert_before(&state_insert, reference, args)
    }));

    let attr_get = Rc::clone(state);
    spec = spec.method(method("getAttribute", 1, move |reference, _call, args| {
        let name = arg_string(args, 0, "attribute name")?;
        let state_ref = attr_get.borrow();
        let id = resolve_node_ref(&state_ref, reference)?;
        let value = state_ref
            .document
            .attribute(id, &name)
            .map_err(host_error)?;
        Ok(match value {
            Some(value) => HostValue::String(value.to_owned()),
            None => HostValue::Null,
        })
    }));
    let attr_set = Rc::clone(state);
    spec = spec.method(method("setAttribute", 2, move |reference, _call, args| {
        let name = arg_string(args, 0, "attribute name")?;
        let value = args
            .get(1)
            .map(stringify)
            .ok_or_else(|| JsError::host("missing attribute value"))?;
        let mut state_ref = attr_set.borrow_mut();
        let id = resolve_node_ref(&state_ref, reference)?;
        state_ref
            .document
            .set_attribute(id, &name, &value)
            .map_err(host_error)?;
        Ok(HostValue::Undefined)
    }));
    let attr_remove = Rc::clone(state);
    spec = spec.method(method(
        "removeAttribute",
        1,
        move |reference, _call, args| {
            let name = arg_string(args, 0, "attribute name")?;
            let mut state_ref = attr_remove.borrow_mut();
            let id = resolve_node_ref(&state_ref, reference)?;
            state_ref
                .document
                .remove_attribute(id, &name)
                .map_err(host_error)?;
            Ok(HostValue::Undefined)
        },
    ));
    let attr_has = Rc::clone(state);
    spec = spec.method(method("hasAttribute", 1, move |reference, _call, args| {
        let name = arg_string(args, 0, "attribute name")?;
        let state_ref = attr_has.borrow();
        let id = resolve_node_ref(&state_ref, reference)?;
        let present = state_ref
            .document
            .attribute(id, &name)
            .map_err(host_error)?
            .is_some();
        Ok(HostValue::Bool(present))
    }));

    let contains_state = Rc::clone(state);
    spec = spec.method(method("contains", 1, move |reference, _call, args| {
        let state_ref = contains_state.borrow();
        let target = resolve_node_ref(&state_ref, reference)?;
        let other = match args.first() {
            Some(HostValue::Object(other_ref)) => resolve_node_ref(&state_ref, other_ref).ok(),
            Some(HostValue::Null | HostValue::Undefined) | None => None,
            Some(_) => return Err(JsError::host("contains expects a DOM node")),
        };
        let Some(mut cursor) = other else {
            return Ok(HostValue::Bool(false));
        };
        loop {
            if cursor == target {
                return Ok(HostValue::Bool(true));
            }
            match state_ref
                .document
                .node(cursor)
                .ok()
                .and_then(|node| node.parent())
            {
                Some(parent) => cursor = parent,
                None => return Ok(HostValue::Bool(false)),
            }
        }
    }));

    let add_state = Rc::clone(state);
    spec = spec.method(method(
        "addEventListener",
        3,
        move |reference, _call, args| add_event_listener(&add_state, reference, args),
    ));
    let remove_state = Rc::clone(state);
    spec = spec.method(method(
        "removeEventListener",
        3,
        move |reference, _call, args| remove_event_listener(&remove_state, reference, args),
    ));
    let dispatch_state = Rc::clone(state);
    spec = spec.method(method("dispatchEvent", 1, move |reference, call, args| {
        dispatch_js_event(&dispatch_state, reference, args, call)
    }));
    spec
}

/// Lookups available on both the document and its nodes.
fn add_query_methods(
    mut spec: HostObjectType,
    state: &Rc<RefCell<WebState>>,
) -> HostObjectType {
    type Lookup = fn(&WebState, NodeId, &str) -> Result<Vec<NodeId>, JsError>;
    let lookups: [(&str, Lookup); 3] = [
        ("querySelectorAll", query::select),
        ("getElementsByTagName", query::by_tag_name),
        ("getElementsByClassName", query::by_class_name),
    ];
    for (name, lookup) in lookups {
        let state = Rc::clone(state);
        spec = spec.method(method(name, 1, move |reference, _call, args| {
            let argument = arg_string(args, 0, "selector")?;
            let mut state_ref = state.borrow_mut();
            let root = resolve_node_ref(&state_ref, reference)?;
            let nodes = lookup(&state_ref, root, &argument)?;
            Ok(expose_nodes(&mut state_ref, &nodes))
        }));
    }
    let state = Rc::clone(state);
    spec.method(method(
        "querySelector",
        1,
        move |reference, _call, args| {
            let selector = arg_string(args, 0, "selector")?;
            let mut state_ref = state.borrow_mut();
            let root = resolve_node_ref(&state_ref, reference)?;
            let found = query::select_first(&state_ref, root, &selector)?;
            Ok(expose_optional(&mut state_ref, found))
        },
    ))
}

/// Relations between elements, HTML text, and insertion of several nodes.
fn add_element_api(mut spec: HostObjectType, state: &Rc<RefCell<WebState>>) -> HostObjectType {
    for name in ["lang", "title", "dir"] {
        let get_state = Rc::clone(state);
        let set_state = Rc::clone(state);
        spec = spec.property(
            name,
            accessor(
                move |reference| {
                    let state_ref = get_state.borrow();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    let value = state_ref.document.attribute(id, name).map_err(host_error)?;
                    Ok(HostValue::String(value.unwrap_or("").to_owned()))
                },
                move |reference, value| {
                    let mut state_ref = set_state.borrow_mut();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    state_ref
                        .document
                        .set_attribute(id, name, &stringify(value))
                        .map_err(host_error)
                },
            ),
        );
    }

    let nodes_state = Rc::clone(state);
    let children_state = Rc::clone(state);
    let count_state = Rc::clone(state);
    spec = spec
        .property(
            "childNodes",
            getter(move |reference| {
                let mut state_ref = nodes_state.borrow_mut();
                let id = resolve_node_ref(&state_ref, reference)?;
                let children = state_ref.document.node(id).map_err(host_error)?.children();
                let children = children.to_vec();
                Ok(expose_nodes(&mut state_ref, &children))
            }),
        )
        .property(
            "children",
            getter(move |reference| {
                let mut state_ref = children_state.borrow_mut();
                let id = resolve_node_ref(&state_ref, reference)?;
                let children = query::child_elements(&state_ref.document, id)?;
                Ok(expose_nodes(&mut state_ref, &children))
            }),
        )
        .property(
            "childElementCount",
            getter(move |reference| {
                let state_ref = count_state.borrow();
                let id = resolve_node_ref(&state_ref, reference)?;
                let children = query::child_elements(&state_ref.document, id)?;
                Ok(HostValue::Number(children.len() as f64))
            }),
        );

    type Relation = fn(&aegis_dom::Document, NodeId) -> Result<Option<NodeId>, JsError>;
    let relations: [(&str, Relation); 4] = [
        ("firstElementChild", |document, node| {
            Ok(query::child_elements(document, node)?.first().copied())
        }),
        ("lastElementChild", |document, node| {
            Ok(query::child_elements(document, node)?.last().copied())
        }),
        ("nextElementSibling", |document, node| {
            query::sibling_element(document, node, 1)
        }),
        ("previousElementSibling", |document, node| {
            query::sibling_element(document, node, -1)
        }),
    ];
    for (name, relation) in relations {
        let state = Rc::clone(state);
        spec = spec.property(
            name,
            getter(move |reference| {
                let mut state_ref = state.borrow_mut();
                let id = resolve_node_ref(&state_ref, reference)?;
                let related = relation(&state_ref.document, id)?;
                Ok(expose_optional(&mut state_ref, related))
            }),
        );
    }

    let get_state = Rc::clone(state);
    let set_state = Rc::clone(state);
    let outer_state = Rc::clone(state);
    spec = spec
        .property(
            "innerHTML",
            accessor(
                move |reference| {
                    let state_ref = get_state.borrow();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    to_html(&state_ref.document, id, false).map(HostValue::String)
                },
                move |reference, value| {
                    let mut state_ref = set_state.borrow_mut();
                    let id = resolve_node_ref(&state_ref, reference)?;
                    let html = match value {
                        HostValue::Null => String::new(),
                        value => stringify(value),
                    };
                    set_inner_html(&mut state_ref, id, &html)
                },
            ),
        )
        .property(
            "outerHTML",
            getter(move |reference| {
                let state_ref = outer_state.borrow();
                let id = resolve_node_ref(&state_ref, reference)?;
                to_html(&state_ref.document, id, true).map(HostValue::String)
            }),
        );

    let html_state = Rc::clone(state);
    spec = spec.method(method(
        "insertAdjacentHTML",
        2,
        move |reference, _call, args| {
            let position = arg_string(args, 0, "position")?;
            let html = args.get(1).map(stringify).unwrap_or_default();
            let mut state_ref = html_state.borrow_mut();
            let id = resolve_node_ref(&state_ref, reference)?;
            insert_adjacent_html(&mut state_ref, id, &position, &html)?;
            Ok(HostValue::Undefined)
        },
    ));

    for (name, place) in [
        ("prepend", Place::Prepend),
        ("append", Place::Append),
        ("before", Place::Before),
        ("after", Place::After),
    ] {
        let state = Rc::clone(state);
        spec = spec.method(method(name, 0, move |reference, _call, args| {
            insert_nodes(&state, reference, place, args)
        }));
    }
    let remove_state = Rc::clone(state);
    spec = spec.method(method("remove", 0, move |reference, _call, _args| {
        let mut state_ref = remove_state.borrow_mut();
        let id = resolve_node_ref(&state_ref, reference)?;
        let parent = state_ref.document.node(id).map_err(host_error)?.parent();
        if let Some(parent) = parent {
            state_ref
                .document
                .remove_child(parent, id)
                .map_err(host_error)?;
        }
        Ok(HostValue::Undefined)
    }));

    let matches_state = Rc::clone(state);
    spec = spec.method(method("matches", 1, move |reference, _call, args| {
        let selector = arg_string(args, 0, "selector")?;
        let state_ref = matches_state.borrow();
        let id = resolve_node_ref(&state_ref, reference)?;
        query::matches(&state_ref, id, &selector).map(HostValue::Bool)
    }));
    let closest_state = Rc::clone(state);
    spec.method(method("closest", 1, move |reference, _call, args| {
        let selector = arg_string(args, 0, "selector")?;
        let mut state_ref = closest_state.borrow_mut();
        let id = resolve_node_ref(&state_ref, reference)?;
        let found = query::closest(&state_ref, id, &selector)?;
        Ok(expose_optional(&mut state_ref, found))
    }))
}

fn expose_nodes(state: &mut WebState, nodes: &[NodeId]) -> HostValue {
    HostValue::List(nodes.iter().map(|&node| expose_node(state, node)).collect())
}

fn expose_optional(state: &mut WebState, node: Option<NodeId>) -> HostValue {
    node.map_or(HostValue::Null, |node| expose_node(state, node))
}

#[derive(Clone, Copy)]
enum Place {
    Prepend,
    Append,
    Before,
    After,
}

/// Insert nodes, or strings as text, relative to a node.
fn insert_nodes(
    state: &Rc<RefCell<WebState>>,
    reference: &HostObjectRef,
    place: Place,
    args: &[HostValue],
) -> Result<HostValue, JsError> {
    let mut state_ref = state.borrow_mut();
    let target = resolve_node_ref(&state_ref, reference)?;
    let mut nodes = Vec::with_capacity(args.len());
    for arg in args {
        nodes.push(match arg {
            HostValue::Object(node) => resolve_node_ref(&state_ref, node)?,
            text => state_ref.document.create_text(stringify(text)),
        });
    }
    let document = &mut state_ref.document;
    let target_node = document.node(target).map_err(host_error)?;
    let (parent, mut before) = match place {
        Place::Prepend => (Some(target), target_node.first_child()),
        Place::Append => (Some(target), None),
        Place::Before => (target_node.parent(), Some(target)),
        Place::After => (
            target_node.parent(),
            document.next_sibling(target).map_err(host_error)?,
        ),
    };
    let Some(parent) = parent else {
        return Ok(HostValue::Undefined);
    };
    // The nodes may come from this very place.
    while let Some(node) = before
        && nodes.contains(&node)
    {
        before = document.next_sibling(node).map_err(host_error)?;
    }
    for node in nodes {
        document
            .insert_before(parent, node, before)
            .map_err(host_error)?;
    }
    Ok(HostValue::Undefined)
}

/// The same answers for every user, so that they do not tell users apart.
fn navigator_spec() -> HostObjectType {
    HostObjectType::new("Navigator")
        .property(
            "language",
            getter(|_| Ok(HostValue::String("en-US".into()))),
        )
        .property(
            "languages",
            getter(|_| {
                let languages = ["en-US", "en"].map(|language| HostValue::String(language.into()));
                Ok(HostValue::List(languages.into()))
            }),
        )
}

fn document_spec(state: &Rc<RefCell<WebState>>) -> HostObjectType {
    let doc_element_state = Rc::clone(state);
    let body_state = Rc::clone(state);
    let head_state = Rc::clone(state);
    let text_state = Rc::clone(state);

    let mut spec = HostObjectType::new("Document")
        .property("nodeType", getter(|_| Ok(HostValue::Number(9.0))))
        .property(
            "nodeName",
            getter(|_| Ok(HostValue::String("#document".into()))),
        )
        .property(
            "documentElement",
            getter(move |_| {
                let mut state_ref = doc_element_state.borrow_mut();
                let element = state_ref.document.document_element();
                Ok(match element {
                    Some(element) => expose_node(&mut state_ref, element),
                    None => HostValue::Null,
                })
            }),
        )
        .property(
            "body",
            getter(move |_| {
                let mut state_ref = body_state.borrow_mut();
                let element = find_element_by_tag(&state_ref, "body");
                Ok(match element {
                    Some(element) => expose_node(&mut state_ref, element),
                    None => HostValue::Null,
                })
            }),
        )
        .property(
            "head",
            getter(move |_| {
                let mut state_ref = head_state.borrow_mut();
                let element = find_element_by_tag(&state_ref, "head");
                Ok(match element {
                    Some(element) => expose_node(&mut state_ref, element),
                    None => HostValue::Null,
                })
            }),
        )
        .property(
            "textContent",
            getter(move |_| {
                let state_ref = text_state.borrow();
                let text = state_ref
                    .document
                    .text_content(state_ref.document.root())
                    .map_err(host_error)?;
                Ok(HostValue::String(text))
            }),
        );

    spec = add_query_methods(spec, state);

    let id_state = Rc::clone(state);
    spec = spec.method(method(
        "getElementById",
        1,
        move |_reference, _call, args| {
            let id = arg_string(args, 0, "id")?;
            let mut state_ref = id_state.borrow_mut();
            let element = state_ref.document.get_element_by_id(&id);
            Ok(match element {
                Some(element) => expose_node(&mut state_ref, element),
                None => HostValue::Null,
            })
        },
    ));

    let create_state = Rc::clone(state);
    spec = spec.method(method(
        "createElement",
        1,
        move |_reference, _call, args| {
            let name = arg_string(args, 0, "element name")?;
            let mut state_ref = create_state.borrow_mut();
            let element = state_ref
                .document
                .create_element(&name)
                .map_err(host_error)?;
            Ok(expose_node(&mut state_ref, element))
        },
    ));

    let text_create_state = Rc::clone(state);
    spec = spec.method(method(
        "createTextNode",
        1,
        move |_reference, _call, args| {
            let text = args.first().map(stringify).unwrap_or_default();
            let mut state_ref = text_create_state.borrow_mut();
            let text = state_ref.document.create_text(text);
            Ok(expose_node(&mut state_ref, text))
        },
    ));

    let comment_create_state = Rc::clone(state);
    spec = spec.method(method(
        "createComment",
        1,
        move |_reference, _call, args| {
            let text = args.first().map(stringify).unwrap_or_default();
            let mut state_ref = comment_create_state.borrow_mut();
            let comment = state_ref.document.create_comment(text);
            Ok(expose_node(&mut state_ref, comment))
        },
    ));

    let event_state = Rc::clone(state);
    spec = spec.method(method("createEvent", 1, move |_reference, _call, args| {
        let event_type = arg_string(args, 0, "event type")?;
        let bubbles = arg_bool(args, 1);
        let cancelable = arg_bool(args, 2);
        let mut state_ref = event_state.borrow_mut();
        Ok(crate::state::create_event(&mut state_ref, event_type, bubbles, cancelable).1)
    }));

    let append_state = Rc::clone(state);
    spec = spec.method(method("appendChild", 1, move |reference, _call, args| {
        append_child(&append_state, reference, args)
    }));
    let remove_state = Rc::clone(state);
    spec = spec.method(method("removeChild", 1, move |reference, _call, args| {
        remove_child(&remove_state, reference, args)
    }));
    let insert_state = Rc::clone(state);
    spec = spec.method(method("insertBefore", 2, move |reference, _call, args| {
        insert_before(&insert_state, reference, args)
    }));
    let add_state = Rc::clone(state);
    spec = spec.method(method(
        "addEventListener",
        3,
        move |reference, _call, args| add_event_listener(&add_state, reference, args),
    ));
    let remove_listener_state = Rc::clone(state);
    spec = spec.method(method(
        "removeEventListener",
        3,
        move |reference, _call, args| {
            remove_event_listener(&remove_listener_state, reference, args)
        },
    ));
    let dispatch_state = Rc::clone(state);
    spec = spec.method(method("dispatchEvent", 1, move |reference, call, args| {
        dispatch_js_event(&dispatch_state, reference, args, call)
    }));
    spec
}

fn event_spec(state: &Rc<RefCell<WebState>>) -> HostObjectType {
    let type_state = Rc::clone(state);
    let bubbles_state = Rc::clone(state);
    let cancelable_state = Rc::clone(state);
    let prevented_state = Rc::clone(state);
    let target_state = Rc::clone(state);
    let current_state = Rc::clone(state);
    let phase_state = Rc::clone(state);

    let mut spec = HostObjectType::new("Event")
        .property(
            "type",
            getter(move |reference| {
                let state_ref = type_state.borrow();
                let id = resolve_event_ref(&state_ref, reference)?;
                Ok(HostValue::String(state_ref.events[&id].event_type.clone()))
            }),
        )
        .property(
            "bubbles",
            getter(move |reference| {
                let state_ref = bubbles_state.borrow();
                let id = resolve_event_ref(&state_ref, reference)?;
                Ok(HostValue::Bool(state_ref.events[&id].bubbles))
            }),
        )
        .property(
            "cancelable",
            getter(move |reference| {
                let state_ref = cancelable_state.borrow();
                let id = resolve_event_ref(&state_ref, reference)?;
                Ok(HostValue::Bool(state_ref.events[&id].cancelable))
            }),
        )
        .property(
            "defaultPrevented",
            getter(move |reference| {
                let state_ref = prevented_state.borrow();
                let id = resolve_event_ref(&state_ref, reference)?;
                Ok(HostValue::Bool(state_ref.events[&id].default_prevented))
            }),
        )
        .property(
            "target",
            getter(move |reference| {
                let mut state_ref = target_state.borrow_mut();
                let id = resolve_event_ref(&state_ref, reference)?;
                let target = state_ref.events[&id].target;
                Ok(match target {
                    Some(target) => expose_node(&mut state_ref, target),
                    None => HostValue::Null,
                })
            }),
        )
        .property(
            "currentTarget",
            getter(move |reference| {
                let mut state_ref = current_state.borrow_mut();
                let id = resolve_event_ref(&state_ref, reference)?;
                let target = state_ref.events[&id].current_target;
                Ok(match target {
                    Some(target) => expose_node(&mut state_ref, target),
                    None => HostValue::Null,
                })
            }),
        )
        .property(
            "eventPhase",
            getter(move |reference| {
                let state_ref = phase_state.borrow();
                let id = resolve_event_ref(&state_ref, reference)?;
                Ok(HostValue::Number(f64::from(state_ref.events[&id].phase)))
            }),
        );

    let prevent_state = Rc::clone(state);
    spec = spec.method(method(
        "preventDefault",
        0,
        move |reference, _call, _args| {
            let mut state_ref = prevent_state.borrow_mut();
            let id = resolve_event_ref(&state_ref, reference)?;
            if let Some(event) = state_ref.events.get_mut(&id) {
                if event.cancelable {
                    event.default_prevented = true;
                }
            }
            Ok(HostValue::Undefined)
        },
    ));
    let stop_state = Rc::clone(state);
    spec = spec.method(method(
        "stopPropagation",
        0,
        move |reference, _call, _args| {
            let mut state_ref = stop_state.borrow_mut();
            let id = resolve_event_ref(&state_ref, reference)?;
            if let Some(event) = state_ref.events.get_mut(&id) {
                event.propagation_stopped = true;
            }
            Ok(HostValue::Undefined)
        },
    ));
    let stop_immediate_state = Rc::clone(state);
    spec = spec.method(method(
        "stopImmediatePropagation",
        0,
        move |reference, _call, _args| {
            let mut state_ref = stop_immediate_state.borrow_mut();
            let id = resolve_event_ref(&state_ref, reference)?;
            if let Some(event) = state_ref.events.get_mut(&id) {
                event.propagation_stopped = true;
                event.immediate_stopped = true;
            }
            Ok(HostValue::Undefined)
        },
    ));
    spec
}

fn console_spec(state: &Rc<RefCell<WebState>>) -> HostObjectType {
    let mut spec = HostObjectType::new("Console");
    for (name, level) in [
        ("log", ConsoleLevel::Log),
        ("info", ConsoleLevel::Info),
        ("warn", ConsoleLevel::Warn),
        ("error", ConsoleLevel::Error),
        ("debug", ConsoleLevel::Debug),
    ] {
        let console_state = Rc::clone(state);
        spec = spec.method(method(name, 0, move |_reference, _call, args| {
            let text = args.iter().map(stringify).collect::<Vec<_>>().join(" ");
            let mut state_ref = console_state.borrow_mut();
            if state_ref.console.len() >= MAX_CONSOLE_MESSAGES {
                state_ref.console.remove(0);
            }
            state_ref
                .console
                .push(aegis_ipc::ConsoleMessage { level, text });
            Ok(HostValue::Undefined)
        }));
    }
    spec
}

pub(crate) fn register_bindings(
    runtime: &mut aegis_js::JsRuntime,
    state: &Rc<RefCell<WebState>>,
) -> Result<(), JsError> {
    runtime.register_host_type(document_spec(state))?;
    runtime.register_host_type(node_spec(state))?;
    runtime.register_host_type(event_spec(state))?;
    runtime.register_host_type(console_spec(state))?;
    runtime.register_host_type(navigator_spec())?;

    runtime.register_global_object("document", HostObjectRef::new("Document", "document"))?;
    runtime.register_global_object("console", HostObjectRef::new("Console", "console"))?;
    runtime
        .register_global_object("navigator", HostObjectRef::new("Navigator", "navigator"))?;
    runtime.register_global_alias("window")?;
    runtime.register_global_alias("self")?;
    runtime.register_global_alias("globalThis")?;

    let timer_timeout_state = Rc::clone(state);
    runtime.register_function(
        "setTimeout",
        2,
        Rc::new(move |_call, args| register_timer(&timer_timeout_state, args, false)),
    )?;
    let timer_interval_state = Rc::clone(state);
    runtime.register_function(
        "setInterval",
        2,
        Rc::new(move |_call, args| register_timer(&timer_interval_state, args, true)),
    )?;
    let clear_state = Rc::clone(state);
    runtime.register_function(
        "clearTimeout",
        1,
        Rc::new(move |_call, args| clear_timer(&clear_state, args)),
    )?;
    let clear_interval_state = Rc::clone(state);
    runtime.register_function(
        "clearInterval",
        1,
        Rc::new(move |_call, args| clear_timer(&clear_interval_state, args)),
    )?;
    let create_event_state = Rc::clone(state);
    runtime.register_function(
        "createEvent",
        3,
        Rc::new(move |_call, args| {
            let event_type = arg_string(args, 0, "event type")?;
            let bubbles = arg_bool(args, 1);
            let cancelable = arg_bool(args, 2);
            let mut state_ref = create_event_state.borrow_mut();
            Ok(crate::state::create_event(&mut state_ref, event_type, bubbles, cancelable).1)
        }),
    )?;
    Ok(())
}

fn register_timer(
    state: &Rc<RefCell<WebState>>,
    args: &[HostValue],
    repeat: bool,
) -> Result<HostValue, JsError> {
    let callback: FunctionId = arg_function(args, 0, "timer callback")?;
    let raw_delay = args
        .get(1)
        .and_then(HostValue::as_number)
        .filter(|value| value.is_finite())
        .unwrap_or(0.0);
    let delay = if raw_delay <= 0.0 {
        if repeat { 1 } else { 0 }
    } else if raw_delay >= u64::MAX as f64 {
        u64::MAX / 2
    } else {
        raw_delay as u64
    };
    let extra = args.get(2..).unwrap_or(&[]).to_vec();
    let mut state_ref = state.borrow_mut();
    if state_ref.timers.len() >= state_ref.max_timers {
        return Err(JsError::host("too many active timers"));
    }
    let id = state_ref.next_timer_id;
    state_ref.next_timer_id = state_ref.next_timer_id.saturating_add(1).max(1);
    let due = state_ref.now_ms.saturating_add(delay);
    state_ref.timers.push(crate::state::TimerEntry {
        id,
        callback,
        args: extra,
        due_ms: due,
        interval_ms: repeat.then_some(delay),
    });
    Ok(HostValue::Number(id as f64))
}

fn clear_timer(state: &Rc<RefCell<WebState>>, args: &[HostValue]) -> Result<HostValue, JsError> {
    let Some(number) = args.first().and_then(HostValue::as_number) else {
        return Ok(HostValue::Undefined);
    };
    if number.is_finite() && number >= 0.0 && number.fract() == 0.0 && number <= u64::MAX as f64 {
        let id = number as u64;
        state.borrow_mut().timers.retain(|timer| timer.id != id);
    }
    Ok(HostValue::Undefined)
}

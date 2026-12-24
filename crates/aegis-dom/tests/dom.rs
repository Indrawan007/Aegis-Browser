use std::cell::RefCell;
use std::rc::Rc;

use aegis_dom::{
    AddEventListenerOptions, ControlKind, DirtyFlags, Document, DocumentLifecycle, DomError, Event,
    EventPhase, Focus, NodeId, NodeKind, TextSelection,
};

fn element(document: &mut Document, name: &str) -> NodeId {
    document.create_element(name).expect("valid element name")
}

fn tag(document: &Document, id: NodeId) -> &str {
    document.tag_name(id).expect("element")
}

fn element_children(document: &Document, id: NodeId) -> Vec<NodeId> {
    document
        .node(id)
        .expect("node")
        .children()
        .iter()
        .copied()
        .filter(|&child| document.node(child).expect("node").is_element())
        .collect()
}

#[test]
fn new_document_has_document_root_and_is_valid() {
    let document = Document::new();

    assert_eq!(document.lifecycle(), DocumentLifecycle::Loading);
    assert!(matches!(
        document.node(document.root()).expect("root").kind(),
        NodeKind::Document
    ));
    assert_eq!(document.live_node_count(), 1);
    assert!(document.document_element().is_none());
    assert!(document.dirty().is_empty());
    document.check_invariants().expect("valid empty document");
}

#[test]
fn append_children_builds_tree_and_traversal_works() {
    let mut document = Document::new();
    let html = element(&mut document, "HTML");
    document
        .append_child(document.root(), html)
        .expect("append html");
    let head = element(&mut document, "head");
    let body = element(&mut document, "body");
    document.append_child(html, head).expect("append head");
    document.append_child(html, body).expect("append body");

    let title = element(&mut document, "title");
    document.append_child(head, title).expect("append title");
    let title_text = document.create_text("Hello");
    document
        .append_child(title, title_text)
        .expect("append text");
    let paragraph = element(&mut document, "p");
    document.append_child(body, paragraph).expect("append p");
    let bold = element(&mut document, "b");
    document.append_child(paragraph, bold).expect("append b");
    let text = document.create_text("world");
    document.append_child(bold, text).expect("append text");

    assert_eq!(tag(&document, html), "html");
    assert_eq!(document.document_element(), Some(html));
    assert_eq!(document.get_element_by_id("missing"), None);
    document
        .set_attribute(paragraph, "ID", "intro")
        .expect("set id");
    assert_eq!(document.get_element_by_id("intro"), Some(paragraph));

    let preorder: Vec<NodeId> = document.descendants(html).expect("descendants").collect();
    assert_eq!(
        preorder,
        vec![html, head, title, title_text, body, paragraph, bold, text]
    );

    let ancestors: Vec<NodeId> = document.ancestors(text).expect("ancestors").collect();
    assert_eq!(
        ancestors,
        vec![bold, paragraph, body, html, document.root()]
    );

    assert_eq!(document.text_content(body).expect("text"), "world");
    assert_eq!(document.text_content(bold).expect("text"), "world");
    assert_eq!(document.text_content(text).expect("text"), "world");
    assert!(document.check_invariants().is_ok());
}

#[test]
fn sibling_navigation_and_insert_before() {
    let mut document = Document::new();
    let parent = element(&mut document, "div");
    document
        .append_child(document.root(), parent)
        .expect("append");
    let a = element(&mut document, "a");
    let c = element(&mut document, "c");
    document.append_child(parent, a).expect("append a");
    document.append_child(parent, c).expect("append c");
    let b = element(&mut document, "b");
    document
        .insert_before(parent, b, Some(c))
        .expect("insert b");

    assert_eq!(
        element_children(&document, parent)
            .iter()
            .map(|&id| tag(&document, id))
            .collect::<Vec<_>>(),
        vec!["a", "b", "c"]
    );
    assert_eq!(document.previous_sibling(b).expect("prev"), Some(a));
    assert_eq!(document.next_sibling(b).expect("next"), Some(c));
    assert_eq!(document.previous_sibling(a).expect("prev"), None);
    assert_eq!(document.next_sibling(c).expect("next"), None);
    assert_eq!(document.previous_sibling(parent).expect("prev"), None);

    // Inserting before itself is a no-op.
    let before_self = document
        .insert_before(parent, b, Some(b))
        .expect("noop insert");
    assert_eq!(before_self, b);
    assert_eq!(document.next_sibling(b).expect("next"), Some(c));

    // Moving an existing node to the front detaches it first.
    document.insert_before(parent, c, Some(a)).expect("move c");
    let order: Vec<&str> = element_children(&document, parent)
        .iter()
        .map(|&id| tag(&document, id))
        .collect();
    assert_eq!(order, vec!["c", "a", "b"]);
    assert!(document.check_invariants().is_ok());
}

#[test]
fn moving_child_updates_old_parent() {
    let mut document = Document::new();
    let container = element(&mut document, "main");
    let first = element(&mut document, "div");
    let second = element(&mut document, "section");
    let child = element(&mut document, "span");
    document
        .append_child(document.root(), container)
        .expect("append");
    document
        .append_child(container, first)
        .expect("append first");
    document
        .append_child(container, second)
        .expect("append second");
    document.append_child(first, child).expect("append child");

    document.append_child(second, child).expect("move child");

    assert_eq!(
        document.node(container).expect("container").children(),
        &[first, second]
    );

    assert_eq!(document.node(child).expect("child").parent(), Some(second));
    assert!(document.node(first).expect("first").children().is_empty());
    assert_eq!(document.node(second).expect("second").children(), &[child]);
    assert!(document.check_invariants().is_ok());
}

#[test]
fn wrong_reference_and_removal_are_rejected() {
    let mut document = Document::new();
    let parent = element(&mut document, "div");
    let other = element(&mut document, "div");
    let child = element(&mut document, "span");
    document
        .append_child(document.root(), parent)
        .expect("append");
    document.append_child(other, child).expect("append child");

    assert_eq!(
        document.insert_before(parent, child, Some(child)),
        Err(DomError::NotAChild {
            node: child,
            parent
        })
    );
    assert_eq!(
        document.remove_child(parent, child),
        Err(DomError::NotAChild {
            node: child,
            parent
        })
    );

    let reference = element(&mut document, "em");
    document
        .append_child(parent, reference)
        .expect("append ref");
    let outsider = element(&mut document, "strong");
    assert_eq!(
        document.insert_before(parent, outsider, Some(other)),
        Err(DomError::NotAChild {
            node: other,
            parent
        })
    );
}

#[test]
fn cycles_and_self_insertion_are_rejected_without_mutation() {
    let mut document = Document::new();
    let outer = element(&mut document, "div");
    let middle = element(&mut document, "div");
    let inner = element(&mut document, "div");
    document
        .append_child(document.root(), outer)
        .expect("append");
    document.append_child(outer, middle).expect("append");
    document.append_child(middle, inner).expect("append");

    assert!(matches!(
        document.append_child(outer, outer),
        Err(DomError::HierarchyRequest(_))
    ));
    assert!(matches!(
        document.append_child(inner, outer),
        Err(DomError::HierarchyRequest(_))
    ));
    assert!(matches!(
        document.append_child(outer, document.root()),
        Err(DomError::HierarchyRequest(_))
    ));
    assert_eq!(
        document.node(outer).expect("outer").parent(),
        Some(document.root())
    );
    assert_eq!(document.node(inner).expect("inner").parent(), Some(middle));
    assert!(document.check_invariants().is_ok());
}

#[test]
fn document_child_constraints_are_enforced() {
    let mut document = Document::new();
    let root = document.root();

    let text = document.create_text("nope");
    assert!(matches!(
        document.append_child(root, text),
        Err(DomError::HierarchyRequest(_))
    ));

    let html = element(&mut document, "html");
    let doctype = document.create_doctype(aegis_dom::DoctypeData {
        name: "html".to_owned(),
        public_id: String::new(),
        system_id: String::new(),
    });
    document.append_child(root, html).expect("append html");

    assert!(matches!(
        document.append_child(root, doctype),
        Err(DomError::HierarchyRequest(_))
    ));

    let doctype_ok = document.create_doctype(aegis_dom::DoctypeData {
        name: "html".to_owned(),
        public_id: String::new(),
        system_id: String::new(),
    });
    let comment = document.create_comment("before");
    document
        .insert_before(root, doctype_ok, Some(html))
        .expect("insert doctype before html");
    document
        .insert_before(root, comment, Some(doctype_ok))
        .expect("insert comment before doctype");

    assert_eq!(
        document.node(root).expect("root").children(),
        &[comment, doctype_ok, html]
    );
    assert!(matches!(
        document.append_child(root, doctype),
        Err(DomError::HierarchyRequest(_))
    ));
    let second_html = element(&mut document, "html");
    assert!(matches!(
        document.append_child(root, second_html),
        Err(DomError::HierarchyRequest(_))
    ));
    assert!(matches!(
        document.append_child(html, doctype),
        Err(DomError::HierarchyRequest(_))
    ));

    let comment_after = document.create_comment("after");
    document
        .append_child(root, comment_after)
        .expect("comment after html");
    assert!(document.check_invariants().is_ok());
}

#[test]
fn leaf_nodes_cannot_have_children() {
    let mut document = Document::new();
    let text = document.create_text("x");
    let comment = document.create_comment("y");
    let child = element(&mut document, "div");

    assert!(matches!(
        document.append_child(text, child),
        Err(DomError::HierarchyRequest(_))
    ));
    assert!(matches!(
        document.append_child(comment, child),
        Err(DomError::HierarchyRequest(_))
    ));
}

#[test]
fn remove_child_keeps_subtree_alive_and_destroy_reclaims_it() {
    let mut document = Document::new();
    let parent = element(&mut document, "div");
    let child = element(&mut document, "span");
    let grandchild = document.create_text("kept");
    document
        .append_child(document.root(), parent)
        .expect("append");
    document.append_child(parent, child).expect("append");
    document.append_child(child, grandchild).expect("append");

    let removed = document.remove_child(parent, child).expect("remove");
    assert_eq!(removed, child);
    assert_eq!(document.node(child).expect("child").parent(), None);
    assert_eq!(document.text_content(child).expect("text"), "kept");
    document
        .check_invariants()
        .expect("detached subtree is valid");

    // Reinsert the same subtree.
    document.append_child(parent, child).expect("reinsert");
    assert_eq!(document.node(child).expect("child").parent(), Some(parent));

    let old_child = child;
    let old_grandchild = grandchild;
    document.destroy_subtree(child).expect("destroy subtree");

    assert!(matches!(
        document.node(old_child),
        Err(DomError::NotFound(id)) if id == old_child
    ));
    assert!(matches!(
        document.node(old_grandchild),
        Err(DomError::NotFound(id)) if id == old_grandchild
    ));
    assert!(document.check_invariants().is_ok());

    // The freed slots are reused with new generations.
    let reused_a = element(&mut document, "em");
    let reused_b = document.create_text("replacement");
    assert_eq!(reused_a.index(), old_child.index());
    assert_ne!(reused_a.generation(), old_child.generation());
    assert_eq!(reused_b.index(), old_grandchild.index());
    assert_ne!(reused_b.generation(), old_grandchild.generation());
    assert!(matches!(
        document.node(old_child),
        Err(DomError::NotFound(id)) if id == old_child
    ));
    assert!(matches!(
        document.destroy_subtree(document.root()),
        Err(DomError::HierarchyRequest(_))
    ));
}

#[test]
fn attributes_are_normalized_and_updated_in_place() {
    let mut document = Document::new();
    let div = element(&mut document, "div");
    let text = document.create_text("x");
    document.append_child(document.root(), div).expect("append");
    document.mark_clean();

    document
        .set_attribute(div, "DATA-Role", "first")
        .expect("set");
    assert_eq!(
        document.attribute(div, "data-role").expect("get"),
        Some("first")
    );
    assert_eq!(
        document.attribute(div, "DATA-ROLE").expect("get"),
        Some("first")
    );
    document
        .set_attribute(div, "data-role", "second")
        .expect("update");
    assert_eq!(document.attributes(div).expect("attrs").len(), 1);
    assert_eq!(
        document.attribute(div, "data-role").expect("get"),
        Some("second")
    );
    assert!(document.dirty().contains(DirtyFlags::ALL));
    assert!(document.take_dirty().contains(DirtyFlags::STYLE));
    assert!(document.dirty().is_empty());

    assert!(!document.remove_attribute(div, "missing").expect("remove"));
    assert!(
        !document
            .remove_attribute(div, "missing")
            .expect("remove again")
    );
    assert_eq!(
        document.attribute(div, "data-role").expect("get"),
        Some("second")
    );
    assert!(document.remove_attribute(div, "data-role").expect("remove"));
    assert_eq!(document.attribute(div, "data-role").expect("get"), None);

    assert!(matches!(
        document.set_attribute(div, "bad name", "x"),
        Err(DomError::InvalidName(_))
    ));
    assert!(matches!(
        document.set_attribute(text, "id", "x"),
        Err(DomError::WrongNodeType {
            expected: "element",
            ..
        })
    ));
    assert!(matches!(
        document.create_element("bad name"),
        Err(DomError::InvalidName(_))
    ));
    assert!(matches!(
        document.create_element(""),
        Err(DomError::InvalidName(_))
    ));
    // HTML tokenizer output may contain legacy punctuation in names.
    let weird = element(&mut document, "x-y");
    document
        .set_attribute(weird, "a\"b", "1")
        .expect("parser-compatible attribute name");
}

#[test]
fn text_content_merges_and_replaces_children() {
    let mut document = Document::new();
    let parent = element(&mut document, "div");
    document
        .append_child(document.root(), parent)
        .expect("append");

    let first = document.append_text(parent, "Hello").expect("text");
    let second = document.append_text(parent, " ").expect("text");
    let third = document.append_text(parent, "world").expect("text");
    assert_eq!(first, second);
    assert_eq!(second, third);
    assert_eq!(document.node(parent).expect("parent").child_count(), 1);
    assert_eq!(document.text_content(parent).expect("text"), "Hello world");

    let child = element(&mut document, "b");
    document.append_child(parent, child).expect("append b");
    document.append_text(child, "!").expect("text");
    assert_eq!(document.text_content(parent).expect("text"), "Hello world!");

    document
        .set_text_content(parent, "replaced")
        .expect("replace");
    assert_eq!(document.node(parent).expect("parent").child_count(), 1);
    assert_eq!(document.text_content(parent).expect("text"), "replaced");
    // Detached old children remain alive.
    assert_eq!(document.text_content(child).expect("text"), "!");

    let text = document.create_text("old");
    document.set_text_content(text, "new").expect("set text");
    assert!(matches!(
        document.node(text).expect("text").kind(),
        NodeKind::Text(value) if value == "new"
    ));
    assert!(matches!(
        document.set_text_content(document.root(), "x"),
        Err(DomError::WrongNodeType { .. })
    ));
}

#[test]
fn only_visible_changes_make_a_document_dirty() {
    let mut document = Document::new();
    let root = document.root();
    let list = element(&mut document, "ul");
    let item = element(&mut document, "li");
    document.append_child(list, item).expect("append");
    document.set_attribute(item, "id", "a").expect("set");
    document.set_text_content(item, "text").expect("text");
    // Nothing of that belongs to the page yet.
    assert!(document.dirty().is_empty());

    let mut is_dirty = |change: &dyn Fn(&mut Document)| {
        document.mark_clean();
        change(&mut document);
        !document.dirty().is_empty()
    };
    assert!(is_dirty(&|it| drop(it.append_child(root, list))));
    assert!(!is_dirty(&|it| drop(it.set_attribute(item, "id", "a"))));
    assert!(is_dirty(&|it| drop(it.set_attribute(item, "id", "b"))));
    assert!(!is_dirty(&|it| drop(it.remove_attribute(item, "class"))));
    assert!(is_dirty(&|it| drop(it.remove_attribute(item, "id"))));
    assert!(is_dirty(&|it| drop(it.set_text_content(item, ""))));
    assert!(!is_dirty(&|it| drop(it.set_text_content(item, ""))));
    assert!(is_dirty(&|it| drop(it.remove_child(list, item))));
    assert!(!is_dirty(&|it| drop(it.set_text_content(item, "text"))));
    assert!(is_dirty(&|it| drop(it.destroy_subtree(list))));
}

#[test]
fn dirty_flags_and_lifecycle_transitions() {
    let mut document = Document::new();
    let div = element(&mut document, "div");
    document.mark_clean();
    assert!(document.dirty().is_empty());

    document.append_child(document.root(), div).expect("append");
    assert!(document.dirty().contains(DirtyFlags::STYLE));
    assert!(document.dirty().contains(DirtyFlags::LAYOUT));
    assert!(document.dirty().contains(DirtyFlags::PAINT));
    let taken = document.take_dirty();
    assert_eq!(taken, DirtyFlags::ALL);
    assert!(document.dirty().is_empty());

    assert!(
        document
            .set_lifecycle(DocumentLifecycle::Interactive)
            .is_ok()
    );
    assert!(document.dirty().contains(DirtyFlags::ALL));
    assert!(document.set_lifecycle(DocumentLifecycle::Loading).is_err());
    assert!(document.set_lifecycle(DocumentLifecycle::Complete).is_ok());
    assert!(document.set_lifecycle(DocumentLifecycle::Loading).is_err());
    assert!(
        document
            .set_lifecycle(DocumentLifecycle::Interactive)
            .is_err()
    );
    assert!(document.set_lifecycle(DocumentLifecycle::Complete).is_ok());
    assert_eq!(document.lifecycle(), DocumentLifecycle::Complete);

    document.mark_clean();
    assert!(document.take_dirty().is_empty());
}

fn record(log: &Rc<RefCell<Vec<String>>>, name: &'static str) -> aegis_dom::EventListener {
    let log = Rc::clone(log);
    Rc::new(move |_event: &mut Event| log.borrow_mut().push(name.to_owned()))
}

fn build_tree() -> (Document, NodeId, NodeId, NodeId) {
    let mut document = Document::new();
    let parent = element(&mut document, "div");
    let target = element(&mut document, "button");
    document
        .append_child(document.root(), parent)
        .expect("append parent");
    document
        .append_child(parent, target)
        .expect("append target");
    let root = document.root();
    (document, root, parent, target)
}

#[test]
fn capture_target_and_bubble_order() {
    let (mut document, root, parent, target) = build_tree();
    let log = Rc::new(RefCell::new(Vec::new()));

    document
        .add_event_listener(
            root,
            "click",
            record(&log, "root-capture"),
            AddEventListenerOptions {
                capture: true,
                once: false,
            },
        )
        .expect("add");
    document
        .add_event_listener(
            parent,
            "click",
            record(&log, "parent-capture"),
            AddEventListenerOptions {
                capture: true,
                once: false,
            },
        )
        .expect("add");
    document
        .add_event_listener(
            target,
            "click",
            record(&log, "target-bubble-listener"),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            target,
            "click",
            record(&log, "target-capture-listener"),
            AddEventListenerOptions {
                capture: true,
                once: false,
            },
        )
        .expect("add");
    document
        .add_event_listener(
            parent,
            "click",
            record(&log, "parent-bubble"),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            root,
            "click",
            record(&log, "root-bubble"),
            AddEventListenerOptions::default(),
        )
        .expect("add");

    let mut event = Event::new("click", true, true);
    document
        .dispatch_event(target, &mut event)
        .expect("dispatch");

    assert_eq!(
        *log.borrow(),
        vec![
            "root-capture",
            "parent-capture",
            "target-bubble-listener",
            "target-capture-listener",
            "parent-bubble",
            "root-bubble"
        ]
    );
    assert_eq!(event.target(), Some(target));
    assert_eq!(event.current_target(), None);
    assert_eq!(event.event_phase(), EventPhase::None);
    assert!(!event.default_prevented());
    assert_eq!(document.listener_count(target).expect("target"), 2);
}

#[test]
fn target_phase_and_phases_seen_by_listeners() {
    let (mut document, _root, parent, target) = build_tree();
    let phases = Rc::new(RefCell::new(Vec::new()));
    let make = |phase_log: Rc<RefCell<Vec<EventPhase>>>| {
        Rc::new(move |event: &mut Event| phase_log.borrow_mut().push(event.event_phase()))
            as aegis_dom::EventListener
    };

    let phase_log = Rc::clone(&phases);
    document
        .add_event_listener(
            parent,
            "ping",
            make(phase_log),
            AddEventListenerOptions {
                capture: true,
                once: false,
            },
        )
        .expect("add");
    let phase_log = Rc::clone(&phases);
    document
        .add_event_listener(
            target,
            "ping",
            make(phase_log),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    let phase_log = Rc::clone(&phases);
    document
        .add_event_listener(
            parent,
            "ping",
            make(phase_log),
            AddEventListenerOptions::default(),
        )
        .expect("add");

    let mut bubbling = Event::new("ping", true, false);
    document
        .dispatch_event(target, &mut bubbling)
        .expect("dispatch");
    assert_eq!(
        *phases.borrow(),
        vec![
            EventPhase::Capturing,
            EventPhase::AtTarget,
            EventPhase::Bubbling
        ]
    );

    phases.borrow_mut().clear();
    let mut non_bubbling = Event::new("ping", false, false);
    document
        .dispatch_event(target, &mut non_bubbling)
        .expect("dispatch");
    assert_eq!(
        *phases.borrow(),
        vec![EventPhase::Capturing, EventPhase::AtTarget]
    );
}

#[test]
fn only_matching_event_type_runs() {
    let (mut document, _root, _parent, target) = build_tree();
    let log = Rc::new(RefCell::new(Vec::new()));
    document
        .add_event_listener(
            target,
            "click",
            record(&log, "click"),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            target,
            "keydown",
            record(&log, "keydown"),
            AddEventListenerOptions::default(),
        )
        .expect("add");

    let mut event = Event::new("keydown", true, true);
    document
        .dispatch_event(target, &mut event)
        .expect("dispatch");
    assert_eq!(*log.borrow(), vec!["keydown"]);
}

#[test]
fn prevent_default_only_for_cancelable_events() {
    let (mut document, _root, _parent, target) = build_tree();
    let cancelable = Rc::new(RefCell::new(0usize));
    let counter = Rc::clone(&cancelable);
    document
        .add_event_listener(
            target,
            "click",
            Rc::new(move |event: &mut Event| {
                event.prevent_default();
                *counter.borrow_mut() += 1;
            }),
            AddEventListenerOptions::default(),
        )
        .expect("add");

    let mut event = Event::new("click", true, true);
    document
        .dispatch_event(target, &mut event)
        .expect("dispatch");
    assert!(event.default_prevented());

    let mut uncancelable = Event::new("click", true, false);
    document
        .dispatch_event(target, &mut uncancelable)
        .expect("dispatch");
    assert!(!uncancelable.default_prevented());

    // Re-dispatching resets transient state before running listeners.
    let fired = Rc::new(RefCell::new(Vec::new()));
    let flag = Rc::clone(&fired);
    document
        .add_event_listener(
            target,
            "other",
            Rc::new(move |_event: &mut Event| flag.borrow_mut().push("fired")),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    let mut other = Event::new("other", false, true);
    other.prevent_default();
    document
        .dispatch_event(target, &mut other)
        .expect("dispatch");
    assert!(!other.default_prevented());
    assert_eq!(fired.borrow().len(), 1);
    assert_eq!(*cancelable.borrow(), 2);
}

#[test]
fn stop_propagation_keeps_other_listeners_on_same_node_only() {
    let (mut document, root, parent, target) = build_tree();
    let log = Rc::new(RefCell::new(Vec::new()));

    document
        .add_event_listener(
            parent,
            "click",
            Rc::new(|event: &mut Event| event.stop_propagation()),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            parent,
            "click",
            record(&log, "parent-second"),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            root,
            "click",
            record(&log, "root"),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            target,
            "click",
            record(&log, "target"),
            AddEventListenerOptions::default(),
        )
        .expect("add");

    let mut event = Event::new("click", true, true);
    document
        .dispatch_event(target, &mut event)
        .expect("dispatch");
    assert_eq!(*log.borrow(), vec!["target", "parent-second"]);
    assert!(event.propagation_stopped());

    // Stopping on the target prevents bubbling but not later listeners there.
    let (mut document, _root, parent, target) = build_tree();
    let log = Rc::new(RefCell::new(Vec::new()));
    document
        .add_event_listener(
            target,
            "click",
            Rc::new(|event: &mut Event| event.stop_propagation()),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            target,
            "click",
            record(&log, "target-second"),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            parent,
            "click",
            Rc::new(|_: &mut Event| unreachable!("bubble must not reach parent")),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    let mut event = Event::new("click", true, true);
    document
        .dispatch_event(target, &mut event)
        .expect("dispatch");
    assert_eq!(*log.borrow(), vec!["target-second"]);
}

#[test]
fn stop_immediate_propagation_skips_remaining_listeners_and_nodes() {
    let (mut document, root, parent, target) = build_tree();
    let log = Rc::new(RefCell::new(Vec::new()));

    document
        .add_event_listener(
            target,
            "click",
            Rc::new(|event: &mut Event| event.stop_immediate_propagation()),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            target,
            "click",
            record(&log, "target-second"),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            parent,
            "click",
            record(&log, "parent"),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            root,
            "click",
            record(&log, "root"),
            AddEventListenerOptions::default(),
        )
        .expect("add");

    let mut event = Event::new("click", true, true);
    document
        .dispatch_event(target, &mut event)
        .expect("dispatch");
    assert!(log.borrow().is_empty());
    assert!(event.immediate_propagation_stopped());
    assert!(event.propagation_stopped());
}

#[test]
fn once_listeners_and_removed_listeners() {
    let (mut document, _root, _parent, target) = build_tree();
    let log = Rc::new(RefCell::new(Vec::new()));

    document
        .add_event_listener(
            target,
            "click",
            record(&log, "once"),
            AddEventListenerOptions {
                capture: false,
                once: true,
            },
        )
        .expect("add");
    document
        .add_event_listener(
            target,
            "click",
            record(&log, "always"),
            AddEventListenerOptions::default(),
        )
        .expect("add");

    for _ in 0..2 {
        let mut event = Event::new("click", true, true);
        document
            .dispatch_event(target, &mut event)
            .expect("dispatch");
    }
    assert_eq!(*log.borrow(), vec!["once", "always", "always"]);

    // Duplicate registration is ignored.
    log.borrow_mut().clear();
    let listener = record(&log, "unique");
    document
        .add_event_listener(
            target,
            "custom",
            Rc::clone(&listener),
            AddEventListenerOptions::default(),
        )
        .expect("add");
    document
        .add_event_listener(
            target,
            "custom",
            Rc::clone(&listener),
            AddEventListenerOptions {
                capture: true,
                once: false,
            },
        )
        .expect("add capture registration is distinct");
    document
        .add_event_listener(
            target,
            "custom",
            Rc::clone(&listener),
            AddEventListenerOptions::default(),
        )
        .expect("duplicate");
    let mut event = Event::new("custom", false, false);
    document
        .dispatch_event(target, &mut event)
        .expect("dispatch");
    assert_eq!(*log.borrow(), vec!["unique", "unique"]);

    log.borrow_mut().clear();
    document
        .remove_event_listener(target, "custom", &listener, true)
        .expect("remove capture");
    let mut event = Event::new("custom", false, false);
    document
        .dispatch_event(target, &mut event)
        .expect("dispatch");
    assert_eq!(*log.borrow(), vec!["unique"]);
    // Removing again is not an error.
    document
        .remove_event_listener(target, "custom", &listener, true)
        .expect("remove again");
}

#[test]
fn removed_listener_is_not_invoked() {
    let (mut document, _root, _parent, target) = build_tree();
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let victim = record(&log, "victim");
    let victim_for_removal = Rc::clone(&victim);
    let sneaky = {
        let log = Rc::clone(&log);
        Rc::new(move |_event: &mut Event| {
            log.borrow_mut().push("first".to_owned());
        }) as aegis_dom::EventListener
    };
    document
        .add_event_listener(target, "click", sneaky, AddEventListenerOptions::default())
        .expect("add first");
    document
        .add_event_listener(target, "click", victim, AddEventListenerOptions::default())
        .expect("add victim");

    // Remove before dispatch via the public API.
    document
        .remove_event_listener(target, "click", &victim_for_removal, false)
        .expect("remove victim");
    let mut event = Event::new("click", true, true);
    document
        .dispatch_event(target, &mut event)
        .expect("dispatch");
    assert_eq!(*log.borrow(), vec!["first"]);
}

#[test]
fn event_operations_on_invalid_target_fail() {
    let mut document = Document::new();
    let ghost = element(&mut document, "div");
    document.destroy_subtree(ghost).expect("destroy");
    let log = Rc::new(RefCell::new(Vec::new()));

    assert_eq!(
        document.add_event_listener(
            ghost,
            "click",
            record(&log, "x"),
            AddEventListenerOptions::default()
        ),
        Err(DomError::NotFound(ghost))
    );
    let mut event = Event::new("click", true, false);
    assert_eq!(
        document.dispatch_event(ghost, &mut event),
        Err(DomError::NotFound(ghost))
    );
}

#[test]
fn controls_have_a_state_besides_their_markup() {
    let mut document = Document::new();
    let root = document.root();
    let mut add = |parent, tag: &str, attributes: &[(&str, &str)]| {
        let node = document.create_element(tag).unwrap();
        for (name, value) in attributes {
            document.set_attribute(node, name, value).unwrap();
        }
        document.append_child(parent, node).unwrap();
        node
    };
    let form = add(root, "fieldset", &[]);
    let text = add(form, "input", &[("value", "a\nb")]);
    let toggle = add(form, "input", &[("type", "CHECKBOX"), ("checked", "")]);
    let list = add(form, "select", &[]);
    let first = add(list, "option", &[("label", "one"), ("disabled", "")]);
    let second = add(list, "option", &[("label", "two")]);
    let third = add(list, "option", &[("label", "three")]);

    assert_eq!(document.control_kind(form), None);
    assert_eq!(document.control_kind(text), Some(ControlKind::Text));
    assert_eq!(document.control_text(text), "ab");
    assert_eq!(document.text_selection(text), TextSelection::at(2));
    document.set_control_text(text, "héllo");
    document.set_attribute(text, "value", "later").unwrap();
    assert_eq!(document.control_text(text), "héllo");
    // In the middle of a character.
    document.set_text_selection(
        text,
        TextSelection {
            anchor: 2,
            cursor: 99,
        },
    );
    let selection = document.text_selection(text);
    assert_eq!((selection.start(), selection.end()), (1, 6));
    document.reset_control(text);
    assert_eq!(document.control_text(text), "later");

    assert!(document.is_checked(toggle));
    document.set_checked(toggle, false);
    assert!(!document.is_checked(toggle));

    // The first option that can be selected.
    assert_eq!(document.selected_options(list), [second]);
    assert_eq!(document.control_text(list), "two");
    document.select_option(list, Some(third));
    assert!(document.is_checked(third) && !document.is_checked(second));
    document.select_option(list, None);
    assert_eq!(document.selected_options(list), []);
    assert!(document.is_disabled(first) && !document.is_disabled(third));

    assert!(document.is_editable(text) && document.is_tab_stop(toggle));
    let focus = Focus {
        node: text,
        by_keyboard: false,
    };
    document.set_focus(Some(focus));
    assert_eq!(document.focus(), Some(focus));
    document.set_attribute(form, "disabled", "").unwrap();
    assert!(!document.is_editable(text) && !document.is_focusable(toggle));
    // It cannot be on something that is gone.
    document.remove_child(root, form).unwrap();
    assert_eq!(document.focus(), None);
}

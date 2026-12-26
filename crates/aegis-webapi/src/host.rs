//! The functions that the prelude calls. It knows nodes by number and brings
//! all arguments into the expected types.

use std::cell::RefCell;
use std::rc::Rc;

use aegis_core::{CredentialMode, FetchMode, FetchRequest, Origin, RedirectMode};
use aegis_css::MediaQueryList;
use aegis_dom::{ControlKind, Focus, NodeId, NodeKind, TextSelection};
use aegis_ipc::page::Navigation;
use aegis_ipc::{ConsoleLevel, ConsoleMessage, PermissionType};
use aegis_js::{HostFn, HostValue, JsError};
use url::{Url, form_urlencoded, quirks};

use crate::layout::rect_value;
use crate::site_data::{StorageArea, StorageChange};
use crate::state::{FetchId, RootKind, ScriptKind, ScrollRequest, TimerEntry, WebState};
use crate::{markup, query};

const MAX_CONSOLE_MESSAGES: usize = 4_096;
/// Requests that can wait for the host.
const MAX_WAITING_FETCHES: usize = 256;
/// Steps through the history that can wait for the host.
const MAX_NAVIGATIONS: usize = 32;
/// Largest content of a form that the page can send.
const MAX_FORM_BYTES: usize = 256 * 1024;
/// Longest address that a page can go to.
const MAX_ADDRESS_BYTES: usize = 16 * 1024;

type Outcome = Result<HostValue, JsError>;
type Function = fn(&mut WebState, Args<'_>) -> Outcome;

/// The arguments of a call.
#[derive(Clone, Copy)]
struct Args<'a>(&'a [HostValue]);

impl<'a> Args<'a> {
    fn text(self, index: usize) -> Result<&'a str, JsError> {
        self.0
            .get(index)
            .and_then(HostValue::as_string)
            .ok_or_else(|| JsError::host("expected a string"))
    }

    fn number(self, index: usize) -> Result<f64, JsError> {
        self.0
            .get(index)
            .and_then(HostValue::as_number)
            .ok_or_else(|| JsError::host("expected a number"))
    }

    fn flag(self, index: usize) -> bool {
        self.0.get(index).and_then(HostValue::as_bool) == Some(true)
    }

    fn is_null(self, index: usize) -> bool {
        matches!(self.0.get(index), None | Some(HostValue::Null))
    }

    fn node(self, state: &WebState, index: usize) -> Result<NodeId, JsError> {
        state
            .node(self.number(index)?)
            .ok_or_else(|| JsError::host("unknown node"))
    }
}

fn error(error: impl std::fmt::Display) -> JsError {
    JsError::host(error.to_string())
}

fn expose(state: &mut WebState, node: impl Into<Option<NodeId>>) -> Outcome {
    Ok(node.into().map(|node| f64::from(state.handle(node))).into())
}

fn expose_all(state: &mut WebState, nodes: impl IntoIterator<Item = NodeId>) -> Outcome {
    let handles = nodes
        .into_iter()
        .map(|node| f64::from(state.handle(node)).into());
    Ok(HostValue::List(handles.collect()))
}

/// All functions by the name under which the prelude finds them.
pub(crate) fn functions(state: &Rc<RefCell<WebState>>) -> Vec<(&'static str, HostFn)> {
    let bind = |(name, function): &(&'static str, Function)| {
        let state = Rc::clone(state);
        let function = *function;
        let call: HostFn = Rc::new(move |args| function(&mut state.borrow_mut(), Args(args)));
        (*name, call)
    };
    [NODES, ELEMENTS, LAYOUT, FORMS, PAGE, VIEW, FETCH, SITE]
        .iter()
        .flat_map(|functions| functions.iter())
        .map(bind)
        .collect()
}

/// Reading and changing the tree.
const NODES: &[(&str, Function)] = &[
    ("isConnected", |state, args| {
        Ok(state.is_connected(args.node(state, 0)?).into())
    }),
    ("parent", |state, args| {
        let node = args.node(state, 0)?;
        let parent = state.document.node(node).map_err(error)?.parent();
        expose(state, parent)
    }),
    ("firstChild", |state, args| {
        let node = args.node(state, 0)?;
        let child = state.document.node(node).map_err(error)?.first_child();
        expose(state, child)
    }),
    ("lastChild", |state, args| {
        let node = args.node(state, 0)?;
        let child = state.document.node(node).map_err(error)?.last_child();
        expose(state, child)
    }),
    ("nextSibling", |state, args| {
        let node = args.node(state, 0)?;
        let sibling = state.document.next_sibling(node).map_err(error)?;
        expose(state, sibling)
    }),
    ("previousSibling", |state, args| {
        let node = args.node(state, 0)?;
        let sibling = state.document.previous_sibling(node).map_err(error)?;
        expose(state, sibling)
    }),
    ("children", |state, args| {
        let node = args.node(state, 0)?;
        let children = state.document.node(node).map_err(error)?.children();
        let children = children.to_vec();
        expose_all(state, children)
    }),
    ("childElements", |state, args| {
        let children = query::child_elements(&state.document, args.node(state, 0)?)?;
        expose_all(state, children)
    }),
    ("siblingElement", |state, args| {
        let step = if args.number(1)? < 0.0 { -1 } else { 1 };
        let sibling = query::sibling_element(&state.document, args.node(state, 0)?, step)?;
        expose(state, sibling)
    }),
    ("text", |state, args| {
        let node = args.node(state, 0)?;
        Ok(state.document.text_content(node).map_err(error)?.into())
    }),
    ("setText", |state, args| {
        let node = args.node(state, 0)?;
        state
            .document
            .set_text_content(node, args.text(1)?)
            .map_err(error)?;
        Ok(HostValue::Undefined)
    }),
    ("clone", |state, args| {
        let node = args.node(state, 0)?;
        let copy = markup::clone_node(state, node, args.flag(1))?;
        expose(state, copy)
    }),
    ("contains", |state, args| {
        let (node, other) = (args.node(state, 0)?, args.node(state, 1)?);
        let mut ancestors = state.document.ancestors(other).map_err(error)?;
        Ok((node == other || ancestors.any(|ancestor| ancestor == node)).into())
    }),
    ("compare", |state, args| {
        compare(state, args.node(state, 0)?, args.node(state, 1)?)
    }),
    ("html", |state, args| {
        let node = args.node(state, 0)?;
        let is_outer = args.flag(1) && !state.roots.contains_key(&node);
        Ok(markup::to_html(state, node, is_outer)?.into())
    }),
    ("describe", |state, args| {
        describe(state, args.node(state, 0)?)
    }),
    ("insert", |state, args| {
        let (parent, node) = (args.node(state, 0)?, args.node(state, 1)?);
        let before = if args.is_null(2) {
            None
        } else {
            Some(args.node(state, 2)?)
        };
        insert(state, parent, node, before)
    }),
    ("remove", |state, args| {
        let (parent, node) = (args.node(state, 0)?, args.node(state, 1)?);
        state.document.remove_child(parent, node).map_err(error)?;
        Ok(HostValue::Undefined)
    }),
    ("setHtml", |state, args| {
        let node = args.node(state, 0)?;
        let nodes = markup::set_inner_html(state, node, args.text(1)?)?;
        expose_all(state, nodes)
    }),
    ("insertHtml", |state, args| {
        let node = args.node(state, 0)?;
        let nodes = markup::insert_adjacent_html(state, node, args.text(1)?, args.text(2)?)?;
        expose_all(state, nodes)
    }),
    ("createElement", |state, args| {
        let node = state
            .document
            .create_element(args.text(0)?)
            .map_err(error)?;
        expose(state, node)
    }),
    ("createText", |state, args| {
        let node = state.document.create_text(args.text(0)?);
        expose(state, node)
    }),
    ("createComment", |state, args| {
        let node = state.document.create_comment(args.text(0)?);
        expose(state, node)
    }),
    ("createFragment", |state, _| {
        let node = state.create_root(RootKind::Fragment)?;
        expose(state, node)
    }),
    ("templateContent", |state, args| {
        let node = args.node(state, 0)?;
        let content = state.container_mut(node)?;
        expose(state, content)
    }),
    ("parseDocument", |state, args| {
        let page = markup::parse_page(state, args.text(0)?)?;
        expose(state, page)
    }),
];

/// Attributes and selectors.
const ELEMENTS: &[(&str, Function)] = &[
    ("localName", |state, args| {
        let node = args.node(state, 0)?;
        Ok(state.document.tag_name(node).map_err(error)?.into())
    }),
    ("getAttribute", |state, args| {
        let node = args.node(state, 0)?;
        let value = state.document.attribute(node, args.text(1)?);
        Ok(value.map_err(error)?.into())
    }),
    ("setAttribute", |state, args| {
        let node = args.node(state, 0)?;
        let name = args.text(1)?;
        state
            .document
            .set_attribute(node, name, args.text(2)?)
            .map_err(error)?;
        if name.eq_ignore_ascii_case("src")
            && state.script_kind(node).is_some()
            && state.is_connected(node)
        {
            state.has_new_scripts = true;
        }
        Ok(HostValue::Undefined)
    }),
    ("removeAttribute", |state, args| {
        let node = args.node(state, 0)?;
        let was_present = state.document.remove_attribute(node, args.text(1)?);
        Ok(was_present.map_err(error)?.into())
    }),
    ("attributeNames", |state, args| {
        let node = args.node(state, 0)?;
        let attributes = state.document.attributes(node).map_err(error)?;
        let names = attributes.iter().map(|attribute| attribute.name.as_str());
        Ok(HostValue::List(names.map(HostValue::from).collect()))
    }),
    ("selectFirst", |state, args| {
        let node = query::select_first(state, args.node(state, 0)?, args.text(1)?)?;
        expose(state, node)
    }),
    ("select", |state, args| {
        let nodes = query::select(state, args.node(state, 0)?, args.text(1)?)?;
        expose_all(state, nodes)
    }),
    ("byTagName", |state, args| {
        let nodes = query::by_tag_name(state, args.node(state, 0)?, args.text(1)?)?;
        expose_all(state, nodes)
    }),
    ("byClassName", |state, args| {
        let nodes = query::by_class_name(state, args.node(state, 0)?, args.text(1)?)?;
        expose_all(state, nodes)
    }),
    ("byId", |state, args| {
        let node = query::by_id(state, args.node(state, 0)?, args.text(1)?)?;
        expose(state, node)
    }),
    ("matches", |state, args| {
        Ok(query::matches(state, args.node(state, 0)?, args.text(1)?)?.into())
    }),
    ("closest", |state, args| {
        let node = query::closest(state, args.node(state, 0)?, args.text(1)?)?;
        expose(state, node)
    }),
];

/// The permission a name stands for, as the prelude uses names.
fn permission_of(name: &str) -> Result<PermissionType, JsError> {
    Ok(match name {
        "camera" => PermissionType::Camera,
        "microphone" => PermissionType::Microphone,
        "geolocation" => PermissionType::Geolocation,
        "notifications" => PermissionType::Notifications,
        "clipboard-read" => PermissionType::ClipboardRead,
        "clipboard-write" => PermissionType::ClipboardWrite,
        name => return Err(error(format!("there is no permission `{name}`"))),
    })
}

/// Everything that is not about nodes.
const PAGE: &[(&str, Function)] = &[
    ("runsScripts", |state, _| Ok(state.runs_scripts.into())),
    ("refuse", |state, args| {
        let permission = permission_of(args.text(0)?)?;
        if !state.refused.contains(&permission) {
            state.refused.push(permission);
        }
        Ok(HostValue::Undefined)
    }),
    ("decide", |state, args| {
        // Names that are not permissions this browser knows (midi, push,
        // ...) are simply never granted.
        let granted = permission_of(args.text(0)?)
            .is_ok_and(|permission| state.granted.contains(&permission));
        Ok(granted.into())
    }),
    ("setHooks", |state, args| {
        state.hooks = args.0.iter().filter_map(HostValue::as_function).collect();
        Ok(HostValue::Undefined)
    }),
    ("reportError", |state, args| {
        state.record_error(args.text(0)?.to_owned());
        Ok(HostValue::Undefined)
    }),
    ("log", |state, args| {
        let level = match args.text(0)? {
            "debug" => ConsoleLevel::Debug,
            "info" => ConsoleLevel::Info,
            "warn" => ConsoleLevel::Warn,
            "error" => ConsoleLevel::Error,
            _ => ConsoleLevel::Log,
        };
        if state.console.len() >= MAX_CONSOLE_MESSAGES {
            state.console.remove(0);
        }
        state.console.push(ConsoleMessage {
            level,
            text: args.text(1)?.to_owned(),
        });
        Ok(HostValue::Undefined)
    }),
    ("now", |state, _| Ok((state.now_ms as f64).into())),
    ("startTimer", |state, args| {
        start_timer(state, args.number(0)?, args.flag(1))
    }),
    ("stopTimer", |state, args| {
        let id = args.number(0)?;
        state.timers.retain(|timer| f64::from(timer.id) != id);
        Ok(HostValue::Undefined)
    }),
    ("viewport", |state, _| {
        let sides = [state.media.width, state.media.height];
        let sides = sides.map(|side| f64::from(side).into());
        Ok(HostValue::List(sides.into()))
    }),
    ("matchMedia", |state, args| {
        let query = args.text(0)?;
        let matches = query.trim().is_empty()
            || MediaQueryList::parse_str(query).is_some_and(|list| list.matches(&state.media));
        Ok(matches.into())
    }),
    ("supports", |_, args| {
        Ok(aegis_style::supports(args.text(0)?, args.text(1)?).into())
    }),
    ("parseUrl", |_, args| {
        let url = if args.is_null(1) {
            Url::parse(args.text(0)?)
        } else {
            Url::parse(args.text(1)?).and_then(|base| base.join(args.text(0).unwrap_or_default()))
        };
        Ok(url.map_or(HostValue::Null, |url| url_parts(&url)))
    }),
    ("setUrlPart", |_, args| {
        let mut url = Url::parse(args.text(0)?).map_err(error)?;
        let value = args.text(2)?;
        // A value that does not fit is ignored, as the standard asks for.
        let _ = match args.text(1)? {
            "href" => quirks::set_href(&mut url, value).map_err(drop),
            "protocol" => quirks::set_protocol(&mut url, value),
            "username" => quirks::set_username(&mut url, value),
            "password" => quirks::set_password(&mut url, value),
            "host" => quirks::set_host(&mut url, value),
            "hostname" => quirks::set_hostname(&mut url, value),
            "port" => quirks::set_port(&mut url, value),
            part => {
                match part {
                    "pathname" => quirks::set_pathname(&mut url, value),
                    "search" => quirks::set_search(&mut url, value),
                    _ => quirks::set_hash(&mut url, value),
                }
                Ok(())
            }
        };
        Ok(url_parts(&url))
    }),
    ("parseQuery", |_, args| {
        let pairs = form_urlencoded::parse(args.text(0)?.as_bytes());
        let texts = pairs.flat_map(|(name, value)| [name, value]);
        Ok(HostValue::List(
            texts.map(|text| text.into_owned().into()).collect(),
        ))
    }),
    ("encodeQuery", |_, args| {
        let text: String = form_urlencoded::byte_serialize(args.text(0)?.as_bytes()).collect();
        Ok(text.into())
    }),
];

fn numbers(numbers: [f32; 2]) -> HostValue {
    HostValue::List(numbers.map(|number| f64::from(number).into()).into())
}

/// How the page looks. The answers are `undefined` if the host does not know it.
const LAYOUT: &[(&str, Function)] = &[
    ("elementBox", |state, args| {
        let node = args.node(state, 0)?;
        let Some(layout) = state.current_layout() else {
            return Ok(HostValue::Undefined);
        };
        let found = layout.borrow().element_box(node);
        Ok(found.map_or(HostValue::Null, |it| it.to_value()))
    }),
    ("visibleArea", |state, args| {
        let node = args.node(state, 0)?;
        let container = if args.is_null(1) {
            None
        } else {
            Some(args.node(state, 1)?)
        };
        let Some(layout) = state.current_layout() else {
            return Ok(HostValue::Undefined);
        };
        let area = layout.borrow().visible_area(node, container);
        Ok(area.map_or(HostValue::Null, rect_value))
    }),
    ("elementsAt", |state, args| {
        let (x, y) = (args.number(0)? as f32, args.number(1)? as f32);
        let layout = state.current_layout();
        let nodes = layout.map(|layout| {
            let layout = &mut *layout.borrow_mut();
            layout.elements_at(&mut state.document, x, y)
        });
        expose_all(state, nodes.unwrap_or_default())
    }),
    ("styleValue", |state, args| {
        let node = args.node(state, 0)?;
        let property = args.text(1)?;
        let pseudo = args.text(2).ok();
        let Some(layout) = state.current_layout() else {
            return Ok(HostValue::Undefined);
        };
        let value = layout.borrow().style_value(node, pseudo, property);
        Ok(value.into())
    }),
    ("styleNames", |_, _| {
        let names = aegis_style::COMPUTED_PROPERTIES.iter();
        Ok(HostValue::List(names.map(|&name| name.into()).collect()))
    }),
    ("scrollElement", |state, args| {
        let node = args.node(state, 0)?;
        let (x, y) = (args.number(1)? as f32, args.number(2)? as f32);
        if let Some(layout) = state.current_layout() {
            layout.borrow_mut().scroll_element(node, x, y);
        }
        Ok(HostValue::Undefined)
    }),
    ("layoutVersion", |state, _| {
        let layout = state.current_layout();
        let version = layout.map(|layout| layout.borrow().version() as f64);
        Ok(version.map_or(HostValue::Undefined, HostValue::from))
    }),
    ("layoutViewport", |state, _| {
        let layout = state.layout.as_ref();
        let size = layout.map(|layout| layout.borrow().viewport());
        let sides = size.map_or([state.media.width, state.media.height], |size| {
            [size.width, size.height]
        });
        Ok(numbers(sides))
    }),
];

/// Where the page is, and what is visible of it.
const VIEW: &[(&str, Function)] = &[
    ("navigate", navigate),
    ("scroll", |state, _| {
        let layout = state.layout.as_ref();
        let scroll = layout.map(|layout| layout.borrow().page_scroll());
        let (x, y) = scroll.map_or(state.scroll, |scroll| (scroll.x, scroll.y));
        Ok(numbers([x, y]))
    }),
    ("scrollTo", |state, args| {
        // The host knows how far the page can scroll. Later, more of it can be
        // there.
        let (x, y) = (args.number(0)? as f32, args.number(1)? as f32);
        let side = |side: f32| if side.is_finite() { side.max(0.0) } else { 0.0 };
        let (x, y) = (side(x), side(y));
        state.scroll_request = Some(ScrollRequest::To(x, y));
        if let Some(layout) = state.current_layout() {
            layout.borrow_mut().scroll_page(x, y);
        }
        Ok(HostValue::Undefined)
    }),
    ("scrollToNode", |state, args| {
        let node = args.node(state, 0)?;
        state.scroll_request = Some(ScrollRequest::Node(node));
        Ok(HostValue::Undefined)
    }),
    ("scrollToFragment", |state, args| {
        let fragment = args.text(0)?.to_owned();
        state.scroll_request = Some(ScrollRequest::Fragment(fragment));
        Ok(HostValue::Undefined)
    }),
    ("imageSize", |state, args| {
        let size = state.image_sizes.get(&args.node(state, 0)?);
        Ok(size.map_or(HostValue::Null, |&(width, height)| {
            HostValue::List([width, height].map(|side| f64::from(side).into()).into())
        }))
    }),
];

/// The state of form controls, and the focus.
const FORMS: &[(&str, Function)] = &[
    ("controlValue", |state, args| {
        let node = args.node(state, 0)?;
        Ok(state.document.control_text(node).into())
    }),
    ("setControlValue", |state, args| {
        let node = args.node(state, 0)?;
        state.document.set_control_text(node, args.text(1)?);
        Ok(HostValue::Undefined)
    }),
    ("resetControl", |state, args| {
        let node = args.node(state, 0)?;
        state.document.reset_control(node);
        for option in state.document.options(node) {
            state.document.reset_control(option);
        }
        Ok(HostValue::Undefined)
    }),
    ("isChecked", |state, args| {
        Ok(state.document.is_checked(args.node(state, 0)?).into())
    }),
    ("setChecked", |state, args| {
        let node = args.node(state, 0)?;
        state.document.set_checked(node, args.flag(1));
        Ok(HostValue::Undefined)
    }),
    ("selectedOptions", |state, args| {
        let options = state.document.selected_options(args.node(state, 0)?);
        expose_all(state, options)
    }),
    ("selectOption", |state, args| {
        let select = args.node(state, 0)?;
        let option = if args.is_null(1) {
            None
        } else {
            Some(args.node(state, 1)?)
        };
        state.document.select_option(select, option);
        Ok(HostValue::Undefined)
    }),
    ("isDisabled", |state, args| {
        Ok(state.document.is_disabled(args.node(state, 0)?).into())
    }),
    ("isFocusable", |state, args| {
        let node = args.node(state, 0)?;
        Ok((state.is_connected(node) && state.document.is_focusable(node)).into())
    }),
    // The element itself, or the one around it that gets the keys.
    ("focusableAt", |state, args| {
        let node = args.node(state, 0)?;
        let ancestors = state.document.ancestors(node).map_err(error)?;
        let focusable = std::iter::once(node)
            .chain(ancestors)
            .find(|&node| state.document.is_focusable(node));
        expose(state, focusable)
    }),
    ("focus", |state, _| {
        let focus = state.document.focus().map(|focus| focus.node);
        expose(state, focus)
    }),
    ("setFocus", |state, args| {
        let focus = if args.is_null(0) {
            None
        } else {
            let node = args.node(state, 0)?;
            let by_keyboard = args.flag(1);
            Some(Focus { node, by_keyboard })
        };
        state.document.set_focus(focus);
        Ok(HostValue::Undefined)
    }),
    // Start, end, and direction. Scripts count in units of UTF-16.
    ("selection", |state, args| {
        let node = args.node(state, 0)?;
        let kind = state.document.control_kind(node);
        if !kind.is_some_and(ControlKind::has_text) {
            return Ok(HostValue::Null);
        }
        let text = state.document.control_text(node);
        let selection = state.document.text_selection(node);
        let units = |place: usize| text[..place].encode_utf16().count() as f64;
        let direction = match selection.anchor.cmp(&selection.cursor) {
            std::cmp::Ordering::Less => "forward",
            std::cmp::Ordering::Equal => "none",
            std::cmp::Ordering::Greater => "backward",
        };
        Ok(HostValue::List(vec![
            units(selection.start()).into(),
            units(selection.end()).into(),
            direction.into(),
        ]))
    }),
    ("setSelection", |state, args| {
        let node = args.node(state, 0)?;
        let text = state.document.control_text(node);
        let place = |units: f64| {
            let mut left = units;
            let letter = text.char_indices().find(|(_, letter)| {
                left -= letter.len_utf16() as f64;
                left < 0.0
            });
            letter.map_or(text.len(), |(place, _)| place)
        };
        let (start, end) = (place(args.number(1)?), place(args.number(2)?));
        let (anchor, cursor) = if args.flag(3) {
            (end, start)
        } else {
            (start, end)
        };
        let selection = TextSelection { anchor, cursor };
        state.document.set_text_selection(node, selection);
        Ok(HostValue::Undefined)
    }),
    // Where the host found the mouse pointer.
    ("placeTextCursor", |state, args| {
        let node = args.node(state, 0)?;
        let selection = TextSelection::at(args.number(1)? as usize);
        state.document.set_text_selection(node, selection);
        Ok(HostValue::Undefined)
    }),
    ("showChoices", |state, args| {
        let node = args.node(state, 0)?;
        let is_dropdown = state.document.control_kind(node) == Some(ControlKind::Select);
        if is_dropdown && !state.document.is_disabled(node) {
            state.open_select = Some(node);
        }
        Ok(HostValue::Undefined)
    }),
    // The address, the type of the content, and the content.
    ("submit", |state, args| {
        let (url, content_type, body) = (args.text(0)?, args.text(1)?, args.text(2)?);
        if url.len() > MAX_ADDRESS_BYTES || content_type.len() > MAX_ADDRESS_BYTES {
            return Err(JsError::host("the address is too long"));
        }
        if body.len() > MAX_FORM_BYTES {
            return Err(JsError::host("the form contains too much text"));
        }
        let form = Navigation::Submit {
            url: Url::parse(url).map_err(error)?,
            content_type: content_type.to_owned(),
            body: body.to_owned(),
        };
        // The host goes to the last one.
        let navigations = &mut state.navigations;
        navigations.retain(|other| !matches!(other, Navigation::Submit { .. }));
        push_navigation(state, form);
        Ok(HostValue::Undefined)
    }),
];

fn push_navigation(state: &mut WebState, navigation: Navigation) {
    // Only the last ones matter to somebody who looks at the page.
    if state.navigations.len() >= MAX_NAVIGATIONS {
        state.navigations.remove(0);
    }
    state.navigations.push(navigation);
}

/// What to do, and the address or the number of steps.
fn navigate(state: &mut WebState, args: Args<'_>) -> Outcome {
    let (kind, target) = (args.text(0)?, args.text(1)?);
    if target.len() > MAX_ADDRESS_BYTES {
        return Err(JsError::host("the address is too long"));
    }
    let navigation = match kind {
        "reload" => Navigation::Reload,
        "go" => Navigation::Go(target.parse::<f64>().map_err(error)? as i32),
        _ => {
            let url = Url::parse(target).map_err(error)?;
            let replace = matches!(kind, "replace" | "replaceAddress");
            if kind == "tab" {
                Navigation::OpenTab { url }
            } else if matches!(kind, "open" | "replace") {
                Navigation::Open { url, replace }
            } else {
                let is_own = state.page_url.as_ref().is_some_and(|page| {
                    Origin::from_url(page) == Origin::from_url(&url)
                        && page.username() == url.username()
                        && page.password() == url.password()
                });
                if !is_own {
                    return Err(JsError::host("the address belongs to another origin"));
                }
                Navigation::Show { url, replace }
            }
        }
    };
    push_navigation(state, navigation);
    Ok(HostValue::Undefined)
}

/// Requests, and text as bytes. Bytes travel as strings with one character each.
const FETCH: &[(&str, Function)] = &[
    ("startFetch", start_fetch),
    ("stopFetch", |state, args| {
        let id = args.number(0)?;
        state.fetches.retain(|(other, _)| f64::from(other.0) != id);
        Ok(HostValue::Undefined)
    }),
    ("bodyText", |state, args| {
        Ok(decode_text(body(state, args)?).into())
    }),
    ("bodyBytes", |state, args| {
        let bytes = body(state, args)?;
        Ok(bytes
            .iter()
            .map(|&byte| char::from(byte))
            .collect::<String>()
            .into())
    }),
    ("decodeText", |_, args| {
        Ok(decode_text(&to_bytes(args.text(0)?)?).into())
    }),
];

/// Cookies and stored data. Without a host for them, nothing happens and the
/// answer is `undefined`.
const SITE: &[(&str, Function)] = &[
    ("keepsData", |state, _| {
        let site_data = state.site_data.as_ref();
        Ok(site_data
            .is_none_or(|site_data| site_data.borrow().keeps_data())
            .into())
    }),
    ("cookies", |state, _| {
        let site_data = state.site_data.as_ref();
        let cookies = site_data.map(|site_data| site_data.borrow_mut().cookies());
        Ok(cookies.map_or(HostValue::Undefined, HostValue::from))
    }),
    ("setCookie", |state, args| {
        let text = args.text(0)?.to_owned();
        if let Some(site_data) = &state.site_data {
            site_data.borrow_mut().set_cookie(text);
        }
        Ok(HostValue::Undefined)
    }),
    ("stored", |state, args| {
        let area = storage_area(args);
        let site_data = state.site_data.as_ref();
        let items = site_data.and_then(|site_data| site_data.borrow_mut().stored(area));
        Ok(items.map_or(HostValue::Undefined, |items| {
            let texts = items.into_iter().flat_map(|(key, value)| [key, value]);
            HostValue::List(texts.map(HostValue::from).collect())
        }))
    }),
    ("changeStorage", |state, args| {
        let change = match (args.is_null(1), args.is_null(2)) {
            (true, _) => StorageChange::Clear,
            (false, true) => StorageChange::Remove {
                key: args.text(1)?.to_owned(),
            },
            (false, false) => StorageChange::Set {
                key: args.text(1)?.to_owned(),
                value: args.text(2)?.to_owned(),
            },
        };
        if let Some(site_data) = &state.site_data {
            let area = storage_area(args);
            site_data.borrow_mut().change_storage(area, change);
        }
        Ok(HostValue::Undefined)
    }),
];

fn storage_area(args: Args<'_>) -> StorageArea {
    if args.flag(0) {
        StorageArea::Local
    } else {
        StorageArea::Session
    }
}

fn body<'a>(state: &'a WebState, args: Args<'_>) -> Result<&'a [u8], JsError> {
    state
        .body(args.number(0)?)
        .ok_or_else(|| JsError::host("unknown body"))
}

fn to_bytes(text: &str) -> Result<Vec<u8>, JsError> {
    text.chars()
        .map(|char| u8::try_from(char).map_err(error))
        .collect()
}

fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// Address, method, mode, credentials, redirect, body, and then the names and
/// values of the headers.
fn start_fetch(state: &mut WebState, args: Args<'_>) -> Outcome {
    if state.fetches.len() >= MAX_WAITING_FETCHES {
        return Err(JsError::host("too many requests"));
    }
    let mode = match args.text(2)? {
        "no-cors" => FetchMode::NoCors,
        "same-origin" => FetchMode::SameOrigin,
        _ => FetchMode::Cors,
    };
    let credentials = match args.text(3)? {
        "omit" => CredentialMode::Omit,
        "include" => CredentialMode::Include,
        _ => CredentialMode::SameOrigin,
    };
    let redirect = match args.text(4)? {
        "error" => RedirectMode::Error,
        "manual" => RedirectMode::Manual,
        _ => RedirectMode::Follow,
    };
    let headers = (6..args.0.len()).step_by(2);
    let request = FetchRequest {
        url: Url::parse(args.text(0)?).map_err(error)?,
        method: args.text(1)?.to_owned(),
        headers: headers
            .map(|index| {
                Ok((
                    args.text(index)?.to_owned(),
                    args.text(index + 1)?.to_owned(),
                ))
            })
            .collect::<Result<_, JsError>>()?,
        body: to_bytes(args.text(5)?)?,
        mode,
        credentials,
        redirect,
    };
    let id = state.next_fetch_id;
    state.next_fetch_id = id.wrapping_add(1);
    state.fetches.push((FetchId(id), request));
    Ok(f64::from(id).into())
}

/// In the order of `URL_PARTS` in the prelude.
fn url_parts(url: &Url) -> HostValue {
    let origin = quirks::origin(url);
    let parts = [
        quirks::href(url),
        &origin,
        quirks::protocol(url),
        quirks::username(url),
        quirks::password(url),
        quirks::host(url),
        quirks::hostname(url),
        quirks::port(url),
        quirks::pathname(url),
        quirks::search(url),
        quirks::hash(url),
    ];
    HostValue::List(parts.map(HostValue::from).into())
}

fn describe(state: &WebState, node: NodeId) -> Outcome {
    let document = &state.document;
    let node_ref = document.node(node).map_err(error)?;
    let name = match (state.roots.get(&node), node_ref.kind()) {
        (Some(RootKind::Fragment), _) => "#document-fragment",
        (Some(RootKind::Document), _) | (_, NodeKind::Document) => "#document",
        (_, NodeKind::Text(_)) => "#text",
        (_, NodeKind::Comment(_)) => "#comment",
        (_, NodeKind::Doctype(_)) => "!doctype",
        (_, NodeKind::Element(element)) => {
            let name = element.name();
            let parent = node_ref.parent();
            if name == "svg" || parent.is_some_and(|node| markup::is_inside_svg(document, node)) {
                return Ok(format!("svg:{name}").into());
            }
            name
        }
    };
    Ok(name.into())
}

/// The bits of `Node.compareDocumentPosition`.
fn compare(state: &WebState, node: NodeId, other: NodeId) -> Outcome {
    const DISCONNECTED: u8 = 1 | 32 | 4;
    const PRECEDING: u8 = 2;
    const FOLLOWING: u8 = 4;
    const CONTAINS: u8 = 8;
    const CONTAINED: u8 = 16;
    let path = |node| -> Result<Vec<NodeId>, JsError> {
        let mut path = vec![node];
        path.extend(state.document.ancestors(node).map_err(error)?);
        path.reverse();
        Ok(path)
    };
    let (path, other_path) = (path(node)?, path(other)?);
    let common = path
        .iter()
        .zip(&other_path)
        .take_while(|(a, b)| a == b)
        .count();
    let position = match (common, path.get(common), other_path.get(common)) {
        (0, ..) => DISCONNECTED,
        (_, None, None) => 0,
        (_, None, Some(_)) => CONTAINED | FOLLOWING,
        (_, Some(_), None) => CONTAINS | PRECEDING,
        (_, Some(a), Some(b)) => {
            let parent = state.document.node(path[common - 1]).map_err(error)?;
            let first = parent
                .children()
                .iter()
                .find(|&node| node == a || node == b);
            if first == Some(a) {
                FOLLOWING
            } else {
                PRECEDING
            }
        }
    };
    Ok(f64::from(position).into())
}

/// Returns the inline scripts that must run now.
fn insert(state: &mut WebState, parent: NodeId, node: NodeId, before: Option<NodeId>) -> Outcome {
    if state.roots.contains_key(&node) {
        return Err(JsError::host("a document cannot be inserted"));
    }
    state
        .document
        .insert_before(parent, node, before)
        .map_err(error)?;
    if !state.is_connected(parent) {
        return Ok(HostValue::List(Vec::new()));
    }
    let scripts: Vec<(NodeId, ScriptKind)> = state
        .document
        .descendants(node)
        .map_err(error)?
        .filter_map(|node| Some((node, state.script_kind(node)?)))
        .collect();
    let mut inline = Vec::new();
    for (script, kind) in scripts {
        if kind != ScriptKind::Classic || state.document.attribute(script, "src") != Ok(None) {
            state.has_new_scripts = true;
        } else if !state
            .document
            .text_content(script)
            .map_err(error)?
            .is_empty()
        {
            state.executed_scripts.insert(script);
            inline.push(script);
        }
    }
    expose_all(state, inline)
}

fn start_timer(state: &mut WebState, delay: f64, repeats: bool) -> Outcome {
    if state.timers.len() >= state.max_timers {
        return Err(JsError::host("too many active timers"));
    }
    // The conversion turns negative numbers into zero.
    let delay = (delay as u64).max(u64::from(repeats));
    let id = state.next_timer_id;
    state.next_timer_id = id.wrapping_add(1).max(1);
    state.timers.push(TimerEntry {
        id,
        due_ms: state.now_ms.saturating_add(delay),
        interval_ms: repeats.then_some(delay),
    });
    Ok(f64::from(id).into())
}

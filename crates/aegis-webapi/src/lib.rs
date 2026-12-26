#![forbid(unsafe_code)]
//! DOM bindings, event handling, timers, and script loading for Aegis.
//!
//! `aegis-webapi` connects the DOM-agnostic [`aegis_js`] runtime to
//! [`aegis_dom::Document`]. The classes and functions that pages see are written
//! in JavaScript, in `prelude/`. They reach the document through a small set of
//! host functions:
//!
//! - reading and changing the tree, attributes, and HTML text
//! - element lookups with CSS selectors
//! - timers on a virtual clock, the console, URLs, and media queries
//! - inline and external `<script>` loading, with modules, through a host-provided
//!   [`ScriptLoader`] (scripts never receive filesystem or socket access)
//! - places, sizes, and final styles of elements, from a host-provided
//!   [`PageLayout`]
//! - cookies and `localStorage`, which a host can keep as [`SiteData`]
//! - `fetch` and `XMLHttpRequest`, whose requests the host takes, sends, and answers
//!
//! See `docs/js-webapi-support.md` for the supported subset and deviations.
//! Malformed or throwing scripts are reported as [`WebError`] values or
//! recorded as uncaught errors; they never panic.

mod error;
mod host;
mod layout;
mod markup;
mod modules;
mod query;
mod site_data;
mod state;

pub use aegis_js::ModuleSource;
pub use error::WebError;
pub use layout::{ElementBox, PageLayout};
pub use site_data::{SiteData, StorageArea, StorageChange};
pub use state::{FetchId, ScrollRequest};

use std::cell::{Ref, RefCell, RefMut};
use std::rc::Rc;

use aegis_core::{FetchRequest, FetchResponse, ResponseKind};
use aegis_dom::{Document, NodeId};
use aegis_ipc::page::{ClickKind, Navigation};
use aegis_ipc::{ConsoleMessage, PermissionType};
use aegis_js::{HostValue, JsEvaluation, JsLimits, JsRuntime};
use url::Url;

use crate::modules::PageModules;
use crate::state::{Hook, ScriptKind, WebState};

/// The Web APIs. The files make up the body of one function.
const PRELUDE: &str = concat!(
    "(function (host) { 'use strict';\n",
    include_str!("prelude/events.js"),
    include_str!("prelude/url.js"),
    include_str!("prelude/dom.js"),
    include_str!("prelude/style.js"),
    include_str!("prelude/elements.js"),
    include_str!("prelude/layout.js"),
    include_str!("prelude/fetch.js"),
    include_str!("prelude/xhr.js"),
    include_str!("prelude/forms.js"),
    include_str!("prelude/window.js"),
    include_str!("prelude/permissions.js"),
    "})",
);

/// Configuration for a [`WebContext`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebConfig {
    /// JavaScript runtime resource limits.
    pub js_limits: JsLimits,
    /// Maximum number of pending timers. Must be non-zero.
    pub max_timers: usize,
    /// Whether the scripts of the page run, with its event attributes and `javascript:`
    /// addresses. Links and forms work without them too. The document must have been
    /// parsed in the same way.
    pub runs_scripts: bool,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            js_limits: JsLimits::default(),
            max_timers: 4_096,
            runs_scripts: true,
        }
    }
}

/// What a page wants to load with a [`ScriptLoader`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptFile {
    Classic,
    Module,
    /// A JSON file that a module imports.
    Json,
}

/// Host hook used to fetch external scripts.
///
/// In the target architecture the browser process authorizes and fetches the
/// script over IPC before handing it to the renderer. `aegis-webapi` itself has
/// no network or filesystem access. Returning `Err` records a failed script
/// load without crashing the document.
pub trait ScriptLoader {
    /// The page needs the script or module at this address soon, unless another
    /// script prevents that. The host can start to load it.
    fn prepare(&mut self, _url: &str, _kind: ScriptFile) {}

    /// Resolve and load the script at the given absolute URL.
    fn load(&mut self, url: &str) -> Result<String, String>;

    /// Load a module, or a JSON file that a module imports. Other than for
    /// classic scripts, servers of other origins must agree, and the type of
    /// the file must be right. The host checks both.
    fn load_module(&mut self, url: &str, _is_json: bool) -> Result<ModuleSource, String> {
        let text = self.load(url)?;
        let url = url.to_owned();
        Ok(ModuleSource { url, text })
    }
}

/// A simple map-backed loader for tests and embedders with a pre-fetched set
/// of scripts.
#[derive(Clone, Debug, Default)]
pub struct MemoryScriptLoader {
    sources: std::collections::HashMap<String, String>,
}

impl MemoryScriptLoader {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn insert(mut self, url: impl Into<String>, source: impl Into<String>) -> Self {
        self.sources.insert(url.into(), source.into());
        self
    }
}

impl ScriptLoader for MemoryScriptLoader {
    fn load(&mut self, url: &str) -> Result<String, String> {
        self.sources
            .get(url)
            .cloned()
            .ok_or_else(|| format!("script not available: {url}"))
    }
}

/// Result of attempting to execute one `<script>` element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptReport {
    pub node: NodeId,
    pub url: Option<String>,
    pub ok: bool,
    pub error: Option<String>,
}

impl ScriptReport {
    fn new(node: NodeId, url: Option<String>, result: Result<(), String>) -> Self {
        Self {
            node,
            url,
            ok: result.is_ok(),
            error: result.err(),
        }
    }
}

/// A key as scripts see it.
#[derive(Clone, Copy, Debug)]
pub struct KeyPress<'a> {
    /// A character, or a name such as `Enter`.
    pub key: &'a str,
    /// The key on a keyboard, such as `KeyA`.
    pub code: &'a str,
    /// The number that old scripts look at.
    pub key_code: u32,
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub is_repeated: bool,
}

/// How far a page has loaded. A new context starts before the first state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadyState {
    /// All scripts of the page ran.
    Interactive,
    /// Everything that the page needs is there.
    Complete,
}

/// A document with an attached JavaScript runtime and Web API bindings.
pub struct WebContext {
    runtime: JsRuntime,
    state: Rc<RefCell<WebState>>,
    loader: Option<Rc<RefCell<dyn ScriptLoader>>>,
    config: WebConfig,
}

impl WebContext {
    /// Create a scripting context with default limits.
    pub fn new(document: Document) -> Result<Self, WebError> {
        Self::with_config(document, WebConfig::default())
    }

    /// Create a scripting context with custom configuration.
    pub fn with_config(document: Document, config: WebConfig) -> Result<Self, WebError> {
        if config.max_timers == 0 {
            return Err(WebError::InvalidConfig(
                "max_timers must be greater than zero".into(),
            ));
        }
        let mut runtime = JsRuntime::with_limits(config.js_limits)?;
        let mut state = WebState::new(document, config.max_timers);
        state.runs_scripts = config.runs_scripts;
        state.separate_templates()?;
        let state = Rc::new(RefCell::new(state));
        runtime.run_prelude(PRELUDE, host::functions(&state))?;
        Ok(Self {
            runtime,
            state,
            loader: None,
            config,
        })
    }

    /// Let the page load scripts and modules. Without a loader, only inline
    /// scripts run.
    pub fn set_script_loader(&mut self, loader: Rc<RefCell<dyn ScriptLoader>>) {
        self.runtime.set_module_host(Rc::new(PageModules {
            state: Rc::clone(&self.state),
            loader: Rc::clone(&loader),
        }));
        self.loader = Some(loader);
    }

    /// Let scripts find out how the page looks. Without this, no element has a
    /// size or a style.
    pub fn set_layout(&mut self, layout: Rc<RefCell<dyn PageLayout>>) {
        self.state.borrow_mut().layout = Some(layout);
    }

    /// Keep cookies and stored data outside of the page. Without this, they last as
    /// long as the page.
    pub fn set_site_data(&mut self, site_data: Rc<RefCell<dyn SiteData>>) {
        self.state.borrow_mut().site_data = Some(site_data);
    }

    /// Tell observers of scripts which elements have another size or came into view.
    /// The host calls this when the page is about to be shown.
    pub fn check_observers(&mut self) {
        self.call_hook(Hook::CheckObservers, &[], "observer");
    }

    /// Tell scripts that the content of an element was scrolled.
    pub fn tell_scrolled(&mut self, node: NodeId) {
        let args = [
            self.handle(node),
            "scroll".into(),
            false.into(),
            false.into(),
        ];
        self.call_hook(Hook::DispatchEvent, &args, "event listener");
    }

    /// Tell scripts the address of the page and the size of its viewport.
    pub fn set_page(&mut self, url: &Url, width: f32, height: f32) {
        {
            let mut state = self.state.borrow_mut();
            state.media.width = width;
            state.media.height = height;
            state.page_url = Some(url.clone());
        }
        self.call_hook(Hook::SetUrl, &[url.as_str().into()], "page address");
    }

    /// Call a function of the prelude and record an uncaught exception.
    fn call_hook(&mut self, hook: Hook, args: &[HostValue], place: &str) -> HostValue {
        let function = self.state.borrow().hooks.get(hook as usize).copied();
        let result = function.map(|function| self.runtime.call_function(function, args));
        match result {
            Some(Ok(value)) => value,
            Some(Err(error)) => {
                self.record_error(format!("uncaught exception in {place}: {error}"));
                HostValue::Undefined
            }
            None => HostValue::Undefined,
        }
    }

    fn handle(&self, node: NodeId) -> HostValue {
        f64::from(self.state.borrow_mut().handle(node)).into()
    }

    /// Tell scripts how far the page has loaded. Fires `DOMContentLoaded` or
    /// `load`.
    pub fn set_ready_state(&mut self, state: ReadyState) {
        let state = match state {
            ReadyState::Interactive => "interactive",
            ReadyState::Complete => "complete",
        };
        self.call_hook(Hook::SetReadyState, &[state.into()], "load event");
    }

    /// The active configuration.
    #[must_use]
    pub const fn config(&self) -> WebConfig {
        self.config
    }

    /// Borrow the current document for reading.
    #[must_use]
    pub fn document(&self) -> Ref<'_, Document> {
        Ref::map(self.state.borrow(), |state| &state.document)
    }

    /// Borrow the current document for mutation. Do not call back into
    /// JavaScript while this borrow is held.
    #[must_use]
    pub fn document_mut(&self) -> RefMut<'_, Document> {
        RefMut::map(self.state.borrow_mut(), |state| &mut state.document)
    }

    /// Evaluate a classic script in the document's global realm.
    pub fn eval(&mut self, source: &str) -> Result<JsEvaluation, WebError> {
        Ok(self.runtime.eval(source)?)
    }

    /// Run queued promise microtasks.
    pub fn run_jobs(&mut self) {
        self.runtime.run_jobs();
    }

    /// Dispatch an event at `target` through registered JavaScript listeners.
    ///
    /// Returns `true` when a cancelable event's default action was prevented.
    pub fn dispatch_event(
        &mut self,
        target: NodeId,
        event_type: &str,
        bubbles: bool,
        cancelable: bool,
    ) -> Result<bool, WebError> {
        self.state.borrow().document.node(target)?;
        let args = [
            self.handle(target),
            event_type.into(),
            bubbles.into(),
            cancelable.into(),
        ];
        let prevented = self.call_hook(Hook::DispatchEvent, &args, "event listener");
        Ok(prevented.as_bool() == Some(true))
    }

    /// The user clicked on an element at a point of the viewport. Scripts get the
    /// events, and then the element does what it is for.
    /// `text_place` is the place in the text of a form control at that point.
    pub fn click(
        &mut self,
        target: NodeId,
        x: f32,
        y: f32,
        text_place: Option<usize>,
        kind: ClickKind,
    ) {
        let args = [
            self.handle(target),
            f64::from(x).into(),
            f64::from(y).into(),
            text_place.map(|place| place as f64).into(),
            f64::from(u8::from(kind == ClickKind::Middle)).into(),
            (kind == ClickKind::Control).into(),
        ];
        self.call_hook(Hook::Click, &args, "event listener");
    }

    /// The user pressed or released a key. Returns whether it is used up, by a
    /// script or by the element that has the focus. Changes to texts and moving
    /// the focus are left to the host.
    pub fn press_key(&mut self, key: &KeyPress<'_>, is_down: bool) -> bool {
        let event = if is_down { "keydown" } else { "keyup" };
        let modifiers = [key.alt, key.control, false, key.shift].map(HostValue::from);
        let args = [
            event.into(),
            key.key.into(),
            key.code.into(),
            f64::from(key.key_code).into(),
            key.is_repeated.into(),
            HostValue::List(modifiers.into()),
        ];
        let is_used = self.call_hook(Hook::PressKey, &args, "event listener");
        is_used.as_bool() == Some(true)
    }

    /// The user is about to change the text of the focused form control. Returns
    /// whether a script prevents it.
    pub fn before_edit(&mut self, input_type: &str, data: Option<&str>) -> bool {
        self.tell_edit("beforeinput", input_type, data)
    }

    /// The user changed the text of the focused form control.
    pub fn after_edit(&mut self, input_type: &str, data: Option<&str>) {
        self.tell_edit("input", input_type, data);
    }

    fn tell_edit(&mut self, event: &str, input_type: &str, data: Option<&str>) -> bool {
        let data = data.map_or(HostValue::Null, HostValue::from);
        let args = [event.into(), input_type.into(), data];
        let is_prevented = self.call_hook(Hook::EditText, &args, "event listener");
        is_prevented.as_bool() == Some(true)
    }

    /// The user moved the focus with the keyboard, to an element or away.
    pub fn move_focus(&mut self, node: Option<NodeId>) {
        let node = node.map_or(HostValue::Null, |node| self.handle(node));
        self.call_hook(Hook::Focus, &[node], "event listener");
    }

    /// The user selected an option of a list, by its position.
    pub fn choose_option(&mut self, select: NodeId, option: u32) {
        let args = [self.handle(select), f64::from(option).into()];
        self.call_hook(Hook::ChooseOption, &args, "event listener");
    }

    /// Remove and return the list whose options the user wants to see.
    #[must_use]
    pub fn take_open_select(&mut self) -> Option<NodeId> {
        self.state.borrow_mut().open_select.take()
    }

    /// Remove and return what scripts asked for that this browser does not do, such as
    /// using the camera. They learned that it was refused.
    #[must_use]
    pub fn take_refused(&mut self) -> Vec<PermissionType> {
        std::mem::take(&mut self.state.borrow_mut().refused)
    }

    /// Permissions the user granted this page's origin. Scripts that ask
    /// for one are told the capability is unavailable instead of refused;
    /// everything else stays refused.
    pub fn set_granted_permissions(&mut self, granted: Vec<PermissionType>) {
        self.state.borrow_mut().granted = granted;
    }

    /// Tell scripts that the viewport has another size.
    pub fn resize(&mut self, width: f32, height: f32) {
        {
            let media = &mut self.state.borrow_mut().media;
            media.width = width;
            media.height = height;
        }
        self.call_hook(Hook::Resize, &[], "event listener");
    }

    /// Tell scripts which part of the page is visible. Fires `scroll` if they did
    /// not know it. Returns whether that happened.
    pub fn set_scroll(&mut self, x: f32, y: f32) -> bool {
        let before = std::mem::replace(&mut self.state.borrow_mut().scroll, (x, y));
        let is_new = before != (x, y);
        if is_new {
            self.call_hook(Hook::Scroll, &[], "event listener");
        }
        is_new
    }

    /// The user went back or forward to an address that this page had before, or
    /// will have again.
    pub fn return_to(&mut self, url: &Url) {
        self.call_hook(Hook::ReturnTo, &[url.as_str().into()], "event listener");
    }

    /// Tell scripts that an image is there, or without a size that it failed.
    pub fn finish_image(&mut self, node: NodeId, size: Option<(u32, u32)>) {
        {
            let sizes = &mut self.state.borrow_mut().image_sizes;
            sizes.insert(node, size.unwrap_or_default());
        }
        self.tell_loaded(node, size.is_some());
    }

    /// Fire `load` or `error` at an element whose file was requested.
    pub fn tell_loaded(&mut self, node: NodeId, is_ok: bool) {
        let event = if is_ok { "load" } else { "error" };
        let args = [self.handle(node), event.into(), false.into(), false.into()];
        self.call_hook(Hook::DispatchEvent, &args, "event listener");
    }

    /// The image of an element is not there anymore, or not yet.
    pub fn forget_image(&mut self, node: NodeId) {
        self.state.borrow_mut().image_sizes.remove(&node);
    }

    /// Remove and return where scripts want to go.
    #[must_use]
    pub fn take_navigations(&mut self) -> Vec<Navigation> {
        std::mem::take(&mut self.state.borrow_mut().navigations)
    }

    /// Remove and return what scripts want to show. Afterwards, the host calls
    /// [`Self::set_scroll`].
    #[must_use]
    pub fn take_scroll_request(&mut self) -> Option<ScrollRequest> {
        self.state.borrow_mut().scroll_request.take()
    }

    #[must_use]
    pub fn has_scroll_request(&self) -> bool {
        self.state.borrow().scroll_request.is_some()
    }

    /// Time until the next timer is due. `None` without timers.
    #[must_use]
    pub fn next_timer_ms(&self) -> Option<u64> {
        let state = self.state.borrow();
        let due = state.timers.iter().map(|timer| timer.due_ms).min()?;
        Some(due.saturating_sub(state.now_ms))
    }

    /// Current logical event-loop time in milliseconds.
    #[must_use]
    pub fn now_ms(&self) -> u64 {
        self.state.borrow().now_ms
    }

    /// Advance the logical clock and run timers that became due.
    ///
    /// The virtual clock keeps timer behavior deterministic and testable. Host
    /// orchestration can call this from its frame scheduler using elapsed real
    /// time.
    pub fn advance_time(&mut self, delta_ms: u64, max_callbacks: usize) -> Result<usize, WebError> {
        self.skip_time(delta_ms);
        self.run_due_timers(max_callbacks)
    }

    /// Advance the logical clock without running anything.
    pub fn skip_time(&mut self, delta_ms: u64) {
        let mut state = self.state.borrow_mut();
        state.now_ms = state.now_ms.saturating_add(delta_ms);
    }

    /// Run timers whose due time is at most the current logical time.
    ///
    /// Returns the number of timer callbacks invoked. Callback exceptions are
    /// recorded in [`WebContext::take_errors`] and do not abort the loop.
    pub fn run_due_timers(&mut self, max_callbacks: usize) -> Result<usize, WebError> {
        let mut ran = 0usize;
        while ran < max_callbacks {
            let timer = {
                let mut state = self.state.borrow_mut();
                let now = state.now_ms;
                let next = state
                    .timers
                    .iter()
                    .enumerate()
                    .filter(|(_, timer)| timer.due_ms <= now)
                    .min_by_key(|(_, timer)| (timer.due_ms, timer.id))
                    .map(|(index, _)| index);
                let Some(index) = next else {
                    break;
                };
                let mut timer = state.timers.remove(index);
                if let Some(interval) = timer.interval_ms {
                    timer.due_ms = now.saturating_add(interval.max(1));
                    state.timers.push(timer);
                }
                timer
            };
            ran += 1;
            self.call_hook(
                Hook::RunTimer,
                &[f64::from(timer.id).into()],
                "timer callback",
            );
        }
        Ok(ran)
    }

    /// Run microtasks and all timers that are due now.
    pub fn run_event_loop(&mut self, max_callbacks: usize) -> Result<usize, WebError> {
        self.runtime.run_jobs();
        self.run_due_timers(max_callbacks)
    }

    /// Remove and return recorded uncaught errors and failed script loads.
    pub fn take_errors(&mut self) -> Vec<String> {
        let mut errors = std::mem::take(&mut self.state.borrow_mut().errors);
        errors.extend(self.runtime.take_uncaught_errors());
        errors
    }

    /// Snapshot of console messages emitted since the context was created.
    #[must_use]
    pub fn console_messages(&self) -> Vec<ConsoleMessage> {
        self.state.borrow().console.clone()
    }

    /// Remove and return the console messages since the last time.
    #[must_use]
    pub fn take_console_messages(&mut self) -> Vec<ConsoleMessage> {
        std::mem::take(&mut self.state.borrow_mut().console)
    }

    /// Whether a script inserted a script that waits for
    /// [`Self::run_document_scripts`].
    #[must_use]
    pub fn has_new_scripts(&self) -> bool {
        self.state.borrow().has_new_scripts
    }

    /// Remove and return the requests that scripts made. The host answers each of
    /// them with [`Self::finish_fetch`].
    ///
    /// The host decides whether to send them, and enforces what the page may
    /// see of the responses.
    #[must_use]
    pub fn take_fetches(&mut self) -> Vec<(FetchId, FetchRequest)> {
        std::mem::take(&mut self.state.borrow_mut().fetches)
    }

    /// Answer a request. An error is recorded like an uncaught one; scripts only
    /// learn that the request failed, not why.
    pub fn finish_fetch(&mut self, id: FetchId, result: Result<FetchResponse, String>) {
        let mut args = vec![f64::from(id.0).into()];
        let response = match result {
            Ok(response) => Some(response),
            Err(message) => {
                self.record_error(message);
                None
            }
        };
        if let Some(response) = response {
            let kind = match response.kind {
                ResponseKind::Basic => "basic",
                ResponseKind::Cors => "cors",
                ResponseKind::Opaque => "opaque",
                ResponseKind::OpaqueRedirect => "opaqueredirect",
            };
            let body = {
                let id = self.state.borrow_mut().add_body(response.body);
                f64::from(id)
            };
            args.extend([
                body.into(),
                kind.into(),
                response.url.as_ref().map_or("", |url| url.as_str()).into(),
                response.is_redirected.into(),
                f64::from(response.status).into(),
            ]);
            let headers = response.headers.into_iter();
            args.extend(headers.flat_map(|(name, value)| [name.into(), value.into()]));
        }
        self.call_hook(Hook::FinishFetch, &args, "response");
    }

    /// Execute unexecuted `<script>` elements: first those that a parser waits
    /// for, then modules and those with `defer` or `async`.
    ///
    /// Inline scripts use their text content. External scripts are resolved
    /// against the address of the page and handed to the loader. Import maps
    /// apply to the modules that load after them. Scripts with other `type`
    /// values are skipped. Errors are recorded per script and in the context
    /// error log; one failing script does not abort later scripts.
    pub fn run_document_scripts(&mut self) -> Result<Vec<ScriptReport>, WebError> {
        self.state.borrow_mut().has_new_scripts = false;
        let scripts = self.waiting_scripts()?;
        self.prepare_scripts(&scripts);

        let mut reports = Vec::new();
        for node in scripts {
            // An earlier script may have run or changed this one.
            let kind = self.state.borrow().script_kind(node);
            let Some(kind) = kind else {
                continue;
            };
            let (src, text) = {
                let mut state = self.state.borrow_mut();
                state.executed_scripts.insert(node);
                let src = state.document.attribute(node, "src")?.map(str::to_owned);
                (src, state.document.text_content(node)?)
            };
            let src = src.filter(|src| !src.is_empty());
            let report = match (kind, src) {
                (ScriptKind::ImportMap, _) => {
                    self.add_import_map(&text);
                    continue;
                }
                (_, Some(src)) => self.run_external_script(node, kind, &src),
                (_, None) => {
                    let result = match kind {
                        ScriptKind::Module => self.run_inline_module(&text),
                        _ => self.run_script(node, &text, "inline script"),
                    };
                    if let Err(message) = &result {
                        self.record_error(format!("inline script failed: {message}"));
                    }
                    ScriptReport::new(node, None, result)
                }
            };
            reports.push(report);
        }
        Ok(reports)
    }

    /// Tell the loader what [`Self::run_document_scripts`] would run.
    pub fn prepare_document_scripts(&self) -> Result<(), WebError> {
        self.prepare_scripts(&self.waiting_scripts()?);
        Ok(())
    }

    /// Scripts that did not run yet, in the order in which they have to.
    fn waiting_scripts(&self) -> Result<Vec<NodeId>, WebError> {
        let mut scripts: Vec<(NodeId, bool)> = {
            let state = self.state.borrow();
            let document = &state.document;
            let has = |node, name| document.attribute(node, name).is_ok_and(|it| it.is_some());
            document
                .descendants(document.root())?
                .filter_map(|node| {
                    let can_wait = match state.script_kind(node)? {
                        ScriptKind::Classic => {
                            has(node, "src") && (has(node, "defer") || has(node, "async"))
                        }
                        ScriptKind::Module => true,
                        ScriptKind::ImportMap => false,
                    };
                    Some((node, can_wait))
                })
                .collect()
        };
        scripts.sort_by_key(|&(_, can_wait)| can_wait);
        Ok(scripts.into_iter().map(|(node, _)| node).collect())
    }

    /// Tell the loader what these elements need.
    fn prepare_scripts(&self, scripts: &[NodeId]) {
        let Some(loader) = &self.loader else {
            return;
        };
        let state = self.state.borrow();
        for &node in scripts {
            let kind = match state.script_kind(node) {
                Some(ScriptKind::Classic) => ScriptFile::Classic,
                Some(ScriptKind::Module) => ScriptFile::Module,
                Some(ScriptKind::ImportMap) | None => continue,
            };
            let src = state.document.attribute(node, "src").ok().flatten();
            let src = src.filter(|src| !src.is_empty());
            if let Some(Ok(url)) = src.map(|src| resolve_script_url(state.page_url.as_ref(), src)) {
                loader.borrow_mut().prepare(&url, kind);
            }
        }
    }

    fn add_import_map(&self, text: &str) {
        let state = &mut *self.state.borrow_mut();
        let result = match &state.page_url {
            Some(base) => state.import_map.add(text, base),
            None => Err("the page has no address".into()),
        };
        if let Err(message) = result {
            state.record_error(format!("import map failed: {message}"));
        }
    }

    fn run_inline_module(&mut self, source: &str) -> Result<(), String> {
        let url = self.state.borrow().page_url.clone();
        let url = url.map_or_else(|| "about:blank".to_owned(), Into::into);
        self.runtime
            .load_inline_module(source, &url)
            .and_then(|module| self.runtime.run_module(&module))
            .map_err(|error| error.to_string())
    }

    fn run_external_script(&mut self, node: NodeId, kind: ScriptKind, src: &str) -> ScriptReport {
        let url = resolve_script_url(self.state.borrow().page_url.as_ref(), src);
        let url = match url {
            Ok(url) => url,
            Err(message) => {
                self.record_error(message.clone());
                return ScriptReport::new(node, Some(src.to_owned()), Err(message));
            }
        };
        let (result, event) = if kind == ScriptKind::Module {
            let module = self.runtime.load_module(&url);
            // The event only tells whether the module could be loaded.
            let event = if module.is_ok() { "load" } else { "error" };
            let result = module
                .and_then(|module| self.runtime.run_module(&module))
                .map_err(|error| error.to_string());
            if let Err(message) = &result {
                self.record_error(format!("module {url} failed: {message}"));
            }
            (result, event)
        } else {
            match self.load_script(&url) {
                Ok(source) => {
                    let result = self.run_script(node, &source, &url);
                    if let Err(message) = &result {
                        self.record_error(format!("script {url} failed: {message}"));
                    }
                    (result, "load")
                }
                Err(message) => {
                    self.record_error(format!("failed to load script {url}: {message}"));
                    (Err(message), "error")
                }
            }
        };
        self.tell_loaded(node, event == "load");
        ScriptReport::new(node, Some(url), result)
    }

    fn load_script(&self, url: &str) -> Result<String, String> {
        let loader = self
            .loader
            .as_ref()
            .ok_or("scripts cannot be loaded here")?;
        loader.borrow_mut().load(url)
    }

    fn run_script(&mut self, node: NodeId, source: &str, name: &str) -> Result<(), String> {
        let handle = self.handle(node);
        self.call_hook(Hook::SetCurrentScript, &[handle], "script");
        let result = self.runtime.run_script(source, name);
        self.call_hook(Hook::SetCurrentScript, &[HostValue::Null], "script");
        result.map_err(|error| error.to_string())
    }

    fn record_error(&self, message: String) {
        self.state.borrow_mut().record_error(message);
    }
}

fn resolve_script_url(base_url: Option<&Url>, src: &str) -> Result<String, String> {
    if let Ok(absolute) = Url::parse(src) {
        return Ok(absolute.to_string());
    }
    let Some(base) = base_url else {
        return Err(format!(
            "cannot resolve relative script URL without base: {src}"
        ));
    };
    base.join(src)
        .map(|url| url.to_string())
        .map_err(|error| format!("invalid script URL `{src}`: {error}"))
}

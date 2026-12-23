#![forbid(unsafe_code)]
//! DOM bindings, event handling, timers, and classic script loading for Aegis.
//!
//! `aegis-webapi` connects the DOM-agnostic [`aegis_js`] runtime to
//! [`aegis_dom::Document`]. It exposes a deliberately small allowlisted surface:
//!
//! - `document`, `window`/`self`/`globalThis`, `navigator`, and `console`
//! - DOM node creation, tree mutation, attributes, `textContent`, and HTML text
//! - element lookups with CSS selectors
//! - `addEventListener`/`removeEventListener`/`dispatchEvent` with capture and
//!   bubble phases
//! - `setTimeout`/`clearTimeout`/`setInterval`/`clearInterval`
//! - classic inline and external `<script>` loading through a host-provided
//!   [`ScriptLoader`] (scripts never receive filesystem or socket access)
//!
//! See `docs/js-webapi-support.md` for the supported subset and deviations.
//! Malformed or throwing scripts are reported as [`WebError`] values or
//! recorded as uncaught errors; they never panic.

mod bindings;
mod error;
mod events;
mod markup;
mod query;
mod state;

pub use error::WebError;

use std::cell::{Ref, RefCell, RefMut};
use std::rc::Rc;

use aegis_dom::{Document, NodeId};
use aegis_ipc::ConsoleMessage;
use aegis_js::{JsEvaluation, JsLimits, JsRuntime};
use url::Url;

use crate::events::dispatch_event_with;
use crate::state::WebState;

/// Configuration for a [`WebContext`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebConfig {
    /// JavaScript runtime resource limits.
    pub js_limits: JsLimits,
    /// Maximum number of pending timers. Must be non-zero.
    pub max_timers: usize,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            js_limits: JsLimits::default(),
            max_timers: 4_096,
        }
    }
}

/// Host hook used to fetch external classic scripts.
///
/// In the target architecture the browser process authorizes and fetches the
/// script over IPC before handing it to the renderer. `aegis-webapi` itself has
/// no network or filesystem access. Returning `Err` records a failed script
/// load without crashing the document.
pub trait ScriptLoader {
    /// Resolve and load the script at the given absolute URL.
    fn load(&mut self, url: &str) -> Result<String, String>;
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

/// Result of attempting to execute one classic `<script>` element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptReport {
    pub node: NodeId,
    pub url: Option<String>,
    pub ok: bool,
    pub error: Option<String>,
}

/// A document with an attached JavaScript runtime and Web API bindings.
pub struct WebContext {
    runtime: JsRuntime,
    state: Rc<RefCell<WebState>>,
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
        let runtime = JsRuntime::with_limits(config.js_limits)?;
        let state = Rc::new(RefCell::new(WebState::new(document, config.max_timers)));
        let mut context = Self {
            runtime,
            state,
            config,
        };
        {
            let state = Rc::clone(&context.state);
            bindings::register_bindings(&mut context.runtime, &state)?;
        }
        Ok(context)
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
        let (event_id, _) = {
            let mut state = self.state.borrow_mut();
            state.document.node(target).map_err(WebError::from)?;
            state::create_event(&mut state, event_type.to_owned(), bubbles, cancelable)
        };
        dispatch_event_with(&self.state, target, event_id, |callback, this, args| {
            self.runtime
                .call_function_with_this(callback, this.as_ref(), args)
        })?;
        let prevented = self
            .state
            .borrow()
            .events
            .get(&event_id)
            .is_some_and(|event| event.default_prevented);
        Ok(prevented)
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
        {
            let mut state = self.state.borrow_mut();
            state.now_ms = state.now_ms.saturating_add(delta_ms);
        }
        self.run_due_timers(max_callbacks)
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
                    state.timers.push(timer.clone());
                }
                timer
            };
            ran += 1;
            if let Err(error) = self.runtime.call_function(timer.callback, &timer.args) {
                self.record_error(format!("uncaught exception in timer callback: {error}"));
            }
            self.runtime.run_jobs();
        }
        Ok(ran)
    }

    /// Run microtasks and all timers that are due now.
    pub fn run_event_loop(&mut self, max_callbacks: usize) -> Result<usize, WebError> {
        self.runtime.run_jobs();
        self.run_due_timers(max_callbacks)
    }

    /// Remove and return recorded uncaught errors and failed script loads.
    pub fn take_errors(&self) -> Vec<String> {
        std::mem::take(&mut self.state.borrow_mut().errors)
    }

    /// Snapshot of console messages emitted since the context was created.
    #[must_use]
    pub fn console_messages(&self) -> Vec<ConsoleMessage> {
        self.state.borrow().console.clone()
    }

    /// Execute unexecuted classic `<script>` elements in document order.
    ///
    /// Inline scripts use their text content. External `src` scripts are
    /// resolved against `base_url` (when provided) and handed to `loader`.
    /// Scripts with non-JavaScript `type` values (including `module`, which is
    /// not supported yet) are skipped. Errors are recorded per script and in
    /// the context error log; one failing script does not abort later scripts.
    pub fn run_document_scripts(
        &mut self,
        base_url: Option<&Url>,
        loader: &mut dyn ScriptLoader,
    ) -> Result<Vec<ScriptReport>, WebError> {
        let script_nodes: Vec<NodeId> = {
            let state = self.state.borrow();
            let root = state.document.root();
            state
                .document
                .descendants(root)
                .map_err(WebError::from)?
                .filter(|&node| {
                    state.document.node(node).is_ok_and(|node| {
                        matches!(node.kind(), aegis_dom::NodeKind::Element(element) if element.name() == "script")
                    })
                })
                .collect()
        };

        let mut reports = Vec::new();
        for node in script_nodes {
            if self.state.borrow().executed_scripts.contains(&node) {
                continue;
            }
            let (script_type, src, text) = {
                let state = self.state.borrow();
                let Ok(node_ref) = state.document.node(node) else {
                    continue;
                };
                if !node_ref.is_element() {
                    continue;
                }
                let script_type = state
                    .document
                    .attribute(node, "type")
                    .ok()
                    .flatten()
                    .map(str::to_owned);
                let src = state
                    .document
                    .attribute(node, "src")
                    .ok()
                    .flatten()
                    .map(str::to_owned);
                let text = state.document.text_content(node).unwrap_or_default();
                (script_type, src, text)
            };

            if !is_classic_script_type(script_type.as_deref()) {
                self.state.borrow_mut().executed_scripts.insert(node);
                continue;
            }

            self.state.borrow_mut().executed_scripts.insert(node);

            let (url, source) = if let Some(src) = src.filter(|src| !src.is_empty()) {
                let resolved = match resolve_script_url(base_url, &src) {
                    Ok(url) => url,
                    Err(message) => {
                        self.record_error(message.clone());
                        reports.push(ScriptReport {
                            node,
                            url: Some(src),
                            ok: false,
                            error: Some(message),
                        });
                        continue;
                    }
                };
                match loader.load(&resolved) {
                    Ok(source) => (Some(resolved), source),
                    Err(message) => {
                        self.record_error(format!("failed to load script {resolved}: {message}"));
                        reports.push(ScriptReport {
                            node,
                            url: Some(resolved),
                            ok: false,
                            error: Some(message),
                        });
                        continue;
                    }
                }
            } else {
                (None, text)
            };

            match self.runtime.eval(&source) {
                Ok(_) => reports.push(ScriptReport {
                    node,
                    url,
                    ok: true,
                    error: None,
                }),
                Err(error) => {
                    let message = error.to_string();
                    if let Some(url) = &url {
                        self.record_error(format!("script {url} failed: {message}"));
                    } else {
                        self.record_error(format!("inline script failed: {message}"));
                    }
                    reports.push(ScriptReport {
                        node,
                        url,
                        ok: false,
                        error: Some(message),
                    });
                }
            }
        }
        Ok(reports)
    }

    fn record_error(&self, message: String) {
        let mut state = self.state.borrow_mut();
        if state.errors.len() < 4_096 {
            state.errors.push(message);
        }
    }
}

fn is_classic_script_type(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return true;
    };
    let mime = value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    mime.is_empty()
        || matches!(
            mime.as_str(),
            "text/javascript"
                | "application/javascript"
                | "application/ecmascript"
                | "text/ecmascript"
                | "text/jscript"
                | "application/x-javascript"
        )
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

#[doc(hidden)]
pub use aegis_js::HostValue;

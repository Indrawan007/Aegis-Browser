# JavaScript and Web API Support (Phase 4 / M4)

This document records the JavaScript runtime and Web API subset implemented by
`aegis-js` and `aegis-webapi`.

## Crates

- `aegis-js` — Boa-backed ECMAScript runtime with explicit host bindings and
  resource limits. It has no DOM, no network, and no filesystem access.
- `aegis-webapi` — document bindings, event dispatch, timers, console capture,
  and classic `<script>` loading over `aegis-js` + `aegis-dom`.

## Security / boundary model

- `aegis-js` only exposes APIs that are explicitly registered by the host. It
  does not register `require`, `process`, `fs`, `fetch`, sockets, or dynamic
  module loading.
- `aegis-webapi` registers a minimal global surface (`document`, `window`,
  `self`, `globalThis`, `navigator`, `console`, `setTimeout/clearTimeout`,
  `setInterval/clearInterval`). No other host capability is exposed.
- External script bodies are fetched only through the host-provided
  `ScriptLoader` trait. The web API layer never opens files or network sockets.
- Renderer/network/storage capability boundaries remain architectural
  requirements; this phase provides the script engine and DOM bindings, not a
  privileged renderer process.

## Implemented JS host (`aegis-js`)

- `JsRuntime::eval` executes classic script source with Boa.
- `JsRuntime::run_jobs` drains queued promise jobs.
- Resource limits: script source size, `RuntimeLimits.loop_iteration_limit`,
  `RuntimeLimits.resursion_limit` (Boa API name), and stack size.
- Host functions: `register_function` and `register_global_object` with
  `HostValue` conversion (`undefined`, `null`, bool, number, string, function,
  host object, and lists that become JavaScript arrays).
- Host objects: named property getters/setters and methods, invoked through a
  safe handle (`HostObjectRef { type_name, key }`).
- JS-to-host callbacks: `call_function` / `call_function_with_this`; callbacks
  are interned so the same JS function maps to a stable `FunctionId`.
- Errors are returned as `JsError` (`Syntax`, `Runtime`, `LimitExceeded`,
  `Host`, `InvalidHostBinding`, ...). Script/host failures do not panic.

## Implemented Web APIs (`aegis-webapi`)

### Globals

- `window`, `self`, `globalThis` (aliases of the global object)
- `document`
- `console.log/info/warn/error/debug` (captured as `aegis_ipc::ConsoleMessage`)
- `setTimeout`, `clearTimeout`, `setInterval`, `clearInterval`
- `navigator.language` and `navigator.languages`, which are `en-US` and
  `en-US, en` for every user so that they cannot tell users apart

Timers use a virtual monotonic clock (`now_ms`, `advance_time`,
`run_due_timers`) so tests and host schedulers can drive them deterministically.
Timer callback exceptions are recorded and do not abort the loop.

### Document / Node subset

- `document.nodeType/nodeName/documentElement/body/head/textContent`
- `document.getElementById(id)`
- `document.createElement(name)`, `createTextNode(text)`, `createComment(text)`
- `document.createEvent(type, bubbles?, cancelable?)` (minimal event object)
- `document.appendChild/insertBefore/removeChild`
- Node properties: `nodeType`, `nodeName`, `tagName`, `localName`, `id`,
  `className`, `textContent`, `parentNode`, `parentElement`, `firstChild`,
  `lastChild`, `nextSibling`, `previousSibling`
- Node methods: `getAttribute`, `setAttribute`, `removeAttribute`,
  `hasAttribute`, `appendChild`, `insertBefore`, `removeChild`, `contains`
- Elements: `children`, `childNodes`, `childElementCount`, `firstElementChild`,
  `lastElementChild`, `nextElementSibling`, `previousElementSibling`, `lang`,
  `title`, `dir`, `prepend`, `append`, `before`, `after`, `remove`, `matches`,
  `closest`
- HTML text: `innerHTML`, `outerHTML` (read-only), `insertAdjacentHTML`. Scripts
  inserted this way never run.
- Lookups on the document and on nodes: `querySelector`, `querySelectorAll`,
  `getElementsByTagName`, `getElementsByClassName`, with the selectors listed in
  `docs/css-support.md`

Collections are plain arrays with the state at the time of the call. They do not
follow later changes, and there is no `item()` method.

DOM mutations mark `aegis_dom::Document` dirty flags; renderer/layout/style can
consume them through the existing document API.

### Events

- `addEventListener(type, callback, capture?)`
- `removeEventListener(type, callback, capture?)`
- `dispatchEvent(event)`

Behavior implemented:

- Capture phase (root to parent), at-target phase (registration order), bubble
  phase (parent to root) for bubbling events.
- `event.type`, `bubbles`, `cancelable`, `target`, `currentTarget`,
  `eventPhase`, `defaultPrevented`.
- `preventDefault()` (only for cancelable events), `stopPropagation()`,
  `stopImmediatePropagation()`.
- Listener list is copied before dispatch; removals/additions affect later
  dispatches safely.
- Listener exceptions are recorded in `WebContext::take_errors()`; dispatch
  continues.

Limitations:

- The `HostValue` bridge does not inspect plain JS option objects. Passing
  `{ once: true }` as the third `addEventListener` argument is not interpreted
  as an options object; a boolean third argument controls capture.
- Only a minimal Event object is provided (`document.createEvent` /
  `createEvent` global helper). There is no full DOM `Event` constructor,
  `CustomEvent.detail`, keyboard/mouse fields, or trusted-event semantics.

### Script loading

- `WebContext::run_document_scripts` scans `<script>` elements in document
  order.
- Inline classic scripts execute from text content.
- External scripts with `src` are resolved against an optional base URL and
  loaded through `ScriptLoader`.
- Scripts with `type="module"` or non-JavaScript MIME types are skipped.
- Each script element is executed at most once per context.
- Load/syntax/runtime failures are reported per script and recorded; later
  scripts still run.

## Known limitations

- No ES modules, dynamic `import()`, `fetch`, XHR, WebSocket, Workers, Service
  Workers, or Streams.
- No HTML parser integration that pauses for `document.write` or async/defer
  script scheduling semantics beyond the provided in-order loader.
- No CSSOM APIs, layout measurement APIs, or mutation observers.
- No time-based execution limit/interrupt; loop/recursion/stack/script-size
  limits are enforced by Boa/runtime config.
- The `aegis-webapi` document tree uses `aegis-dom` (not a full Web DOM spec).

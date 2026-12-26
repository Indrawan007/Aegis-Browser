# JavaScript and Web API Support (Phase 4 / M4)

This document records the JavaScript runtime and Web API subset implemented by
`aegis-js` and `aegis-webapi`.

## Crates

- `aegis-js` — Boa 0.22 with explicit host functions and resource limits. It has
  no DOM, no network, and no filesystem access.
- `aegis-webapi` — the Web APIs, event dispatch, timers, console capture, and
  `<script>` loading with modules over `aegis-js` + `aegis-dom`.

## Security / boundary model

- Scripts only reach what the host registers. There is no `require`, `process`,
  or socket, and Boa's default module loader, which reads local files, is
  replaced.
- The classes that pages see are written in JavaScript
  (`crates/aegis-webapi/src/prelude/`). They run before any script and call a
  private set of host functions that take numbers, strings, and booleans. Pages
  can change the public classes, but cannot get hold of the host functions'
  object.
- External script bodies are fetched only through the host-provided
  `ScriptLoader` trait. The web API layer never opens files or network sockets.
- Modules go through `ScriptLoader::load_module`. Scripts can read what a module
  exports, so the host uses `BrowserNetwork::fetch_for_script`: files of other
  origins need CORS.
- `fetch` and `XMLHttpRequest` only put a request into a queue (`WebContext::take_fetches`). The host
  sends it with `BrowserNetwork::fetch_for_script`, which applies the privacy
  policy to every request, and answers with what the page may see.
- Every user gets the same answers from `navigator`, and the time zone is UTC.
- `localStorage`, `sessionStorage`, and `document.cookie` belong to the host
  (`WebContext::set_site_data`), which decides what the page can reach. Without a
  host for them, they live as long as the page.
- Boa is not a security boundary. That is the job of the renderer sandbox.

## JavaScript host (`aegis-js`)

- `eval` and `run_script` execute classic script source and then all promise
  jobs. `run_prelude` runs trusted host code with functions that scripts cannot
  reach.
- `load_module` and `load_inline_module` load a module with everything that it
  imports, `run_module` runs it. A `ModuleHost` resolves specifiers and loads the
  files. Each address is loaded once.
- `register_function`, `call_function`, and `HostValue` (`undefined`, `null`,
  boolean, number, string, function, and lists that become arrays). The same
  JavaScript function always maps to the same `FunctionId`.
- Limits: script size, loop iterations, recursion, stack size, promise jobs in
  one go, retained functions, and `ArrayBuffer` size.
- Errors are returned as `JsError` with the innermost calls. Rejected promises
  without a handler are collected (`take_uncaught_errors`). Nothing panics.

## Web APIs (`aegis-webapi`)

### Document tree

- `Node`, `Element`, `HTMLElement`, `SVGElement`, `Text`, `Comment`, `Document`,
  `DocumentFragment`, `DocumentType`, and the classes of HTML elements, with the
  usual members to read, search, and change the tree
- `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `DOMParser` (HTML only),
  `XMLSerializer`, `<template>`. Scripts inserted as text never run.
- `classList`, `dataset`, `attributes`, `style`, and members that mirror
  attributes, such as `href`, `checked`, and `hidden`
- Custom elements with all callbacks except `adoptedCallback`, and
  `MutationObserver`
- Selectors as listed in `docs/css-support.md`

### Events

- `EventTarget` with capture, bubbling, and the options `capture`, `once`, and
  `signal`; objects with `handleEvent`; `on…` members and attributes
- `Event`, `CustomEvent`, and the common event classes; `AbortController`
- `readystatechange`, `DOMContentLoaded`, `load`, and `pageshow`; `load` and
  `error` on external scripts, stylesheets, and images
- `WebContext::click` sends the pointer and mouse events of a click and does what
  follows, unless a script prevents it: links, checkboxes, radio buttons, labels,
  `<details>`, the focus, and forms
- `press_key`, `before_edit`, `after_edit`, `move_focus`, and `choose_option` do the
  same for `keydown`, `keypress`, `keyup`, `beforeinput`, `input`, `change`, `focus`,
  `focusin`, `blur`, and `focusout`. The host changes the text and draws the options
  of a `<select>`.
- `scroll`, `resize`, `change` of `matchMedia`, `hashchange`, and `popstate`

### Forms

- The state of controls (`value`, `checked`, `selectedIndex`, `setSelectionRange`)
  apart from their attributes; `form.elements`, also as `form.name`; `labels`
- `FormData`, `requestSubmit`, `submit`, `reset`, `formaction` and the like
- Sending with GET, or with POST as `application/x-www-form-urlencoded`,
  `multipart/form-data`, or `text/plain` (up to 256 KiB); `method=dialog`
- `required`, `pattern`, `min`, `max`, and the types `email`, `url`, and `number`
  stop a form, with `checkValidity`, `setCustomValidity`, and the `invalid` event.
  The focus moves to the first problem, but no message appears.

### Window

- `location` and `history`. The page does not leave by itself: the host gets its
  wishes from `take_navigations` and decides. `pushState` and `replaceState` only
  accept addresses of the same origin, with the same user name.
- `navigator`, `screen`, the size of the window, `matchMedia`
- `scrollTo`, `scrollBy`, and `scrollIntoView` (always at once, never animated)
- `localStorage` and `sessionStorage` (5 Mi characters each), `document.cookie`.
  Pages see the changes of other tabs the next time that they run, but there are
  no `storage` events.
- `setTimeout`, `setInterval`, `requestAnimationFrame`, `requestIdleCallback`,
  `queueMicrotask`, and `performance` on a virtual clock (`advance_time` while
  the page loads, `skip_time` with the real time afterwards)
- `URL`, `URLSearchParams`, `atob`, `btoa`, `TextEncoder`, `CSS`, `console`

### Layout

- `getBoundingClientRect`, `getClientRects`, `offsetWidth`, `offsetTop`,
  `offsetParent`, `clientWidth`, `scrollHeight`, and the like; `width` and `height`
  of images that are shown; `elementFromPoint`, `elementsFromPoint`, and
  `checkVisibility`
- `scrollTop`, `scrollTo`, `scrollBy`, and the `scroll` event for elements too
- `getComputedStyle` with the final values, in pixels where the standard says so.
  Shorthands such as `margin` work as well. It cannot be changed.
- `IntersectionObserver` with `root`, `rootMargin`, and `threshold`, and
  `ResizeObserver`
- The host answers through the trait `PageLayout`. It runs the style and the
  layout again if something changed since the last question, and loads the
  stylesheets first. A page of 9,800 nodes (a long Wikipedia article) takes about
  0.2 s each time. Together, these layouts may have 1,000,000 nodes until the page
  answers the browser; after that, scripts get old sizes, and the user a warning.
- Until the whole document has run its scripts, images without a given size count as
  not loaded.

### `fetch`

- `fetch`, `Request`, `Response`, `Headers`, `Blob`, `TextDecoder` (UTF-8 only),
  with `method`, `headers`, `body`, `mode`, `credentials`, `redirect`, and
  `signal`
- Other origins: `crates/aegis-browser/src/cors.rs` follows the CORS rules of the
  Fetch standard. It asks the server first where needed, checks every redirect,
  and removes hidden headers and bodies before the page gets the response.
- Cookies go to the origin of the page, and with `credentials: 'include'` to other
  origins of the same site. The policy never sends them to other sites.
- An `Authorization` header only goes to the origin of the page, and not with
  `credentials: 'omit'`.
- `Referer` is never sent. `Origin` is, as CORS needs it. `User-Agent` is the same
  for every user, and scripts cannot change it.
- When a request fails, the page only sees a `TypeError`. The reason, such as a
  blocked tracker, is reported to the user.

### `XMLHttpRequest`

- Uses the queue and the rules of `fetch`; `withCredentials` is
  `credentials: 'include'`.
- `responseType` with `text`, `json`, `arraybuffer`, `blob`, and `document` (HTML
  only), `timeout`, `abort`, response headers, `overrideMimeType`, and all events.
  Those of `upload` come together with the response.
- Synchronous requests are refused with a `NotSupportedError`.

### Script loading

- Classic scripts run in document order, those with `src` and `defer` or `async`
  after the others.
- Inline scripts that a script inserts run at once. External ones run after the
  current scripts.
- `<script type="module">` runs after the classic scripts, in document order, and
  can use `import`, `import()`, `import.meta.url`, top-level `await`, and JSON
  files (`with { type: 'json' }`). `import()` also works in classic scripts.
- `<script type="importmap">` with `imports` and `scopes`. Several maps are
  merged; entries that exist stay.
- A module must be sent as JavaScript, or as JSON where it is imported as such.
  When one cannot be loaded, the page only learns its address. The reason is
  reported to the user.
- Scripts with `nomodule` or non-JavaScript types are skipped.
- Failures are reported per script; later scripts still run.

### Permissions

- `navigator.geolocation`, `navigator.mediaDevices`, `navigator.permissions`,
  `navigator.clipboard`, and `Notification` exist. Without a user grant for
  the origin they refuse at once with the error that the standards define, and
  `take_refused` tells the host what the page asked for. With a grant there is
  no device behind it yet, so the page learns "unavailable" instead:
  `getUserMedia` rejects with `NotFoundError`, geolocation answers
  `POSITION_UNAVAILABLE`, and `Notification.permission` /
  `permissions.query()` report the stored decision. Grants come from the host
  (`WebContext::set_granted_permissions`) and are re-read before the page
  continues, so revoking applies to an open page at its next interaction.
- `mediaDevices` and `clipboard` only exist in secure contexts: `https` pages and
  those of the own computer. `isSecureContext` tells which ones these are.
- With `WebConfig::runs_scripts` off, no script, event attribute, or `javascript:`
  address runs. Links and forms still work. The host has to parse the page
  with `parse_document`, so that the content of `noscript` counts.

## Known limitations

- No WebSocket, Workers, Service
  Workers, Streams, or shadow DOM.
- `fetch` has no `data:` and `blob:` addresses, or `statusText`. The
  options `cache`, `keepalive`, `integrity`, and `referrer` have no effect. Answers
  to CORS questions are not remembered.
- Modules ignore `crossorigin`, `integrity`, and `<link rel="modulepreload">`, and
  cannot come from `data:` and `blob:` addresses. Modules with `async` wait for
  the others. There is no `import.meta.resolve`.
- `XMLHttpRequest` has no XML documents, and reads all text as UTF-8.
- Pages on the internet can send requests to the local network, as with images and
  scripts. They cannot read the responses without CORS.
- `getComputedStyle` answers for `::before` and `::after` when the element has
  that box, and ignores other pseudo-elements. Properties that the engine does
  not know are empty. Inline elements without any content have no place or size.
- `rootMargin` only takes pixels and percent. Observers are called when the page is
  about to be shown, not on every frame.
- `innerText` is the same as `textContent`.
- `NodeList`, `HTMLCollection`, and `attributes` keep the state at the time of the
  call.
- File inputs are always empty. Forms with `method=post` ignore `target` and always
  open in the same tab.
- Links, GET forms, and `open` can ask for another tab with `target`. The host decides
  about it. Names of windows have no meaning: each one but `_self`, `_parent`, and
  `_top` stands for a new tab. `open` returns `null` if the user did nothing within
  5 seconds, and otherwise an object that only takes the first address of the tab.
  The pages cannot reach each other: `opener` is always `null`, and `postMessage`
  does nothing.
- There are no events for movements of the mouse, the clipboard, or input methods.
- Elements with an `id` are not properties of `window`.
- `document.write` puts its text before the running script. The whole document is
  already parsed when the first script runs.
- `RegExp.$1` to `RegExp.$9` and `RegExp.lastMatch` exist, but not the other
  legacy members of `RegExp`.
- `let` and `const` of an inline script that a script inserted are not visible to
  other scripts.
- `setAttributeNS` and `getAttributeNS` ignore the namespace.
- There is no limit on the time that scripts take, only on loops, recursion, and
  sizes.

// The document object and everything else that belongs to a page's window.

/** The `<script>` element that runs now. */
let currentScript = null;
let readyState = 'loading';

class Document extends Node {
  get nodeType() { return Node.DOCUMENT_NODE; }
  get nodeName() { return '#document'; }
  get textContent() { return null; }
  set textContent(text) {}
  get ownerDocument() { return null; }
  get documentElement() { return this.firstElementChild; }
  get head() { return this.documentElement?.children.find((el) => el.localName === 'head') ?? null; }
  get body() {
    return this.documentElement?.children
      .find((el) => el.localName === 'body' || el.localName === 'frameset') ?? null;
  }
  get doctype() { return this.childNodes.find((node) => node instanceof DocumentType) ?? null; }
  get URL() { return pageUrl.href; }
  get documentURI() { return pageUrl.href; }
  get defaultView() { return this === document ? globalThis : null; }
  get readyState() { return this === document ? readyState : 'complete'; }
  get currentScript() { return currentScript; }
  get activeElement() { return this.body; }
  get scrollingElement() { return this.documentElement; }
  get title() { return (this.querySelector('title')?.textContent ?? '').trim(); }
  set title(text) {
    let title = this.querySelector('title');
    if (!title) this.head?.append((title = this.createElement('title')));
    if (title) title.textContent = text;
  }
  get dir() { return this.documentElement?.dir ?? ''; }
  set dir(value) { if (this.documentElement) this.documentElement.dir = value; }
  get styleSheets() { return []; }
  get implementation() { return implementation; }
  get cookie() { return [...cookies].map((pair) => pair.join('=')).join('; '); }
  set cookie(text) { setCookie(String(text)); }
  get location() { return this === document ? location : null; }
  set location(url) {}

  createElement(name) { return wrap(host.createElement(String(name))); }
  createElementNS(namespace, name) {
    const local = String(name).replace(/^.*:/, '');
    const handle = host.createElement(local);
    if (namespace === SVG_NAMESPACE) {
      const SvgClass = interfaceOf(`svg:${local}`);
      wrappers[handle] = Reflect.construct(Node, [constructing, handle], SvgClass);
    }
    return wrap(handle);
  }
  createTextNode(text) { return wrap(host.createText(String(text))); }
  createComment(text) { return wrap(host.createComment(String(text))); }
  createDocumentFragment() { return wrap(host.createFragment()); }
  createAttribute(name) {
    const element = this.createElement('div');
    return new Attr(constructing, element, String(name).toLowerCase(), '');
  }
  createEvent(name) {
    const EventClass = EVENT_CLASSES[String(name).toLowerCase()];
    if (!EventClass) throw new DOMException(`"${name}" is not an event class`, 'NotSupportedError');
    return new EventClass('');
  }
  importNode(node, deep = false) { return node.cloneNode(deep); }
  adoptNode(node) {
    node.remove?.();
    return node;
  }
  getElementById(id) { return wrap(host.byId(handleOf(this), String(id))); }
  getElementsByName(name) { return this.querySelectorAll(`[name="${CSS.escape(name)}"]`); }
  elementFromPoint() { return null; }
  hasFocus() { return true; }
  execCommand() { return false; }
  getSelection() { return null; }
  open() { return this; }
  close() {}
  write(...texts) {
    // Once the page is loaded, this would replace all of it.
    if (readyState === 'loading') {
      currentScript?.insertAdjacentHTML('beforebegin', texts.join(''));
    }
  }
  writeln(...texts) { this.write(...texts, '\n'); }
}
mixin(Document, ParentNode);
Object.assign(Document.prototype, {
  characterSet: 'UTF-8', charset: 'UTF-8', compatMode: 'CSS1Compat', contentType: 'text/html',
  hidden: false, visibilityState: 'visible', referrer: '', designMode: 'off',
  fullscreenElement: null, adoptedStyleSheets: [],
  fonts: { ready: Promise.resolve(), status: 'loaded', check: () => true, load: async () => [] },
});
defineCollections(Document.prototype, {
  anchors: 'a[name]', forms: 'form', images: 'img', links: 'a[href], area[href]', scripts: 'script',
});
defineHandlers(
  Document.prototype, `${COMMON_EVENTS} readystatechange selectionchange visibilitychange`,
);
defineClass('Document', Document);

class HTMLDocument extends Document {}
defineClass('HTMLDocument', HTMLDocument);

const EVENT_CLASSES = {
  customevent: CustomEvent, event: Event, events: Event, htmlevents: Event, mouseevent: MouseEvent,
  mouseevents: MouseEvent, uievent: UIEvent, uievents: UIEvent,
};

const implementation = {
  hasFeature: () => true,
  createHTMLDocument(title) {
    const page = wrap(host.parseDocument('<!doctype html><html><head></head><body></body></html>'));
    if (title !== undefined) page.title = title;
    return page;
  },
};

class DOMParser {
  parseFromString(text, type) {
    if (type !== 'text/html') {
      throw new DOMException(`"${type}" cannot be parsed`, 'NotSupportedError');
    }
    return wrap(host.parseDocument(String(text)));
  }
}
defineClass('DOMParser', DOMParser);

class XMLSerializer {
  serializeToString(node) { return host.html(handleOf(node), true); }
}
defineClass('XMLSerializer', XMLSerializer);

const document = wrap(0);
define('document', document);

/** Cookies that scripts set. They stay in the page and are never sent. */
const cookies = new Map();

const setCookie = (text) => {
  const [pair, ...attributes] = text.split(';');
  const equals = pair.indexOf('=');
  const name = pair.slice(0, Math.max(equals, 0)).trim();
  const value = pair.slice(equals + 1).trim();
  const isExpired = attributes.some((attribute) => {
    const [key, limit = ''] = attribute.split('=').map((part) => part.trim());
    if (/^max-age$/i.test(key)) return Number(limit) <= 0;
    return /^expires$/i.test(key) && Date.parse(limit) <= Date.now();
  });
  if (isExpired) cookies.delete(name);
  else if (cookies.has(name) || cookies.size < 256) cookies.set(name, value.slice(0, 4096));
};

// Location and history. Scripts cannot leave the page.

class Location {
  assign() {}
  replace() {}
  reload() {}
  toString() { return this.href; }
}
for (const part of URL_PARTS.filter((part) => !['username', 'password'].includes(part))) {
  Object.defineProperty(Location.prototype, part, {
    get() { return pageUrl[part]; },
    set(value) {
      if (part !== 'hash') return;
      const oldURL = pageUrl.href;
      pageUrl.hash = value;
      const newURL = pageUrl.href;
      if (oldURL !== newURL) {
        setTimeout(() => fire(globalThis, 'hashchange', { oldURL, newURL }, HashChangeEvent));
      }
    },
    enumerable: true,
    configurable: true,
  });
}
defineClass('Location', Location);
const location = new Location();
Object.defineProperty(globalThis, 'location', {
  get: () => location, set() {}, enumerable: true, configurable: true,
});

class History {
  #states = [null];

  get length() { return this.#states.length; }
  get state() { return this.#states.at(-1); }
  get scrollRestoration() { return 'auto'; }
  set scrollRestoration(value) {}

  #go(state, url) {
    if (url === undefined || url === null) return state;
    const next = new URL(url, pageUrl);
    if (next.origin !== pageUrl.origin) {
      throw new DOMException('the address belongs to another origin', 'SecurityError');
    }
    pageUrl = next;
    return state;
  }
  pushState(state, _, url) { this.#states.push(this.#go(state, url)); }
  replaceState(state, _, url) { this.#states[this.#states.length - 1] = this.#go(state, url); }
  back() {}
  forward() {}
  go() {}
}
defineClass('History', History);
define('history', new History());

/** The same answers for every user, so that they do not tell users apart. */
class Navigator {}
Object.defineProperties(Navigator.prototype, Object.getOwnPropertyDescriptors({
  userAgent: 'Aegis/0.1',
  appName: 'Netscape', appCodeName: 'Mozilla', appVersion: '5.0', product: 'Gecko',
  platform: 'Linux x86_64', vendor: '', language: 'en-US',
  get languages() { return Object.freeze(['en-US', 'en']); },
  cookieEnabled: true, onLine: true, webdriver: false, hardwareConcurrency: 2, maxTouchPoints: 0,
  doNotTrack: '1', globalPrivacyControl: true, pdfViewerEnabled: false,
  javaEnabled() { return false; },
}));
defineClass('Navigator', Navigator);
define('navigator', new Navigator());

// Storage that lasts as long as the page.

const MAX_STORAGE_CHARS = 5 * 1024 * 1024;

class Storage {
  #items = new Map();
  #size = 0;

  get length() { return this.#items.size; }
  key(index) { return [...this.#items.keys()][index] ?? null; }
  getItem(name) { return this.#items.get(String(name)) ?? null; }
  setItem(name, value) {
    name = String(name);
    value = String(value);
    const old = this.#items.get(name);
    const size = this.#size - (old === undefined ? 0 : name.length + old.length)
      + name.length + value.length;
    if (size > MAX_STORAGE_CHARS) {
      throw new DOMException('the storage is full', 'QuotaExceededError');
    }
    this.#size = size;
    this.#items.set(name, value);
  }
  removeItem(name) {
    name = String(name);
    const old = this.#items.get(name);
    if (old === undefined) return;
    this.#size -= name.length + old.length;
    this.#items.delete(name);
  }
  clear() {
    this.#items.clear();
    this.#size = 0;
  }
}
defineClass('Storage', Storage);

/** Items can also be used as members, as in `localStorage.theme`. */
const createStorage = () => {
  const storage = new Storage();
  const isItem = (name) => (
    typeof name === 'string' && !(name in Storage.prototype) && storage.getItem(name) !== null
  );
  return new Proxy(storage, {
    get(_, name) {
      if (isItem(name)) return storage.getItem(name);
      const value = storage[name];
      return typeof value === 'function' && name !== 'constructor' ? value.bind(storage) : value;
    },
    set(_, name, value) {
      if (!(name in Storage.prototype)) storage.setItem(name, value);
      return true;
    },
    has: (_, name) => isItem(name) || name in Storage.prototype,
    deleteProperty(_, name) {
      storage.removeItem(name);
      return true;
    },
    ownKeys: () => Array.from({ length: storage.length }, (_, index) => storage.key(index)),
    getOwnPropertyDescriptor: (_, name) => (isItem(name) ? {
      value: storage.getItem(name), writable: true, enumerable: true, configurable: true,
    } : undefined),
  });
};
define('localStorage', createStorage());
define('sessionStorage', createStorage());

// Timers.

/** Timer number -> what to call. */
const timers = new Map();

const startTimer = (callback, delay, args, repeats) => {
  if (typeof callback !== 'function') {
    const source = String(callback);
    callback = () => (0, eval)(source);
  }
  const id = host.startTimer(Number(delay) || 0, repeats);
  timers.set(id, { callback, args, repeats });
  return id;
};
const stopTimer = (id) => {
  if (timers.delete(id)) host.stopTimer(id);
};
define('setTimeout', (callback, delay, ...args) => startTimer(callback, delay, args, false));
define('setInterval', (callback, delay, ...args) => startTimer(callback, delay, args, true));
define('clearTimeout', stopTimer);
define('clearInterval', stopTimer);
define('requestAnimationFrame', (callback) => (
  startTimer(() => callback(performance.now()), 16, [], false)
));
define('cancelAnimationFrame', stopTimer);
define('requestIdleCallback', (callback) => (
  startTimer(callback, 1, [{ didTimeout: false, timeRemaining: () => 50 }], false)
));
define('cancelIdleCallback', stopTimer);
define('queueMicrotask', (callback) => {
  if (typeof callback !== 'function') throw new TypeError('the callback must be a function');
  Promise.resolve().then(() => guarded('microtask', callback));
});

class Performance extends EventTarget {
  #entries = [];

  get timeOrigin() { return timeOrigin; }
  get timing() { return { navigationStart: timeOrigin }; }
  now() { return host.now(); }
  mark(name, options) { return this.#add(name, 'mark', options?.startTime ?? this.now(), 0); }
  measure(name) { return this.#add(name, 'measure', 0, this.now()); }
  #add(name, entryType, startTime, duration) {
    const entry = { name: String(name), entryType, startTime, duration, detail: null };
    if (this.#entries.length < 1024) this.#entries.push(entry);
    return entry;
  }
  getEntries() { return [...this.#entries]; }
  getEntriesByName(name) { return this.#entries.filter((entry) => entry.name === name); }
  getEntriesByType(type) { return this.#entries.filter((entry) => entry.entryType === type); }
  clearMarks() { this.#entries = this.#entries.filter((entry) => entry.entryType !== 'mark'); }
  clearMeasures() {
    this.#entries = this.#entries.filter((entry) => entry.entryType !== 'measure');
  }
}
const timeOrigin = Date.now();
defineClass('Performance', Performance);
define('performance', new Performance());

// Viewport.

class MediaQueryList extends EventTarget {
  #media;

  constructor(key, media) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    super();
    this.#media = media;
  }

  get media() { return this.#media; }
  get matches() { return host.matchMedia(this.#media); }
  addListener(callback) { this.addEventListener('change', callback); }
  removeListener(callback) { this.removeEventListener('change', callback); }
}
defineHandlers(MediaQueryList.prototype, 'change');
defineClass('MediaQueryList', MediaQueryList);
define('matchMedia', (media) => new MediaQueryList(constructing, String(media)));

/** The page is painted as a whole, so everything counts as visible. */
class IntersectionObserver {
  #callback;
  #targets = new Set();

  constructor(callback, options = {}) {
    if (typeof callback !== 'function') throw new TypeError('the callback must be a function');
    this.#callback = callback;
    this.root = options.root ?? null;
    this.rootMargin = options.rootMargin ?? '0px';
    this.thresholds = [options.threshold ?? 0].flat();
  }

  observe(target) {
    handleOf(target);
    if (this.#targets.has(target)) return;
    this.#targets.add(target);
    setTimeout(() => {
      if (!this.#targets.has(target)) return;
      const rect = target.getBoundingClientRect();
      this.#callback.call(this, [{
        target, isIntersecting: true, intersectionRatio: 1, boundingClientRect: rect,
        intersectionRect: rect, rootBounds: null, time: performance.now(),
      }], this);
    });
  }
  unobserve(target) { this.#targets.delete(target); }
  disconnect() { this.#targets.clear(); }
  takeRecords() { return []; }
}
defineClass('IntersectionObserver', IntersectionObserver);

/** Never calls back, because sizes are only known after the scripts. */
class ResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}
defineClass('ResizeObserver', ResizeObserver);

// Console.

const toText = (value) => {
  if (value instanceof Error) return describeError(value);
  if (typeof value !== 'object' || value === null || value instanceof Node) return String(value);
  try {
    return JSON.stringify(value) ?? String(value);
  } catch {
    return String(value);
  }
};
const log = (level) => (...values) => host.log(level, values.map(toText).join(' '));
const counts = new Map();
define('console', {
  ...Object.fromEntries(['log', 'info', 'warn', 'error', 'debug'].map((name) => [name, log(name)])),
  trace: log('debug'),
  dir: log('log'),
  dirxml: log('log'),
  table: log('log'),
  group: log('log'),
  groupCollapsed: log('log'),
  groupEnd() {},
  clear() {},
  time() {},
  timeLog() {},
  timeEnd() {},
  assert(condition, ...values) {
    if (!condition) log('error')('assertion failed', ...values);
  },
  count(label = 'default') {
    counts.set(label, (counts.get(label) ?? 0) + 1);
    log('info')(`${label}: ${counts.get(label)}`);
  },
});

// `RegExp.$1` and its kind, which the engine does not have. All methods that use
// a pattern call `exec`.

const { exec } = RegExp.prototype;
const { slice } = Array.prototype;
let lastMatch = [''];
Object.defineProperty(RegExp.prototype, 'exec', {
  value: {
    exec(text) {
      const match = Reflect.apply(exec, this, [text]);
      // A copy, because scripts can change the match.
      if (match !== null) lastMatch = Reflect.apply(slice, match, [0, 10]);
      return match;
    },
  }.exec,
  writable: true,
  configurable: true,
});
for (let group = 1; group <= 9; group += 1) {
  Object.defineProperty(RegExp, `$${group}`, {
    get: () => lastMatch[group] ?? '', set() {}, configurable: true,
  });
}
for (const name of ['lastMatch', '$&']) {
  Object.defineProperty(RegExp, name, {
    get: () => lastMatch[0], set() {}, configurable: true,
  });
}

// The global object.

class Window extends EventTarget {
  constructor() {
    throw new TypeError('Illegal constructor');
  }
}
defineHandlers(Window.prototype, `${COMMON_EVENTS} afterprint beforeprint beforeunload hashchange`
  + ' languagechange message messageerror offline online pagehide pageshow popstate'
  + ' rejectionhandled storage unhandledrejection unload');
defineClass('Window', Window);
Object.setPrototypeOf(globalThis, Window.prototype);

for (const name of ['window', 'self', 'frames', 'parent', 'top']) define(name, globalThis);
for (const [name, value] of Object.entries({
  closed: false, crossOriginIsolated: false, devicePixelRatio: 1, frameElement: null, length: 0,
  name: '', opener: null, pageXOffset: 0, pageYOffset: 0, screenLeft: 0, screenTop: 0, screenX: 0,
  screenY: 0, scrollX: 0, scrollY: 0, status: '',
})) {
  define(name, value);
}
for (const name of [
  'alert', 'blur', 'close', 'focus', 'moveTo', 'print', 'resizeTo', 'scroll', 'scrollBy',
  'scrollTo', 'stop',
]) {
  define(name, () => {});
}
define('confirm', () => false);
define('getSelection', () => null);
define('open', () => null);
define('prompt', () => null);
const defineGetters = (getters) => {
  for (const [name, get] of Object.entries(getters)) {
    Object.defineProperty(globalThis, name, {
      get,
      set(value) { define(name, value); },
      configurable: true,
    });
  }
};
defineGetters({
  innerWidth: () => host.viewport()[0],
  innerHeight: () => host.viewport()[1],
  outerWidth: () => host.viewport()[0],
  outerHeight: () => host.viewport()[1],
  isSecureContext: () => pageUrl.protocol === 'https:',
  origin: () => pageUrl.origin,
});
class Screen {}
Object.defineProperties(Screen.prototype, Object.getOwnPropertyDescriptors({
  get width() { return host.viewport()[0]; },
  get height() { return host.viewport()[1]; },
  get availWidth() { return host.viewport()[0]; },
  get availHeight() { return host.viewport()[1]; },
  colorDepth: 24,
  pixelDepth: 24,
  orientation: { type: 'landscape-primary', angle: 0 },
}));
defineClass('Screen', Screen);
define('screen', new Screen());

// What the browser calls.

host.setHooks(
  function dispatchEvent(handle, type, bubbles, cancelable) {
    return !fire(wrap(handle), type, { bubbles, cancelable });
  },
  function runTimer(id) {
    const timer = timers.get(id);
    if (!timer) return;
    if (!timer.repeats) timers.delete(id);
    timer.callback.apply(globalThis, timer.args);
  },
  function setUrl(url) {
    pageUrl = new URL(url);
  },
  function setCurrentScript(handle) {
    currentScript = wrap(handle);
  },
  function setReadyState(state) {
    readyState = state;
    fire(document, 'readystatechange');
    if (state === 'interactive') {
      fire(document, 'DOMContentLoaded', { bubbles: true });
    } else if (state === 'complete') {
      const code = document.body?.getAttribute('onload');
      if (code && !globalThis.onload) {
        globalThis.onload = guarded('event attribute', () => new Function('event', code));
      }
      fire(globalThis, 'load');
      fire(globalThis, 'pageshow', {}, PageTransitionEvent);
    }
  },
  finishFetch,
);

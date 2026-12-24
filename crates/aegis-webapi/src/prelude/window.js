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
  get activeElement() {
    return (this === document ? focusedElement() : null) ?? this.body;
  }
  hasFocus() { return true; }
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
  get cookie() {
    return host.cookies() ?? [...cookies].map((pair) => pair.join('=')).join('; ');
  }
  set cookie(text) { setCookie(String(text)); }
  get location() { return this === document ? location : null; }
  set location(url) { if (this === document) location.assign(url); }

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
  elementFromPoint(x, y) { return this.elementsFromPoint(x, y)[0] ?? null; }
  elementsFromPoint(x, y) {
    const [width, height] = host.viewport();
    const isInside = x >= 0 && y >= 0 && x < width && y < height;
    if (this !== document || !isInside) return [];
    const elements = wrapAll(host.elementsAt(Number(x), Number(y)));
    const root = this.documentElement;
    return root && !elements.includes(root) ? [...elements, root] : elements;
  }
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

/** Cookies of scripts, if there is no host that keeps them. */
const cookies = new Map();

const setCookie = (text) => {
  host.setCookie(text);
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

// Location and history. The browser decides where the page can go.

/** What scripts stored with an address in the history. */
const historyStates = new Map();
let historyLength = 1;

/** Give the page another address of its own origin. */
const showAddress = (url, replaces) => {
  pageUrl = url;
  if (!replaces) historyLength = Math.min(historyLength + 1, 50);
  host.navigate(replaces ? 'replaceAddress' : 'pushAddress', url.href);
};

const tellHashChange = (oldURL) => {
  const newURL = pageUrl.href;
  if (oldURL !== newURL) {
    setTimeout(() => fire(globalThis, 'hashchange', { oldURL, newURL }, HashChangeEvent));
  }
};

const withoutHash = (url) => url.href.split('#', 1)[0];

/** Go to an address, which can be a place in this page. */
const openUrl = (url, replaces = false) => {
  if (url.protocol === 'javascript:') {
    if (!host.runsScripts()) return;
    guarded('address', () => (0, eval)(decodeURIComponent(url.href.slice('javascript:'.length))));
    return;
  }
  if (url.href.includes('#') && withoutHash(url) === withoutHash(pageUrl)) {
    openPlace(url, replaces);
  } else {
    host.navigate(replaces ? 'replace' : 'open', url.href);
  }
};

/** Whether a link with this target opens in another tab. All pages are alone in theirs. */
const isOtherTab = (target) => (
  target !== '' && !['_self', '_parent', '_top'].includes(target.toLowerCase())
);

/** Go to the address of a link or a form with this target. */
const openTarget = (url, target) => {
  if (url.protocol !== 'javascript:' && isOtherTab(target)) host.navigate('tab', url.href);
  else openUrl(url);
};

const defaultTarget = () => document.querySelector('base[target]')?.getAttribute('target') ?? '';

/** When the user clicked or pressed a key the last time. */
let userTime = -Infinity;

/** What scripts get of another tab, which they cannot reach: only its first address. */
const otherTab = (address) => {
  let isUsed = false;
  const go = (url) => {
    const next = parseTarget(String(url));
    if (isUsed || ['about:', 'javascript:'].includes(next.protocol)) return;
    isUsed = true;
    host.navigate('tab', next.href);
  };
  go(address);
  const place = {
    assign: go, replace: go, toString: () => 'about:blank',
    get href() { return 'about:blank'; },
    set href(url) { go(url); },
  };
  return {
    get location() { return place; },
    set location(url) { go(url); },
    closed: false, name: '', opener: null,
    blur() {}, close() {}, focus() {}, postMessage() {},
  };
};

const openWindow = (url = '', target = '_blank') => {
  const address = String(url) || 'about:blank';
  target = String(target) || '_blank';
  if (!isOtherTab(target)) {
    if (url) openUrl(parseTarget(address));
    return globalThis;
  }
  // The browser would not open the tab either.
  if (performance.now() - userTime > 5000) return null;
  return otherTab(address);
};

const openPlace = (url, replaces) => {
  const oldURL = pageUrl.href;
  showAddress(url, replaces || url.href === oldURL);
  host.scrollToFragment(url.hash.slice(1));
  tellHashChange(oldURL);
};

const parseTarget = (url) => {
  const target = URL.parse(url, pageUrl);
  if (!target) throw new DOMException(`"${url}" is not an address`, 'SyntaxError');
  return target;
};

class Location {
  assign(url) { openUrl(parseTarget(url)); }
  replace(url) { openUrl(parseTarget(url), true); }
  reload() { host.navigate('reload', ''); }
  toString() { return this.href; }
}
for (const part of URL_PARTS.filter((part) => !['username', 'password'].includes(part))) {
  Object.defineProperty(Location.prototype, part, {
    get() { return pageUrl[part]; },
    set(value) {
      if (part === 'origin') return;
      if (part === 'href') {
        this.assign(value);
        return;
      }
      const url = new URL(pageUrl);
      url[part] = value;
      if (part !== 'hash') openUrl(url);
      else if (url.href !== pageUrl.href) openPlace(url, false);
    },
    enumerable: true,
    configurable: true,
  });
}
defineClass('Location', Location);
const location = new Location();
Object.defineProperty(globalThis, 'location', {
  get: () => location, set(url) { location.assign(url); }, enumerable: true, configurable: true,
});

class History {
  get length() { return historyLength; }
  get state() { return historyStates.get(pageUrl.href) ?? null; }
  get scrollRestoration() { return 'auto'; }
  set scrollRestoration(value) {}

  #go(state, url, replaces) {
    const next = new URL(url ?? pageUrl, pageUrl);
    if (['origin', 'username', 'password'].some((part) => next[part] !== pageUrl[part])) {
      throw new DOMException('the address belongs to another origin', 'SecurityError');
    }
    showAddress(next, replaces);
    historyStates.delete(next.href);
    historyStates.set(next.href, state ?? null);
    if (historyStates.size > 100) historyStates.delete(historyStates.keys().next().value);
  }
  pushState(state, _, url) { this.#go(state, url, false); }
  replaceState(state, _, url) { this.#go(state, url, true); }
  back() { this.go(-1); }
  forward() { this.go(1); }
  go(steps) {
    steps = Math.trunc(Number(steps)) || 0;
    if (steps === 0) location.reload();
    else host.navigate('go', String(steps));
  }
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
  get cookieEnabled() { return host.keepsData(); },
  onLine: true, webdriver: false, hardwareConcurrency: 2, maxTouchPoints: 0,
  doNotTrack: '1', globalPrivacyControl: true, pdfViewerEnabled: false,
  javaEnabled() { return false; },
}));
defineClass('Navigator', Navigator);
define('navigator', new Navigator());

// Storage. The host keeps the data; without one, it lasts as long as the page.

const MAX_STORAGE_CHARS = 5 * 1024 * 1024;
/** Only the page itself can make a storage. */
const STORAGE_KEY = Symbol('storage');

class Storage {
  #isLocal;
  #items = new Map();
  #size = 0;

  constructor(key, isLocal) {
    if (key !== STORAGE_KEY) throw new TypeError('Illegal constructor');
    this.#isLocal = isLocal;
  }

  /** The items, together with what other pages changed. */
  get #current() {
    const stored = host.stored(this.#isLocal);
    if (stored) {
      this.#items = new Map();
      this.#size = 0;
      for (let index = 0; index < stored.length; index += 2) {
        this.#items.set(stored[index], stored[index + 1]);
        this.#size += stored[index].length + stored[index + 1].length;
      }
    }
    return this.#items;
  }

  get length() { return this.#current.size; }
  key(index) { return [...this.#current.keys()][Math.trunc(index) || 0] ?? null; }
  getItem(name) { return this.#current.get(String(name)) ?? null; }
  setItem(name, value) {
    name = String(name);
    value = String(value);
    const old = this.#current.get(name);
    if (old === value) return;
    const size = this.#size - (old === undefined ? 0 : name.length + old.length)
      + name.length + value.length;
    if (size > MAX_STORAGE_CHARS) {
      throw new DOMException('the storage is full', 'QuotaExceededError');
    }
    this.#size = size;
    this.#items.set(name, value);
    host.changeStorage(this.#isLocal, name, value);
  }
  removeItem(name) {
    name = String(name);
    const old = this.#current.get(name);
    if (old === undefined) return;
    this.#size -= name.length + old.length;
    this.#items.delete(name);
    host.changeStorage(this.#isLocal, name, null);
  }
  clear() {
    if (this.#current.size === 0) return;
    this.#items.clear();
    this.#size = 0;
    host.changeStorage(this.#isLocal, null, null);
  }
}
defineClass('Storage', Storage);

/** Items can also be used as members, as in `localStorage.theme`. */
const createStorage = (isLocal) => {
  const storage = new Storage(STORAGE_KEY, isLocal);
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
define('localStorage', createStorage(true));
define('sessionStorage', createStorage(false));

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

let checkMedia;
class MediaQueryList extends EventTarget {
  #media;
  #matched;

  constructor(key, media) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    super();
    this.#media = media;
    this.#matched = this.matches;
  }

  static {
    checkMedia = (list) => {
      const { media, matches } = list;
      if (matches === list.#matched) return;
      list.#matched = matches;
      fire(list, 'change', { media, matches }, MediaQueryListEvent);
    };
  }

  get media() { return this.#media; }
  get matches() { return host.matchMedia(this.#media); }
  addListener(callback) { this.addEventListener('change', callback); }
  removeListener(callback) { this.removeEventListener('change', callback); }
}
defineHandlers(MediaQueryList.prototype, 'change');
defineClass('MediaQueryList', MediaQueryList);
/** Each query has one list, which the browser finds again when the viewport changes. */
const mediaLists = new Map();
define('matchMedia', (media) => {
  media = String(media);
  let list = mediaLists.get(media);
  if (!list) {
    list = new MediaQueryList(constructing, media);
    if (mediaLists.size < 1024) mediaLists.set(media, list);
  }
  return list;
});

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
  name: '', opener: null, screenLeft: 0, screenTop: 0, screenX: 0, screenY: 0, status: '',
})) {
  define(name, value);
}
for (const name of [
  'alert', 'blur', 'close', 'focus', 'moveTo', 'print', 'resizeTo', 'stop',
]) {
  define(name, () => {});
}
define('scroll', (...place) => scrollPage(place));
define('scrollTo', (...place) => scrollPage(place));
define('scrollBy', (...way) => scrollPage(way, host.scroll()));
define('confirm', () => false);
define('getSelection', () => null);
define('open', openWindow);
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

/** Whether nobody else can read or change the page on its way. */
const isTrustworthy = () => (
  pageUrl.protocol === 'https:' || ['localhost', '127.0.0.1', '[::1]'].includes(pageUrl.hostname)
);
defineGetters({
  innerWidth: () => host.viewport()[0],
  innerHeight: () => host.viewport()[1],
  outerWidth: () => host.viewport()[0],
  outerHeight: () => host.viewport()[1],
  scrollX: () => host.scroll()[0],
  scrollY: () => host.scroll()[1],
  pageXOffset: () => host.scroll()[0],
  pageYOffset: () => host.scroll()[1],
  isSecureContext: isTrustworthy,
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

// Clicks, and what the browser does after them.

const CLICK = { bubbles: true, cancelable: true, composed: true, view: globalThis };

/** Elements whose click did not end yet. */
const clicked = new Set();

/** Change a checkbox or a radio button. Returns how to undo it. */
const toggle = (input) => {
  const { type } = input;
  if (type !== 'checkbox' && type !== 'radio') return null;
  const group = type === 'radio' && input.name ? radioGroup(input) : [input];
  const before = Array.from(group, (other) => [other, other.checked]);
  const isChecked = type === 'radio' || !input.checked;
  for (const other of group) other.checked = other === input && isChecked;
  if (before.every(([other, wasChecked]) => other.checked === wasChecked)) return null;
  return () => {
    for (const [other, wasChecked] of before) other.checked = wasChecked;
  };
};

const press = (button) => {
  const { form } = button;
  const isOther = button.localName === 'input' && !['submit', 'image', 'reset'].includes(button.type);
  if (!form || isOther) return;
  if (button.type === 'reset') form.reset();
  else if (button.type !== 'button') form.requestSubmit(button);
};

const openSummary = (summary) => {
  const details = summary.parentElement;
  if (details?.localName !== 'details') return;
  if (details.children.find((child) => child.localName === 'summary') !== summary) return;
  details.open = !details.open;
  setTimeout(() => fire(details, 'toggle'));
};

/** Send a click and do what the element is for. Returns false if prevented. */
function clickOn(target, event) {
  const element = target.closest(
    'a[href], area[href], button, input, label, option, select, summary, textarea',
  );
  if (element && host.isDisabled(handleOf(element))) return true;
  if (clicked.has(target)) return true;
  clicked.add(target);
  const undo = element?.localName === 'input' ? toggle(element) : null;
  try {
    if (!dispatch(target, event)) {
      undo?.();
      return false;
    }
    if (undo) {
      fire(element, 'input', { bubbles: true, composed: true });
      fire(element, 'change', { bubbles: true });
    }
    switch (element?.localName) {
      case 'a':
      case 'area': {
        const url = URL.parse(element.href);
        const target = element.getAttribute('target') ?? defaultTarget();
        if (url) openTarget(url, event.ctrlKey ? '_blank' : target);
        break;
      }
      case 'button':
      case 'input': press(element); break;
      case 'label': {
        const { control } = element;
        if (!control || control === target) break;
        if (event.isTrusted) moveFocus(control);
        control.click();
        break;
      }
      case 'option': pickOption(element); break;
      case 'summary': openSummary(element); break;
      default:
    }
    return true;
  } finally {
    clicked.delete(target);
  }
}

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
      if (code && !globalThis.onload && host.runsScripts()) {
        globalThis.onload = guarded('event attribute', () => new Function('event', code));
      }
      if (!focusedElement()) {
        const first = document.querySelector('[autofocus]');
        if (first) moveFocus(first);
      }
      fire(globalThis, 'load');
      fire(globalThis, 'pageshow', {}, PageTransitionEvent);
    }
  },
  finishFetch,
  function click(handle, clientX, clientY, textPlace, button, ctrlKey) {
    const target = wrap(handle);
    userTime = performance.now();
    const [scrollX, scrollY] = host.scroll();
    const inner = target.getBoundingClientRect();
    const init = {
      ...CLICK, button, ctrlKey, detail: 1, clientX, clientY, screenX: clientX, screenY: clientY,
      pageX: clientX + scrollX, pageY: clientY + scrollY,
      offsetX: clientX - inner.left - target.clientLeft,
      offsetY: clientY - inner.top - target.clientTop,
    };
    const pointer = { ...init, detail: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true };
    const buttons = button === 1 ? 4 : 1;
    const hasMouse = fire(target, 'pointerdown', { ...pointer, buttons }, PointerEvent);
    const isAccepted = !hasMouse || fire(target, 'mousedown', { ...init, buttons }, MouseEvent);
    if (isAccepted && button === 0) {
      const focus = wrap(host.focusableAt(handle));
      moveFocus(focus);
      if (focus === target && textPlace !== null) host.placeTextCursor(handle, textPlace);
      if (focus?.localName === 'select') host.showChoices(handleOf(focus));
    }
    fire(target, 'pointerup', pointer, PointerEvent);
    if (hasMouse) fire(target, 'mouseup', init, MouseEvent);
    if (button === 0) {
      clickOn(target, createTrusted('click', { ...pointer, detail: 1 }, PointerEvent));
    } else if (fire(target, 'auxclick', { ...pointer, detail: 1 }, PointerEvent)) {
      const url = URL.parse(target.closest('a[href], area[href]')?.href ?? '');
      if (url) openTarget(url, '_blank');
    }
  },
  function resize() {
    fire(globalThis, 'resize');
    for (const list of mediaLists.values()) checkMedia(list);
  },
  function scroll() {
    fire(document, 'scroll', { bubbles: true });
  },
  function returnTo(url) {
    const oldURL = pageUrl.href;
    pageUrl = new URL(url);
    fire(globalThis, 'popstate', { state: history.state }, PopStateEvent);
    if (withoutHash(new URL(oldURL)) === withoutHash(pageUrl)) tellHashChange(oldURL);
  },
  pressKey,
  editText,
  function focus(handle) {
    moveFocus(wrap(handle), true);
  },
  chooseOption,
  checkObservers,
);

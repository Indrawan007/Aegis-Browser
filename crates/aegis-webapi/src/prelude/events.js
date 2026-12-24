// Events, event targets, and `AbortController`.

/** What `Object.prototype.toString` calls an object. Libraries depend on it. */
const setTag = (target, name) => {
  Object.defineProperty(target, Symbol.toStringTag, { value: name, configurable: true });
};

const define = (name, value) => {
  Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
};

const defineClass = (name, value) => {
  setTag(value.prototype, name);
  define(name, value);
};

/** Copy the members of the class `source` to the class `target`. */
const mixin = (target, source) => {
  const { constructor, ...members } = Object.getOwnPropertyDescriptors(source.prototype);
  Object.defineProperties(target.prototype, members);
};

const describeError = (error) => {
  if (!(error instanceof Error)) return String(error);
  const calls = String(error.stack ?? '').split('\n').filter(Boolean).slice(0, 2);
  return [`${error.name}: ${error.message}`, ...calls.map((call) => call.trim())].join(' ');
};

/** Call page code. Its exceptions are reported and never reach the caller. */
const guarded = (where, callback) => {
  try {
    return callback();
  } catch (error) {
    host.reportError(`uncaught exception in ${where}: ${describeError(error)}`);
    return undefined;
  }
};

let stateOf;
class Event {
  #state;

  static {
    stateOf = (event) => event.#state;
  }

  constructor(type, init) {
    if (arguments.length === 0) throw new TypeError('Event needs a type');
    this.#state = {
      type: String(type),
      bubbles: Boolean(init?.bubbles),
      cancelable: Boolean(init?.cancelable),
      composed: Boolean(init?.composed),
      target: null,
      currentTarget: null,
      phase: 0,
      path: [],
      prevented: false,
      stopped: false,
      stoppedNow: false,
      trusted: false,
      timeStamp: host.now(),
    };
  }

  get type() { return this.#state.type; }
  get bubbles() { return this.#state.bubbles; }
  get cancelable() { return this.#state.cancelable; }
  get composed() { return this.#state.composed; }
  get target() { return this.#state.target; }
  get srcElement() { return this.#state.target; }
  get currentTarget() { return this.#state.currentTarget; }
  get eventPhase() { return this.#state.phase; }
  get defaultPrevented() { return this.#state.prevented; }
  get isTrusted() { return this.#state.trusted; }
  get timeStamp() { return this.#state.timeStamp; }
  get returnValue() { return !this.#state.prevented; }
  set returnValue(value) { if (!value) this.preventDefault(); }
  get cancelBubble() { return this.#state.stopped; }
  set cancelBubble(value) { if (value) this.#state.stopped = true; }

  composedPath() { return this.#state.currentTarget ? [...this.#state.path] : []; }
  preventDefault() { if (this.#state.cancelable) this.#state.prevented = true; }
  stopPropagation() { this.#state.stopped = true; }
  stopImmediatePropagation() {
    this.#state.stopped = true;
    this.#state.stoppedNow = true;
  }
  initEvent(type, bubbles = false, cancelable = false) {
    Object.assign(this.#state, {
      type: String(type),
      bubbles: Boolean(bubbles),
      cancelable: Boolean(cancelable),
      prevented: false,
    });
  }
}
for (const target of [Event, Event.prototype]) {
  Object.assign(target, { NONE: 0, CAPTURING_PHASE: 1, AT_TARGET: 2, BUBBLING_PHASE: 3 });
}
defineClass('Event', Event);

/** Define an event class. `fields` are its further members with their defaults. */
const defineEvent = (name, parent, fields) => {
  const EventClass = {
    [name]: class extends parent {
      constructor(type, init) {
        super(type, init);
        for (const [field, fallback] of Object.entries(fields)) {
          this[field] = init?.[field] ?? fallback;
        }
      }
    },
  }[name];
  defineClass(name, EventClass);
  return EventClass;
};

const CustomEvent = defineEvent('CustomEvent', Event, { detail: null });
CustomEvent.prototype.initCustomEvent = function (type, bubbles, cancelable, detail = null) {
  this.initEvent(type, bubbles, cancelable);
  this.detail = detail;
};
const UIEvent = defineEvent('UIEvent', Event, { detail: 0, view: null });
const modifiers = { altKey: false, ctrlKey: false, metaKey: false, shiftKey: false };
const MouseEvent = defineEvent('MouseEvent', UIEvent, {
  ...modifiers, button: 0, buttons: 0, clientX: 0, clientY: 0, pageX: 0, pageY: 0, offsetX: 0,
  offsetY: 0, screenX: 0, screenY: 0, movementX: 0, movementY: 0, relatedTarget: null,
});
const PointerEvent = defineEvent('PointerEvent', MouseEvent, { pointerId: 0, pointerType: '', isPrimary: false });
defineEvent('WheelEvent', MouseEvent, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 });
const KeyboardEvent = defineEvent('KeyboardEvent', UIEvent, {
  ...modifiers, key: '', code: '', location: 0, repeat: false, isComposing: false, keyCode: 0,
  charCode: 0, which: 0,
});
KeyboardEvent.prototype.getModifierState = function (name) {
  return { Alt: this.altKey, Control: this.ctrlKey, Meta: this.metaKey, Shift: this.shiftKey }[name]
    ?? false;
};
const FocusEvent = defineEvent('FocusEvent', UIEvent, { relatedTarget: null });
const InputEvent = defineEvent('InputEvent', UIEvent, { data: null, inputType: '', isComposing: false });
defineEvent('MessageEvent', Event, { data: null, origin: '', source: null });
defineEvent('ErrorEvent', Event, { message: '', filename: '', lineno: 0, colno: 0, error: null });
const HashChangeEvent = defineEvent('HashChangeEvent', Event, { oldURL: '', newURL: '' });
const PopStateEvent = defineEvent('PopStateEvent', Event, { state: null });
defineEvent('StorageEvent', Event, {
  key: null, oldValue: null, newValue: null, url: '', storageArea: null,
});
const MediaQueryListEvent = defineEvent('MediaQueryListEvent', Event, { media: '', matches: false });
const PageTransitionEvent = defineEvent('PageTransitionEvent', Event, { persisted: false });
defineEvent('AnimationEvent', Event, { animationName: '', elapsedTime: 0, pseudoElement: '' });
defineEvent('TransitionEvent', Event, { propertyName: '', elapsedTime: 0, pseudoElement: '' });

/** Event target -> event type -> listeners in the order of their registration. */
const listeners = new WeakMap();

const removeListener = (list, listener) => {
  const index = list.indexOf(listener);
  if (index >= 0) list.splice(index, 1);
  listener.removed = true;
};

const isCapture = (options) => Boolean(typeof options === 'object' ? options?.capture : options);

const addListener = (target, type, listener) => {
  let types = listeners.get(target);
  if (!types) listeners.set(target, (types = new Map()));
  const list = types.get(type);
  if (list) list.push(listener);
  else types.set(type, [listener]);
};

class EventTarget {
  addEventListener(type, callback, options) {
    if (callback === null || callback === undefined) return;
    if (typeof callback !== 'function' && typeof callback !== 'object') {
      throw new TypeError('an event listener must be a function or an object');
    }
    const target = this ?? globalThis;
    const capture = isCapture(options);
    const signal = options?.signal;
    if (signal?.aborted) return;
    type = String(type);
    const known = listeners.get(target)?.get(type)
      ?.some((other) => other.callback === callback && other.capture === capture);
    if (known) return;
    addListener(target, type, { callback, capture, once: Boolean(options?.once) });
    signal?.addEventListener('abort', () => target.removeEventListener(type, callback, capture));
  }

  removeEventListener(type, callback, options) {
    const list = listeners.get(this ?? globalThis)?.get(String(type));
    const capture = isCapture(options);
    const listener = list
      ?.find((other) => other.callback === callback && other.capture === capture);
    if (listener) removeListener(list, listener);
  }

  dispatchEvent(event) {
    if (!(event instanceof Event)) throw new TypeError('dispatchEvent expects an Event');
    if (this instanceof Element && event.type === 'click' && event instanceof MouseEvent) {
      return clickOn(this, event);
    }
    return dispatch(this ?? globalThis, event);
  }
}
defineClass('EventTarget', EventTarget);

const invokeListeners = (target, event, phase) => {
  const state = stateOf(event);
  if (phase !== 1) compileHandler(target, state.type);
  const list = listeners.get(target)?.get(state.type);
  if (!list) return;
  state.currentTarget = target;
  state.phase = phase;
  for (const listener of [...list]) {
    if (listener.removed || (phase === 1 && !listener.capture)) continue;
    if (phase === 3 && listener.capture) continue;
    if (listener.once) removeListener(list, listener);
    guarded('event listener', () => {
      const { callback } = listener;
      if (typeof callback === 'function') callback.call(target, event);
      else callback.handleEvent(event);
    });
    if (state.stoppedNow) return;
  }
};

/** Send an event to its listeners. Returns false if one prevented the default. */
const dispatch = (target, event) => {
  const state = stateOf(event);
  state.target = target;
  state.path = [target];
  for (let node = target; node instanceof Node;) {
    const parent = node.parentNode ?? (node === document ? globalThis : null);
    if (!parent || (parent === globalThis && state.type === 'load')) break;
    state.path.push(parent);
    node = parent;
  }
  const ancestors = state.path.slice(1);
  for (const node of ancestors.toReversed()) {
    if (!state.stopped) invokeListeners(node, event, 1);
  }
  if (!state.stopped) invokeListeners(target, event, 2);
  if (state.bubbles) {
    for (const node of ancestors) {
      if (!state.stopped) invokeListeners(node, event, 3);
    }
  }
  Object.assign(state, { currentTarget: null, phase: 0, stopped: false, stoppedNow: false });
  return !state.prevented;
};

/** Create an event that comes from the browser. */
const createTrusted = (type, init, EventClass = Event) => {
  const event = new EventClass(type, init);
  stateOf(event).trusted = true;
  return event;
};

const fire = (target, type, init, EventClass) => (
  dispatch(target, createTrusted(type, init, EventClass))
);

/** Event target -> event type -> `{ handler }` for `onclick` and the like. */
const handlers = new WeakMap();

const setHandler = (target, type, handler) => {
  let types = handlers.get(target);
  if (!types) handlers.set(target, (types = new Map()));
  const known = types.get(type);
  if (known) {
    known.handler = handler;
    return;
  }
  const entry = { handler };
  types.set(type, entry);
  const callback = function (event) {
    if (typeof entry.handler !== 'function') return;
    if (entry.handler.call(this, event) === false) event.preventDefault();
  };
  addListener(target, type, { callback, capture: false, once: false });
};

/** Turn an attribute such as `onclick` into a handler. */
const compileHandler = (target, type) => {
  if (!(target instanceof Element) || handlers.get(target)?.has(type)) return;
  if (!host.runsScripts()) return;
  const code = target.getAttribute(`on${type}`);
  if (code === null) return;
  setHandler(target, type, guarded('event attribute', () => new Function('event', code)));
};

const defineHandlers = (prototype, types) => {
  for (const type of types.split(' ')) {
    Object.defineProperty(prototype, `on${type}`, {
      get() {
        const target = this ?? globalThis;
        compileHandler(target, type);
        return handlers.get(target)?.get(type)?.handler ?? null;
      },
      set(handler) {
        setHandler(this ?? globalThis, type, typeof handler === 'function' ? handler : null);
      },
      enumerable: true,
      configurable: true,
    });
  }
};

const COMMON_EVENTS = 'abort animationend animationstart auxclick beforeinput blur cancel canplay'
  + ' change click close contextmenu copy cut dblclick drag dragend dragenter dragleave dragover'
  + ' dragstart drop error focus input invalid keydown keypress keyup load loadeddata loadstart'
  + ' mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pause play playing'
  + ' pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover'
  + ' pointerup progress reset resize scroll select submit toggle touchcancel touchend touchmove'
  + ' touchstart transitionend wheel';

const constructing = Symbol('constructing');

let abortWith;
class AbortSignal extends EventTarget {
  #reason;
  #aborted = false;

  constructor(key) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    super();
  }

  static abort(reason) {
    const controller = new AbortController();
    controller.abort(reason);
    return controller.signal;
  }

  static timeout(delay) {
    const controller = new AbortController();
    setTimeout(() => controller.abort(new DOMException('timed out', 'TimeoutError')), delay);
    return controller.signal;
  }

  static {
    abortWith = (signal, reason) => {
      if (signal.#aborted) return;
      signal.#aborted = true;
      signal.#reason = reason ?? new DOMException('aborted', 'AbortError');
      fire(signal, 'abort');
    };
  }

  get aborted() { return this.#aborted; }
  get reason() { return this.#reason; }
  throwIfAborted() { if (this.#aborted) throw this.#reason; }
}
defineHandlers(AbortSignal.prototype, 'abort');
defineClass('AbortSignal', AbortSignal);

class AbortController {
  #signal = new AbortSignal(constructing);

  get signal() { return this.#signal; }
  abort(reason) { abortWith(this.#signal, reason); }
}
defineClass('AbortController', AbortController);

class DOMException extends Error {
  #name;

  constructor(message = '', name = 'Error') {
    super(message);
    this.#name = String(name);
  }

  get name() { return this.#name; }
  get code() { return EXCEPTION_CODES[this.#name] ?? 0; }
}
const EXCEPTION_CODES = {
  HierarchyRequestError: 3, InvalidCharacterError: 5, NotFoundError: 8, NotSupportedError: 9,
  InvalidStateError: 11,
  SyntaxError: 12, SecurityError: 18, NetworkError: 19, AbortError: 20, QuotaExceededError: 22,
  TimeoutError: 23,
};
defineClass('DOMException', DOMException);

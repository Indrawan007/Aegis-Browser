// Where elements are and how large, and observers that tell when that changes.

class DOMRectReadOnly {
  constructor(x = 0, y = 0, width = 0, height = 0) {
    Object.assign(this, {
      x: Number(x), y: Number(y), width: Number(width), height: Number(height),
    });
  }

  static fromRect({ x, y, width, height } = {}) { return new this(x, y, width, height); }
  get left() { return Math.min(this.x, this.x + this.width); }
  get top() { return Math.min(this.y, this.y + this.height); }
  get right() { return Math.max(this.x, this.x + this.width); }
  get bottom() { return Math.max(this.y, this.y + this.height); }
  toJSON() {
    const { x, y, width, height, top, right, bottom, left } = this;
    return { x, y, width, height, top, right, bottom, left };
  }
}
defineClass('DOMRectReadOnly', DOMRectReadOnly);
class DOMRect extends DOMRectReadOnly {}
defineClass('DOMRect', DOMRect);

class DOMRectList extends Array {
  static get [Symbol.species]() { return Array; }
  item(index) { return this[index] ?? null; }
}
defineClass('DOMRectList', DOMRectList);

/** What the layout knows about an element. `null` if the page does not show it. */
const boxOf = (element) => {
  const numbers = host.elementBox(handleOf(element));
  if (!numbers) return null;
  return {
    x: numbers[0], y: numbers[1], width: numbers[2], height: numbers[3],
    borderLeft: numbers[4], borderTop: numbers[5],
    clientWidth: numbers[6], clientHeight: numbers[7],
    paddingLeft: numbers[8], paddingTop: numbers[9],
    contentWidth: numbers[10], contentHeight: numbers[11],
    scrollLeft: numbers[12], scrollTop: numbers[13],
    scrollWidth: numbers[14], scrollHeight: numbers[15],
    areas: numbers.slice(16),
  };
};

const rectsOf = (box) => {
  const rects = new DOMRectList();
  for (let i = 0; i < (box?.areas.length ?? 0); i += 4) {
    rects.push(new DOMRect(...box.areas.slice(i, i + 4)));
  }
  return rects;
};

/** The smallest rectangle with all parts of an element. */
const boundsOf = (box) => {
  const rects = rectsOf(box);
  if (rects.length <= 1) return rects[0] ?? new DOMRect();
  // Empty parts only count if there are no others.
  const filled = rects.filter((rect) => rect.width > 0 || rect.height > 0);
  if (filled.length === 0) return rects[0];
  const left = Math.min(...filled.map((rect) => rect.left));
  const top = Math.min(...filled.map((rect) => rect.top));
  const right = Math.max(...filled.map((rect) => rect.right));
  const bottom = Math.max(...filled.map((rect) => rect.bottom));
  return new DOMRect(left, top, right - left, bottom - top);
};

const isRoot = (element) => element === document.documentElement;

/** Where `(x, y)` or `({ left, top })` leads, counted from `start`. */
const scrollTarget = (place, now, start = [0, 0]) => {
  const [x, y] = typeof place[0] === 'object' && place[0] !== null
    ? [place[0].left, place[0].top] : place;
  const side = (value, index) => (
    value === undefined ? now[index] : (Number(value) || 0) + start[index]
  );
  return [side(x, 0), side(y, 1)];
};

/** Scroll the page to a place, counted from `start`. */
const scrollPage = (place, start) => host.scrollTo(...scrollTarget(place, host.scroll(), start));

/** How far to scroll so that `start` to `end` shows between `from` and `to`. */
const scrollWay = (mode, start, end, from, to) => {
  if (mode === 'start') return start - from;
  if (mode === 'end') return end - to;
  if (mode === 'center') return (start + end - from - to) / 2;
  if ((start >= from && end <= to) || (start < from && end > to)) return 0;
  return (start < from) === (end - start <= to - from) ? start - from : end - to;
};

class LayoutMembers {
  get clientWidth() {
    return isRoot(this) ? host.viewport()[0] : Math.round(boxOf(this)?.clientWidth ?? 0);
  }
  get clientHeight() {
    return isRoot(this) ? host.viewport()[1] : Math.round(boxOf(this)?.clientHeight ?? 0);
  }
  get clientLeft() { return Math.round(boxOf(this)?.borderLeft ?? 0); }
  get clientTop() { return Math.round(boxOf(this)?.borderTop ?? 0); }
  get scrollWidth() {
    const width = Math.round(boxOf(this)?.scrollWidth ?? 0);
    return isRoot(this) ? Math.max(width, host.viewport()[0]) : width;
  }
  get scrollHeight() {
    const height = Math.round(boxOf(this)?.scrollHeight ?? 0);
    return isRoot(this) ? Math.max(height, host.viewport()[1]) : height;
  }
  get scrollTop() { return isRoot(this) ? host.scroll()[1] : boxOf(this)?.scrollTop ?? 0; }
  set scrollTop(value) { this.scroll({ top: value }); }
  get scrollLeft() { return isRoot(this) ? host.scroll()[0] : boxOf(this)?.scrollLeft ?? 0; }
  set scrollLeft(value) { this.scroll({ left: value }); }
  getBoundingClientRect() { return boundsOf(boxOf(this)); }
  getClientRects() { return rectsOf(boxOf(this)); }
  scroll(...place) {
    if (isRoot(this)) {
      scrollPage(place);
      return;
    }
    const now = [this.scrollLeft, this.scrollTop];
    host.scrollElement(handleOf(this), ...scrollTarget(place, now));
  }
  scrollTo(...place) { this.scroll(...place); }
  scrollBy(...way) {
    const now = [this.scrollLeft, this.scrollTop];
    const [left, top] = scrollTarget(way, now, now);
    this.scroll({ left, top });
  }
  scrollIntoView(options) {
    const { block = 'start', inline = 'nearest' } = typeof options === 'object' && options !== null
      ? options : { block: options === false ? 'end' : 'start' };
    const show = (outer, scroll) => {
      const own = this.getBoundingClientRect();
      const x = scrollWay(inline, own.left, own.right, outer.left, outer.right);
      const y = scrollWay(block, own.top, own.bottom, outer.top, outer.bottom);
      if (x !== 0 || y !== 0) scroll(x, y);
    };
    const isShown = boxOf(this) !== null;
    for (let outer = isShown ? this.parentElement : null; outer; outer = outer.parentElement) {
      const box = isRoot(outer) ? null : boxOf(outer);
      if (!box) continue;
      const isLarger = box.scrollWidth > box.clientWidth || box.scrollHeight > box.clientHeight;
      if (isLarger) show(paddingRect(box), (x, y) => outer.scrollBy(x, y));
    }
    if (!isShown || (readyState !== 'complete' && block === 'start')) {
      // What is above can still change its size, so the browser looks for the place.
      host.scrollToNode(handleOf(this));
      return;
    }
    show(new DOMRect(0, 0, ...host.viewport()), (x, y) => scrollPage([x, y], host.scroll()));
  }
  checkVisibility(options = {}) {
    if (boxOf(this) === null) return false;
    const checksVisibility = options.visibilityProperty || options.checkVisibilityCSS;
    return !checksVisibility || host.styleValue(handleOf(this), 'visibility') !== 'hidden';
  }
}
mixin(Element, LayoutMembers);

/** The area in which the content of an element shows. */
const paddingRect = (box) => {
  const { x, y } = boundsOf(box);
  return new DOMRect(x + box.borderLeft, y + box.borderTop, box.clientWidth, box.clientHeight);
};

const offsetParentOf = (element) => {
  const style = (node, name) => host.styleValue(handleOf(node), name);
  if (isRoot(element) || element === document.body || boxOf(element) === null) return null;
  const position = style(element, 'position');
  if (position === 'fixed') return null;
  for (let outer = element.parentElement; outer; outer = outer.parentElement) {
    if (outer === document.body || style(outer, 'position') !== 'static') return outer;
    if (style(outer, 'transform') !== 'none') return outer;
    if (position === 'static' && ['td', 'th', 'table'].includes(outer.localName)) return outer;
  }
  return null;
};

/** The distance to the upper left corner of `offsetParent`. */
const offsetOf = (element) => {
  const box = boxOf(element);
  if (!box) return [0, 0];
  const outer = offsetParentOf(element);
  const isOnPage = !outer || (
    outer === document.body && host.styleValue(handleOf(outer), 'position') === 'static'
  );
  const start = isOnPage ? null : boxOf(outer);
  return [
    Math.round(box.x - (start ? start.x + start.borderLeft : 0)),
    Math.round(box.y - (start ? start.y + start.borderTop : 0)),
  ];
};

class OffsetMembers {
  get offsetParent() { return offsetParentOf(this); }
  get offsetLeft() { return offsetOf(this)[0]; }
  get offsetTop() { return offsetOf(this)[1]; }
  get offsetWidth() { return Math.round(boxOf(this)?.width ?? 0); }
  get offsetHeight() { return Math.round(boxOf(this)?.height ?? 0); }
}
mixin(HTMLElement, OffsetMembers);

// An image that is shown has the size that it is shown with.
for (const [index, name] of ['width', 'height'].entries()) {
  const { get, set } = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, name);
  Object.defineProperty(HTMLImageElement.prototype, name, {
    get() {
      const box = boxOf(this);
      if (box) return Math.round(index === 0 ? box.contentWidth : box.contentHeight);
      return get.call(this) || (host.imageSize(handleOf(this))?.[index] ?? 0);
    },
    set,
    enumerable: true,
    configurable: true,
  });
}

// Observers.

/** Those that have something to look at. */
const layoutObservers = new Set();
let hasNewTargets = false;
let checkedVersion;

let observeTarget;
let callObserver;
/** What these observers have in common: targets, with what was last told about them. */
class LayoutObserver {
  #callback;
  #targets = new Map();

  constructor(callback) {
    if (typeof callback !== 'function') throw new TypeError('the callback must be a function');
    this.#callback = callback;
  }

  static {
    observeTarget = (observer, target, state) => {
      handleOf(target);
      const known = observer.#targets.get(target);
      if (known && known.box === state.box) return;
      observer.#targets.set(target, state);
      layoutObservers.add(observer);
      hasNewTargets = true;
    };
    callObserver = (observer, look) => {
      const entries = [];
      for (const [target, state] of observer.#targets) {
        const entry = look(target, state);
        if (entry) entries.push(entry);
      }
      if (entries.length > 0) observer.#callback.call(observer, entries, observer);
    };
  }

  unobserve(target) {
    this.#targets.delete(target);
    if (this.#targets.size === 0) layoutObservers.delete(this);
  }
  disconnect() {
    this.#targets.clear();
    layoutObservers.delete(this);
  }
}

/** Four lengths like those of `margin`, as functions of the size of the root. */
const parseRootMargin = (text) => {
  const sides = text.trim().split(/\s+/).map((side) => {
    const [, number, unit] = /^([+-]?[\d.]+)(px|%)$/.exec(side) ?? (side === '0' ? [0, 0, 'px'] : []);
    if (number === undefined) {
      throw new DOMException(`"${text}" is not in pixels or percent`, 'SyntaxError');
    }
    return (size) => (unit === '%' ? (size * number) / 100 : Number(number));
  });
  const [top, right = top, bottom = top, left = right] = sides;
  return { top, right, bottom, left };
};

const overlap = (a, b) => {
  const left = Math.max(a.left, b.left);
  const top = Math.max(a.top, b.top);
  const right = Math.min(a.right, b.right);
  const bottom = Math.min(a.bottom, b.bottom);
  return left <= right && top <= bottom ? new DOMRect(left, top, right - left, bottom - top) : null;
};

class IntersectionObserverEntry {
  constructor(facts) { Object.assign(this, facts); }
}
defineClass('IntersectionObserverEntry', IntersectionObserverEntry);

let checkIntersections;
class IntersectionObserver extends LayoutObserver {
  #root;
  #margin;
  #marginText;
  #thresholds;

  constructor(callback, options) {
    super(callback);
    const { root, rootMargin, threshold } = options ?? {};
    this.#root = root ?? null;
    this.#marginText = String(rootMargin || '0px');
    this.#margin = parseRootMargin(this.#marginText);
    this.#thresholds = [threshold ?? 0].flat().map(Number).sort((a, b) => a - b);
    if (this.#thresholds.length === 0) this.#thresholds.push(0);
    if (!this.#thresholds.every((value) => value >= 0 && value <= 1)) {
      throw new RangeError('a threshold must be between 0 and 1');
    }
  }

  get root() { return this.#root; }
  get rootMargin() { return this.#marginText; }
  get thresholds() { return [...this.#thresholds]; }
  observe(target) { observeTarget(this, target, { step: -1 }); }
  takeRecords() { return []; }

  static {
    checkIntersections = (observer) => {
      const root = observer.#root instanceof Element ? observer.#root : null;
      const rootBox = root && boxOf(root);
      const inner = rootBox ? paddingRect(rootBox) : new DOMRect(0, 0, ...host.layoutViewport());
      const margin = observer.#margin;
      const [top, bottom] = [margin.top(inner.height), margin.bottom(inner.height)];
      const [left, right] = [margin.left(inner.width), margin.right(inner.width)];
      const rootBounds = new DOMRect(
        inner.x - left, inner.y - top, inner.width + left + right, inner.height + top + bottom,
      );
      callObserver(observer, (target, state) => {
        const box = !root || (rootBox && root.contains(target)) ? boxOf(target) : null;
        const boundingClientRect = boundsOf(box);
        const visible = box && host.visibleArea(handleOf(target), root && handleOf(root));
        const shown = visible ? overlap(new DOMRect(...visible), rootBounds) : null;
        const isIntersecting = shown !== null;
        const area = boundingClientRect.width * boundingClientRect.height;
        const ratio = isIntersecting && area > 0
          ? Math.min((shown.width * shown.height) / area, 1) : Number(isIntersecting);
        const thresholds = observer.#thresholds;
        const above = thresholds.findIndex((threshold) => threshold > ratio);
        const step = isIntersecting ? 1 + (above < 0 ? thresholds.length : above) : 0;
        if (step === state.step) return null;
        state.step = step;
        return new IntersectionObserverEntry({
          target, isIntersecting, intersectionRatio: ratio, boundingClientRect, rootBounds,
          intersectionRect: shown ?? new DOMRect(), time: performance.now(),
        });
      });
    };
  }
}
defineClass('IntersectionObserver', IntersectionObserver);

class ResizeObserverEntry {
  constructor(facts) { Object.assign(this, facts); }
}
defineClass('ResizeObserverEntry', ResizeObserverEntry);

class ResizeObserver extends LayoutObserver {
  observe(target, { box = 'content-box' } = {}) {
    observeTarget(this, target, { box, width: 0, height: 0 });
  }
}
defineClass('ResizeObserver', ResizeObserver);

const checkSizes = (observer) => {
  callObserver(observer, (target, state) => {
    const box = boxOf(target);
    const content = [box?.contentWidth ?? 0, box?.contentHeight ?? 0];
    const outer = [box?.width ?? 0, box?.height ?? 0];
    const [width, height] = state.box === 'border-box' ? outer : content;
    if (width === state.width && height === state.height) return null;
    Object.assign(state, { width, height });
    const size = ([inlineSize, blockSize]) => [{ inlineSize, blockSize }];
    return new ResizeObserverEntry({
      target,
      contentRect: new DOMRect(box?.paddingLeft ?? 0, box?.paddingTop ?? 0, ...content),
      contentBoxSize: size(content),
      borderBoxSize: size(outer),
      devicePixelContentBoxSize: size(content.map(Math.round)),
    });
  });
};

/** Observers that change the page are called again right away, but not endlessly. */
const MAX_OBSERVER_ROUNDS = 4;

/** The browser calls this when the page is about to be shown. */
const checkObservers = () => {
  for (let round = 0; round < MAX_OBSERVER_ROUNDS && layoutObservers.size > 0; round += 1) {
    const version = host.layoutVersion();
    if (version === checkedVersion && !hasNewTargets) return;
    checkedVersion = version;
    hasNewTargets = false;
    for (const [ObserverClass, check] of [
      [ResizeObserver, checkSizes], [IntersectionObserver, checkIntersections],
    ]) {
      for (const observer of [...layoutObservers]) {
        if (observer instanceof ObserverClass) guarded('observer', () => check(observer));
      }
    }
  }
};

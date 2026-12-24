// The document tree: nodes, elements, and what watches them.

const SVG_NAMESPACE = 'http://www.w3.org/2000/svg';
const HTML_NAMESPACE = 'http://www.w3.org/1999/xhtml';

let handleOf;
class Node extends EventTarget {
  #handle;

  static {
    handleOf = (node) => {
      if (typeof node !== 'object' || node === null || !(#handle in node)) {
        throw new TypeError('the argument is not a DOM node');
      }
      return node.#handle;
    };
  }

  constructor(key, handle) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    super();
    this.#handle = handle;
  }

  get nodeType() { return Node.ELEMENT_NODE; }
  get nodeName() { return this.tagName; }
  get nodeValue() { return null; }
  set nodeValue(value) {}
  get baseURI() { return pageUrl.href; }
  get ownerDocument() { return document; }
  get isConnected() { return host.isConnected(this.#handle); }
  get parentNode() { return wrap(host.parent(this.#handle)); }
  get parentElement() {
    const parent = this.parentNode;
    return parent instanceof Element ? parent : null;
  }
  get firstChild() { return wrap(host.firstChild(this.#handle)); }
  get lastChild() { return wrap(host.lastChild(this.#handle)); }
  get nextSibling() { return wrap(host.nextSibling(this.#handle)); }
  get previousSibling() { return wrap(host.previousSibling(this.#handle)); }
  get childNodes() { return wrapAll(host.children(this.#handle), NodeList); }
  get textContent() { return host.text(this.#handle); }
  set textContent(text) { setText(this, text ?? ''); }

  hasChildNodes() { return this.firstChild !== null; }
  appendChild(node) { return insertNode(this, node, null); }
  insertBefore(node, before = null) { return insertNode(this, node, before); }
  removeChild(node) { return removeNode(this, node); }
  replaceChild(node, old) {
    if (node !== old) {
      insertNode(this, node, old);
      removeNode(this, old);
    }
    return old;
  }
  cloneNode(deep = false) {
    return wrap(host.clone(this.#handle, Boolean(deep)));
  }
  contains(other) {
    return other !== null && other !== undefined && host.contains(this.#handle, handleOf(other));
  }
  compareDocumentPosition(other) { return host.compare(this.#handle, handleOf(other)); }
  isSameNode(other) { return this === other; }
  isEqualNode(other) {
    return other instanceof Node && this.nodeType === other.nodeType
      && host.html(this.#handle, true) === host.html(handleOf(other), true);
  }
  getRootNode() {
    let node = this;
    for (let parent = node.parentNode; parent; parent = node.parentNode) node = parent;
    return node;
  }
  normalize() {
    for (const child of this.childNodes) {
      if (!(child instanceof Text)) {
        child.normalize();
      } else if (child.data === '') {
        child.remove();
      } else if (child.previousSibling instanceof Text) {
        child.previousSibling.data += child.data;
        child.remove();
      }
    }
  }
}
for (const target of [Node, Node.prototype]) {
  Object.assign(target, {
    ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4,
    PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_TYPE_NODE: 10,
    DOCUMENT_FRAGMENT_NODE: 11, DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2,
    DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8,
    DOCUMENT_POSITION_CONTAINED_BY: 16, DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32,
  });
}
defineClass('Node', Node);

/** Lists with the state at the time of the call; they do not follow later changes. */
class NodeList extends Array {
  static get [Symbol.species]() { return Array; }
  item(index) { return this[index] ?? null; }
}
defineClass('NodeList', NodeList);

class HTMLCollection extends NodeList {
  namedItem(name) {
    return this.find((element) => element.id === name || element.getAttribute('name') === name)
      ?? null;
  }
}
defineClass('HTMLCollection', HTMLCollection);

/** Let `find` look for the properties that the objects of a class do not have. */
const findProperties = (prototype, find) => {
  const names = new Proxy(Object.create(Object.getPrototypeOf(prototype)), {
    get(target, key, object) {
      if (typeof key === 'symbol' || key in target || object === prototype) {
        return Reflect.get(target, key, object);
      }
      return find(object, key) ?? undefined;
    },
  });
  Object.setPrototypeOf(prototype, names);
};
findProperties(HTMLCollection.prototype, (collection, name) => collection.namedItem(name));

/** Handle -> the one object that stands for this node. */
const wrappers = [];
/** Tag name -> class. */
const interfaces = new Map();

const wrap = (handle) => {
  if (handle === null) return null;
  return wrappers[handle]
    ??= Reflect.construct(Node, [constructing, handle], interfaceOf(host.describe(handle)));
};

const interfaceOf = (name) => {
  switch (name) {
    case '#text': return Text;
    case '#comment': return Comment;
    case '#document': return HTMLDocument;
    case '#document-fragment': return DocumentFragment;
    case '!doctype': return DocumentType;
    case 'svg:svg': return SVGSVGElement;
    default:
  }
  if (name.startsWith('svg:')) return SVGElement;
  return interfaces.get(name) ?? (name.includes('-') ? HTMLElement : HTMLUnknownElement);
};

const wrapAll = (handles, List = NodeList) => {
  for (let i = 0; i < handles.length; i += 1) handles[i] = wrap(handles[i]);
  return Object.setPrototypeOf(handles, List.prototype);
};

// Changes to the tree. All of them go through here, so that custom elements and
// mutation observers learn about them.

const insertNode = (parent, node, before) => {
  const target = handleOf(parent);
  handleOf(node);
  const nodes = node instanceof DocumentFragment ? node.childNodes : [node];
  if (before === node) before = node.nextSibling;
  const position = before === null || before === undefined ? null : handleOf(before);
  let previous = null;
  if (isWatched()) {
    for (const child of nodes) if (child.parentNode) removeNode(child.parentNode, child);
    previous = position === null ? parent.lastChild : before.previousSibling;
  }
  const scripts = [];
  for (const child of nodes) scripts.push(...host.insert(target, handleOf(child), position));
  if (isWatched() && nodes.length > 0) notifyInserted(parent, nodes, previous, before ?? null);
  for (const script of scripts) runInsertedScript(script);
  return node;
};

const removeNode = (parent, node) => {
  const wasConnected = isWatched() && node.isConnected;
  const previousSibling = isWatched() ? node.previousSibling : null;
  const nextSibling = isWatched() ? node.nextSibling : null;
  host.remove(handleOf(parent), handleOf(node));
  if (isWatched()) {
    notifyObservers('childList', parent, { removedNodes: [node], previousSibling, nextSibling });
    if (wasConnected) disconnectCustomElements(node);
  }
  return node;
};

const setText = (node, text) => {
  text = String(text);
  if (!isWatched()) {
    host.setText(handleOf(node), text);
  } else if (node instanceof CharacterData) {
    const oldValue = node.data;
    host.setText(handleOf(node), text);
    notifyObservers('characterData', node, { oldValue });
  } else {
    for (const child of node.childNodes) removeNode(node, child);
    if (text !== '') insertNode(node, document.createTextNode(text), null);
  }
};

const setAttribute = (element, name, value) => {
  value = String(value);
  if (!isWatched()) {
    host.setAttribute(handleOf(element), name, value);
    return;
  }
  const oldValue = element.getAttribute(name);
  host.setAttribute(handleOf(element), name, value);
  notifyAttribute(element, name, oldValue, value);
};

const removeAttribute = (element, name) => {
  const oldValue = isWatched() ? element.getAttribute(name) : null;
  if (host.removeAttribute(handleOf(element), name) && isWatched()) {
    notifyAttribute(element, name, oldValue, null);
  }
};

const runInsertedScript = (handle) => {
  const source = host.text(handle);
  const previous = currentScript;
  currentScript = wrap(handle);
  guarded('inserted script', () => (0, eval)(source));
  currentScript = previous;
};

// Mutation observers.

const observers = new Set();
const definitions = new Map();
const isWatched = () => observers.size > 0 || definitions.size > 0;

const notifyObservers = (type, target, fields) => {
  for (const observer of observers) {
    const { options } = observer.targets.find(({ node, options }) => (
      options[type] && (node === target || (options.subtree && node.contains(target)))
    )) ?? {};
    if (!options) continue;
    const filter = type === 'attributes' && options.attributeFilter;
    if (filter && !filter.includes(fields.attributeName)) continue;
    const keepOld = type === 'attributes' ? options.attributeOldValue
      : options.characterDataOldValue;
    if (observer.records.length === 0) {
      queueMicrotask(() => {
        const records = observer.records.splice(0);
        if (records.length === 0) return;
        guarded('mutation observer', () => (
          observer.callback.call(observer.api, records, observer.api)
        ));
      });
    }
    observer.records.push({
      type, target, addedNodes: [], removedNodes: [], previousSibling: null, nextSibling: null,
      attributeName: null, attributeNamespace: null, ...fields,
      oldValue: keepOld ? fields.oldValue : null,
    });
  }
};

const notifyInserted = (parent, nodes, previousSibling, nextSibling) => {
  notifyObservers('childList', parent, { addedNodes: [...nodes], previousSibling, nextSibling });
  if (parent.isConnected) nodes.forEach(connectCustomElements);
};

const notifyAttribute = (element, name, oldValue, value) => {
  name = String(name).toLowerCase();
  notifyObservers('attributes', element, { attributeName: name, oldValue });
  const definition = upgraded.get(element);
  if (definition?.observed.includes(name)) {
    callReaction(element, 'attributeChangedCallback', name, oldValue, value, null);
  }
};

class MutationObserver {
  #observer;

  constructor(callback) {
    if (typeof callback !== 'function') throw new TypeError('the callback must be a function');
    this.#observer = { api: this, callback, targets: [], records: [] };
  }

  observe(node, options = {}) {
    handleOf(node);
    options = { ...options };
    if (options.attributeOldValue || options.attributeFilter) options.attributes ??= true;
    if (options.characterDataOldValue) options.characterData ??= true;
    if (!options.childList && !options.attributes && !options.characterData) {
      throw new TypeError('observe needs childList, attributes, or characterData');
    }
    const { targets } = this.#observer;
    const known = targets.find((target) => target.node === node);
    if (known) known.options = options;
    else targets.push({ node, options });
    observers.add(this.#observer);
  }

  disconnect() {
    this.#observer.targets = [];
    this.#observer.records = [];
    observers.delete(this.#observer);
  }

  takeRecords() { return this.#observer.records.splice(0); }
}
defineClass('MutationObserver', MutationObserver);

// Custom elements.

/** Element -> definition, once the constructor ran. */
const upgraded = new WeakMap();
const connected = new WeakSet();
const constructors = new Map();
const awaited = new Map();

const callReaction = (element, name, ...args) => {
  const callback = element[name];
  if (typeof callback === 'function') guarded(name, () => callback.apply(element, args));
};

const customElementsIn = (root) => {
  if (definitions.size === 0 || !(root instanceof Element)) return [];
  const below = root.querySelectorAll([...definitions.keys()].join(','));
  return definitions.has(root.localName) ? [root, ...below] : below;
};

const upgradeElement = (element) => {
  const definition = definitions.get(element.localName);
  if (!definition || upgraded.has(element)) return;
  upgraded.set(element, definition);
  definition.upgrading.push(element);
  const result = guarded('custom element constructor', () => new definition.constructor());
  definition.upgrading.length = 0;
  if (result !== element) return;
  for (const name of definition.observed) {
    const value = element.getAttribute(name);
    if (value !== null) {
      callReaction(element, 'attributeChangedCallback', name, null, value, null);
    }
  }
};

const connectCustomElements = (root) => {
  for (const element of customElementsIn(root)) {
    upgradeElement(element);
    if (!connected.has(element) && element.isConnected) {
      connected.add(element);
      callReaction(element, 'connectedCallback');
    }
  }
};

const disconnectCustomElements = (root) => {
  for (const element of customElementsIn(root)) {
    if (connected.delete(element)) callReaction(element, 'disconnectedCallback');
  }
};

class CustomElementRegistry {
  define(name, constructor) {
    name = String(name);
    if (typeof constructor !== 'function') throw new TypeError('the constructor is no function');
    if (!/^[a-z][^A-Z\s/>]*-[^A-Z\s/>]*$/.test(name)) {
      throw new DOMException(`"${name}" is not a valid custom element name`, 'SyntaxError');
    }
    if (definitions.has(name) || constructors.has(constructor)) {
      throw new DOMException(`"${name}" is already defined`, 'NotSupportedError');
    }
    const observed = [...(constructor.observedAttributes ?? [])].map(String);
    const definition = { name, constructor, observed, upgrading: [] };
    definitions.set(name, definition);
    constructors.set(constructor, definition);
    for (const element of document.querySelectorAll(name)) connectCustomElements(element);
    awaited.get(name)?.resolve(constructor);
  }

  get(name) { return definitions.get(name)?.constructor; }
  getName(constructor) { return constructors.get(constructor)?.name ?? null; }
  upgrade(root) { customElementsIn(root).forEach(upgradeElement); }
  whenDefined(name) {
    const definition = definitions.get(name);
    if (definition) return Promise.resolve(definition.constructor);
    if (!awaited.has(name)) awaited.set(name, Promise.withResolvers());
    return awaited.get(name).promise;
  }
}
defineClass('CustomElementRegistry', CustomElementRegistry);
define('customElements', new CustomElementRegistry());

// Members that several kinds of nodes share.

const toNode = (value) => (value instanceof Node ? value : document.createTextNode(String(value)));

const insertAll = (parent, values, before) => {
  // The nodes may come from this very place.
  while (before && values.includes(before)) before = before.nextSibling;
  for (const value of values) insertNode(parent, toNode(value), before);
};

class ParentNode {
  get children() { return wrapAll(host.childElements(handleOf(this)), HTMLCollection); }
  get childElementCount() { return host.childElements(handleOf(this)).length; }
  get firstElementChild() { return this.children[0] ?? null; }
  get lastElementChild() { return this.children.at(-1) ?? null; }
  append(...values) { insertAll(this, values, null); }
  prepend(...values) { insertAll(this, values, this.firstChild); }
  replaceChildren(...values) {
    for (const child of this.childNodes) removeNode(this, child);
    insertAll(this, values, null);
  }
  querySelector(selector) { return wrap(host.selectFirst(handleOf(this), String(selector))); }
  querySelectorAll(selector) { return wrapAll(host.select(handleOf(this), String(selector))); }
  getElementsByTagName(name) {
    return wrapAll(host.byTagName(handleOf(this), String(name)), HTMLCollection);
  }
  getElementsByTagNameNS(_, name) { return this.getElementsByTagName(name); }
  getElementsByClassName(names) {
    return wrapAll(host.byClassName(handleOf(this), String(names)), HTMLCollection);
  }
}

class ChildNode {
  before(...values) { if (this.parentNode) insertAll(this.parentNode, values, this); }
  after(...values) { if (this.parentNode) insertAll(this.parentNode, values, this.nextSibling); }
  replaceWith(...values) {
    const parent = this.parentNode;
    if (!parent) return;
    insertAll(parent, values, this);
    if (!values.includes(this)) this.remove();
  }
  remove() { if (this.parentNode) removeNode(this.parentNode, this); }
  get nextElementSibling() { return wrap(host.siblingElement(handleOf(this), 1)); }
  get previousElementSibling() { return wrap(host.siblingElement(handleOf(this), -1)); }
}

class CharacterData extends Node {
  get data() { return host.text(handleOf(this)); }
  set data(text) { setText(this, text ?? ''); }
  get nodeValue() { return this.data; }
  set nodeValue(text) { this.data = text; }
  get length() { return this.data.length; }
  appendData(text) { this.data += text; }
  substringData(start, count) { return this.data.substring(start, start + count); }
  insertData(start, text) { this.replaceData(start, 0, text); }
  deleteData(start, count) { this.replaceData(start, count, ''); }
  replaceData(start, count, text) {
    const { data } = this;
    this.data = data.slice(0, start) + text + data.slice(start + count);
  }
}
mixin(CharacterData, ChildNode);
defineClass('CharacterData', CharacterData);

class Text extends CharacterData {
  constructor(key, handle) {
    if (key === constructing) super(key, handle);
    else return document.createTextNode(key ?? '');
  }
  get nodeType() { return Node.TEXT_NODE; }
  get nodeName() { return '#text'; }
  get wholeText() { return this.data; }
  splitText(offset) {
    const { data } = this;
    const rest = document.createTextNode(data.slice(offset));
    this.data = data.slice(0, offset);
    this.after(rest);
    return rest;
  }
}
defineClass('Text', Text);

class Comment extends CharacterData {
  constructor(key, handle) {
    if (key === constructing) super(key, handle);
    else return document.createComment(key ?? '');
  }
  get nodeType() { return Node.COMMENT_NODE; }
  get nodeName() { return '#comment'; }
}
defineClass('Comment', Comment);

class DocumentType extends Node {
  get nodeType() { return Node.DOCUMENT_TYPE_NODE; }
  get nodeName() { return this.name; }
  get name() { return 'html'; }
  get publicId() { return ''; }
  get systemId() { return ''; }
  get textContent() { return null; }
  set textContent(text) {}
}
mixin(DocumentType, ChildNode);
defineClass('DocumentType', DocumentType);

class DocumentFragment extends Node {
  constructor(key, handle) {
    if (key === constructing) super(key, handle);
    else return document.createDocumentFragment();
  }
  get nodeType() { return Node.DOCUMENT_FRAGMENT_NODE; }
  get nodeName() { return '#document-fragment'; }
  getElementById(id) { return wrap(host.byId(handleOf(this), String(id))); }
}
mixin(DocumentFragment, ParentNode);
defineClass('DocumentFragment', DocumentFragment);

/** The space-separated words of an attribute. */
class DOMTokenList {
  #element;
  #name;

  constructor(key, element, name) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    this.#element = element;
    this.#name = name;
  }

  #tokens() { return [...new Set(this.value.split(/[\t\n\f\r ]+/).filter(Boolean))]; }

  #change(change) {
    const tokens = new Set(this.#tokens());
    change(tokens);
    const value = [...tokens].join(' ');
    if (value !== '' || this.#element.hasAttribute(this.#name)) this.value = value;
  }

  static #check(token) {
    token = String(token);
    if (token === '') throw new DOMException('the token is empty', 'SyntaxError');
    if (/\s/.test(token)) {
      throw new DOMException(`"${token}" contains white space`, 'InvalidCharacterError');
    }
    return token;
  }

  get value() { return this.#element.getAttribute(this.#name) ?? ''; }
  set value(value) { this.#element.setAttribute(this.#name, value); }
  get length() { return this.#tokens().length; }
  item(index) { return this.#tokens()[index] ?? null; }
  contains(token) { return this.#tokens().includes(String(token)); }
  add(...tokens) {
    tokens = tokens.map(DOMTokenList.#check);
    this.#change((all) => tokens.forEach((token) => all.add(token)));
  }
  remove(...tokens) {
    tokens = tokens.map(DOMTokenList.#check);
    this.#change((all) => tokens.forEach((token) => all.delete(token)));
  }
  toggle(token, force) {
    token = DOMTokenList.#check(token);
    const present = force === undefined ? !this.contains(token) : Boolean(force);
    if (present) this.add(token);
    else this.remove(token);
    return present;
  }
  replace(old, token) {
    if (!this.contains(old)) return false;
    const tokens = this.#tokens().map((other) => (other === old ? String(token) : other));
    this.value = [...new Set(tokens)].join(' ');
    return true;
  }
  supports() { return true; }
  forEach(callback, context) {
    this.#tokens().forEach((token, index) => callback.call(context, token, index, this));
  }
  keys() { return this.#tokens().keys(); }
  values() { return this.#tokens().values(); }
  entries() { return this.#tokens().entries(); }
  [Symbol.iterator]() { return this.values(); }
  toString() { return this.value; }
}
defineClass('DOMTokenList', DOMTokenList);

class Attr {
  #element;

  constructor(key, element, name, value) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    this.#element = element;
    Object.assign(this, { name, localName: name, nodeName: name, specified: true });
    this.nodeType = Node.ATTRIBUTE_NODE;
    Object.defineProperty(this, 'value', {
      get: () => element.getAttribute(name) ?? value,
      set: (text) => element.setAttribute(name, text),
      enumerable: true,
    });
  }

  get ownerElement() { return this.#element; }
}
defineClass('Attr', Attr);

class NamedNodeMap extends NodeList {
  getNamedItem(name) {
    return this.find((attribute) => attribute.name === String(name).toLowerCase()) ?? null;
  }
}
defineClass('NamedNodeMap', NamedNodeMap);

/** Element -> name -> object, for members that are always the same object. */
const members = new WeakMap();
const member = (element, name, create) => {
  let known = members.get(element);
  if (!known) members.set(element, (known = {}));
  return known[name] ??= create();
};

const EMPTY_RECT = { x: 0, y: 0, width: 0, height: 0, top: 0, right: 0, bottom: 0, left: 0 };

class Element extends Node {
  get tagName() {
    const name = this.localName;
    return this instanceof SVGElement ? name : name.toUpperCase();
  }
  get localName() { return host.localName(handleOf(this)); }
  get namespaceURI() { return this instanceof SVGElement ? SVG_NAMESPACE : HTML_NAMESPACE; }
  get prefix() { return null; }
  get id() { return this.getAttribute('id') ?? ''; }
  set id(value) { this.setAttribute('id', value); }
  get className() { return this.getAttribute('class') ?? ''; }
  set className(value) { this.setAttribute('class', value); }
  get slot() { return this.getAttribute('slot') ?? ''; }
  set slot(value) { this.setAttribute('slot', value); }
  get classList() {
    return member(this, 'classList', () => new DOMTokenList(constructing, this, 'class'));
  }
  set classList(value) { this.setAttribute('class', value); }

  get attributes() {
    const attributes = this.getAttributeNames()
      .map((name) => new Attr(constructing, this, name, this.getAttribute(name)));
    return Object.setPrototypeOf(attributes, NamedNodeMap.prototype);
  }
  getAttribute(name) { return host.getAttribute(handleOf(this), String(name)); }
  getAttributeNames() { return host.attributeNames(handleOf(this)); }
  getAttributeNode(name) { return this.attributes.getNamedItem(name); }
  getAttributeNS(_, name) { return this.getAttribute(name); }
  hasAttribute(name) { return this.getAttribute(name) !== null; }
  hasAttributeNS(_, name) { return this.hasAttribute(name); }
  hasAttributes() { return this.getAttributeNames().length > 0; }
  setAttribute(name, value) { setAttribute(this, String(name), value); }
  setAttributeNS(_, name, value) { this.setAttribute(name, value); }
  removeAttribute(name) { removeAttribute(this, String(name)); }
  removeAttributeNS(_, name) { this.removeAttribute(name); }
  toggleAttribute(name, force) {
    const present = force === undefined ? !this.hasAttribute(name) : Boolean(force);
    if (!present) this.removeAttribute(name);
    else if (!this.hasAttribute(name)) this.setAttribute(name, '');
    return present;
  }

  matches(selector) { return host.matches(handleOf(this), String(selector)); }
  webkitMatchesSelector(selector) { return this.matches(selector); }
  closest(selector) { return wrap(host.closest(handleOf(this), String(selector))); }

  get innerHTML() { return host.html(handleOf(this), false); }
  set innerHTML(html) {
    const removed = isWatched() ? this.childNodes : [];
    for (const child of removed) removeNode(this, child);
    const nodes = host.setHtml(handleOf(this), String(html ?? ''));
    if (isWatched() && nodes.length > 0) notifyInserted(this, wrapAll(nodes), null, null);
  }
  get outerHTML() { return host.html(handleOf(this), true); }
  set outerHTML(html) {
    this.insertAdjacentHTML('beforebegin', html);
    this.remove();
  }
  insertAdjacentHTML(position, html) {
    const nodes = host.insertHtml(handleOf(this), String(position), String(html));
    if (!isWatched() || nodes.length === 0) return;
    const inserted = wrapAll(nodes);
    notifyInserted(
      inserted[0].parentNode, inserted, inserted[0].previousSibling, inserted.at(-1).nextSibling,
    );
  }
  insertAdjacentElement(position, element) {
    switch (String(position).toLowerCase()) {
      case 'beforebegin': this.before(element); break;
      case 'afterbegin': this.prepend(element); break;
      case 'beforeend': this.append(element); break;
      case 'afterend': this.after(element); break;
      default: throw new DOMException(`"${position}" is not a position`, 'SyntaxError');
    }
    return element;
  }
  insertAdjacentText(position, text) {
    this.insertAdjacentElement(position, document.createTextNode(text));
  }

  // Scripts do not know the sizes of elements. Only the page itself scrolls.
  get clientWidth() { return isPageElement(this) ? host.viewport()[0] : 0; }
  get clientHeight() { return this === document.documentElement ? host.viewport()[1] : 0; }
  get clientLeft() { return 0; }
  get clientTop() { return 0; }
  get scrollWidth() { return this.clientWidth; }
  get scrollHeight() { return this.clientHeight; }
  get scrollTop() { return this === document.documentElement ? host.scroll()[1] : 0; }
  set scrollTop(value) { this.scroll({ top: value }); }
  get scrollLeft() { return this === document.documentElement ? host.scroll()[0] : 0; }
  set scrollLeft(value) { this.scroll({ left: value }); }
  getBoundingClientRect() {
    const width = this.clientWidth;
    return { ...EMPTY_RECT, width, right: width, toJSON() { return { ...this }; } };
  }
  getClientRects() { return []; }
  scroll(...place) { if (this === document.documentElement) scrollPage(place); }
  scrollTo(...place) { this.scroll(...place); }
  scrollBy(...way) { if (this === document.documentElement) scrollPage(way, host.scroll()); }
  scrollIntoView() { host.scrollToNode(handleOf(this)); }
  getAnimations() { return []; }
}
mixin(Element, ParentNode);
mixin(Element, ChildNode);
defineClass('Element', Element);

const isPageElement = (element) => (
  element === document.documentElement || element === document.body
);

/** Scroll to `(x, y)` or `({ left, top })`, counted from `start`. */
const scrollPage = (place, start) => {
  const now = host.scroll();
  const [x, y] = typeof place[0] === 'object' && place[0] !== null
    ? [place[0].left, place[0].top] : place;
  const side = (value, index) => (
    value === undefined ? now[index] : (Number(value) || 0) + (start?.[index] ?? 0)
  );
  host.scrollTo(side(x, 0), side(y, 1));
};

/** Members that HTML and SVG elements have. */
class ElementMembers {
  get style() { return member(this, 'style', () => new CSSStyleDeclaration(constructing, this)); }
  set style(text) { this.style.cssText = text; }
  get dataset() { return member(this, 'dataset', () => createDataset(this)); }
  get tabIndex() {
    const value = parseInt(this.getAttribute('tabindex'), 10);
    if (!Number.isNaN(value)) return value;
    return this.matches('a[href], button, input, select, textarea, iframe') ? 0 : -1;
  }
  set tabIndex(value) { this.setAttribute('tabindex', value); }
  focus() { moveFocus(this); }
  blur() { if (focusedElement() === this) moveFocus(null); }
}

const datasetAttribute = (name) => (
  `data-${name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`)}`
);

const createDataset = (element) => {
  const names = () => element.getAttributeNames()
    .filter((name) => name.startsWith('data-'))
    .map((name) => name.slice(5).replace(/-([a-z])/g, (_, letter) => letter.toUpperCase()));
  const get = (name) => element.getAttribute(datasetAttribute(name)) ?? undefined;
  return new Proxy({}, {
    get: (target, name) => (typeof name === 'string' ? get(name) : undefined) ?? target[name],
    has: (target, name) => (typeof name === 'string' && get(name) !== undefined) || name in target,
    set(_, name, value) {
      element.setAttribute(datasetAttribute(String(name)), value);
      return true;
    },
    deleteProperty(_, name) {
      element.removeAttribute(datasetAttribute(String(name)));
      return true;
    },
    ownKeys: names,
    getOwnPropertyDescriptor(_, name) {
      const value = typeof name === 'string' ? get(name) : undefined;
      if (value === undefined) return undefined;
      return { value, writable: true, enumerable: true, configurable: true };
    },
  });
};

class HTMLElement extends Element {
  constructor(key, handle) {
    if (key === constructing) {
      super(key, handle);
      return;
    }
    // A custom element is created, or an existing one gets its behavior.
    const definition = constructors.get(new.target);
    if (!definition) throw new TypeError('Illegal constructor');
    let element = definition.upgrading.pop();
    if (!element) {
      element = wrap(host.createElement(definition.name));
      upgraded.set(element, definition);
    }
    return Object.setPrototypeOf(element, new.target.prototype);
  }

  get innerText() { return this.textContent; }
  set innerText(text) {
    const lines = String(text).split(/\r\n|\r|\n/);
    this.replaceChildren(...lines.flatMap((line, index) => (
      index === 0 ? [line] : [document.createElement('br'), line]
    )).filter((line) => line !== ''));
  }
  get outerText() { return this.innerText; }
  get isContentEditable() { return false; }
  get offsetParent() { return this.isConnected ? document.body : null; }
  get offsetTop() { return 0; }
  get offsetLeft() { return 0; }
  get offsetWidth() { return this.clientWidth; }
  get offsetHeight() { return this.clientHeight; }
  click() { clickOn(this, createTrusted('click', CLICK, PointerEvent)); }
}
mixin(HTMLElement, ElementMembers);
defineHandlers(HTMLElement.prototype, COMMON_EVENTS);
defineClass('HTMLElement', HTMLElement);

class HTMLUnknownElement extends HTMLElement {}
defineClass('HTMLUnknownElement', HTMLUnknownElement);

class SVGAnimatedString {
  #element;

  constructor(key, element) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    this.#element = element;
  }

  get baseVal() { return this.#element.getAttribute('class') ?? ''; }
  set baseVal(value) { this.#element.setAttribute('class', value); }
  get animVal() { return this.baseVal; }
}
defineClass('SVGAnimatedString', SVGAnimatedString);

class SVGElement extends Element {
  get className() { return new SVGAnimatedString(constructing, this); }
  get ownerSVGElement() { return this.parentElement?.closest('svg') ?? null; }
}
mixin(SVGElement, ElementMembers);
defineHandlers(SVGElement.prototype, COMMON_EVENTS);
defineClass('SVGElement', SVGElement);

class SVGSVGElement extends SVGElement {}
defineClass('SVGSVGElement', SVGSVGElement);

// `element.style`, `getComputedStyle`, and `CSS`.

const DECLARATION = /(?:[^;"'(]|"[^"]*"|'[^']*'|\((?:[^)"']|"[^"]*"|'[^']*')*\))+/g;

/** Property name -> `{ value, important }`. */
const parseDeclarations = (text) => {
  const declarations = new Map();
  for (const declaration of text.replace(/\/\*[^]*?\*\//g, '').match(DECLARATION) ?? []) {
    const colon = declaration.indexOf(':');
    if (colon < 0) continue;
    const name = cssName(declaration.slice(0, colon).trim());
    const text = declaration.slice(colon + 1).trim();
    const value = text.replace(/\s*!\s*important$/i, '');
    if (name && value) declarations.set(name, { value, important: value !== text });
  }
  return declarations;
};

const cssName = (name) => (name.startsWith('--') ? name : name.toLowerCase());

const writeDeclarations = (declarations) => (
  [...declarations].map(([name, { value, important }]) => (
    `${name}: ${value}${important ? ' !important' : ''};`
  )).join(' ')
);

class CSSStyleDeclaration {
  #element;

  constructor(key, element) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    this.#element = element;
  }

  #read() { return parseDeclarations(this.#element.getAttribute('style') ?? ''); }
  #write(declarations) {
    this.#element.setAttribute('style', writeDeclarations(declarations));
  }

  get cssText() { return writeDeclarations(this.#read()); }
  set cssText(text) { this.#write(parseDeclarations(String(text))); }
  get length() { return this.#read().size; }
  get parentRule() { return null; }
  item(index) { return [...this.#read().keys()][index] ?? ''; }
  getPropertyValue(name) { return this.#read().get(cssName(String(name)))?.value ?? ''; }
  getPropertyPriority(name) {
    return this.#read().get(cssName(String(name)))?.important ? 'important' : '';
  }
  setProperty(name, value, priority = '') {
    name = cssName(String(name));
    value = String(value ?? '').trim();
    const declarations = this.#read();
    if (value === '') {
      if (!declarations.delete(name)) return;
    } else {
      declarations.set(name, { value, important: String(priority).toLowerCase() === 'important' });
    }
    this.#write(declarations);
  }
  removeProperty(name) {
    const old = this.getPropertyValue(name);
    this.setProperty(name, '');
    return old;
  }
  [Symbol.iterator]() { return this.#read().keys(); }
}

const sides = (prefix, suffix = '') => (
  ['', '-top', '-right', '-bottom', '-left'].map((side) => `${prefix}${side}${suffix}`)
);
const CSS_PROPERTIES = [
  ...sides('margin'), ...sides('padding'), ...sides('border'), ...sides('border', '-width'),
  ...sides('border', '-style'), ...sides('border', '-color'),
  ...`align-content align-items align-self animation animation-delay animation-duration
    animation-name appearance aspect-ratio backdrop-filter background background-attachment
    background-clip background-color background-image background-origin background-position
    background-repeat background-size border-collapse border-radius border-bottom-left-radius
    border-bottom-right-radius border-top-left-radius border-top-right-radius border-spacing
    bottom box-shadow box-sizing caption-side clear clip clip-path color column-count column-gap
    columns contain content cursor direction display empty-cells fill filter flex flex-basis
    flex-direction flex-flow flex-grow flex-shrink flex-wrap float font font-family
    font-feature-settings font-size font-stretch font-style font-variant font-weight gap grid
    grid-area grid-auto-columns grid-auto-flow grid-auto-rows grid-column grid-gap grid-row
    grid-template grid-template-areas grid-template-columns grid-template-rows height hyphens inset
    isolation justify-content justify-items justify-self left letter-spacing line-height list-style
    list-style-image list-style-position list-style-type margin-block margin-inline mask mask-image
    max-height max-width min-height min-width mix-blend-mode object-fit object-position opacity
    order outline outline-color outline-offset outline-style outline-width overflow overflow-wrap
    overflow-x overflow-y padding-block padding-inline perspective place-content place-items
    pointer-events position quotes resize right rotate row-gap scale scroll-behavior
    scroll-snap-type stroke stroke-width table-layout text-align text-decoration
    text-decoration-color text-decoration-line text-indent text-overflow text-shadow text-transform
    top touch-action transform transform-origin transform-style transition transition-delay
    transition-duration transition-property translate unicode-bidi user-select vertical-align
    visibility white-space width will-change word-break word-spacing word-wrap writing-mode z-index
    -webkit-appearance -webkit-mask -webkit-text-fill-color -webkit-transform -webkit-transition
    -webkit-user-select zoom`.split(/\s+/),
];
for (const property of CSS_PROPERTIES) {
  const descriptor = {
    get() { return this.getPropertyValue(property); },
    set(value) { this.setProperty(property, value); },
    enumerable: true,
    configurable: true,
  };
  const names = new Set([property, camelCase(property)]);
  if (property === 'float') names.add('cssFloat');
  for (const name of names) {
    Object.defineProperty(CSSStyleDeclaration.prototype, name, descriptor);
  }
}
defineClass('CSSStyleDeclaration', CSSStyleDeclaration);

function camelCase(property) {
  return property.replace(/^-(webkit)/, '$1').replace(/-([a-z])/g, (_, letter) => (
    letter.toUpperCase()
  ));
}

/** What the stylesheets make of an element. Always up to date. */
class ComputedStyle extends CSSStyleDeclaration {
  #element;
  #pseudo;

  constructor(key, element, pseudo) {
    super(key, element);
    this.#element = element;
    this.#pseudo = pseudo;
  }

  #refuse() {
    throw new DOMException('computed styles are read-only', 'NoModificationAllowedError');
  }

  get cssText() { return ''; }
  set cssText(text) { this.#refuse(); }
  get length() { return this.#names().length; }
  item(index) { return this.#names()[index] ?? ''; }
  #names() { return host.isConnected(handleOf(this.#element)) ? host.styleNames() : []; }
  getPropertyValue(name) {
    name = cssName(String(name));
    if (this.#pseudo === '::before' || this.#pseudo === '::after') {
      return host.styleValue(handleOf(this.#element), name, this.#pseudo)
        ?? (name === 'content' ? 'none' : '');
    }
    // Other pseudo-elements have no style here.
    if (this.#pseudo) return name === 'content' ? 'none' : '';
    return host.styleValue(handleOf(this.#element), name) ?? '';
  }
  getPropertyPriority() { return ''; }
  setProperty() { this.#refuse(); }
  [Symbol.iterator]() { return this.#names().values(); }
}
define('getComputedStyle', (element, pseudo) => {
  handleOf(element);
  const match = /^::?(before|after|marker|placeholder)$/i.exec(pseudo ?? '');
  const name = match ? '::' + match[1].toLowerCase() : '';
  return new ComputedStyle(constructing, element, name);
});

define('CSS', {
  supports(property, value) {
    if (value !== undefined) return host.supports(String(property), String(value));
    const declaration = /^\s*\(?\s*([\w-]+)\s*:([^()]*(?:\([^()]*\)[^()]*)*?)\)?\s*$/
      .exec(String(property));
    return declaration !== null && host.supports(declaration[1], declaration[2]);
  },
  escape(text) {
    return [...String(text)].map((char, index, all) => {
      if (char === '\0') return '\ufffd';
      const isLeadingDigit = /\d/.test(char) && (index === 0 || (index === 1 && all[0] === '-'));
      if (isLeadingDigit || /[\x01-\x1f\x7f]/.test(char)) {
        return `\\${char.codePointAt(0).toString(16)} `;
      }
      if (char === '-' && all.length === 1) return '\\-';
      return /[\w\u0080-\u{10ffff}-]/u.test(char) ? char : `\\${char}`;
    }).join('');
  },
});

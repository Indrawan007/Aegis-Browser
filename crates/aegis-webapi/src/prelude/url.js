// URLs, base64, and text encoding.

/** In the order of `host.parseUrl`. */
const URL_PARTS = [
  'href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname',
  'search', 'hash',
];

class URLSearchParams {
  #pairs = [];
  #changed = () => {};

  constructor(init = '', changed = undefined) {
    if (typeof init === 'object' && init !== null) {
      const pairs = typeof init[Symbol.iterator] === 'function' ? init : Object.entries(init);
      this.#pairs = [...pairs].map(([name, value]) => [String(name), String(value)]);
    } else {
      this.#parse(String(init));
    }
    if (typeof changed === 'function') this.#changed = changed;
  }

  #parse(text) {
    const flat = host.parseQuery(text.replace(/^\?/, ''));
    for (let i = 0; i < flat.length; i += 2) this.#pairs.push([flat[i], flat[i + 1]]);
  }

  get size() { return this.#pairs.length; }
  get(name) { return this.#pairs.find(([other]) => other === String(name))?.[1] ?? null; }
  getAll(name) {
    return this.#pairs.filter(([other]) => other === String(name)).map(([, value]) => value);
  }
  has(name, value) {
    return this.#pairs.some((pair) => (
      pair[0] === String(name) && (value === undefined || pair[1] === String(value))
    ));
  }
  append(name, value) {
    this.#pairs.push([String(name), String(value)]);
    this.#changed();
  }
  delete(name) {
    this.#pairs = this.#pairs.filter(([other]) => other !== String(name));
    this.#changed();
  }
  set(name, value) {
    const known = this.#pairs.find(([other]) => other === String(name));
    if (!known) {
      this.append(name, value);
      return;
    }
    known[1] = String(value);
    this.#pairs = this.#pairs.filter((pair) => pair === known || pair[0] !== known[0]);
    this.#changed();
  }
  sort() {
    this.#pairs.sort(([a], [b]) => (a < b ? -1 : Number(a > b)));
    this.#changed();
  }
  forEach(callback, context) {
    for (const [name, value] of this) callback.call(context, value, name, this);
  }
  keys() { return this.#pairs.map(([name]) => name).values(); }
  values() { return this.#pairs.map(([, value]) => value).values(); }
  entries() { return this.#pairs.map((pair) => [...pair]).values(); }
  [Symbol.iterator]() { return this.entries(); }
  toString() {
    return this.#pairs
      .map((pair) => pair.map((text) => host.encodeQuery(text)).join('='))
      .join('&');
  }
}
defineClass('URLSearchParams', URLSearchParams);

class URL {
  #parts;
  #searchParams;

  constructor(url, base) {
    const parts = host.parseUrl(String(url), base === undefined ? null : String(base));
    if (!parts) throw new TypeError(`"${url}" is not a valid URL`);
    this.#parts = parts;
  }

  static parse(url, base) {
    try {
      return new URL(url, base);
    } catch {
      return null;
    }
  }
  static canParse(url, base) { return URL.parse(url, base) !== null; }

  static {
    URL_PARTS.forEach((part, index) => {
      Object.defineProperty(URL.prototype, part, {
        get() { return this.#parts[index]; },
        set: part === 'origin' ? undefined : function set(value) {
          this.#parts = host.setUrlPart(this.#parts[0], part, String(value)) ?? this.#parts;
          this.#searchParams = undefined;
        },
        enumerable: true,
        configurable: true,
      });
    });
  }

  get searchParams() {
    return this.#searchParams ??= new URLSearchParams(this.search, () => {
      const params = this.#searchParams;
      this.search = params.toString();
      this.#searchParams = params;
    });
  }
  toString() { return this.href; }
  toJSON() { return this.href; }
}
defineClass('URL', URL);

/** The address of the page, which scripts can change within its origin. */
let pageUrl = new URL('about:blank');

const BASE64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

define('btoa', (text) => {
  text = String(text);
  let output = '';
  for (let i = 0; i < text.length; i += 3) {
    const codes = [0, 1, 2].map((offset) => text.charCodeAt(i + offset) || 0);
    if (codes.some((code) => code > 255)) {
      throw new DOMException('the text has characters beyond Latin-1', 'InvalidCharacterError');
    }
    const bits = (codes[0] << 16) | (codes[1] << 8) | codes[2];
    const digits = [18, 12, 6, 0].map((shift) => BASE64[(bits >> shift) & 63]);
    output += digits.slice(0, text.length - i + 1).join('').padEnd(4, '=');
  }
  return output;
});

define('atob', (text) => {
  text = String(text).replace(/[\t\n\f\r ]/g, '');
  if (text.length % 4 === 0) text = text.replace(/={1,2}$/, '');
  if (text.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(text)) {
    throw new DOMException('the text is not valid base64', 'InvalidCharacterError');
  }
  let output = '';
  let bits = 0;
  let count = 0;
  for (const char of text) {
    bits = ((bits << 6) | BASE64.indexOf(char)) & 0xfff;
    count += 6;
    if (count >= 8) {
      count -= 8;
      output += String.fromCharCode((bits >> count) & 255);
    }
  }
  return output;
});

class TextEncoder {
  get encoding() { return 'utf-8'; }
  encode(text = '') {
    const bytes = unescape(encodeURIComponent(String(text).toWellFormed()));
    return Uint8Array.from(bytes, (char) => char.charCodeAt(0));
  }
}
defineClass('TextEncoder', TextEncoder);

/** Bytes as a string with one character for each. */
const toBinary = (bytes) => {
  let text = '';
  for (let i = 0; i < bytes.length; i += 1024) {
    text += String.fromCharCode(...bytes.subarray(i, i + 1024));
  }
  return text;
};
const fromBinary = (text) => Uint8Array.from(text, (char) => char.charCodeAt(0));

/** A view of the bytes of a buffer or of another view. */
const viewOf = (data) => (
  ArrayBuffer.isView(data)
    ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength)
    : new Uint8Array(data)
);

class TextDecoder {
  constructor(label = 'utf-8') {
    if (!/^\s*utf-?8\s*$/i.test(label)) throw new RangeError(`"${label}" is not supported`);
  }

  get encoding() { return 'utf-8'; }
  get fatal() { return false; }
  get ignoreBOM() { return false; }
  decode(data = new Uint8Array()) { return host.decodeText(toBinary(viewOf(data))); }
}
defineClass('TextDecoder', TextDecoder);

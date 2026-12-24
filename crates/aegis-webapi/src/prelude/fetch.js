// `fetch` and its classes. The browser decides which requests are sent, which
// headers they carry, and what the page sees of the responses.

const HEADER_NAME = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/;

class Headers {
  /** Name in lower case -> value. */
  #values = new Map();

  constructor(init) {
    if (init === undefined || init === null) return;
    if (typeof init !== 'object') throw new TypeError('headers must be an object');
    const pairs = typeof init[Symbol.iterator] === 'function' ? [...init] : Object.entries(init);
    for (const pair of pairs) {
      const [name, value, ...rest] = pair;
      if (value === undefined || rest.length > 0) throw new TypeError('a header must be a pair');
      this.append(name, value);
    }
  }

  static #name(name) {
    name = String(name);
    if (!HEADER_NAME.test(name)) throw new TypeError(`"${name}" is not a header name`);
    return name.toLowerCase();
  }
  static #value(value) {
    value = String(value).replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, '');
    if (/[\0\n\r]|[^\0-\xff]/.test(value)) throw new TypeError('the header value is not valid');
    return value;
  }

  append(name, value) {
    name = Headers.#name(name);
    value = Headers.#value(value);
    const known = this.#values.get(name);
    this.#values.set(name, known === undefined ? value : `${known}, ${value}`);
  }
  set(name, value) { this.#values.set(Headers.#name(name), Headers.#value(value)); }
  get(name) { return this.#values.get(Headers.#name(name)) ?? null; }
  has(name) { return this.#values.has(Headers.#name(name)); }
  delete(name) { this.#values.delete(Headers.#name(name)); }
  getSetCookie() { return []; }
  forEach(callback, context) {
    for (const [name, value] of this) callback.call(context, value, name, this);
  }
  *entries() { yield* [...this.#values].sort(([a], [b]) => (a < b ? -1 : 1)); }
  *keys() { for (const [name] of this) yield name; }
  *values() { for (const [, value] of this) yield value; }
  [Symbol.iterator]() { return this.entries(); }
}
defineClass('Headers', Headers);

let bytesOfBlob;
class Blob {
  #bytes;
  #type;

  constructor(parts = [], { type = '' } = {}) {
    const bytes = [...parts].map(bytesOf);
    this.#bytes = new Uint8Array(bytes.reduce((size, part) => size + part.length, 0));
    let offset = 0;
    for (const part of bytes) {
      this.#bytes.set(part, offset);
      offset += part.length;
    }
    this.#type = /[^ -~]/.test(type) ? '' : String(type).toLowerCase();
  }

  static {
    bytesOfBlob = (blob) => blob.#bytes;
  }

  get size() { return this.#bytes.length; }
  get type() { return this.#type; }
  slice(start, end, type) { return new Blob([this.#bytes.slice(start, end)], { type }); }
  async bytes() { return this.#bytes.slice(); }
  async arrayBuffer() { return this.#bytes.slice().buffer; }
  async text() { return host.decodeText(toBinary(this.#bytes)); }
}
defineClass('Blob', Blob);

const isBinary = (data) => data instanceof ArrayBuffer || ArrayBuffer.isView(data);

/**
 * Bytes of something that a page passes, or of the source of a body: null, a
 * string, bytes, or the number of a body that the host keeps.
 */
const bytesOf = (data) => {
  if (data === null) return new Uint8Array();
  if (typeof data === 'number') return fromBinary(host.bodyBytes(data));
  if (data instanceof Blob) return bytesOfBlob(data);
  if (isBinary(data)) return viewOf(data);
  return new TextEncoder().encode(String(data));
};

/** The source of a body that a page passes, and its type. */
const readBody = (data) => {
  if (data === null || data === undefined) return [null, null];
  if (data instanceof URLSearchParams) {
    return [String(data), 'application/x-www-form-urlencoded;charset=UTF-8'];
  }
  if (data instanceof FormData) return multipartBody([...data]);
  if (data instanceof Blob) return [bytesOfBlob(data), data.type || null];
  // A copy, because the page can change the bytes.
  if (isBinary(data)) return [viewOf(data).slice(), null];
  return [String(data), 'text/plain;charset=UTF-8'];
};

let takeBody;
let copyBody;
/** What requests and responses have in common. */
class Body {
  #source;
  #isUsed = false;

  constructor(key, source) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    this.#source = source;
  }

  static {
    copyBody = (body) => {
      if (body.#isUsed) throw new TypeError('the body was already read');
      return body.#source;
    };
    takeBody = (body) => {
      const source = copyBody(body);
      body.#isUsed = source !== null;
      return source;
    };
  }

  /** There are no streams. */
  get body() { return null; }
  get bodyUsed() { return this.#isUsed; }
  async text() {
    const source = takeBody(this);
    if (typeof source === 'number') return host.bodyText(source);
    if (typeof source === 'string') return source.toWellFormed();
    return host.decodeText(toBinary(bytesOf(source)));
  }
  async json() { return JSON.parse(await this.text()); }
  async bytes() { return bytesOf(takeBody(this)).slice(); }
  async arrayBuffer() { return bytesOf(takeBody(this)).slice().buffer; }
  async blob() {
    return new Blob([bytesOf(takeBody(this))], { type: this.headers.get('content-type') ?? '' });
  }
}

const REQUEST_OPTIONS = {
  mode: ['cors', 'no-cors', 'same-origin'],
  credentials: ['same-origin', 'omit', 'include'],
  redirect: ['follow', 'error', 'manual'],
  cache: ['default', 'no-store', 'reload', 'no-cache', 'force-cache', 'only-if-cached'],
};

class Request extends Body {
  #url;
  #method;
  #headers;
  #signal;
  #options = {};

  constructor(input, init) {
    init ??= {};
    const from = input instanceof Request ? input : null;
    const url = from ? from.url : new URL(input, pageUrl);
    if (!from && (url.username || url.password)) {
      throw new TypeError('the address must not have a password');
    }
    let method = String(init.method ?? from?.method ?? 'GET');
    if (!HEADER_NAME.test(method) || /^(connect|trace|track)$/i.test(method)) {
      throw new TypeError(`"${method}" is not an allowed method`);
    }
    if (/^(delete|get|head|options|post|put)$/i.test(method)) method = method.toUpperCase();

    const hasBody = init.body !== undefined && init.body !== null;
    let [source, type] = readBody(init.body);
    if (!hasBody && from) source = copyBody(from);
    if (source !== null && (method === 'GET' || method === 'HEAD')) {
      throw new TypeError(`a ${method} request has no body`);
    }
    const headers = new Headers(init.headers ?? from?.headers);
    if (type && !headers.has('content-type')) headers.set('content-type', type);

    super(constructing, source);
    if (!hasBody && from) takeBody(from);
    this.#url = String(url);
    this.#method = method;
    this.#headers = headers;
    this.#signal = init.signal === undefined ? from?.signal ?? null : init.signal;
    for (const [name, values] of Object.entries(REQUEST_OPTIONS)) {
      const value = init[name] ?? from?.[name] ?? values[0];
      if (!values.includes(value)) throw new TypeError(`"${value}" is not a value for "${name}"`);
      this.#options[name] = value;
    }
  }

  get url() { return this.#url; }
  get method() { return this.#method; }
  get headers() { return this.#headers; }
  get signal() { return this.#signal ??= new AbortController().signal; }
  get mode() { return this.#options.mode; }
  get credentials() { return this.#options.credentials; }
  get redirect() { return this.#options.redirect; }
  get cache() { return this.#options.cache; }
  get destination() { return ''; }
  get integrity() { return ''; }
  get keepalive() { return false; }
  get referrer() { return 'about:client'; }
  get referrerPolicy() { return ''; }
  clone() {
    const source = copyBody(this);
    const body = typeof source === 'number' ? bytesOf(source) : source;
    return new Request(this.#url, {
      ...this.#options, method: this.#method, headers: this.#headers, signal: this.#signal, body,
    });
  }
}
defineClass('Request', Request);

class Response extends Body {
  #headers;
  #info;

  constructor(body, init) {
    if (body === constructing) {
      super(constructing, init.source);
      this.#headers = new Headers(init.headers);
      this.#info = init.info;
      return;
    }
    init ??= {};
    const status = Number(init.status ?? 200);
    if (!(status >= 200 && status <= 599)) throw new RangeError(`${init.status} is not a status`);
    const [source, type] = readBody(body);
    if (source !== null && [204, 205, 304].includes(status)) {
      throw new TypeError(`a response with status ${status} has no body`);
    }
    super(constructing, source);
    this.#headers = new Headers(init.headers);
    if (type && !this.#headers.has('content-type')) this.#headers.set('content-type', type);
    this.#info = {
      type: 'default', url: '', redirected: false, status, statusText: String(init.statusText ?? ''),
    };
  }

  static error() {
    const response = new Response();
    response.#info = { ...response.#info, type: 'error', status: 0 };
    return response;
  }
  static json(data, init) {
    const text = JSON.stringify(data);
    if (text === undefined) throw new TypeError('the data has no JSON form');
    const response = new Response(text, init);
    if (!new Headers(init?.headers).has('content-type')) {
      response.#headers.set('content-type', 'application/json');
    }
    return response;
  }
  static redirect(url, status = 302) {
    if (![301, 302, 303, 307, 308].includes(status)) {
      throw new RangeError(`${status} is not a redirect`);
    }
    return new Response(null, { status, headers: { location: new URL(url, pageUrl).href } });
  }

  get type() { return this.#info.type; }
  get url() { return this.#info.url; }
  get redirected() { return this.#info.redirected; }
  get status() { return this.#info.status; }
  get ok() { return this.status >= 200 && this.status <= 299; }
  get statusText() { return this.#info.statusText; }
  get headers() { return this.#headers; }
  clone() {
    const source = copyBody(this);
    return new Response(constructing, { source, headers: this.#headers, info: this.#info });
  }
}
defineClass('Response', Response);

/** Number of a request -> what waits for its response. */
const pendingFetches = new Map();

/** Hand a request to the browser. Returns its number. */
const sendRequest = (request, resolve, reject) => {
  const body = toBinary(bytesOf(takeBody(request)));
  const { url, method, mode, credentials, redirect } = request;
  const id = host.startFetch(
    url, method, mode, credentials, redirect, body, ...[...request.headers].flat(),
  );
  pendingFetches.set(id, { resolve, reject });
  return id;
};

define('fetch', async (input, init) => {
  const request = new Request(input, init);
  const { signal } = request;
  signal.throwIfAborted();
  return new Promise((resolve, reject) => {
    const id = sendRequest(request, resolve, reject);
    signal.addEventListener('abort', () => {
      if (!pendingFetches.delete(id)) return;
      host.stopFetch(id);
      reject(signal.reason);
    });
  });
});

/** Without a body, the request failed. */
function finishFetch(id, body, type, url, redirected, status, ...headers) {
  const pending = pendingFetches.get(id);
  if (!pending) return;
  pendingFetches.delete(id);
  if (body === undefined) {
    pending.reject(new TypeError('failed to fetch'));
    return;
  }
  const pairs = [];
  for (let i = 0; i < headers.length; i += 2) pairs.push([headers[i], headers[i + 1]]);
  const info = { type, url, redirected, status, statusText: '' };
  pending.resolve(new Response(constructing, { source: body, headers: pairs, info }));
}

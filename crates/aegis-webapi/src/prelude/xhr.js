// `XMLHttpRequest`, on top of `fetch`. The same rules apply to its requests.

const ProgressEvent = defineEvent('ProgressEvent', Event, {
  lengthComputable: false, loaded: 0, total: 0,
});

class XMLHttpRequestEventTarget extends EventTarget {
  constructor(key) {
    if (key !== constructing) throw new TypeError('Illegal constructor');
    super();
  }
}
defineHandlers(
  XMLHttpRequestEventTarget.prototype, 'abort error load loadend loadstart progress timeout',
);
defineClass('XMLHttpRequestEventTarget', XMLHttpRequestEventTarget);

class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}
defineClass('XMLHttpRequestUpload', XMLHttpRequestUpload);

const RESPONSE_TYPES = ['', 'arraybuffer', 'blob', 'document', 'json', 'text'];

class XMLHttpRequest extends XMLHttpRequestEventTarget {
  #state = 0;
  #upload = new XMLHttpRequestUpload(constructing);
  #method;
  #url;
  #headers;
  #mime = null;
  #withCredentials = false;
  #timeout = 0;
  #responseType = '';
  /** What happens at the moment: `{ id, timer, hasBody }`. Null if nothing does. */
  #running = null;
  /** The `Response`, and what `response` made of it. */
  #answer = null;
  #content;

  constructor() { super(constructing); }

  #check(isValid) {
    if (!isValid) throw new DOMException('the request is in another state', 'InvalidStateError');
  }
  #isOpen() { return this.#state === 1 && !this.#running; }

  open(method, url, async = true) {
    method = String(method);
    if (!HEADER_NAME.test(method)) {
      throw new DOMException(`"${method}" is not a method`, 'SyntaxError');
    }
    if (/^(connect|trace|track)$/i.test(method)) {
      throw new DOMException(`"${method}" is not an allowed method`, 'SecurityError');
    }
    let address;
    try {
      address = new URL(url, pageUrl);
    } catch {
      throw new DOMException(`"${url}" is not an address`, 'SyntaxError');
    }
    // The page would stand still until the server answers.
    if (!async) {
      throw new DOMException('synchronous requests are not supported', 'NotSupportedError');
    }
    this.#stop();
    this.#method = method;
    this.#url = address.href;
    this.#headers = new Headers();
    this.#forget();
    if (this.#state !== 1) this.#enter(1);
  }

  setRequestHeader(name, value) {
    this.#check(this.#isOpen());
    try {
      this.#headers.append(name, value);
    } catch (error) {
      throw new DOMException(error.message, 'SyntaxError');
    }
  }

  send(body = null) {
    this.#check(this.#isOpen());
    if (/^(get|head)$/i.test(this.#method)) body = null;
    const request = new Request(this.#url, {
      method: this.#method,
      headers: this.#headers,
      credentials: this.#withCredentials ? 'include' : 'same-origin',
      body,
    });
    const running = { id: null, timer: null, hasBody: body !== null };
    this.#running = running;
    fire(this, 'loadstart', {}, ProgressEvent);
    if (running.hasBody) fire(this.#upload, 'loadstart', {}, ProgressEvent);
    if (this.#running !== running) return;
    try {
      running.id = sendRequest(
        request, (response) => this.#finish(response), () => this.#fail('error'),
      );
    } catch {
      queueMicrotask(() => { if (this.#running === running) this.#fail('error'); });
      return;
    }
    this.#startTimer();
  }

  abort() {
    if (this.#running) {
      this.#stop(true);
      this.#fail('abort');
    }
    if (this.#state === 4) {
      this.#state = 0;
      this.#forget();
    }
  }

  #startTimer() {
    const running = this.#running;
    clearTimeout(running.timer);
    if (this.#timeout === 0) return;
    running.timer = setTimeout(() => {
      if (this.#running !== running) return;
      this.#stop(true);
      this.#fail('timeout');
    }, this.#timeout);
  }

  /** Forget the request that waits for its response. */
  #stop(willFail = false) {
    const running = this.#running;
    if (!running) return;
    clearTimeout(running.timer);
    if (pendingFetches.delete(running.id)) host.stopFetch(running.id);
    if (!willFail) this.#running = null;
  }

  #forget() {
    this.#answer = null;
    this.#content = undefined;
  }

  #enter(state) {
    this.#state = state;
    fire(this, 'readystatechange');
  }

  /** The listeners of each event can start something else. */
  #finish(response) {
    const running = this.#running;
    clearTimeout(running.timer);
    const isCurrent = () => this.#running === running;
    if (running.hasBody) {
      for (const type of ['progress', 'load', 'loadend']) {
        fire(this.#upload, type, {}, ProgressEvent);
        if (!isCurrent()) return;
      }
      running.hasBody = false;
    }
    this.#answer = response;
    const size = Number(response.headers.get('content-length')) || 0;
    const progress = {
      lengthComputable: size > 0 && !response.headers.has('content-encoding'),
      loaded: size,
      total: size,
    };
    if (!progress.lengthComputable) progress.total = 0;
    for (const state of [2, 3]) {
      this.#enter(state);
      if (!isCurrent()) return;
    }
    fire(this, 'progress', progress, ProgressEvent);
    if (!isCurrent()) return;
    this.#running = null;
    this.#end('load', progress);
  }

  #fail(type) {
    const { hasBody, timer } = this.#running;
    clearTimeout(timer);
    this.#running = null;
    this.#forget();
    this.#end(type, {}, hasBody);
  }

  #end(type, progress, isUpload = false) {
    // A request that a listener opens is another one.
    const url = this.#url;
    const headers = this.#headers;
    const isCurrent = () => (
      this.#state === 4 && this.#url === url && this.#headers === headers
    );
    this.#enter(4);
    if (isUpload && isCurrent()) {
      fire(this.#upload, type, progress, ProgressEvent);
      fire(this.#upload, 'loadend', progress, ProgressEvent);
    }
    if (isCurrent()) fire(this, type, progress, ProgressEvent);
    if (isCurrent()) fire(this, 'loadend', progress, ProgressEvent);
  }

  get readyState() { return this.#state; }
  get upload() { return this.#upload; }
  get status() { return this.#answer?.status ?? 0; }
  get statusText() { return this.#answer?.statusText ?? ''; }
  get responseURL() { return this.#answer?.url.replace(/#.*/, '') ?? ''; }

  get timeout() { return this.#timeout; }
  set timeout(value) {
    this.#timeout = Math.max(0, Math.trunc(Number(value)) || 0);
    if (this.#running && this.#running.id !== null) this.#startTimer();
  }
  get withCredentials() { return this.#withCredentials; }
  set withCredentials(value) {
    this.#check(this.#state <= 1 && !this.#running);
    this.#withCredentials = Boolean(value);
  }
  get responseType() { return this.#responseType; }
  set responseType(value) {
    this.#check(this.#state < 3);
    if (RESPONSE_TYPES.includes(value)) this.#responseType = value;
  }
  overrideMimeType(mime) {
    this.#check(this.#state < 3);
    this.#mime = String(mime);
  }

  getResponseHeader(name) {
    return HEADER_NAME.test(name) ? this.#answer?.headers.get(name) ?? null : null;
  }
  getAllResponseHeaders() {
    return [...this.#answer?.headers ?? []].map(([name, value]) => `${name}: ${value}\r\n`).join('');
  }

  get response() {
    if (this.#responseType === '' || this.#responseType === 'text') return this.responseText;
    if (this.#state !== 4 || !this.#answer) return null;
    // Every read gives the same object.
    if (this.#content === undefined) this.#content = this.#read();
    return this.#content;
  }
  get responseText() {
    this.#check(this.#responseType === '' || this.#responseType === 'text');
    if (this.#state < 3 || !this.#answer) return '';
    this.#content ??= host.bodyText(copyBody(this.#answer));
    return this.#content;
  }
  get responseXML() {
    this.#check(this.#responseType === '' || this.#responseType === 'document');
    return this.#responseType === 'document' ? this.response : null;
  }

  #read() {
    const body = copyBody(this.#answer);
    const mime = this.#mime ?? this.getResponseHeader('content-type') ?? '';
    switch (this.#responseType) {
      case 'arraybuffer': return bytesOf(body).slice().buffer;
      case 'blob': return new Blob([bytesOf(body)], { type: mime || 'text/xml' });
      case 'json':
        try {
          return JSON.parse(host.bodyText(body));
        } catch {
          return null;
        }
      default:
        // There is no parser for XML.
        return /^\s*text\/html\s*(;|$)/i.test(mime)
          ? new DOMParser().parseFromString(host.bodyText(body), 'text/html') : null;
    }
  }
}
defineHandlers(XMLHttpRequest.prototype, 'readystatechange');
for (const target of [XMLHttpRequest, XMLHttpRequest.prototype]) {
  Object.assign(target, { UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 });
}
defineClass('XMLHttpRequest', XMLHttpRequest);

// The kinds of HTML elements and the members that mirror their attributes.

const defineAttribute = (prototype, property, attribute, read, write = String) => {
  Object.defineProperty(prototype, property, {
    get() { return read(this.getAttribute(attribute), this); },
    set(value) {
      const text = write(value);
      if (text === null) this.removeAttribute(attribute);
      else this.setAttribute(attribute, text);
    },
    enumerable: true,
    configurable: true,
  });
};

const absoluteUrl = (value) => (
  value === null ? '' : host.parseUrl(value, pageUrl.href)?.[0] ?? value
);

const ATTRIBUTE_NAMES = {
  acceptCharset: 'accept-charset', defaultValue: 'value', defaultChecked: 'checked',
  htmlFor: 'for', httpEquiv: 'http-equiv',
};

/** Mirror attributes, given as space-separated names of members. */
const reflect = (prototype, { text = '', flags = '', urls = '', numbers = '' }) => {
  const each = (names, read, write) => {
    for (const name of names.split(' ').filter(Boolean)) {
      const attribute = ATTRIBUTE_NAMES[name] ?? name.toLowerCase();
      defineAttribute(prototype, name, attribute, read, write);
    }
  };
  each(text, (value) => value ?? '');
  each(flags, (value) => value !== null, (value) => (value ? '' : null));
  each(urls, absoluteUrl);
  each(numbers, (value) => parseInt(value, 10) || 0);
};

reflect(HTMLElement.prototype, {
  text: 'title lang dir accessKey autocapitalize contentEditable enterKeyHint inputMode nonce',
  flags: 'hidden inert autofocus draggable',
});

const defineElement = (name, tags, attributes = {}, parent = HTMLElement) => {
  const ElementClass = { [name]: class extends parent {} }[name];
  reflect(ElementClass.prototype, attributes);
  for (const tag of tags.split(' ').filter(Boolean)) interfaces.set(tag, ElementClass);
  defineClass(name, ElementClass);
  return ElementClass;
};

for (const tag of ('abbr acronym address article aside b bdi bdo big center cite code dd dfn dt em'
  + ' figcaption figure footer header hgroup i kbd main mark nav nobr noembed noframes noscript'
  + ' plaintext rp rt ruby s samp search section small strike strong sub summary sup tt u var wbr'
).split(' ')) {
  interfaces.set(tag, HTMLElement);
}

const HTMLAnchorElement = defineElement('HTMLAnchorElement', 'a', {
  text: 'target download rel hreflang type name referrerPolicy', urls: 'href',
});
const HTMLAreaElement = defineElement('HTMLAreaElement', 'area', {
  text: 'alt coords shape target download rel', urls: 'href',
});
for (const { prototype } of [HTMLAnchorElement, HTMLAreaElement]) {
  for (const part of URL_PARTS.slice(1)) {
    Object.defineProperty(prototype, part, {
      get() { return URL.parse(this.href)?.[part] ?? ''; },
      set(value) {
        const url = URL.parse(this.href);
        if (!url) return;
        url[part] = value;
        this.href = url.href;
      },
      enumerable: true,
      configurable: true,
    });
  }
  prototype.toString = function () { return this.href; };
  defineAttribute(prototype, 'relList', 'rel', (_, element) => (
    member(element, 'relList', () => new DOMTokenList(constructing, element, 'rel'))
  ));
}
Object.defineProperty(HTMLAnchorElement.prototype, 'text', {
  get() { return this.textContent; },
  set(text) { this.textContent = text; },
  configurable: true,
});

defineElement('HTMLBaseElement', 'base', { text: 'target', urls: 'href' });
defineElement('HTMLBodyElement', 'body', { text: 'bgColor text' });
defineElement('HTMLBRElement', 'br');
defineElement('HTMLCanvasElement', 'canvas', { numbers: 'width height' })
  .prototype.getContext = () => null;
defineElement('HTMLDataElement', 'data', { text: 'value' });
defineElement('HTMLDataListElement', 'datalist');
defineElement('HTMLDetailsElement', 'details', { text: 'name', flags: 'open' });
const HTMLDialogElement = defineElement('HTMLDialogElement', 'dialog', { flags: 'open' });
Object.assign(HTMLDialogElement.prototype, {
  returnValue: '',
  show() { this.open = true; },
  showModal() { this.open = true; },
  close(value) {
    if (value !== undefined) this.returnValue = String(value);
    this.open = false;
  },
});
defineElement('HTMLDivElement', 'div', { text: 'align' });
defineElement('HTMLDListElement', 'dl');
defineElement('HTMLEmbedElement', 'embed', { text: 'type width height', urls: 'src' });
defineElement('HTMLFontElement', 'font', { text: 'color face size' });
defineElement('HTMLFrameSetElement', 'frameset');
defineElement('HTMLHeadElement', 'head');
defineElement('HTMLHeadingElement', 'h1 h2 h3 h4 h5 h6', { text: 'align' });
defineElement('HTMLHRElement', 'hr');
defineElement('HTMLHtmlElement', 'html');
const HTMLIFrameElement = defineElement('HTMLIFrameElement', 'iframe frame', {
  text: 'name allow width height loading srcdoc referrerPolicy', flags: 'allowFullscreen',
  urls: 'src',
});
Object.assign(HTMLIFrameElement.prototype, { contentWindow: null, contentDocument: null });
defineElement('HTMLLegendElement', 'legend');
defineElement('HTMLLIElement', 'li', { numbers: 'value' });
defineElement('HTMLMapElement', 'map', { text: 'name' });
defineElement('HTMLMetaElement', 'meta', { text: 'name content httpEquiv media charset' });
defineElement('HTMLModElement', 'del ins', { text: 'dateTime', urls: 'cite' });
defineElement('HTMLObjectElement', 'object', { text: 'type width height name', urls: 'data' });
defineElement('HTMLOListElement', 'ol', { text: 'type', flags: 'reversed', numbers: 'start' });
defineElement('HTMLParagraphElement', 'p', { text: 'align' });
defineElement('HTMLPictureElement', 'picture');
defineElement('HTMLPreElement', 'pre listing xmp');
defineElement('HTMLQuoteElement', 'blockquote q', { urls: 'cite' });
defineElement('HTMLSlotElement', 'slot', { text: 'name' });
defineElement('HTMLSourceElement', 'source', { text: 'srcset sizes type media', urls: 'src' });
defineElement('HTMLSpanElement', 'span');
defineElement('HTMLStyleElement', 'style', { text: 'media type', flags: 'disabled' });
defineElement('HTMLTimeElement', 'time', { text: 'dateTime' });
defineElement('HTMLTitleElement', 'title');
defineElement('HTMLTrackElement', 'track', { text: 'kind label srclang', urls: 'src' });
defineElement('HTMLUListElement', 'ul', { text: 'type' });

const HTMLLinkElement = defineElement('HTMLLinkElement', 'link', {
  text: 'rel media type hreflang as sizes integrity crossOrigin referrerPolicy',
  flags: 'disabled', urls: 'href',
});
defineAttribute(HTMLLinkElement.prototype, 'relList', 'rel', (_, element) => (
  member(element, 'relList', () => new DOMTokenList(constructing, element, 'rel'))
));

const HTMLImageElement = defineElement('HTMLImageElement', 'img', {
  text: 'alt srcset sizes loading decoding name useMap crossOrigin referrerPolicy fetchPriority',
  flags: 'isMap', urls: 'src', numbers: 'width height',
});
Object.defineProperties(HTMLImageElement.prototype, Object.getOwnPropertyDescriptors({
  // Images load after the first scripts, and only those in the document.
  get complete() { return !this.getAttribute('src') || host.imageSize(handleOf(this)) !== null; },
  get currentSrc() { return this.src; },
  get naturalWidth() { return host.imageSize(handleOf(this))?.[0] ?? 0; },
  get naturalHeight() { return host.imageSize(handleOf(this))?.[1] ?? 0; },
  decode() { return Promise.resolve(); },
}));
define('Image', function Image(width, height) {
  const image = document.createElement('img');
  if (width !== undefined) image.width = width;
  if (height !== undefined) image.height = height;
  return image;
});

const HTMLScriptElement = defineElement('HTMLScriptElement', 'script', {
  text: 'type charset integrity crossOrigin referrerPolicy', flags: 'defer async noModule',
  urls: 'src',
});
HTMLScriptElement.supports = (type) => ['classic', 'module', 'importmap'].includes(type);
Object.defineProperty(HTMLScriptElement.prototype, 'text', {
  get() { return this.textContent; },
  set(text) { this.textContent = text; },
  configurable: true,
});

const HTMLTemplateElement = defineElement('HTMLTemplateElement', 'template');
Object.defineProperty(HTMLTemplateElement.prototype, 'content', {
  get() { return wrap(host.templateContent(handleOf(this))); },
  configurable: true,
});

const HTMLMediaElement = defineElement('HTMLMediaElement', '', {
  text: 'preload crossOrigin', flags: 'autoplay controls loop defaultMuted', urls: 'src',
});
Object.assign(HTMLMediaElement.prototype, {
  paused: true, ended: false, muted: false, volume: 1, currentTime: 0, duration: NaN,
  readyState: 0, networkState: 0, playbackRate: 1,
  canPlayType() { return ''; },
  load() {},
  pause() {},
  play() { return Promise.reject(new DOMException('media is not supported', 'NotSupportedError')); },
});
defineElement('HTMLAudioElement', 'audio', {}, HTMLMediaElement);
defineElement('HTMLVideoElement', 'video', {
  numbers: 'width height', flags: 'playsInline', urls: 'poster',
}, HTMLMediaElement);

// Tables.

const defineCollections = (prototype, collections) => {
  for (const [name, selector] of Object.entries(collections)) {
    Object.defineProperty(prototype, name, {
      get() { return wrapAll(host.select(handleOf(this), selector), HTMLCollection); },
      enumerable: true,
      configurable: true,
    });
  }
};
const childrenNamed = (element, ...names) => (
  Object.setPrototypeOf(
    element.children.filter((child) => names.includes(child.localName)), HTMLCollection.prototype,
  )
);

const HTMLTableElement = defineElement('HTMLTableElement', 'table', {
  text: 'align bgColor border cellPadding cellSpacing width',
});
Object.defineProperties(HTMLTableElement.prototype, Object.getOwnPropertyDescriptors({
  get caption() { return childrenNamed(this, 'caption')[0] ?? null; },
  get tHead() { return childrenNamed(this, 'thead')[0] ?? null; },
  get tFoot() { return childrenNamed(this, 'tfoot')[0] ?? null; },
  get tBodies() { return childrenNamed(this, 'tbody'); },
  get rows() {
    const rows = this.children.flatMap((child) => (
      child.localName === 'tr' ? [child] : childrenNamed(child, 'tr')
    ));
    return Object.setPrototypeOf(rows, HTMLCollection.prototype);
  },
}));
const HTMLTableSectionElement = defineElement('HTMLTableSectionElement', 'thead tbody tfoot');
Object.defineProperty(HTMLTableSectionElement.prototype, 'rows', {
  get() { return childrenNamed(this, 'tr'); },
  configurable: true,
});
const HTMLTableRowElement = defineElement('HTMLTableRowElement', 'tr');
Object.defineProperties(HTMLTableRowElement.prototype, Object.getOwnPropertyDescriptors({
  get cells() { return childrenNamed(this, 'td', 'th'); },
  get rowIndex() { return this.closest('table')?.rows.indexOf(this) ?? -1; },
}));
const HTMLTableCellElement = defineElement('HTMLTableCellElement', 'td th', {
  text: 'abbr align headers scope',
});
for (const name of ['colSpan', 'rowSpan']) {
  defineAttribute(HTMLTableCellElement.prototype, name, name.toLowerCase(), (value) => (
    parseInt(value, 10) || 1
  ));
}
defineElement('HTMLTableColElement', 'col colgroup', { numbers: 'span' });
defineElement('HTMLTableCaptionElement', 'caption');

// Forms. The document keeps the state of a control, where the style and the layout
// look for it. What the user does with them is in `forms.js`.

const SubmitEvent = defineEvent('SubmitEvent', Event, { submitter: null });
const HTMLFormElement = defineElement('HTMLFormElement', 'form', {
  text: 'name method target enctype acceptCharset autocomplete rel', flags: 'noValidate',
  urls: 'action',
});
Object.defineProperties(HTMLFormElement.prototype, Object.getOwnPropertyDescriptors({
  get elements() {
    const controls = controlsOf(this).filter((control) => control.type !== 'image');
    return Object.setPrototypeOf(controls, HTMLCollection.prototype);
  },
  get length() { return this.elements.length; },
  checkValidity() { return findInvalid(this).length === 0; },
  reportValidity() { return showInvalid(this); },
  requestSubmit(submitter = null) { submitForm(this, submitter); },
  submit() { sendForm(this, null); },
  reset() {
    if (!fire(this, 'reset', { bubbles: true, cancelable: true })) return;
    for (const control of controlsOf(this)) host.resetControl(handleOf(control));
  },
}));
// Such as `form.user` for the control with this name.
findProperties(HTMLFormElement.prototype, (form, name) => {
  const { elements } = form;
  if (/^\d+$/.test(name)) return elements[name];
  const found = elements.filter((control) => control.id === name || control.name === name);
  if (found.length < 2) return found[0];
  // Radio buttons have one value together.
  Object.defineProperty(found, 'value', {
    get() { return this.find((control) => control.checked)?.value ?? ''; },
    set(value) {
      for (const control of this) if (control.value === String(value)) control.checked = true;
    },
  });
  return found;
});

const defineControl = (name, tags, attributes) => {
  const ControlClass = defineElement(name, tags, attributes);
  Object.defineProperties(ControlClass.prototype, Object.getOwnPropertyDescriptors({
    get form() {
      const id = this.getAttribute('form');
      return id === null ? this.closest('form') : document.getElementById(id);
    },
    get labels() {
      const labels = this.id ? [...document.querySelectorAll(`label[for="${CSS.escape(this.id)}"]`)]
        : [];
      const parent = this.closest('label');
      return parent && !labels.includes(parent) ? [...labels, parent] : labels;
    },
    get validity() { return validityOf(this); },
    get validationMessage() { return messageFor(this); },
    get willValidate() { return isValidated(this); },
    checkValidity() {
      if (validityOf(this).valid) return true;
      fire(this, 'invalid', { cancelable: true });
      return false;
    },
    reportValidity() {
      const isValid = this.checkValidity();
      if (!isValid) moveFocus(this, true);
      return isValid;
    },
    setCustomValidity(message) { customErrors.set(this, String(message)); },
  }));
  return ControlClass;
};

const HTMLButtonElement = defineControl('HTMLButtonElement', 'button', {
  text: 'name value formMethod formTarget', flags: 'disabled', urls: 'formAction',
});
defineAttribute(HTMLButtonElement.prototype, 'type', 'type', (value) => (
  ['button', 'reset'].includes(value) ? value : 'submit'
));
defineControl('HTMLFieldSetElement', 'fieldset', { text: 'name', flags: 'disabled' });
defineControl('HTMLOutputElement', 'output', { text: 'name' });

const HTMLInputElement = defineControl('HTMLInputElement', 'input', {
  text: 'accept alt autocomplete defaultValue list max min name pattern placeholder step',
  flags: 'defaultChecked disabled formNoValidate multiple readOnly required',
  urls: 'src formAction', numbers: 'maxLength minLength size width height',
});
defineAttribute(HTMLInputElement.prototype, 'type', 'type', (value) => (
  value?.toLowerCase() || 'text'
));
/** Types of inputs whose value is always the one of the markup. */
const FIXED_INPUTS = ['button', 'checkbox', 'hidden', 'image', 'radio', 'reset', 'submit'];
Object.defineProperties(HTMLInputElement.prototype, Object.getOwnPropertyDescriptors({
  get value() {
    const { type } = this;
    if (type === 'file') return '';
    if (!FIXED_INPUTS.includes(type)) return host.controlValue(handleOf(this));
    return this.getAttribute('value') ?? (['checkbox', 'radio'].includes(type) ? 'on' : '');
  },
  set value(value) {
    const text = value === null ? '' : String(value);
    const { type } = this;
    if (FIXED_INPUTS.includes(type)) this.setAttribute('value', text);
    else if (type !== 'file') host.setControlValue(handleOf(this), text);
  },
  get valueAsNumber() { return this.value.trim() === '' ? NaN : Number(this.value); },
  set valueAsNumber(value) { this.value = value; },
  get checked() { return host.isChecked(handleOf(this)); },
  set checked(value) {
    if (value && this.type === 'radio' && this.name) {
      for (const other of radioGroup(this)) {
        if (other !== this) host.setChecked(handleOf(other), false);
      }
    }
    host.setChecked(handleOf(this), Boolean(value));
  },
  get files() { return this.type === 'file' ? [] : null; },
}));

const HTMLTextAreaElement = defineControl('HTMLTextAreaElement', 'textarea', {
  text: 'autocomplete name placeholder wrap', flags: 'disabled readOnly required',
  numbers: 'cols rows maxLength minLength',
});
Object.defineProperties(HTMLTextAreaElement.prototype, Object.getOwnPropertyDescriptors({
  get type() { return 'textarea'; },
  get value() { return host.controlValue(handleOf(this)); },
  set value(text) { host.setControlValue(handleOf(this), text === null ? '' : String(text)); },
  get textLength() { return this.value.length; },
  get defaultValue() { return this.textContent; },
  set defaultValue(text) { this.textContent = text ?? ''; },
}));
for (const { prototype } of [HTMLInputElement, HTMLTextAreaElement]) {
  Object.defineProperties(prototype, Object.getOwnPropertyDescriptors({
    get selectionStart() { return host.selection(handleOf(this))?.[0] ?? null; },
    set selectionStart(place) {
      this.setSelectionRange(place, Math.max(place, this.selectionEnd));
    },
    get selectionEnd() { return host.selection(handleOf(this))?.[1] ?? null; },
    set selectionEnd(place) {
      this.setSelectionRange(Math.min(place, this.selectionStart), place);
    },
    get selectionDirection() { return host.selection(handleOf(this))?.[2] ?? null; },
    select() { this.setSelectionRange(0, this.value.length); },
    setSelectionRange(start, end, direction = 'none') {
      const [from, to] = [Number(start) || 0, Number(end) || 0];
      host.setSelection(handleOf(this), Math.min(from, to), to, direction === 'backward');
    },
    setRangeText(text, start = this.selectionStart, end = this.selectionEnd) {
      const { value } = this;
      this.value = value.slice(0, start) + text + value.slice(end);
      this.setSelectionRange(start + String(text).length, start + String(text).length);
    },
  }));
}

const HTMLOptionElement = defineElement('HTMLOptionElement', 'option', {
  flags: 'disabled defaultSelected',
});
Object.defineProperties(HTMLOptionElement.prototype, Object.getOwnPropertyDescriptors({
  get value() { return this.getAttribute('value') ?? this.text; },
  set value(value) { this.setAttribute('value', value); },
  get label() { return this.getAttribute('label') ?? this.text; },
  set label(value) { this.setAttribute('label', value); },
  get text() { return this.textContent.trim().replace(/\s+/g, ' '); },
  set text(text) { this.textContent = text; },
  get index() { return this.closest('select')?.options.indexOf(this) ?? 0; },
  get form() { return this.closest('select')?.form ?? null; },
  get selected() { return host.isChecked(handleOf(this)); },
  set selected(value) {
    const select = this.closest('select');
    if (value && select && !select.multiple) host.selectOption(handleOf(select), handleOf(this));
    else host.setChecked(handleOf(this), Boolean(value));
  },
}));
define('Option', function Option(text = '', value = undefined, _ = false, selected = false) {
  const option = document.createElement('option');
  option.text = text;
  if (value !== undefined) option.value = value;
  if (selected) option.setAttribute('selected', '');
  return option;
});
defineElement('HTMLOptGroupElement', 'optgroup', { text: 'label', flags: 'disabled' });

const HTMLSelectElement = defineControl('HTMLSelectElement', 'select', {
  text: 'name autocomplete', flags: 'disabled multiple required', numbers: 'size',
});
defineCollections(HTMLSelectElement.prototype, { options: 'option' });
Object.defineProperties(HTMLSelectElement.prototype, Object.getOwnPropertyDescriptors({
  get type() { return this.multiple ? 'select-multiple' : 'select-one'; },
  get length() { return this.options.length; },
  get selectedOptions() {
    return wrapAll(host.selectedOptions(handleOf(this)), HTMLCollection);
  },
  get selectedIndex() { return this.options.indexOf(this.selectedOptions[0]); },
  set selectedIndex(index) {
    const option = this.options[index];
    host.selectOption(handleOf(this), option ? handleOf(option) : null);
  },
  get value() { return this.selectedOptions[0]?.value ?? ''; },
  set value(value) {
    this.selectedIndex = this.options.findIndex((option) => option.value === String(value));
  },
  add(option, before = null) {
    this.insertBefore(option, typeof before === 'number' ? this.options[before] ?? null : before);
  },
  item(index) { return this.options[index] ?? null; },
  remove(index) {
    if (index === undefined) Element.prototype.remove.call(this);
    else this.options[index]?.remove();
  },
}));

const HTMLLabelElement = defineElement('HTMLLabelElement', 'label', { text: 'htmlFor' });
Object.defineProperty(HTMLLabelElement.prototype, 'control', {
  get() {
    return this.htmlFor ? document.getElementById(this.htmlFor)
      : this.querySelector('button, input, meter, output, progress, select, textarea');
  },
  configurable: true,
});
defineElement('HTMLMeterElement', 'meter', { numbers: 'value min max' });
defineElement('HTMLProgressElement', 'progress', { numbers: 'value max' });

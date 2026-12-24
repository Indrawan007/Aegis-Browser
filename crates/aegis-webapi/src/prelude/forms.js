// What the user does with forms: the focus, keys, and sending the entries.

// The focus.

/** What the focused control contained when the user came to it. */
let valueBefore = '';
let isEdited = false;

const focusedElement = () => wrap(host.focus());

/** Fire `change` if the user is done with changing a text. */
const finishEdit = (element) => {
  const wasEdited = isEdited && element.value !== valueBefore;
  isEdited = false;
  valueBefore = element.value;
  if (wasEdited) fire(element, 'change', { bubbles: true });
};

/** Give an element the keys, or none. */
const moveFocus = (to, byKeyboard = false) => {
  if (to && !host.isFocusable(handleOf(to))) return;
  const from = focusedElement();
  if (from && from !== to) {
    if (isEdited) finishEdit(from);
    host.setFocus(null, false);
    fire(from, 'blur', { relatedTarget: to, composed: true }, FocusEvent);
    fire(from, 'focusout', { relatedTarget: to, bubbles: true, composed: true }, FocusEvent);
    // A listener can move it as well.
    if (focusedElement()) return;
  }
  if (!to) return;
  host.setFocus(handleOf(to), byKeyboard);
  if (from === to) return;
  valueBefore = to.value;
  isEdited = false;
  fire(to, 'focus', { relatedTarget: from, composed: true }, FocusEvent);
  fire(to, 'focusin', { relatedTarget: from, bubbles: true, composed: true }, FocusEvent);
};

// Groups of controls.

const CONTROLS = 'button, fieldset, input, object, output, select, textarea';
const BUTTONS = ['submit', 'image'];

/** The controls that belong to a form, also those outside of it. */
const controlsOf = (form) => {
  const inside = host.select(handleOf(form), CONTROLS).map(wrap)
    .filter((control) => !control.hasAttribute('form') || control.form === form);
  if (!form.id || !form.isConnected) return inside;
  const others = document.querySelectorAll(`[form="${CSS.escape(form.id)}"]`);
  return [...inside, ...[...others].filter((it) => it.matches(CONTROLS) && !inside.includes(it))];
};

/** The radio buttons of which only one can be on. */
const radioGroup = (radio) => {
  const { form, name } = radio;
  const root = form ?? radio.getRootNode();
  const others = [...root.querySelectorAll('input')].filter((other) => (
    other.type === 'radio' && other.name === name && other.form === form
  ));
  return new Set([radio, ...others]);
};

const tellChange = (element) => {
  fire(element, 'input', { bubbles: true, composed: true });
  fire(element, 'change', { bubbles: true });
};

/** Select an option of a list that shows several. */
const pickOption = (option) => {
  const select = option.closest('select');
  if (!select) return;
  if (select.multiple) option.selected = !option.selected;
  else if (option.selected) return;
  else option.selected = true;
  tellChange(select);
};

/** The user selected an option of a list that shows one. */
const chooseOption = (handle, index) => {
  const select = wrap(handle);
  const option = select.options[index];
  if (!option || option.selected || host.isDisabled(handleOf(option))) return;
  option.selected = true;
  tellChange(select);
};

/** Select the next option in one direction. */
const stepOption = (select, step) => {
  const { options } = select;
  let index = select.selectedIndex + step;
  while (options[index] && host.isDisabled(handleOf(options[index]))) index += step;
  chooseOption(handleOf(select), index);
};

const stepRadio = (radio, step) => {
  const group = [...radioGroup(radio)]
    .sort((a, b) => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1))
    .filter((other) => !host.isDisabled(handleOf(other)));
  const next = group.at((group.indexOf(radio) + step) % group.length);
  if (!next || next === radio) return;
  moveFocus(next, true);
  next.click();
};

// Keys.

const clickByKey = (element) => (
  clickOn(element, createTrusted('click', { ...CLICK, detail: 0 }, PointerEvent))
);

/** Send a form because the user pressed Enter in one of its fields. */
const submitByKey = (form) => {
  if (!form) return;
  const controls = controlsOf(form);
  const button = controls.find((control) => BUTTONS.includes(control.type));
  if (button) {
    clickByKey(button);
    return;
  }
  const texts = controls.filter((control) => (
    control.localName === 'input' && control.type !== 'file' && !FIXED_INPUTS.includes(control.type)
  ));
  if (texts.length <= 1) form.requestSubmit();
};

/** Do what a key is for, unless that is about the text. Returns whether it was. */
const useKey = (element, key) => {
  const { localName, type } = element;
  const isButton = localName === 'button' || localName === 'summary'
    || (localName === 'input' && ['button', 'file', 'image', 'reset', 'submit'].includes(type));
  const isToggle = localName === 'input' && ['checkbox', 'radio'].includes(type);
  const step = { ArrowUp: -1, ArrowLeft: -1, ArrowDown: 1, ArrowRight: 1 }[key];
  if (localName === 'select') {
    if (step) stepOption(element, step);
    else if (key === ' ' || key === 'Enter') host.showChoices(handleOf(element));
    else return false;
    return true;
  }
  if (step && type === 'radio') {
    stepRadio(element, step);
    return true;
  }
  if (key === ' ' && (isButton || isToggle)) {
    clickByKey(element);
    return true;
  }
  if (key !== 'Enter' || localName === 'textarea') return false;
  if (localName === 'input' && !isButton) {
    if (!isToggle) finishEdit(element);
    submitByKey(element.form);
  } else if (isButton || element.matches('a[href], area[href]')) {
    clickByKey(element);
  } else {
    return false;
  }
  return true;
};

/**
 * Tell scripts about a key. Returns whether it is used up, by a script or because
 * the focused element did what the key is for.
 */
const pressKey = (type, key, code, keyCode, isRepeated, [altKey, ctrlKey, metaKey, shiftKey]) => {
  const target = focusedElement() ?? document.body ?? document.documentElement;
  if (!target) return false;
  userTime = performance.now();
  const init = {
    ...CLICK, key, code, keyCode, which: keyCode, repeat: isRepeated, altKey, ctrlKey, metaKey,
    shiftKey,
  };
  if (!fire(target, type, init, KeyboardEvent)) return true;
  if (type !== 'keydown' || ctrlKey || altKey || metaKey) return false;
  const letter = key === 'Enter' ? '\r' : key;
  if ([...letter].length === 1) {
    const charCode = letter.codePointAt(0);
    const press = { ...init, keyCode: charCode, which: charCode, charCode };
    const element = focusedElement() ?? target;
    if (!fire(element, 'keypress', press, KeyboardEvent)) return true;
  }
  const element = focusedElement();
  return element !== null && useKey(element, key);
};

/** The user changes a text. Returns whether a script prevented it. */
const editText = (type, inputType, data) => {
  const element = focusedElement();
  if (!element) return true;
  if (type === 'input') isEdited = true;
  const init = { bubbles: true, cancelable: type === 'beforeinput', composed: true, inputType, data };
  return !fire(element, type, init, InputEvent);
};

// Rules for what the user enters.

/** Control -> the error that a script gave it. */
const customErrors = new WeakMap();

const isValidated = (control) => (
  ['input', 'select', 'textarea', 'button'].includes(control.localName)
  && !['hidden', 'reset', 'button'].includes(control.type)
  && !control.readOnly && !host.isDisabled(handleOf(control))
);

const EMAIL = /^[\w.!#$%&'*+/=?^`{|}~-]+@[a-z\d](?:[a-z\d-]*[a-z\d])?(?:\.[a-z\d](?:[a-z\d-]*[a-z\d])?)*$/i;

const isMissing = (control) => {
  if (!control.hasAttribute('required')) return false;
  if (control.type === 'checkbox') return !control.checked;
  if (control.type === 'radio') return ![...radioGroup(control)].some((radio) => radio.checked);
  return control.value === '';
};

const matchesPattern = (pattern, value) => {
  try {
    return new RegExp(`^(?:${pattern})$`, 'u').test(value);
  } catch {
    return true;
  }
};

const validityOf = (control) => {
  const problems = {
    badInput: false, customError: false, patternMismatch: false, rangeOverflow: false,
    rangeUnderflow: false, stepMismatch: false, tooLong: false, tooShort: false,
    typeMismatch: false, valueMissing: false,
  };
  if (isValidated(control)) {
    const { type, value } = control;
    problems.customError = Boolean(customErrors.get(control));
    problems.valueMissing = isMissing(control);
    if (control.localName === 'input' && value !== '' && !FIXED_INPUTS.includes(type)) {
      const pattern = control.getAttribute('pattern');
      problems.patternMismatch = pattern !== null && !matchesPattern(pattern, value);
      problems.typeMismatch = (type === 'email' && !control.multiple && !EMAIL.test(value))
        || (type === 'url' && !URL.canParse(value));
      if (type === 'number') {
        problems.badInput = Number.isNaN(Number(value));
        problems.rangeUnderflow = control.min !== '' && Number(value) < Number(control.min);
        problems.rangeOverflow = control.max !== '' && Number(value) > Number(control.max);
      }
    }
  }
  return Object.freeze({ ...problems, valid: !Object.values(problems).includes(true) });
};

const messageFor = (control) => {
  const validity = validityOf(control);
  if (validity.valid) return '';
  if (validity.customError) return customErrors.get(control);
  return validity.valueMissing ? 'Please fill out this field.' : 'Please enter a valid value.';
};

/** The controls of a form whose content breaks a rule. Scripts learn about them. */
const findInvalid = (form) => controlsOf(form).filter((control) => (
  isValidated(control) && !control.checkValidity()
));

/** Lead the user to the first control that is not valid. Returns `true` without one. */
const showInvalid = (form) => {
  const [first] = findInvalid(form);
  if (first) moveFocus(first, true);
  return !first;
};

// Sending.

/** The names and values that a form sends. */
const entriesOf = (form, submitter) => controlsOf(form).flatMap((control) => {
  const { localName, name, type } = control;
  if (host.isDisabled(handleOf(control)) || control.closest('datalist')) return [];
  if (['fieldset', 'object', 'output'].includes(localName)) return [];
  if (['button', 'image', 'reset', 'submit'].includes(type) && control !== submitter) return [];
  if (type === 'image') {
    const prefix = name ? `${name}.` : '';
    return [[`${prefix}x`, '0'], [`${prefix}y`, '0']];
  }
  if (!name) return [];
  if (localName === 'select') {
    return [...control.selectedOptions]
      .filter((option) => !host.isDisabled(handleOf(option)))
      .map((option) => [name, option.value]);
  }
  if (['checkbox', 'radio'].includes(type) && !control.checked) return [];
  return [[name, control.value]];
});

class FormData {
  #entries = [];

  constructor(form = undefined, submitter = null) {
    if (form === undefined) return;
    if (!(form instanceof HTMLFormElement)) throw new TypeError('expected a form');
    this.#entries = entriesOf(form, submitter);
    fire(form, 'formdata', { bubbles: true, formData: this }, FormDataEvent);
  }

  static #value(value, fileName) {
    if (!(value instanceof Blob)) return String(value);
    if (value instanceof File && fileName === undefined) return value;
    return new File([value], fileName ?? 'blob', { type: value.type });
  }

  append(name, value, fileName) {
    this.#entries.push([String(name), FormData.#value(value, fileName)]);
  }
  set(name, value, fileName) {
    const entry = [String(name), FormData.#value(value, fileName)];
    const index = this.#entries.findIndex(([other]) => other === entry[0]);
    this.delete(name);
    if (index < 0) this.#entries.push(entry);
    else this.#entries.splice(index, 0, entry);
  }
  get(name) { return this.#entries.find(([other]) => other === String(name))?.[1] ?? null; }
  getAll(name) {
    return this.#entries.filter(([other]) => other === String(name)).map(([, value]) => value);
  }
  has(name) { return this.#entries.some(([other]) => other === String(name)); }
  delete(name) {
    this.#entries = this.#entries.filter(([other]) => other !== String(name));
  }
  forEach(callback, context) {
    for (const [name, value] of this) callback.call(context, value, name, this);
  }
  keys() { return this.#entries.map(([name]) => name).values(); }
  values() { return this.#entries.map(([, value]) => value).values(); }
  entries() { return this.#entries.map((entry) => [...entry]).values(); }
  [Symbol.iterator]() { return this.entries(); }
}
defineClass('FormData', FormData);
const FormDataEvent = defineEvent('FormDataEvent', Event, { formData: null });

class File extends Blob {
  #name;

  constructor(parts, name, options = {}) {
    super(parts, options);
    this.#name = String(name);
    this.lastModified = options.lastModified ?? Date.now();
  }

  get name() { return this.#name; }
}
defineClass('File', File);

const withLineEnds = (text) => text.replace(/\r\n|\r|\n/g, '\r\n');

/** The parts of a body that can hold files, and its type. */
const multipartOf = (entries) => {
  const random = Array.from({ length: 4 }, () => Math.random().toString(36).slice(2, 10));
  const boundary = `----AegisFormBoundary${random.join('')}`;
  const quote = (text) => (
    `"${text.replace(/\r/g, '%0D').replace(/\n/g, '%0A').replace(/"/g, '%22')}"`
  );
  const parts = entries.flatMap(([name, value]) => {
    const start = `--${boundary}\r\nContent-Disposition: form-data; name=${quote(name)}`;
    if (typeof value === 'string') return [`${start}\r\n\r\n${withLineEnds(value)}\r\n`];
    const type = value.type || 'application/octet-stream';
    const file = `; filename=${quote(value.name)}\r\nContent-Type: ${type}\r\n\r\n`;
    return [start + file, value, '\r\n'];
  });
  return [[...parts, `--${boundary}--\r\n`], `multipart/form-data; boundary=${boundary}`];
};

const multipartBody = (entries) => {
  const [parts, type] = multipartOf(entries);
  return [bytesOfBlob(new Blob(parts)), type];
};

/** Go where a form leads, with what is in it. */
const sendForm = (form, submitter) => {
  if (!form.isConnected) return;
  const attribute = (name) => (
    submitter?.getAttribute(`form${name}`) ?? form.getAttribute(name) ?? ''
  );
  const target = attribute('target') || defaultTarget();
  const url = URL.parse(attribute('action').trim() || pageUrl.href, pageUrl.href);
  const method = attribute('method').toLowerCase();
  if (method === 'dialog') {
    form.closest('dialog')?.close(submitter?.value);
    return;
  }
  // There are no files to choose, so all values are texts.
  const entries = [...new FormData(form, submitter)]
    .map(([name, value]) => [name, typeof value === 'string' ? withLineEnds(value) : value.name]);
  if (!url) return;
  if (method !== 'post' || !url.protocol.startsWith('http')) {
    if (url.protocol.startsWith('http')) url.search = String(new URLSearchParams(entries));
    openTarget(url, target);
    return;
  }
  const encoding = attribute('enctype').toLowerCase();
  if (encoding === 'multipart/form-data') {
    const [parts, type] = multipartOf(entries);
    host.submit(url.href, type, parts.join(''));
  } else if (encoding === 'text/plain') {
    const lines = entries.map(([name, value]) => `${name}=${value}\r\n`);
    host.submit(url.href, encoding, lines.join(''));
  } else {
    const type = 'application/x-www-form-urlencoded';
    host.submit(url.href, type, String(new URLSearchParams(entries)));
  }
};

/** Check a form, ask scripts about it, and send it. */
const submitForm = (form, submitter) => {
  if (!form.isConnected) return;
  const isChecked = !form.noValidate && !submitter?.hasAttribute('formnovalidate');
  if (isChecked && !showInvalid(form)) return;
  if (fire(form, 'submit', { bubbles: true, cancelable: true, submitter }, SubmitEvent)) {
    sendForm(form, submitter);
  }
};


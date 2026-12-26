// What a page may only do if the user agrees: finding out where the user is, using
// the camera, and so on. The user decides per origin (see the site panel); without a
// grant the answer is no, at once and in the way that pages expect, and the browser
// window tells the user what the page asked for. With a grant there is still no
// device behind it, so the page learns "unavailable" instead of "denied".

const mustBeNew = (key) => {
  if (key !== constructing) throw new TypeError('Illegal constructor');
};

/** Whether the user granted these permissions to this origin. */
const allowed = (...names) => names.every((name) => host.decide(name));

/** Refuse what needs these permissions, with a promise. Permissions the
 *  user already granted are not reported as refused. */
const refuse = async (message, ...names) => {
  for (const name of names) {
    if (!host.decide(name)) host.refuse(name);
  }
  throw new DOMException(message, 'NotAllowedError');
};

/** Granted, but this browser has no device for it: unavailable, not denied. */
const unavailable = (message) => new DOMException(message, 'NotFoundError');

const POSITION_ERRORS = { PERMISSION_DENIED: 1, POSITION_UNAVAILABLE: 2, TIMEOUT: 3 };

class GeolocationPositionError {
  #code;
  constructor(key, code = POSITION_ERRORS.PERMISSION_DENIED) {
    mustBeNew(key);
    this.#code = code;
  }
  get code() { return this.#code; }
  get message() { return 'the page may not know where the user is'; }
}
Object.assign(GeolocationPositionError, POSITION_ERRORS);
Object.assign(GeolocationPositionError.prototype, POSITION_ERRORS);
defineClass('GeolocationPositionError', GeolocationPositionError);

const refusePosition = (success, error) => {
  if (typeof success !== 'function') throw new TypeError('the callback is not a function');
  const granted = allowed('geolocation');
  if (!granted) host.refuse('geolocation');
  if (typeof error === 'function') {
    const code = granted ? POSITION_ERRORS.POSITION_UNAVAILABLE : POSITION_ERRORS.PERMISSION_DENIED;
    setTimeout(() => error(new GeolocationPositionError(constructing, code)));
  }
};

class Geolocation {
  #watches = 0;

  constructor(key) { mustBeNew(key); }
  getCurrentPosition(success, error) { refusePosition(success, error); }
  watchPosition(success, error) {
    refusePosition(success, error);
    this.#watches += 1;
    return this.#watches;
  }
  clearWatch() {}
}
defineClass('Geolocation', Geolocation);

class MediaDevices extends EventTarget {
  constructor(key) {
    mustBeNew(key);
    super();
  }
  async getUserMedia(constraints) {
    const names = [constraints?.audio && 'microphone', constraints?.video && 'camera'];
    if (!names.some(Boolean)) throw new TypeError('neither audio nor video is wanted');
    const wanted = names.filter(Boolean);
    if (!allowed(...wanted)) {
      return refuse('the page may not use the camera or the microphone', ...wanted);
    }
    throw unavailable('no camera or microphone is available in this browser');
  }
  async getDisplayMedia() { return refuse('the page may not see the screen'); }
  async enumerateDevices() { return []; }
  getSupportedConstraints() { return {}; }
}
defineHandlers(MediaDevices.prototype, 'devicechange');
defineClass('MediaDevices', MediaDevices);

class Clipboard extends EventTarget {
  constructor(key) {
    mustBeNew(key);
    super();
  }
  async read() {
    if (allowed('clipboard-read')) throw unavailable('the clipboard is not available in this browser');
    return refuse('the page may not read the clipboard', 'clipboard-read');
  }
  async readText() { return this.read(); }
  async write() {
    if (allowed('clipboard-write')) throw unavailable('the clipboard is not available in this browser');
    return refuse('the page may not change the clipboard', 'clipboard-write');
  }
  async writeText() { return this.write(); }
}
defineClass('Clipboard', Clipboard);

const PERMISSIONS = [
  'camera', 'clipboard-read', 'clipboard-write', 'geolocation', 'microphone', 'midi',
  'notifications', 'persistent-storage', 'push', 'screen-wake-lock', 'storage-access',
];

class PermissionStatus extends EventTarget {
  #name;

  constructor(key, name) {
    mustBeNew(key);
    super();
    this.#name = name;
  }
  get name() { return this.#name; }
  get state() { return allowed(this.#name) ? 'granted' : 'denied'; }
}
defineHandlers(PermissionStatus.prototype, 'change');
defineClass('PermissionStatus', PermissionStatus);

class Permissions {
  constructor(key) { mustBeNew(key); }
  async query(descriptor) {
    const name = String(descriptor?.name);
    if (!PERMISSIONS.includes(name)) throw new TypeError(`there is no permission "${name}"`);
    return new PermissionStatus(constructing, name);
  }
}
defineClass('Permissions', Permissions);

class Notification extends EventTarget {
  #title;
  #options;

  constructor(title, options = {}) {
    if (title === undefined) throw new TypeError('a notification needs a title');
    super();
    this.#title = String(title);
    this.#options = options ?? {};
    if (!allowed('notifications')) host.refuse('notifications');
    setTimeout(() => fire(this, 'error'));
  }
  static get permission() { return allowed('notifications') ? 'granted' : 'denied'; }
  static get maxActions() { return 0; }
  static async requestPermission(callback) {
    const state = allowed('notifications') ? 'granted' : 'denied';
    if (state === 'denied') host.refuse('notifications');
    if (typeof callback === 'function') callback(state);
    return state;
  }
  get title() { return this.#title; }
  get body() { return String(this.#options.body ?? ''); }
  get icon() { return String(this.#options.icon ?? ''); }
  get tag() { return String(this.#options.tag ?? ''); }
  get data() { return this.#options.data ?? null; }
  close() {}
}
defineHandlers(Notification.prototype, 'click close error show');
defineClass('Notification', Notification);

const devices = {
  geolocation: new Geolocation(constructing),
  permissions: new Permissions(constructing),
};
/** Only for pages that nobody could change on their way. */
const secureDevices = {
  clipboard: new Clipboard(constructing),
  mediaDevices: new MediaDevices(constructing),
};
Object.defineProperties(Navigator.prototype, Object.getOwnPropertyDescriptors({
  get geolocation() { return devices.geolocation; },
  get permissions() { return devices.permissions; },
  get clipboard() { return isTrustworthy() ? secureDevices.clipboard : undefined; },
  get mediaDevices() { return isTrustworthy() ? secureDevices.mediaDevices : undefined; },
}));

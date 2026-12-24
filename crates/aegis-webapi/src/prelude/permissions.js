// What a page may only do if the user agrees: finding out where the user is, using
// the camera, and so on. This browser can do none of it, so it always says no, at once
// and in the way that pages expect. The user learns what the page asked for.

const mustBeNew = (key) => {
  if (key !== constructing) throw new TypeError('Illegal constructor');
};

/** Refuse what needs these permissions, with a promise. */
const refuse = async (message, ...names) => {
  for (const name of names) host.refuse(name);
  throw new DOMException(message, 'NotAllowedError');
};

const POSITION_ERRORS = { PERMISSION_DENIED: 1, POSITION_UNAVAILABLE: 2, TIMEOUT: 3 };

class GeolocationPositionError {
  constructor(key) { mustBeNew(key); }
  get code() { return POSITION_ERRORS.PERMISSION_DENIED; }
  get message() { return 'the page may not know where the user is'; }
}
Object.assign(GeolocationPositionError, POSITION_ERRORS);
Object.assign(GeolocationPositionError.prototype, POSITION_ERRORS);
defineClass('GeolocationPositionError', GeolocationPositionError);

const refusePosition = (success, error) => {
  if (typeof success !== 'function') throw new TypeError('the callback is not a function');
  host.refuse('geolocation');
  if (typeof error === 'function') {
    setTimeout(() => error(new GeolocationPositionError(constructing)));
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
    return refuse('the page may not use the camera or the microphone', ...names.filter(Boolean));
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
  async read() { return refuse('the page may not read the clipboard', 'clipboard-read'); }
  async readText() { return this.read(); }
  async write() { return refuse('the page may not change the clipboard', 'clipboard-write'); }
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
  get state() { return 'denied'; }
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
    host.refuse('notifications');
    setTimeout(() => fire(this, 'error'));
  }
  static get permission() { return 'denied'; }
  static get maxActions() { return 0; }
  static async requestPermission(callback) {
    host.refuse('notifications');
    if (typeof callback === 'function') callback('denied');
    return 'denied';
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

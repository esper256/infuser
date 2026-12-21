// Per-game, per-player device settings. Keep the limits in sync with
// sdk_contract::device_settings. This module never lists storage keys: one
// namespace is one localStorage entry, and platform fields stay out of all().
export const LIMITS = Object.freeze({
  maxBytes: 8192,
  maxKeys: 32,
  maxKeyLength: 64,
});

export class DeviceSettingsError extends Error {
  constructor(message, code) {
    super(message);
    this.name = 'DeviceSettingsError';
    this.code = code;
  }
}

const RESERVED_KEYS = new Set(['__proto__', 'constructor', 'prototype']);

export function validAppId(app) {
  return typeof app === 'string'
    && app.length >= 1
    && app.length <= 48
    && /^[a-z][a-z0-9-]*$/.test(app)
    && !app.endsWith('-');
}

export function validProfile(profile) {
  return profile === 'guest' || (typeof profile === 'string' && /^[a-f0-9]{64}$/.test(profile));
}

export function storageKey(app, profile) {
  if (!validAppId(app) || !validProfile(profile)) {
    throw new DeviceSettingsError(
      'Device settings were opened for an unknown game or player.',
      'device_unavailable',
    );
  }
  return `infuser.device.v1.${app}.${profile}`;
}

export function memoryStorage() {
  const items = new Map();
  return {
    getItem(key) { return items.has(key) ? items.get(key) : null; },
    setItem(key, value) { items.set(String(key), String(value)); },
    removeItem(key) { items.delete(key); },
  };
}

function fail(message, code) {
  throw new DeviceSettingsError(message, code);
}

export function validKey(key) {
  if (typeof key !== 'string' || key.length === 0) {
    fail('Device setting names must be non-empty text.', 'device_key');
  }
  if (key.length > LIMITS.maxKeyLength) {
    fail(`Device setting names can be at most ${LIMITS.maxKeyLength} characters.`, 'device_key');
  }
  if (/[\u0000-\u001f\u007f]/.test(key) || RESERVED_KEYS.has(key) || key.startsWith('infuser.')) {
    fail('That device setting name is reserved.', 'device_key');
  }
  return key;
}

function sameJson(left, right) {
  if (left === right) return true;
  if (typeof left !== 'object' || typeof right !== 'object' || left === null || right === null) return false;
  if (Array.isArray(left) !== Array.isArray(right)) return false;
  if (Array.isArray(left)) {
    return left.length === right.length && left.every((item, index) => sameJson(item, right[index]));
  }
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  return leftKeys.length === rightKeys.length
    && leftKeys.every(key => Object.hasOwn(right, key) && sameJson(left[key], right[key]));
}

export function jsonValue(value) {
  if (value === undefined || typeof value === 'function' || typeof value === 'symbol' || typeof value === 'bigint') {
    fail('Device settings must be JSON values.', 'device_value');
  }
  let encoded;
  try { encoded = JSON.stringify(value); }
  catch { fail('Device settings must be JSON values.', 'device_value'); }
  if (encoded === undefined) fail('Device settings must be JSON values.', 'device_value');
  const parsed = JSON.parse(encoded);
  if (!sameJson(value, parsed)) fail('Device settings must be JSON values.', 'device_value');
  return parsed;
}

function byteLength(settings) {
  return new TextEncoder().encode(JSON.stringify(settings)).length;
}

function copySettings(settings) {
  const copy = Object.create(null);
  for (const [key, value] of Object.entries(settings)) copy[key] = value;
  return copy;
}

function readSettings(value) {
  const settings = Object.create(null);
  if (!value || typeof value !== 'object' || Array.isArray(value)) return settings;
  for (const [key, entry] of Object.entries(value)) {
    try { settings[validKey(key)] = jsonValue(entry); }
    catch { /* Drop a corrupt entry. The next write stores the cleaned map. */ }
  }
  return settings;
}

// A separate platform field keeps these settings out of game keys and quotas.
function environment(value) {
  const {muted, gain, textScale} = value ?? {};
  if (typeof muted !== 'boolean' || !Number.isFinite(gain) || gain < 0 || gain > 1 ||
      !Number.isFinite(textScale) || textScale < 0.5 || textScale > 3) return null;
  return {muted,gain,textScale};
}

function readBlob(raw) {
  const empty = {settings: Object.create(null), resolution: null};
  if (!raw) return empty;
  try {
    const parsed = JSON.parse(raw);
    const resolution = parsed?.platform?.resolution;
    return {
      settings: readSettings(parsed?.settings),
      environment: environment(parsed?.platform?.environment),
      resolution: resolution === 'hd' || resolution === 'max' ? resolution : null,
    };
  } catch {
    return empty;
  }
}

export function createDeviceStore(storage, {app, profile, persisted}) {
  const key = storageKey(app, profile);
  let durable = persisted === true;
  let state = {settings: Object.create(null), resolution: null};

  // Re-read on every operation. A cached blob would let a second tab, or the
  // HD/MAX toggle, overwrite keys it never saw.
  function load() {
    let raw = null;
    try { raw = storage.getItem(key); }
    catch {
      durable = false;
      return state;
    }
    state = readBlob(raw);
    return state;
  }
  load();

  function commit(next) {
    const payload = {v: 1, settings: next.settings};
    if (next.resolution || next.environment) {
      payload.platform = {resolution: next.resolution ?? undefined, environment: next.environment ?? undefined};
    }
    try { storage.setItem(key, JSON.stringify(payload)); }
    catch {
      durable = false;
      fail('Device settings could not be saved in this browser.', 'device_unavailable');
    }
    state = next;
  }

  return {
    get persisted() { return durable; },
    get(name) {
      validKey(name);
      const current = load();
      return Object.hasOwn(current.settings, name) ? current.settings[name] : null;
    },
    set(name, value) {
      validKey(name);
      const parsed = jsonValue(value);
      const current = load();
      const settings = copySettings(current.settings);
      if (!Object.hasOwn(settings, name) && Object.keys(settings).length >= LIMITS.maxKeys) {
        fail(`This game can store at most ${LIMITS.maxKeys} device settings.`, 'device_quota');
      }
      settings[name] = parsed;
      if (byteLength(settings) > LIMITS.maxBytes) {
        fail(`Device settings are limited to ${LIMITS.maxBytes} bytes for this game on this device.`, 'device_quota');
      }
      commit({...current, settings});
      return {persisted: durable};
    },
    remove(name) {
      validKey(name);
      const current = load();
      if (Object.hasOwn(current.settings, name)) {
        const settings = copySettings(current.settings);
        delete settings[name];
        commit({...current, settings});
      }
      return {persisted: durable};
    },
    all() {
      return JSON.parse(JSON.stringify(load().settings));
    },
    environment() { return environment(load().environment); },
    setEnvironment(value) {
      const next = environment(value);
      if (!next) fail('Invalid audio or text settings.', 'device_value');
      commit({...load(), environment: next});
      return {persisted: durable};
    },
    resolution() {
      return load().resolution;
    },
    setResolution(mode) {
      if (mode !== 'hd' && mode !== 'max') fail('Resolution must be HD or MAX.', 'device_value');
      const current = load();
      commit({...current, resolution: mode});
      return {persisted: durable};
    },
  };
}

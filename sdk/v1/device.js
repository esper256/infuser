// Game-side device settings. Inside the player this posts to the parent on
// this origin; the parent forwards to the Library relay. Outside the player
// the same calls use page memory and report that nothing was persisted.
import {DeviceSettingsError, LIMITS, createDeviceStore, jsonValue, memoryStorage, validKey} from './device-store.js';

export {DeviceSettingsError, LIMITS};

function memoryTransport() {
  const store = createDeviceStore(memoryStorage(), {app: 'local', profile: 'guest', persisted: false});
  return async (op, fields) => {
    if (op === 'environment-get') return {value:store.environment(), persisted:false};
    if (op === 'environment-set') return store.setEnvironment(fields.value);
    if (op === 'get') return {value: store.get(fields.key), persisted: false};
    if (op === 'set') return store.set(fields.key, fields.value);
    if (op === 'remove') return store.remove(fields.key);
    if (op === 'all') return {value: store.all(), persisted: false};
    if (op === 'persisted') return {persisted: false};
    throw new DeviceSettingsError('Unknown device settings request.', 'device_unavailable');
  };
}

export function createPostMessageTransport(host, timeoutMs = 5000) {
  const pending = new Map();
  const prefix = host.crypto?.randomUUID?.() || Math.random().toString(36).slice(2);
  let nextId = 0;
  host.addEventListener('message', event => {
    if (event.origin !== host.location.origin || event.source !== host.parent) return;
    const data = event.data;
    if (!data || data.type !== 'infuser-device-result' || typeof data.id !== 'string') return;
    const waiter = pending.get(data.id);
    if (!waiter) return;
    pending.delete(data.id);
    clearTimeout(waiter.timer);
    if (data.ok === true) waiter.resolve({value: data.value ?? null, persisted: data.persisted === true});
    else waiter.reject(new DeviceSettingsError(
      typeof data.error?.message === 'string' ? data.error.message : 'Device settings failed.',
      typeof data.error?.code === 'string' ? data.error.code : 'device_unavailable',
    ));
  });
  return (op, fields) => new Promise((resolve, reject) => {
    const id = `${prefix}-${++nextId}`;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new DeviceSettingsError('Device settings are unavailable in this player.', 'device_unavailable'));
    }, timeoutMs);
    pending.set(id, {resolve, reject, timer});
    const message = {type: 'infuser-device', id, op};
    if (fields.key !== undefined) message.key = fields.key;
    if (fields.value !== undefined) message.value = fields.value;
    try { host.parent.postMessage(message, host.location.origin); }
    catch {
      clearTimeout(timer);
      pending.delete(id);
      reject(new DeviceSettingsError('Device settings must be JSON values.', 'device_value'));
    }
  });
}

// A cross-origin parent throws on location access, and a same-origin parent that
// is not the player never answers. Both would drop or ignore the post, so use
// memory immediately instead of waiting out the timeout.
export function embeddedTransport(host) {
  try {
    const player = host?.parent && host.parent !== host && host.parent.location.origin === host.location.origin
      && typeof host.parent.infuserHdCap === 'function';
    if (player) return createPostMessageTransport(host);
  } catch { /* Cross-origin parent. */ }
  return memoryTransport();
}

function browserTransport() {
  if (typeof window === 'undefined') return memoryTransport();
  return embeddedTransport(window);
}

export function createDeviceApi(transport) {
  async function request(op, fields = {}) {
    if (op === 'get' || op === 'set' || op === 'remove') validKey(fields.key);
    if (op === 'set') fields = {key: fields.key, value: jsonValue(fields.value)};
    return transport(op, fields);
  }
  return {
    limits: LIMITS,
    get: key => request('get', {key}).then(result => result.value),
    set: (key, value) => request('set', {key, value}).then(result => ({persisted: result.persisted === true})),
    remove: key => request('remove', {key}).then(result => ({persisted: result.persisted === true})),
    all: () => request('all').then(result => result.value && typeof result.value === 'object' ? result.value : {}),
    persisted: () => request('persisted').then(result => result.persisted === true),
  };
}

const transport = browserTransport();
export const device = createDeviceApi(transport);
export const environmentStore = {
  read: () => transport('environment-get', {}),
  write: value => transport('environment-set', {value})
};

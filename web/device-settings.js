// Library-origin relay. The app and profile come from the URL the player
// opened, never from a game message. Only that one storage entry is touched.
import {DeviceSettingsError, createDeviceStore, memoryStorage, validAppId, validProfile} from '/assets/device-store.js';

const params = new URLSearchParams(location.hash.slice(1));
const app = params.get('app') || '';
const profile = params.get('profile') || '';
const parentOrigin = params.get('parent') || '';
const opened = validAppId(app) && validProfile(profile);
const queue = [];
let ready = false;
let store = null;

function parentOriginOk(origin) {
  let url;
  try { url = new URL(origin); }
  catch { return false; }
  return url.origin === origin
    && url.protocol === location.protocol
    && url.port === location.port
    && url.hostname !== location.hostname
    && url.hostname.endsWith('.' + location.hostname);
}

async function storageAvailable() {
  if (typeof document.hasStorageAccess === 'function') {
    try {
      if (await document.hasStorageAccess() === false) return false;
    } catch { return false; }
  }
  try {
    const probe = 'infuser.device.probe';
    localStorage.setItem(probe, '1');
    const ok = localStorage.getItem(probe) === '1';
    localStorage.removeItem(probe);
    return ok;
  } catch { return false; }
}

function reply(event, body) {
  event.source.postMessage({type: 'infuser-device-result', id: event.data.id, ...body}, event.origin);
}

function handle(event) {
  if (event.source !== parent || !parentOriginOk(event.origin)) return;
  const data = event.data;
  if (!data || data.type !== 'infuser-device' || typeof data.id !== 'string' || data.id.length < 1 || data.id.length > 64) return;
  if (!store) {
    reply(event, {ok: false, error: {message: 'Device settings are unavailable in this player.', code: 'device_unavailable'}});
    return;
  }
  try {
    if (data.op === 'get') reply(event, {ok: true, value: store.get(data.key), persisted: store.persisted});
    else if (data.op === 'set') reply(event, {ok: true, persisted: store.set(data.key, data.value).persisted});
    else if (data.op === 'remove') reply(event, {ok: true, persisted: store.remove(data.key).persisted});
    else if (data.op === 'all') reply(event, {ok: true, value: store.all(), persisted: store.persisted});
    else if (data.op === 'persisted') reply(event, {ok: true, persisted: store.persisted});
    else if (data.op === 'environment-get') reply(event, {ok:true, value:store.environment(), persisted:store.persisted});
    else if (data.op === 'environment-set') reply(event, {ok:true, persisted:store.setEnvironment(data.value).persisted});
    else if (data.op === 'resolution-set') reply(event, {ok: true, persisted: store.setResolution(data.value).persisted});
    else reply(event, {ok: false, error: {message: 'Unknown device settings request.', code: 'device_unavailable'}});
  } catch (error) {
    const known = error instanceof DeviceSettingsError;
    reply(event, {ok: false, error: {
      message: known ? error.message : 'Device settings failed.',
      code: known ? error.code : 'device_unavailable',
    }});
  }
}

async function boot() {
  if (parent === window) return;
  if (opened) {
    const persisted = await storageAvailable();
    try { store = createDeviceStore(persisted ? localStorage : memoryStorage(), {app, profile, persisted}); }
    catch { store = null; }
  }
  ready = true;
  if (parentOriginOk(parentOrigin)) {
    parent.postMessage({
      type: 'infuser-device-ready',
      persisted: store?.persisted === true,
      resolution: store?.resolution() ?? null,
    }, parentOrigin);
  }
  for (const event of queue.splice(0)) handle(event);
}

window.addEventListener('message', event => {
  if (!ready) {
    if (queue.length < 32) queue.push(event);
    return;
  }
  handle(event);
});
void boot();

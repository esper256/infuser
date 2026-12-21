import test from 'node:test';
import assert from 'node:assert/strict';
import {createDeviceApi, createPostMessageTransport, device, embeddedTransport} from '../sdk/v1/device.js';
import {createDeviceStore, memoryStorage, storageKey} from '../sdk/v1/device-store.js';

const profile = 'ab'.repeat(32);
const open = {app: 'pond', profile: 'guest', persisted: true};

test('one namespace cannot read or write another game or profile', () => {
  const backend = memoryStorage();
  const guest = createDeviceStore(backend, open);
  const member = createDeviceStore(backend, {app: 'pond', profile, persisted: true});
  const other = createDeviceStore(backend, {app: 'river', profile: 'guest', persisted: true});
  guest.set('secret', 'guest-only');
  member.set('secret', 'profile');
  other.set('secret', 'river');
  assert.equal(guest.get('secret'), 'guest-only');
  assert.equal(member.get('secret'), 'profile');
  assert.equal(other.get('secret'), 'river');
  assert.equal(guest.all().secret, 'guest-only');
  assert.notEqual(backend.getItem(storageKey('pond', 'guest')), backend.getItem(storageKey('pond', profile)));
  assert.throws(() => storageKey('Pond', 'guest'), error => error.code === 'device_unavailable');
  assert.throws(() => storageKey('a-', 'guest'), error => error.code === 'device_unavailable');
  assert.throws(() => storageKey('pond', 'Guest'), error => error.code === 'device_unavailable');
  assert.throws(() => storageKey('pond', 'guest-launch'), error => error.code === 'device_unavailable');
});

test('JSON values round-trip, and non-JSON or reserved names are rejected', () => {
  const store = createDeviceStore(memoryStorage(), open);
  const value = {level: 1, flags: [true, false, null]};
  store.set('cfg', value);
  value.level = 9;
  assert.equal(store.get('cfg').level, 1);
  const snapshot = store.all();
  snapshot.cfg.level = 3;
  assert.deepEqual(store.get('cfg'), {level: 1, flags: [true, false, null]});
  store.set('price', '€'.repeat(20));
  assert.equal(store.get('price'), '€'.repeat(20));
  for (const bad of [undefined, () => {}, Symbol('x'), 1n, NaN, Infinity, {gone: undefined}, [undefined]]) {
    assert.throws(() => store.set('cfg', bad), error => error.code === 'device_value');
  }
  assert.equal(store.get('cfg').level, 1);
  const circular = {};
  circular.self = circular;
  assert.throws(() => store.set('cfg', circular), error => error.code === 'device_value');
  for (const name of ['', 'k'.repeat(65), 'infuser.hd', '__proto__', 'a\nb']) {
    assert.throws(() => store.set(name, 1), error => error.code === 'device_key');
  }
  store.set('k'.repeat(64), 1);
  assert.equal(store.get('k'.repeat(64)), 1);
  assert.equal(store.get('missing'), null);
  assert.deepEqual(store.remove('missing'), {persisted: true});
});

test('the cap rejects the overflowing write and keeps the previous values', () => {
  const store = createDeviceStore(memoryStorage(), open);
  store.set('keep', 'x');
  assert.throws(() => store.set('keep', 'y'.repeat(9000)), error => error.code === 'device_quota' && error.message.includes('8192'));
  assert.equal(store.get('keep'), 'x');
  assert.throws(() => store.set('wide', '€'.repeat(3000)), error => error.code === 'device_quota');
  store.remove('keep');
  for (let i = 0; i < 32; i++) store.set('k' + i, i);
  assert.throws(() => store.set('overflow', 1), error => error.code === 'device_quota' && error.message.includes('32'));
  store.set('k0', 'replaced');
  store.remove('k1');
  store.set('fresh', true);
  assert.equal(store.get('fresh'), true);
  assert.equal(store.get('k1'), null);
});

test('platform preferences survive resolution and game writes without consuming game quota', () => {
  const storage = memoryStorage();
  const a = createDeviceStore(storage, open);
  const b = createDeviceStore(storage, open);
  const prefs = {muted:true,gain:0.25,textScale:1.35};
  assert.deepEqual(a.setEnvironment({...prefs, extra:'ignored'}), {persisted:true});
  b.setResolution('hd');
  for (let i = 0; i < 32; i++) b.set('k' + i, i);
  assert.throws(() => a.setEnvironment({...prefs, gain:2}), e => e.code === 'device_value');
  assert.throws(() => a.set('infuser.environment.v1',prefs), e => e.code === 'device_key');
  assert.deepEqual(a.environment(), prefs);
  assert.equal(a.resolution(), 'hd');
  assert.equal(Object.keys(a.all()).length, 32);
  assert.equal(createDeviceStore(storage,{...open,profile}).environment(),null);
});

test('platform resolution stays out of the game map and out of its quota', () => {
  const store = createDeviceStore(memoryStorage(), open);
  assert.equal(store.resolution(), null);
  assert.deepEqual(store.setResolution('max'), {persisted: true});
  for (let i = 0; i < 32; i++) store.set('k' + i, 1);
  assert.equal(store.resolution(), 'max');
  assert.equal(Object.hasOwn(store.all(), 'resolution'), false);
  assert.equal(store.get('platform'), null);
  assert.throws(() => store.setResolution('ultra'), error => error.code === 'device_value');
  assert.equal(store.resolution(), 'max');
});

test('a corrupt entry is ignored until the next write, and blocked storage does not pretend to persist', () => {
  const backend = memoryStorage();
  backend.setItem(storageKey('pond', 'guest'), '{');
  backend.setItem('infuser.device.v1.river.guest', '{"v":1,"settings":{"secret":1}}');
  const store = createDeviceStore(backend, open);
  assert.deepEqual(store.all(), {});
  store.set('ok', 1);
  assert.equal(JSON.parse(backend.getItem(storageKey('pond', 'guest'))).settings.ok, 1);
  assert.equal(backend.getItem('infuser.device.v1.river.guest'), '{"v":1,"settings":{"secret":1}}');
  const blocked = {
    getItem() { throw new Error('blocked'); },
    setItem() { throw new Error('blocked'); },
    removeItem() {},
  };
  const fallback = createDeviceStore(blocked, open);
  assert.equal(fallback.persisted, false);
  assert.deepEqual(fallback.all(), {});
  assert.throws(() => fallback.set('a', 1), error => error.code === 'device_unavailable');
  const memory = createDeviceStore(memoryStorage(), {...open, persisted: false});
  assert.deepEqual(memory.set('a', 1), {persisted: false});
  assert.equal(memory.get('a'), 1);
});

test('the game message carries the operation only, and a foreign reply cannot satisfy it', async () => {
  const listeners = [];
  const sent = [];
  const parent = {postMessage(data, origin) { sent.push({data, origin}); }};
  const host = {
    parent,
    location: {origin: 'https://build-a.library.test'},
    addEventListener(_type, fn) { listeners.push(fn); },
  };
  const emit = event => { for (const fn of listeners) fn(event); };
  const transport = createPostMessageTransport(host, 40);
  const pending = transport('set', {key: 'graphics', value: 'low'});
  assert.deepEqual(Object.keys(sent[0].data).sort(), ['id', 'key', 'op', 'type', 'value']);
  assert.equal(sent[0].data.app, undefined);
  assert.equal(sent[0].data.profile, undefined);
  assert.equal(sent[0].origin, host.location.origin);
  const reply = (origin, source, data) => emit({origin, source, data: {type: 'infuser-device-result', id: sent.at(-1).data.id, ...data}});
  reply('https://evil.test', parent, {ok: true, value: 'no', persisted: true});
  reply(host.location.origin, {}, {ok: true, value: 'no', persisted: true});
  reply(host.location.origin, parent, {ok: true, value: null, persisted: true});
  assert.deepEqual(await pending, {value: null, persisted: true});
  const denied = transport('get', {key: 'graphics'});
  reply(host.location.origin, parent, {ok: false, error: {message: 'Device settings are limited to 8192 bytes for this game on this device.', code: 'device_quota'}});
  await assert.rejects(denied, error => error.name === 'DeviceSettingsError' && error.code === 'device_quota' && error.message.includes('8192'));
  await assert.rejects(transport('all', {}), error => error.code === 'device_unavailable');
});

test('the client enforces names and JSON before asking the player', async () => {
  let calls = 0;
  const api = createDeviceApi(async () => { calls += 1; return {value: {ok: true}, persisted: true}; });
  await assert.rejects(api.set('', 1), error => error.code === 'device_key');
  await assert.rejects(api.set('graphics', undefined), error => error.code === 'device_value');
  assert.equal(calls, 0);
  assert.deepEqual(await api.set('graphics', {ok: true}), {persisted: true});
  assert.deepEqual(await api.get('graphics'), {ok: true});
  assert.equal(calls, 2);
  assert.equal(api.limits.maxBytes, 8192);
  assert.equal(api.limits.maxKeys, 32);
  assert.equal(api.limits.maxKeyLength, 64);
});

test('a second tab re-reads storage and does not wipe the other tab or the resolution', () => {
  const backend = memoryStorage();
  const left = createDeviceStore(backend, open);
  const right = createDeviceStore(backend, open);
  left.set('graphics', 'low');
  right.set('sound', true);
  assert.equal(left.get('graphics'), 'low');
  assert.equal(left.get('sound'), true);
  assert.equal(right.get('graphics'), 'low');
  right.setResolution('max');
  left.set('voice', 1);
  assert.equal(left.resolution(), 'max');
  assert.equal(right.get('voice'), 1);
  assert.equal(right.get('sound'), true);
  assert.equal(JSON.parse(backend.getItem(storageKey('pond', 'guest'))).platform.resolution, 'max');
});

test('request ids are prefixed per transport, and a cross-origin parent uses memory immediately', async () => {
  function host() {
    const sent = [];
    const parent = {postMessage(data, origin) { sent.push({data, origin}); }};
    const page = {
      parent,
      location: {origin: 'https://build-a.library.test'},
      crypto: {randomUUID: () => `id-${sent.length}-${Math.random().toString(36).slice(2)}`},
      addEventListener() {},
    };
    page.parent.location = {origin: page.location.origin};
    return {page, sent};
  }
  const first = host();
  const second = host();
  const left = createPostMessageTransport(first.page, 30);
  const right = createPostMessageTransport(second.page, 30);
  left('get', {key: 'graphics'}).catch(() => {});
  right('get', {key: 'sound'}).catch(() => {});
  assert.notEqual(first.sent[0].data.id, second.sent[0].data.id);
  assert.match(first.sent[0].data.id, /^id-0-.+-1$/);
  assert.match(second.sent[0].data.id, /^id-0-.+-1$/);
  const crossParent = {};
  Object.defineProperty(crossParent, 'location', {get() { throw new Error('cross-origin'); }});
  const cross = embeddedTransport({parent: crossParent, location: {origin: 'https://game.test'}, addEventListener() {}});
  const api = createDeviceApi(cross);
  const quick = await Promise.race([
    api.set('graphics', 'low'),
    new Promise(resolve => setTimeout(() => resolve('slow'), 200)),
  ]);
  assert.deepEqual(quick, {persisted: false});
  const top = {location: {origin: 'https://game.test'}, addEventListener() {}};
  top.parent = top;
  const local = createDeviceApi(embeddedTransport(top));
  assert.equal(await local.persisted(), false);
  const stranger = {location: {origin: 'https://game.test'}};
  const sibling = {parent: stranger, location: {origin: 'https://game.test'}, addEventListener() {}};
  const notPlayer = createDeviceApi(embeddedTransport(sibling));
  const immediate = await Promise.race([
    notPlayer.set('graphics', 'low'),
    new Promise(resolve => setTimeout(() => resolve('slow'), 200)),
  ]);
  assert.deepEqual(immediate, {persisted: false});
});

test('a failed read keeps the last good copy', () => {
  let fail = false;
  const items = new Map();
  const backend = {
    getItem(key) { if (fail) throw new Error('blocked'); return items.has(key) ? items.get(key) : null; },
    setItem(key, value) { items.set(String(key), String(value)); },
    removeItem(key) { items.delete(key); },
  };
  const store = createDeviceStore(backend, open);
  store.set('graphics', 'low');
  fail = true;
  assert.equal(store.get('graphics'), 'low');
  assert.equal(store.persisted, false);
  assert.deepEqual(store.all(), {graphics: 'low'});
  assert.equal(store.resolution(), null);
});

test('outside the player the API works and reports that it did not persist', async () => {
  assert.equal(await device.persisted(), false);
  assert.deepEqual(await device.set('outside', 1), {persisted: false});
  assert.equal(await device.get('outside'), 1);
  assert.equal((await device.all()).outside, 1);
  assert.deepEqual(await device.remove('outside'), {persisted: false});
  assert.equal(await device.get('outside'), null);
});

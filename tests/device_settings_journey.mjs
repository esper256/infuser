// Library-origin device settings across two build hosts.
// INFUSER_PLAYWRIGHT=/path/to/playwright/index.mjs INFUSER_CHROMIUM=/path/to/chromium node tests/device_settings_journey.mjs
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';

const {chromium} = await import(process.env.INFUSER_PLAYWRIGHT || 'playwright');
const browser = await chromium.launch(process.env.INFUSER_CHROMIUM ? {executablePath: process.env.INFUSER_CHROMIUM} : {});
const root = new URL('../', import.meta.url);
const libraryOrigin = 'https://library.test';
const playerId = 'ab'.repeat(32);
const storageKey = `infuser.device.v1.pond.${playerId}`;
const guestKey = 'infuser.device.v1.pond.guest';
const playerFiles = {
  '/_infuser/player.js': 'web/game-player.js',
  '/_infuser/player.css': 'web/game-player.css',
  '/_infuser/screenshot-capture.js': 'web/screenshot-capture.js',
  '/_infuser/screenshot-webp.js': 'web/screenshot-webp.js',
  '/_infuser/sdk/v1/gamepads.js': 'web/gamepad-layout.js',
  '/_infuser/client-updates.js': 'web/client-updates.js',
  '/_infuser/activity-input.js': 'web/activity-input.js',
  '/_infuser/sdk.js': 'sdk/infuser.js',
  '/_infuser/sdk/v1.js': 'sdk/v1/infuser.js',
  '/_infuser/sdk/v1/device.js': 'sdk/v1/device.js',
  '/_infuser/sdk/v1/session-fetch.js': 'sdk/v1/session-fetch.js',
  '/_infuser/sdk/v1/cloud.js': 'sdk/v1/cloud.js',
  '/_infuser/sdk/v1/device-store.js': 'sdk/v1/device-store.js',
};
const gameHtml = `<!doctype html><meta charset="utf-8"><script type="module">
import { device, environmentStore } from '/_infuser/sdk/v1/device.js';
window.prefs = environmentStore;
window.device = device;
</script>`;

function headers(type, extra = {}) {
  return {'content-type': type, 'cross-origin-resource-policy': 'same-site', 'cross-origin-embedder-policy': 'require-corp', ...extra};
}
async function text(file) {
  return readFile(new URL(file, root));
}

try {
  const seen = [];
  const context = await browser.newContext({deviceScaleFactor:1.5});
  context.setDefaultTimeout(15000);
  context.on('request', request => {
    const body = request.postData() || '';
    if (body.includes('amber-glow') || request.url().includes('amber-glow')) seen.push(request.url());
  });
  await context.addInitScript(() => {
    if (location.hostname === 'build-a.library.test' && location.pathname === '/_infuser/play') {
      localStorage.setItem('infuser.hd.pond', '0');
    }
    if (location.hostname === 'managed.library.test' && location.pathname === '/_infuser/play') {
      window.arrivedDevicePreference = null;
      addEventListener('message', event => {
        if (event.origin === 'https://library.test' && event.data?.type === 'infuser-device-ready') {
          window.arrivedDevicePreference = event.data.resolution;
        }
      });
    }
  });
  let delayRelayScript = false;
  await context.route(/https:\/\/[^/]+\.library\.test\//, async route => {
    const url = new URL(route.request().url());
    const guest = url.hostname.startsWith('guest-');
    const managed = url.hostname === 'managed.library.test';
    if (url.pathname === '/_infuser/play' && (managed || url.hostname === 'late.library.test' || url.hostname === 'bulk.library.test')) delayRelayScript = true;
    if (url.pathname === '/_infuser/play') {
      return route.fulfill({
        body: await text('web/game-player.html'),
        headers: headers('text/html', {
          'cross-origin-opener-policy': 'same-origin',
          'content-security-policy': "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-src 'self' https://library.test/device-settings; frame-ancestors 'none'; base-uri 'none'",
        }),
      });
    }
    if (url.pathname === '/_infuser/context') {
      return route.fulfill({json: {
        manifest: {title: 'Pond', orientation: 'landscape', resolution: 'hd'},
        ...(managed ? {graphics_resolution:'game_managed'} : {}),
        library_url: libraryOrigin + '/library',
        app_id: 'pond',
        player_id: guest ? 'guest-launch-id' : playerId,
        guest,
      }});
    }
    if (managed && url.pathname === '/_infuser/api/v1/context') return route.fulfill({json:{}});
    if (managed && url.pathname === '/') return route.fulfill({headers:headers('text/html'),body:`<!doctype html>
      <button id="target" style="position:fixed;right:20px;bottom:20px" onclick="window.hits++">Hit target</button>
      <script>window.hits=0;window.initialGetContext=HTMLCanvasElement.prototype.getContext;</script>
      <script type="module">
        import {device} from '/_infuser/sdk/v1/device.js';
        import '/_infuser/sdk.js';
        import '/_infuser/sdk/v1.js';
        window.device=device;
      </script>`});
    if (url.pathname === '/') return route.fulfill({body: gameHtml, headers: headers('text/html')});
    const file = playerFiles[url.pathname];
    if (!file) return route.fulfill({status: 404, body: ''});
    const type = file.endsWith('.css') ? 'text/css' : 'text/javascript';
    return route.fulfill({body: await text(file), headers: headers(type)});
  });
  await context.route(libraryOrigin + '/**', async route => {
    const url = new URL(route.request().url());
    if (url.pathname === '/device-settings') {
      return route.fulfill({
        body: await text('web/device-settings.html'),
        headers: headers('text/html', {
          'content-security-policy': "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'none'; frame-ancestors https://*.library.test; base-uri 'none'",
        }),
      });
    }
    if (url.pathname === '/assets/device-settings.js') {
      if (delayRelayScript) {
        delayRelayScript = false;
        await new Promise(resolve => setTimeout(resolve, 2500));
      }
      return route.fulfill({body: await text('web/device-settings.js'), headers: headers('text/javascript')});
    }
    if (url.pathname === '/assets/device-store.js') {
      return route.fulfill({body: await text('sdk/v1/device-store.js'), headers: headers('text/javascript')});
    }
    if (url.pathname === '/library') return route.fulfill({body: '<!doctype html><title>Library</title>', headers: headers('text/html')});
    return route.fulfill({status: 404, body: ''});
  });

  const library = await context.newPage();
  await library.goto(libraryOrigin + '/library');
  async function stored(key) {
    return library.evaluate(name => localStorage.getItem(name), key);
  }
  async function launch(host, viewport) {
    const page = await context.newPage();
    if (viewport) await page.setViewportSize(viewport);
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(`https://${host}/_infuser/play`);
    await page.waitForFunction(() => document.getElementById('game')?.contentWindow?.device?.set);
    assert.deepEqual(errors, [], errors.join('\n'));
    return page;
  }
  async function call(page, method, ...args) {
    return page.evaluate(async ({method, args}) => {
      const device = document.getElementById('game').contentWindow.device;
      return device[method](...args);
    }, {method, args});
  }

  const first = await launch('build-a.library.test');
  assert.equal(await first.locator('#resolution').textContent(), 'MAX');
  await library.waitForFunction(key => (localStorage.getItem(key) || '').includes('"resolution":"max"'), storageKey);
  const access = await first.frame({url: /\/device-settings/}).evaluate(async () => {
    if (typeof document.hasStorageAccess !== 'function') return 'absent';
    return document.hasStorageAccess();
  });
  assert.notEqual(access, false, 'Chromium same-site relay should see unpartitioned Library storage');
  assert.deepEqual(await call(first, 'set', 'graphics', 'amber-glow'), {persisted: true});
  assert.equal(await call(first, 'get', 'graphics'), 'amber-glow');
  assert.equal(await call(first, 'persisted'), true);
  const quota = await first.evaluate(async () => {
    const device = document.getElementById('game').contentWindow.device;
    try { await device.set('huge', 'x'.repeat(9000)); return 'saved'; }
    catch (error) { return error.code + ':' + error.name; }
  });
  assert.equal(quota, 'device_quota:DeviceSettingsError');
  assert.equal(await call(first, 'get', 'graphics'), 'amber-glow');
  await first.evaluate(profile => new Promise((resolve, reject) => {
    const game = document.getElementById('game').contentWindow;
    game.__bridged = resolve;
    game.__bridgedFail = message => reject(new Error(message));
    const script = game.document.createElement('script');
    script.textContent = `
      addEventListener('message', function onMessage(event) {
        if (!event.data || event.data.id !== 'extra-fields') return;
        removeEventListener('message', onMessage);
        if (event.data.ok) window.__bridged(event.data.persisted);
        else window.__bridgedFail(event.data.error && event.data.error.message);
      });
      parent.postMessage({type:'infuser-device', id:'extra-fields', op:'set', key:'bridged', value:'kept', app:'other-game', profile:${JSON.stringify(profile)}}, location.origin);
    `;
    game.document.documentElement.append(script);
  }), 'f'.repeat(64));
  await first.evaluate(() => {
    const game = document.getElementById('game').contentWindow;
    const script = game.document.createElement('script');
    script.textContent = `parent.document.getElementById('device-settings').contentWindow.postMessage({
      type:'infuser-device', id:'hack', op:'set', key:'pwned', value:'yes', app:'river', profile:'guest'
    }, 'https://library.test');`;
    game.document.documentElement.append(script);
  });
  await first.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const raw = await stored(storageKey);
  assert.match(raw, /amber-glow/);
  assert.match(raw, /"bridged":"kept"/);
  assert.equal(raw.includes('pwned'), false);
  assert.equal(await stored('infuser.device.v1.other-game.' + 'f'.repeat(64)), null);
  assert.equal(await stored('infuser.device.v1.river.guest'), null);
  assert.deepEqual(await first.evaluate(() => {
    const found = [];
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if ((localStorage.getItem(key) || '').includes('amber-glow')) found.push(key);
    }
    return found;
  }), []);

  const prefs = {muted:true,gain:0.25,textScale:1.35};
  const settings = (page, value) => page.frameLocator('#game').locator('html').evaluate(
    (_, value) => value ? window.prefs.write(value) : window.prefs.read(), value);
  assert.equal((await settings(first,prefs)).persisted,true);
  const second = await launch('build-b.library.test');
  assert.deepEqual((await settings(second)).value,prefs);
  assert.equal(await second.locator('#resolution').textContent(), 'MAX');
  assert.equal(await call(second, 'get', 'graphics'), 'amber-glow');
  assert.equal(await second.evaluate(() => localStorage.getItem('infuser.hd.pond')), null);
  await second.setViewportSize({width: 3840, height: 2160});
  await second.waitForFunction(() => {
    const button = document.getElementById('resolution');
    return button && !button.hidden && button.textContent === 'MAX';
  });
  await second.locator('#resolution').click();
  await library.waitForFunction(key => (localStorage.getItem(key) || '').includes('"resolution":"hd"'), storageKey);
  assert.equal(await second.locator('#resolution').textContent(), 'HD');

  const managed = await launch('managed.library.test', {width:3840,height:2160});
  const assertUntouched = () => managed.evaluate(() => {
    const frame = document.getElementById('game');
    const win = frame.contentWindow;
    const viewport = document.getElementById('viewport').getBoundingClientRect();
    return {
      hidden: document.getElementById('resolution').hidden,
      dpr: win.devicePixelRatio,
      size: win.innerWidth === Math.round(viewport.width) && win.innerHeight === Math.round(viewport.height),
      unwrapped: win.HTMLCanvasElement.prototype.getContext === win.initialGetContext && !win.infuserGraphicsTuned,
      transform: frame.style.transform,
    };
  });
  const expected = {hidden:true,dpr:1.5,size:true,unwrapped:true,transform:''};
  assert.deepEqual(await assertUntouched(), expected, 'normal viewport and browser APIs even before the delayed relay replies');
  await managed.locator('#resolution').evaluate(button => button.click());
  assert.deepEqual(await assertUntouched(), expected, 'an old control cannot change this mode');
  const target = managed.frameLocator('#game').locator('#target');
  await target.click();
  await managed.setViewportSize({width:1600,height:1000});
  await managed.locator('#fullscreen').click();
  await managed.waitForFunction(() => document.fullscreenElement);
  await target.click();
  assert.equal(await target.evaluate(button => button.ownerDocument.defaultView.hits), 2);
  await managed.waitForFunction(() => window.arrivedDevicePreference === 'hd');
  assert.deepEqual(await assertUntouched(), expected, 'a late saved HD preference does not change rendering');
  assert.equal(await call(managed, 'get', 'graphics'), 'amber-glow', 'device settings still work');
  assert.match(await stored(storageKey), /"resolution":"hd"/, 'leave the legacy preference alone');
  await managed.close();

  const guest = await launch('guest-1.library.test');
  assert.equal((await settings(guest)).value,null);
  assert.deepEqual((await settings(second)).value,prefs);
  assert.equal(await call(guest, 'get', 'graphics'), null);
  assert.deepEqual(await call(guest, 'set', 'sound', true), {persisted: true});
  const guestAgain = await launch('guest-2.library.test');
  assert.equal(await call(guestAgain, 'get', 'sound'), true);
  assert.equal(await call(guestAgain, 'get', 'graphics'), null);
  assert.equal(await call(second, 'get', 'sound'), null);
  assert.match(await stored(guestKey), /"sound":true/);
  assert.equal((await stored(storageKey)).includes('"sound"'), false);
  assert.deepEqual(seen, []);

  await library.evaluate(key => localStorage.setItem(key, JSON.stringify({
    v: 1, settings: {saved: 'from-before', keep: 'yes'}, platform: {resolution: 'max'},
  })), storageKey);
  const late = await launch('late.library.test');
  assert.deepEqual(await call(late, 'set', 'graphics', 'session-write'), {persisted: false});
  assert.deepEqual(await call(late, 'remove', 'keep'), {persisted: false});
  await library.waitForFunction(key => {
    const raw = localStorage.getItem(key) || '';
    return raw.includes('session-write') && raw.includes('from-before') && !raw.includes('"keep"');
  }, storageKey);
  assert.equal(await call(late, 'get', 'saved'), 'from-before');
  assert.equal(await call(late, 'get', 'graphics'), 'session-write');
  assert.equal(await call(late, 'get', 'keep'), null);
  assert.equal(await call(late, 'persisted'), true);
  assert.equal(await late.locator('#resolution').textContent(), 'MAX');

  await library.evaluate(key => localStorage.removeItem(key), storageKey);
  const bulk = await launch('bulk.library.test');
  await bulk.setViewportSize({width: 3840, height: 2160});
  await bulk.waitForFunction(() => !document.getElementById('resolution').hidden);
  for (let i = 0; i < 32; i++) assert.deepEqual(await call(bulk, 'set', 'k' + i, i), {persisted: false});
  await bulk.locator('#resolution').click();
  await library.waitForFunction(key => {
    const raw = localStorage.getItem(key);
    if (!raw) return false;
    const parsed = JSON.parse(raw);
    const settings = parsed.settings || {};
    return parsed.platform?.resolution === 'max' && [...Array(32).keys()].every(i => settings['k' + i] === i);
  }, storageKey);
  assert.equal(await call(bulk, 'persisted'), true);
  await context.close();

  for (const [label, script] of [
    ['storage access denied', () => {
      if (location.pathname !== '/device-settings') return;
      document.hasStorageAccess = () => Promise.resolve(false);
    }],
    ['localStorage throws', () => {
      if (location.pathname !== '/device-settings') return;
      const deny = () => { throw new DOMException('The operation is insecure.', 'SecurityError'); };
      const storage = {getItem: deny, setItem: deny, removeItem: deny, clear: deny, key: deny, length: 0};
      Object.defineProperty(window, 'localStorage', {configurable: true, get: () => storage});
    }],
  ]) {
    const blocked = await browser.newContext();
    blocked.setDefaultTimeout(15000);
    await blocked.addInitScript(script);
    await blocked.route(/https:\/\/[^/]+\.library\.test\//, async route => {
      const url = new URL(route.request().url());
      if (url.pathname === '/_infuser/play') {
        return route.fulfill({body: await text('web/game-player.html'), headers: headers('text/html', {
          'cross-origin-opener-policy': 'same-origin',
          'content-security-policy': "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-src 'self' https://library.test/device-settings; frame-ancestors 'none'; base-uri 'none'",
        })});
      }
      if (url.pathname === '/_infuser/context') {
        return route.fulfill({json: {
          manifest: {title: 'Pond', orientation: 'landscape', resolution: 'hd'},
          library_url: libraryOrigin + '/library', app_id: 'pond', player_id: playerId, guest: false,
        }});
      }
      if (url.pathname === '/') return route.fulfill({body: gameHtml, headers: headers('text/html')});
      const file = playerFiles[url.pathname];
      if (!file) return route.fulfill({status: 404, body: ''});
      return route.fulfill({body: await text(file), headers: headers(file.endsWith('.css') ? 'text/css' : 'text/javascript')});
    });
    await blocked.route(libraryOrigin + '/**', async route => {
      const url = new URL(route.request().url());
      if (url.pathname === '/device-settings') {
        return route.fulfill({body: await text('web/device-settings.html'), headers: headers('text/html')});
      }
      if (url.pathname === '/assets/device-settings.js') return route.fulfill({body: await text('web/device-settings.js'), headers: headers('text/javascript')});
      if (url.pathname === '/assets/device-store.js') return route.fulfill({body: await text('sdk/v1/device-store.js'), headers: headers('text/javascript')});
      if (url.pathname === '/library') return route.fulfill({body: '<!doctype html>', headers: headers('text/html')});
      return route.fulfill({status: 404, body: ''});
    });
    const shelf = await blocked.newPage();
    await shelf.goto(libraryOrigin + '/library');
    const page = await blocked.newPage();
    await page.goto('https://blocked.library.test/_infuser/play');
    await page.waitForFunction(() => document.getElementById('game')?.contentWindow?.device?.set);
    assert.deepEqual(await page.evaluate(async () => {
      const device = document.getElementById('game').contentWindow.device;
      return device.set('graphics', 'session-only');
    }), {persisted: false}, label);
    assert.equal(await page.evaluate(async () => document.getElementById('game').contentWindow.device.get('graphics')), 'session-only', label);
    assert.equal(await shelf.evaluate(key => localStorage.getItem(key), storageKey), null, label);
    await page.reload();
    await page.waitForFunction(() => document.getElementById('game')?.contentWindow?.device?.get);
    assert.equal(await page.evaluate(async () => document.getElementById('game').contentWindow.device.get('graphics')), null, label);
    await blocked.close();
  }
  console.log('PASS: game-managed rendering ignores legacy HD; device settings survive a new build host, stay on the Library origin, isolate guests, and fall back when storage is blocked.');
} finally {
  await browser.close();
}

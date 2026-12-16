// Node 24 has no HTTPS module loader. Serve unmodified module bytes to Node,
// including the sessions -> core cycle, under a fresh origin per page.
import {registerHooks} from 'node:module';
import {readFile} from 'node:fs/promises';
import assert from 'node:assert/strict';

const prefix = '/_infuser/sdk/';
const entry = 'v1.js';
const dependencies = [
  'cloud', 'device', 'device-store', 'gamepads', 'peerjs', 'peers',
  'session-fetch', 'sessions',
].map(name => 'v1/' + name + '.js');
const pages = new Map();
registerHooks({
  resolve(specifier, context, next) {
    if (specifier.startsWith('https://') || context.parentURL?.startsWith('https://')) {
      const url = new URL(specifier, context.parentURL);
      if (pages.has(url.origin)) return {url:url.href, shortCircuit:true};
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    const {origin, pathname} = new URL(url);
    const page = pages.get(origin);
    if (!page) return next(url, context);
    assert.ok(page.has(pathname), 'Missing SDK module in compatibility journey: ' + pathname);
    return {format:'module', source:page.get(pathname), shortCircuit:true};
  }
});

export async function loadModules(mode, fetchModule) {
  const origin = 'https://page-' + pages.size + '.example.test';
  const page = new Map();
  for (const name of [entry, ...dependencies]) {
    const path = prefix + name;
    if (mode === 'frozen' || (mode === 'mixed' && name === entry)) {
      const file = name === entry ? 'infuser.js' : name.slice(3);
      page.set(path, await readFile(new URL('../fixtures/sdk-preview-1/browser/' + file, import.meta.url)));
    } else {
      const response = await fetchModule(path);
      assert.equal(response.status, 200, path);
      page.set(path, await response.text());
    }
  }
  pages.set(origin, page);
  const sdk = await import(origin + prefix + entry);
  for (const name of dependencies) await import(origin + prefix + name);
  return sdk;
}

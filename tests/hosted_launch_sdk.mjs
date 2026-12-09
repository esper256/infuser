import test from 'node:test';
import assert from 'node:assert/strict';
import {connectInfuser} from '../sdk/optional.js';
import {connectInfuser as nodeConnect} from '../examples/dedicated-node/public/infuser-optional.js';
import {hostedLaunch} from '../sdk/unity/Assets/Infuser/Web/bridge.mjs';

function withWindow(t, window) {
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, 'window');
  Object.defineProperty(globalThis, 'window', {configurable: true, writable: true, value: window});
  t.after(() => {
    if (descriptor) Object.defineProperty(globalThis, 'window', descriptor);
    else delete globalThis.window;
  });
}

test('standalone returns null without an Infuser parent', async t => {
  const window = {infuserHosted: true};
  window.parent = window;
  withWindow(t, window);
  const sdk = {ready: Promise.resolve({}), Infuser: {hosted: true}};
  assert.equal(await connectInfuser(() => sdk), null);
  assert.equal(await nodeConnect(() => sdk), null);
  assert.equal(hostedLaunch(), false);
});

test('hosted launch connects without an author script tag', async t => {
  const window = {};
  window.parent = {infuserHosted: true};
  withWindow(t, window);
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, 'document');
  Object.defineProperty(globalThis, 'document', {
    configurable: true, writable: true, value: {scripts: []}
  });
  t.after(() => {
    if (descriptor) Object.defineProperty(globalThis, 'document', descriptor);
    else delete globalThis.document;
  });
  const sdk = {ready: Promise.resolve({name: 'Ada'}), Infuser: {name: 'Ada'}};
  assert.equal(hostedLaunch(), true);
  assert.equal(await connectInfuser(() => Promise.resolve(sdk)), sdk.Infuser);
  assert.equal(await nodeConnect(() => Promise.resolve(sdk)), sdk.Infuser);
});

test('a hosted session failure does not become standalone', async t => {
  const window = {};
  window.parent = {infuserHosted: true};
  withWindow(t, window);
  await assert.rejects(
    connectInfuser(async () => { throw Object.assign(new Error('Launch expired'), {status: 401}); }),
    /Launch expired/
  );
});

test('a parent that cannot be read is standalone', async t => {
  const parent = {};
  Object.defineProperty(parent, 'infuserHosted', {get() { throw new Error('cross-origin'); }});
  const window = {parent};
  withWindow(t, window);
  assert.equal(hostedLaunch(), false);
  assert.equal(await connectInfuser(() => { throw new Error('should not load'); }), null);
});

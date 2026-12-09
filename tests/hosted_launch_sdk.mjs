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
  window.top = window;
  window.parent = window;
  withWindow(t, window);
  assert.equal(await connectInfuser(), null);
  assert.equal(await nodeConnect(), null);
  assert.equal(hostedLaunch(), false);
});

test('a child frame of the player is hosted even with no author script tag', async t => {
  const top = {infuserHosted: true};
  const parent = {top};
  const window = {parent, top};
  withWindow(t, window);
  assert.equal(hostedLaunch(), true);
  // The helper imports the SDK instead of returning null. Node has no such module.
  await assert.rejects(connectInfuser());
  await assert.rejects(nodeConnect());
});

test('a top window that cannot be read is standalone', async t => {
  const window = {};
  Object.defineProperty(window, 'top', {get() { throw new Error('cross-origin'); }});
  withWindow(t, window);
  assert.equal(hostedLaunch(), false);
  assert.equal(await connectInfuser(), null);
  assert.equal(await nodeConnect(), null);
});

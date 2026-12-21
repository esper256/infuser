// Exercise the hosted SDK with a controlled runtime and WebSocket handshake.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

const source = readFileSync(new URL('../sdk/v1/sessions.js', import.meta.url), 'utf8')
  .replace(/^import .*;$/gm, '').replace(/^export /gm, '');

function fixture(runtime, overrides = {}) {
  const deadlines = new Map();
  const connect = vm.runInNewContext(source + '\nconnect', {
    ready: {capabilities: {sdk: {capabilities: ['sessions.v1']}}},
    runtime, AbortController, AbortSignal, crypto, URL,
    InfuserError: class extends Error {
      constructor(message, status) { super(message); this.status = status; }
    },
    location: {origin: 'https://game.example'},
    setTimeout(fn, ms) { deadlines.set(fn, ms); return fn; },
    clearTimeout(fn) { deadlines.delete(fn); },
    ...overrides
  });
  return {connect, deadlines};
}

test('cold start leaves time for admission and honours shorter player deadlines', async () => {
  for (const [timeoutMs, expected] of [[undefined, 105000], [0, 105000], [3000, 3000], [180000, 105000]]) {
    const {connect, deadlines} = fixture({
      acquire: ({signal}) => new Promise((_, reject) => {
        signal.addEventListener('abort', () => reject(signal.reason));
      })
    });
    const pending = connect({activity: 'multiplayer', timeoutMs});
    await Promise.resolve();
    assert.deepEqual([...deadlines.values()], [expected]);
    deadlines.keys().next().value();
    await assert.rejects(pending, {code: 'connection_timeout'});
    assert.equal(deadlines.size, 0);
  }
});

test('a failed WebSocket upgrade recovers the capacity error from the owned attempt', async () => {
  const {connect} = fixture({acquire: async () => ({state: 'ready'})}, {
    WebSocket: class extends EventTarget {
      constructor() {
        super();
        queueMicrotask(() => this.dispatchEvent(new Event('error')));
      }
      close() {}
    },
    sessionFetch: async (url, options) => {
      if (url.endsWith('/v1')) return Response.json({epoch: 'test', connection: {protocols: []}});
      if (options.method) return Response.json({});
      return Response.json({state: 'failed', error: {code: 'capacity_unavailable'}});
    }
  });
  await assert.rejects(connect({activity: 'multiplayer'}), {
    code: 'capacity_unavailable', status: 429,
    message: 'Game connections are full. Try again shortly.'
  });
});

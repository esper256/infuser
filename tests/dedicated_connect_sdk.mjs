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

// Hold the final status response while the browser receives early game messages.
async function admission() {
  const started = Promise.withResolvers(), status = Promise.withResolvers();
  const window = {};
  window.parent = window;
  let socket, deletes = 0;
  const {connect, deadlines} = fixture({acquire: async () => ({state: 'ready'})}, {
    window, TextEncoder, MessageEvent,
    WebSocket: class extends EventTarget {
      static OPEN = 1;
      readyState = 1;
      closes = [];
      constructor() {
        super();
        socket = this;
        queueMicrotask(() => this.dispatchEvent(new Event('open')));
      }
      close(code, reason) {
        this.closes.push({code, reason});
        this.readyState = 2;
      }
    },
    sessionFetch: async (url, options) => {
      if (url.endsWith('/v1')) return Response.json({epoch: 'test', connection: {protocols: [], max_message_bytes: 1024}});
      if (options.method === 'DELETE') deletes++;
      if (options.method) return Response.json({});
      started.resolve();
      return status.promise; // Resolve even after abort to exercise the race.
    }
  });
  const pending = connect({activity: 'multiplayer'});
  await started.promise;
  return {
    socket,
    send(data) { socket.dispatchEvent(new MessageEvent('message', {data})); },
    admit() {
      status.resolve(Response.json({state: 'connected', admitted: true, session: {id: 'table'}}));
      return pending;
    },
    flush() {
      for (const [fn, ms] of deadlines) if (ms === 0) fn();
    },
    deletes: () => deletes
  };
}

for (const [limit, messages, extra] of [
  ['bytes', ['🎮'.repeat(225), new ArrayBuffer(124)], 'a'],
  ['message count', Array.from({length: 128}, (_, i) => String(i)), '129']
]) {
  test('early ' + limit + ' at the limit replays every message in order', async () => {
    const game = await admission();
    const received = [];
    messages.forEach(game.send);
    const socket = await game.admit();
    socket.addEventListener('message', event => received.push(event.data));
    game.flush();
    game.send('live');
    assert.deepEqual(received, [...messages, 'live']);
    assert.deepEqual(socket.closes, []);
  });

  test('early ' + limit + ' overflow wins over a successful final admission response', async () => {
    const game = await admission();
    messages.forEach(game.send);
    game.send(extra);
    await assert.rejects(game.admit(), {code: 'message_overflow', status: 413});
    assert.deepEqual(game.socket.closes, [{code: 4009, reason: 'message_overflow'}]);
    assert.equal(game.deletes(), 1);
  });

  test('early ' + limit + ' overflow after admission closes without partial replay', async () => {
    const game = await admission();
    const received = [];
    messages.forEach(game.send);
    const socket = await game.admit();
    socket.addEventListener('message', event => received.push(event.data));
    game.send(extra);
    game.send('already queued');
    game.flush();
    assert.deepEqual(received, []);
    assert.deepEqual(socket.closes, [{code: 4009, reason: 'message_overflow'}]);
  });
}

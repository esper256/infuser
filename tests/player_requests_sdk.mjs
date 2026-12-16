import test from 'node:test';
import assert from 'node:assert/strict';
import {connectRequests} from '../web/sdk-requests.js';

test('player only accepts its game and launch, and resumes only its own pauses', async () => {
  const origin = 'https://pond.example.test';
  globalThis.location = {origin};
  globalThis.window = new EventTarget();
  globalThis.document = Object.assign(new EventTarget(),{hidden:false});
  const queue = [];
  const game = {contentWindow:{postMessage(data,target) {
    assert.equal(target,origin);
    queue.push(data);
  }}};
  function receive(data,source=game.contentWindow,from=origin) {
    window.dispatchEvent(Object.assign(new Event('message'),{source,origin:from,data}));
  }
  function visible(hidden) {
    document.hidden=hidden;
    document.dispatchEvent(new Event('visibilitychange'));
  }
  const bridge=connectRequests(game,'launch');
  const ready={type:'infuser-requests-ready',launch:'launch'};
  receive(ready,{});
  receive(ready,game.contentWindow,'https://other.example.test');
  receive({...ready,launch:'other'});
  assert.equal(await bridge.request('save_now','visit'),'unsupported');
  receive(ready);
  visible(true);
  const first=queue.shift();
  assert.equal(first.kind,'pause');
  const reply={type:'infuser-request-result',launch:'launch',id:first.id,status:'declined'};
  receive(reply);
  await Promise.resolve();
  visible(false);
  assert.equal(queue.length,0);
  visible(true);
  const next=queue.shift();
  visible(false);
  assert.equal(queue.length,0);
  receive({...reply,id:next.id,status:'completed'});
  await Promise.resolve();
  assert.equal(queue.shift().kind,'resume');
  const saving=bridge.request('save_now','visit');
  const id=queue.shift().id;
  receive({...reply,id,launch:'wrong'});
  receive({...reply,id},{});
  bridge.close();
  assert.equal(await saving,'expired');
  assert.equal(await bridge.request('closing','library'),'unsupported');
});

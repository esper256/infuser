import test from 'node:test';
import assert from 'node:assert/strict';
import {checkpoint} from '../sdk/starter/checkpoint.js';
test('failed and unknown loads lock writes, lost replies reuse the exact checkpoint', async()=>{
  const sent=[];
  let state=null;
  const save=checkpoint({
    async load(){ if(!state)throw Error('offline');return state; },
    async commit(group,body){sent.push(structuredClone(body));if(sent.length===1)throw Error('lost reply');return {status:'saved'};}
  },'race',files=>files?.schema===1);
  await assert.rejects(save.retry());
  await assert.rejects(save.save({schema:1}));
  state={files:{schema:2},revision:'old'};
  await assert.rejects(save.retry());
  await assert.rejects(save.save({schema:1}));
  assert.equal(sent.length,0);
  state.files.schema=1;
  await save.retry();
  const files={schema:1,count:5};
  await assert.rejects(save.save(files));
  files.count=6;
  await assert.rejects(save.save(files));
  await save.retry();
  assert.deepEqual(sent[0],sent[1]);
  assert.equal(sent[0].files.count,5);
  assert.equal(sent[0].expectedRevision,'old');
});
test('conflicts require an explicit choice using the original head', async()=>{
  let selected;
  const save=checkpoint({
    async load(){return selected?{files:selected.files,revision:'resolved'}:{files:{n:1},revision:'head',conflicts:[{candidate_revision:'other'}]};},
    async read(){return {files:{n:2}};},
    async resolve(group,value){selected=value;return {status:'saved'};}
  },'race',files=>Number.isInteger(files?.n));
  assert.deepEqual((await save.retry()).choices,[{n:1},{n:2}]);
  await assert.rejects(save.save({n:3}));
  await save.choose(1);
  assert.equal(selected.expectedRevision,'head');
  assert.equal(selected.candidateRevision,'other');
  assert.equal(selected.files.n,2);
});

test('a choice settled on another device reloads the winner without resubmitting',async()=>{
  let settled=false, attempts=0;
  const save=checkpoint({
    async load(){return settled?{files:{n:3},revision:'winner'}:
      {files:{n:1},revision:'head',conflicts:[{candidate_revision:'other'}]};},
    async read(){return {files:{n:2}};},
    async resolve(){attempts++;throw Object.assign(Error('settled'),{code:'conflict_already_resolved'});}
  },'race',files=>Number.isInteger(files?.n));
  await save.retry();
  settled=true;
  assert.deepEqual(await save.choose(1),{files:{n:3}});
  assert.equal(save.confirmed,true);
  assert.deepEqual(await save.retry(),{files:{n:3}});
  assert.equal(attempts,1);
});

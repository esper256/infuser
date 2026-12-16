import assert from 'node:assert/strict';
import {readFile,writeFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';

export async function changeover({open,memberHeaders,json},phase) {
  const file = process.env.SDK_TEST_DIR + '/artifact.json';
  const digest = bytes => createHash('sha256').update(bytes).digest('hex');
  if (phase === 'publish') {
    const post = data => ({method:'POST',headers:memberHeaders,body:JSON.stringify(data)});
    const {app_id,setup_code} = await json('/api/my-games',post({title:'Race'}));
    const {token} = await json('/api/publisher/claim',post({app_id,token:setup_code.slice('infuser_setup_'.length)}));
    const headers = {Host:memberHeaders.Host, Authorization:'Bearer '+token, 'Content-Type':'application/json'};
    const base = '/api/publisher/apps/'+app_id+'/builds/frozen';
    const manifest = {schema_version:1,app_id,title:'Race',play_modes:['solo'],solo_runtime:'client_only',
      sdk:{target:1,features:{'achievements.v1':{items:[{id:'win',name:'Won'}]}}}};
    await json(base,{method:'PUT',headers,body:JSON.stringify({manifest})});
    const game = await readFile(new URL('../fixtures/sdk-target-1/race.js',import.meta.url));
    await json(base+'/files/race.js',{method:'PUT',headers,body:game});
    await json(base+'/files/index.html',{method:'PUT',headers,body:'<script type=module src="race.js"></script>'});
    await json(base+'/publish',{method:'POST',headers,body:'{}'});
    await writeFile(file,JSON.stringify({app_id,sha:digest(game)}));
  }
  const {app_id,sha} = JSON.parse(await readFile(file));
  const {sdk,context} = await open(false,'current',null,app_id);
  assert.equal(context.build_id,'frozen');
  if (phase === 'pause' || phase === 'rollback') {
    assert(!sdk.supports('achievements.v1'));
    const direct = await fetch('/_infuser/api/v1/achievements/v1/earned');
    assert.deepEqual(await direct.json(),{status:'unavailable'});
  }
  const response = await fetch('/race.js');
  assert.equal(response.status,200);
  const game = Buffer.from(await response.arrayBuffer());
  assert.equal(digest(game),sha);
  const {finish,restore} = await import('data:text/javascript;base64,'+game.toString('base64'));
  const enabled = ['upgrade','reenable'].includes(phase);
  const result = phase==='publish' ? await finish() : await restore();
  assert.deepEqual(result,enabled ? {status:'recorded',added:[]} : {status:'unavailable'});
  assert.deepEqual(await sdk.achievements.list(),enabled ? {status:'ok',ids:['win']} : {status:'unavailable'});
  await sdk.leave();
  console.log(phase,sha,result.status);
}

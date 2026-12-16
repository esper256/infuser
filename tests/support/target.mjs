import assert from 'node:assert/strict';

// Run the same game with a preview host, a dormant provider and a live one.
export async function pilot({mode,open,transport,memberHeaders,json}) {
  const post = data => ({method:'POST',headers:memberHeaders,body:JSON.stringify(data)});
  const {app_id,setup_code} = await json('/api/my-games',post({title:'Pilot Race'}));
  const {token} = await json('/api/publisher/claim',post({app_id,token:setup_code.slice('infuser_setup_'.length)}));
  const headers = {Host:memberHeaders.Host, Authorization:'Bearer '+token, 'Content-Type':'application/json'};
  const base = '/api/publisher/apps/'+app_id+'/builds/';
  const call = (method,path,body) => transport(base+path,{method,headers,
    body:typeof body === 'string' ? body : JSON.stringify(body)});
  async function ok(...args) {
    const r = await call(...args);
    const text = await r.text();
    assert.ok(r.ok, args[1]+' '+r.status+' '+text);
    return JSON.parse(text);
  }
  const features = {
    'achievements.v1':{items:[{id:'forest_win',name:'Secret champion',hidden:true},{id:'start',name:'Start'}]},
    'bests.v1':{items:[{id:'forest_ms',label:'Time',unit:'ms',order:'min',rules:1}]}
  };
  const manifest = {schema_version:1,app_id,title:'Pilot Race',play_modes:['solo'],solo_runtime:'client_only',
    sdk:{target:1,features}};
  const caps = await json('/api/publisher/capabilities',{headers});
  if (mode === 'preview') {
    assert.ok(!('sdk_contract' in caps));
    assert.equal((await call('PUT','one',{manifest})).status,422);
    return;
  }
  assert.equal(caps.sdk_contract.targets[0].target,1);
  async function stage(id) {
    await ok('PUT',id,{manifest});
    await ok('PUT',id+'/files/index.html','<!doctype html><script type=module src="/_infuser/sdk/v1.js"></script>');
    const {sdk_contract:receipt} = await ok('GET',id);
    assert.equal(receipt.target,1);
    assert.deepEqual(receipt.features,Object.keys(features));
    assert.match(receipt.sha256,/^[a-f0-9]{64}$/);
    return receipt;
  }
  const receipt = await stage('one');
  await ok('POST','one/publish',{beta:true});
  const launch = async (guest=false,member='admin') => {
    const {context,sdk} = await open(guest,'current',null,app_id,member);
    assert.ok(!JSON.stringify(context).includes('Secret champion'));
    assert.equal(sdk.supports('achievements.v1'),mode==='active' && !guest);
    assert.equal((await sdk.lifecycle.mark('interactive')).status,'accepted');
    assert.equal((await sdk.lifecycle.mark('interactive')).status,'accepted');
    return sdk.Infuser;
  };
  let game = await launch();
  const active = mode==='active';
  const play = () => game.achievements.reportEarned(['forest_win']);
  assert.equal((await play()).status,active?'recorded':'unavailable');
  await game.leave();
  await ok('POST','one/publish',{});
  const library = await json('/api/library',{headers:memberHeaders});
  assert.deepEqual(library.apps.find(game=>game.id===app_id).sdk_update,
    {status:'current',from:'1.0',current:'1.0'});
  assert.deepEqual((await ok('GET','one')).sdk_contract,receipt);
  game = await launch();
  const list = () => game.achievements.list();
  assert.deepEqual(await list(),active?{status:'ok',ids:[]}:{status:'unavailable'});
  assert.deepEqual(await game.achievements.reportEarned([]),{status:'skipped'});
  await game.saves.save('progress',{medals:['forest_win']},0);
  if (active) {
    assert.equal((await game.achievements.reportEarned(['start','unknown'])).status,'rejected');
    assert.deepEqual((await list()).ids,[]);
    const online = globalThis.fetch;
    globalThis.fetch = async (...args) => {
      const reply = await online(...args);
      assert.equal(reply.status,200);
      throw new TypeError('Lost reply after commit');
    };
    assert.equal((await game.achievements.reportEarned(['forest_win'],{source:'restore'})).status,'retryable');
    globalThis.fetch = online;
    const restore = () => game.achievements.reportEarned(['forest_win'],{source:'restore'});
    assert.deepEqual(await restore(),{status:'recorded',added:[]});
    assert.deepEqual((await play()).added,[]);
    const results = await Promise.all([1,2].map(()=>game.achievements.reportEarned(['start'])));
    assert.deepEqual(results.flatMap(r=>r.added),['start']);
    assert.deepEqual((await list()).ids,['forest_win','start']);
    for (const [ms,best] of [[50,50],[60,50],[40,40]]) {
      assert.deepEqual(await game.bests.report('forest_ms',ms),{status:'recorded',value:best});
    }
  }
  await game.leave();
  game = await launch(true);
  assert.equal((await list()).status,'unavailable');
  assert.equal((await play()).status,'unavailable');
  const direct = await fetch('/_infuser/api/v1/achievements/v1/earned');
  assert.equal((await direct.json()).status,'unavailable');
  await game.leave();
  game = await launch(false,'user');
  if (active) assert.deepEqual((await list()).ids,[]);
  await game.leave();
  game = await launch();
  assert.deepEqual((await game.saves.load('progress')).data.medals,['forest_win']);
  if (active) assert.deepEqual((await list()).ids,['forest_win','start']);
  await game.leave();
  if (active && process.env.INFUSER_SDK_BROWSER==='1') {
    const {browserJourney} = await import('./target_browser.mjs');
    const {url} = await json('/api/apps/'+app_id+'/launch',post({}));
    await browserJourney(url,transport);
    game = await launch();
    assert.deepEqual((await game.saves.load('exit')).data,['save_now','closing']);
    await game.leave();
  }
  features['bests.v1'].items[0].rules = 2;
  await stage('changed');
  assert.equal((await call('POST','changed/publish',{})).status,409);
}

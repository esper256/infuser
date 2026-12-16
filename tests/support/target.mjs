import assert from 'node:assert/strict';

// Run the same game with a preview host, a dormant provider and a live one.
export async function pilot({mode,open,transport,memberHeaders,json}) {
  const post = data => ({method:'POST',headers:memberHeaders,body:JSON.stringify(data)});
  const {app_id,setup_code,recommended_sdk_target} = await json('/api/my-games',post({title:'Pilot Race'}));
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
  assert.equal(recommended_sdk_target,caps.sdk_contract?.recommended_target);
  if (mode === 'preview') {
    assert.ok(!('sdk_contract' in caps));
    assert.equal((await call('PUT','one',{manifest})).status,422);
    return;
  }
  assert.equal(caps.sdk_contract.targets[0].target,1);
  assert.equal(caps.sdk_contract.native['linux-x86_64'].status,'preview');
  if(mode==='dormant')assert.equal(caps.sdk_contract.recommended_target,undefined);
  // Retain a preview build to exercise deliberate and accidental downgrades.
  const preview = {...manifest,sdk:{major:1,api_major:1}};
  await ok('PUT','previous',{manifest:preview});
  await ok('PUT','previous/files/index.html','<!doctype html>Preview');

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
  const starts=async()=>(await json('/api/operator/health',{headers:memberHeaders})).sdk_starts;
  let game = await launch();
  assert.deepEqual(await starts(),[],'private beta launches are excluded');
  const active = mode==='active';
  const play = () => game.achievements.reportEarned(['forest_win']);
  assert.equal((await play()).status,active?'recorded':'unavailable');
  await game.leave();
  await ok('POST','one/publish',{});
  const library = await json('/api/library',{headers:memberHeaders});
  const card=library.apps.find(game=>game.id===app_id);
  assert.deepEqual(card.sdk_update,caps.sdk_contract.recommended_target===1
    ? {status:'current',from:'1.0',current:'1.0'} : undefined);
  assert.deepEqual((await ok('GET','one')).sdk_contract,receipt);
  game = await launch();
  assert.deepEqual(await starts(),[{build:app_id+'/one',launches:1,interactive:1}],'duplicate marks count once');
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
    await browserJourney(url,transport,()=>starterLaunch(json,post,memberHeaders.Host));
    game = await launch();
    assert.deepEqual((await game.saves.load('exit')).data,['save_now','closing']);
    await game.leave();
  }
  features['bests.v1'].items[0].rules = 2;
  await stage('changed');
  assert.equal((await call('POST','changed/publish',{})).status,409);
  const legacy={...manifest};delete legacy.sdk;
  await ok('PUT','legacy',{manifest:legacy});
  await ok('PUT','legacy/files/index.html','<!doctype html>Legacy');
  for (const id of ['previous','legacy']) {
    const rejected=await call('POST',id+'/publish',{});
    assert.equal(rejected.status,409);
    assert.match((await rejected.json()).error,/allow_sdk_downgrade/);
  }
  const activeBuild=async()=>(await json('/api/library',{headers:memberHeaders})).apps.find(g=>g.id===app_id).build;
  assert.equal(await activeBuild(),'one');
  await ok('POST','previous/publish',{allow_sdk_downgrade:true});
  assert.equal(await activeBuild(),'previous');
}

// The test controls the publisher binary and the local transport. No author
// credentials, external hostname or project directory are accepted.
async function starterLaunch(json,post,Host) {
  const {execFileSync}=await import('node:child_process');
  const {mkdtemp,readFile,readdir,rm}=await import('node:fs/promises');
  const {tmpdir}=await import('node:os');
  const {join}=await import('node:path');
  const root=await mkdtemp(join(tmpdir(),'infuser-starter-'));
  try {
    execFileSync(process.env.INFUSER_TEST_PUBLISHER,['sdk','init',root,'--engine','web','--target','1']);
    const {title,play_modes,sdk,cloud_saves}=JSON.parse(await readFile(join(root,'infuser.game.json')));
    const {app_id,setup_code}=await json('/api/my-games',post({title}));
    const {token}=await json('/api/publisher/claim',post({app_id,token:setup_code.slice('infuser_setup_'.length)}));
    const headers={Host,Authorization:'Bearer '+token,'Content-Type':'application/json'};
    const base='/api/publisher/apps/'+app_id+'/builds/starter';
    const manifest={schema_version:1,app_id,title,play_modes,solo_runtime:'client_only',sdk,cloud_saves};
    await json(base,{method:'PUT',headers,body:JSON.stringify({manifest})});
    for(const name of await readdir(join(root,'web'))) {
      await json(base+'/files/'+name,{method:'PUT',headers,body:await readFile(join(root,'web',name))});
    }
    await json(base+'/publish',{method:'POST',headers,body:'{}'});
    return async ()=>(await json('/api/apps/'+app_id+'/launch',post({}))).url;
  } finally { await rm(root,{recursive:true,force:true}); }
}

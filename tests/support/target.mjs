import assert from 'node:assert/strict';

import {assertV1} from './sdk_v1_contract.mjs';

// Run the same game with a preview host, a dormant provider and a live one.
export async function pilot({mode,open,transport,memberHeaders,json}) {
  const post = data => ({method:'POST',headers:memberHeaders,body:JSON.stringify(data)});
  if(mode==='before-require'||mode==='require'||mode==='require_web_v1')return requireJourney({mode,open,transport,json,post,memberHeaders});
  const {app_id,setup_code,recommended_sdk_target,required_sdk_target} = await json('/api/my-games',post({title:'Pilot Race'}));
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
  assert.equal(required_sdk_target,undefined);
  assert.equal(caps.sdk_contract?.required_target,undefined);
  assert.equal(caps.max_files,8192);
  if (mode === 'preview') {
    assert.ok(!('sdk_contract' in caps));
    assert.equal((await call('PUT','one',{manifest})).status,422);
    return;
  }
  assert.equal(caps.sdk_contract.status,'stable');
  assert.equal(caps.sdk_contract.targets[0].target,1);
  assert.equal(caps.sdk_contract.native['linux-x86_64'].status,'preview');
  if(mode==='dormant')assert.equal(caps.sdk_contract.recommended_target,undefined);
  // Retain a preview build to exercise deliberate and accidental downgrades.
  const preview = {...manifest,sdk:{major:1,api_major:1}};
  await ok('PUT','previous',{manifest:preview});
  await ok('PUT','previous/files/index.html','<!doctype html>Preview');

  await ok('POST','previous/publish',{});
  {
    const published=await json('/api/library',{headers:memberHeaders});
    assert.equal(published.apps.find(game=>game.id===app_id).sdk_level,'Preview v1');
  }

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
  {
    const held=await json('/api/library',{headers:memberHeaders});
    const live=held.apps.find(game=>game.id===app_id);
    assert.equal(live.build,'previous');
    assert.equal(live.sdk_level,'Preview v1','a held beta does not change the published SDK level');
  }
  const launch = async (guest=false,member='admin',beta=false) => {
    const {context,sdk} = await open(guest,'current',null,app_id,member,beta);
    await assertV1(sdk,context,mode==='active' && !guest);
    assert.ok(!JSON.stringify(context).includes('Secret champion'));
    assert.equal(sdk.supports('achievements.v1'),mode==='active' && !guest);
    assert.equal((await sdk.lifecycle.mark('interactive')).status,'accepted');
    assert.equal((await sdk.lifecycle.mark('interactive')).status,'accepted');
    return sdk.Infuser;
  };
  const starts=async()=>(await json('/api/operator/health',{headers:memberHeaders})).sdk_starts;
  let game = await launch(false,'admin',true);
  assert.deepEqual(await starts(),[],'private beta launches are excluded');
  const active = mode==='active';
  const readBest = () => game.bests.get('forest_ms');
  if (active) {
    assert.deepEqual(await game.bests.report('forest_ms',0),{status:'recorded',value:0});
    assert.deepEqual(await readBest(),{status:'ok',value:0});
  }
  const play = () => game.achievements.reportEarned(['forest_win']);
  assert.equal((await play()).status,active?'recorded':'unavailable');
  await game.leave();
  await ok('POST','one/publish',{});
  const library = await json('/api/library',{headers:memberHeaders});
  const card=library.apps.find(game=>game.id===app_id);
  assert.equal(card.sdk_level,'1.0');
  assert.deepEqual(card.sdk_update,caps.sdk_contract.recommended_target===1
    ? {status:'current',from:'1.0',current:'1.0'} : undefined);
  assert.deepEqual((await ok('GET','one')).sdk_contract,receipt);
  game = await launch();
  assert.deepEqual(await starts(),[{build:app_id+'/one',launches:1,interactive:1}],'duplicate marks count once');
  assert.deepEqual(await readBest(),active?{status:'ok',value:null}:{status:'unavailable'});
  if(active){
    assert.equal((await game.bests.get('unknown')).status,'rejected');
    assert.equal((await fetch('/_infuser/api/v1/bests/v1/unknown')).status,422);
  }
  const list = () => game.achievements.list();
  assert.deepEqual(await list(),active?{status:'ok',ids:[]}:{status:'unavailable'});
  assert.deepEqual(await game.achievements.reportEarned([]),{status:'skipped'});
  assert.deepEqual(await game.saves.load('progress'),{version:0,data:null});
  assert.deepEqual(await game.saves.save('progress',{medals:['forest_win']},0),{version:1});
  assert.deepEqual(await game.saves.load('progress'),{version:1,data:{medals:['forest_win']}});
  await assert.rejects(game.saves.save('progress',{},0),e=>e.status===409);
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
  assert.deepEqual(await readBest(),{status:'unavailable'});
  assert.equal((await (await fetch('/_infuser/api/v1/bests/v1/forest_ms')).json()).status,'unavailable');
  assert.equal((await list()).status,'unavailable');
  assert.equal((await play()).status,'unavailable');
  const direct = await fetch('/_infuser/api/v1/achievements/v1/earned');
  assert.equal((await direct.json()).status,'unavailable');
  await game.leave();
  game = await launch(false,'user');
  if (active) assert.deepEqual(await readBest(),{status:'ok',value:null});
  if (active) assert.deepEqual((await list()).ids,[]);
  await game.leave();
  game = await launch();
  assert.deepEqual((await game.saves.load('progress')).data.medals,['forest_win']);
  if (active) assert.deepEqual(await readBest(),{status:'ok',value:40});
  if (active) assert.deepEqual((await list()).ids,['forest_win','start']);
  await game.leave();
  if (active && process.env.INFUSER_SDK_BROWSER==='1') {
    const {browserJourney} = await import('./target_browser.mjs');
    const {url} = await json('/api/apps/'+app_id+'/launch',post({}));
    await browserJourney(url,transport,(example,isolated)=>starterLaunch(json,post,memberHeaders.Host,example,isolated));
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
  assert.equal((await call('POST','legacy/publish',{allow_sdk_downgrade:true})).status,409);
  const activeBuild=async()=>(await json('/api/library',{headers:memberHeaders})).apps.find(g=>g.id===app_id).build;
  assert.equal(await activeBuild(),'one');
  features['bests.v1'].items[0].rules=1;
  const awards=features['achievements.v1'].items;
  awards[0].name='Corrected label';
  await stage('edit');await ok('POST','edit/publish',{});
  awards.shift();
  await stage('retire');await ok('POST','retire/publish',{});
  awards.push({id:'forest_win',name:'Beat the desert'});
  await stage('reuse');
  const reassigned=await call('POST','reuse/publish',{});
  assert.equal(reassigned.status,409);
  assert.match((await reassigned.json()).error,/retired/);
  assert.equal(await activeBuild(),'retire');
  await ok('POST','one/publish',{});
  assert.equal(await activeBuild(),'one');
  if (active) {
    game=await launch();
    assert.deepEqual((await list()).ids,['forest_win','start']);
    await game.leave();
  }
  await ok('POST','previous/publish',{allow_sdk_downgrade:true});
  assert.equal(await activeBuild(),'previous');
}

// The test controls the publisher binary and the local transport. No author
// credentials, external hostname or project directory are accepted.
async function starterLaunch(json,post,Host,example,cross_origin_isolation=false) {
  const {execFileSync}=await import('node:child_process');
  const {cp,mkdtemp,readFile,readdir,rm}=await import('node:fs/promises');
  const {tmpdir}=await import('node:os');
  const {join}=await import('node:path');
  const root=await mkdtemp(join(tmpdir(),'infuser-starter-'));
  try {
    if (example === 'moonhop' || example === 'stone-run') {
      const src = new URL('../../examples/'+example+'/',import.meta.url);
      for (const name of ['infuser.game.json','web']) {
        await cp(new URL(name,src),join(root,name),{recursive:true});
      }
    } else {
      execFileSync(process.env.INFUSER_TEST_PUBLISHER,['sdk','init',root,'--engine','web','--target','1']);
      if(!process.env.SDK_TEST_PHASE)await checkHostedSlot(root);
    }
    const {title:name,play_modes,sdk,cloud_saves}=JSON.parse(await readFile(join(root,'infuser.game.json')));
    const title=cross_origin_isolation ? name+' Isolated' : name;
    const {app_id,setup_code}=await json('/api/my-games',post({title}));
    const {token}=await json('/api/publisher/claim',post({app_id,token:setup_code.slice('infuser_setup_'.length)}));
    const headers={Host,Authorization:'Bearer '+token,'Content-Type':'application/json'};
    const base='/api/publisher/apps/'+app_id+'/builds/starter';
    const manifest={schema_version:1,app_id,title,play_modes,solo_runtime:'client_only',sdk,cloud_saves};
    await json(base,{method:'PUT',headers,body:JSON.stringify({manifest,cross_origin_isolation})});
    for(const name of await readdir(join(root,'web'))) {
      await json(base+'/files/'+name,{method:'PUT',headers,body:await readFile(join(root,'web',name))});
    }
    await json(base+'/publish',{method:'POST',headers,body:'{}'});
    return async (guest=false)=>(await json('/api/apps/'+app_id+'/launch',post({guest}))).url;
  } finally { await rm(root,{recursive:true,force:true}); }
}

// A standalone-capable game must see the hosted frame during --playtest.
// Require the actual empty-slot shape on one run and the outage on the other.
async function checkHostedSlot(root) {
  const {execFileSync}=await import('node:child_process');
  const {mkdir,writeFile,copyFile}=await import('node:fs/promises');
  const dir=root+'/slots';
  await mkdir(dir+'/web',{recursive:true});
  const {brotliCompressSync,gzipSync}=await import('node:zlib');
  const wasm=Buffer.from('0061736d01000000','hex');
  await writeFile(dir+'/web/check.wasm.gz',gzipSync(wasm));
  await writeFile(dir+'/web/check.wasm.br',brotliCompressSync(wasm));
  await writeFile(dir+'/infuser.game.json',JSON.stringify({title:'Slot',play_modes:['solo'],web_dir:'web',cross_origin_isolation:true,
    sdk:{target:1,required_capabilities:['identity.v1','saves.v1']}}));
  await copyFile(new URL('../../sdk/optional.js',import.meta.url),dir+'/web/optional.js');
  await writeFile(dir+'/web/index.html',`<script type="module">
    import {connectInfuser} from './optional.js';
    const sdk=await connectInfuser();
    if(!crossOriginIsolated || typeof SharedArrayBuffer!=='function')throw Error('Expected shared memory');
    const worker=new Worker(URL.createObjectURL(new Blob(['postMessage(crossOriginIsolated)'],{type:'text/javascript'})));
    if(!await new Promise(resolve=>{worker.onmessage=e=>resolve(e.data);}))throw Error('Expected an isolated worker');
    worker.terminate();
    for(const suffix of ['gz','br'])await WebAssembly.instantiateStreaming(fetch('/check.wasm.'+suffix));
    if(!sdk?.supports('saves.v1'))throw Error('Not a hosted slot game');
    try{
      const slot=await sdk.saves.load('progress');
      if(slot.data!==null||slot.version!==0)throw Error('Invalid slot');
    }catch(error){if(error.status!==503)throw error;}
    await sdk.lifecycle.mark('interactive');
  </script>`);
  const output=execFileSync(process.env.INFUSER_TEST_PUBLISHER,
    ['sdk','check',dir,'--offline','--playtest'],{encoding:'utf8'});
  assert.match(output,/Reached interactive/);
  assert.match(output,/Unavailable save reached recovery/);
}

// Restart the same disposable catalog under strict admission, retaining the
// publisher credential and a real player's legacy save across the restart.
async function requireJourney({mode,open,transport,json,post,memberHeaders}) {
  const fs=await import('node:fs/promises');
  const file=process.env.INFUSER_TEST_ROOT+'/test-connection.json';
  const setup=await json('/api/my-games',post({title:mode==='require'?'New Race':'Old Race'}));
  const reserve=async()=>{
    const {app_id,setup_code}=setup;
    const {token}=await json('/api/publisher/claim',post({app_id,token:setup_code.slice('infuser_setup_'.length)}));
    return {app_id,token};
  };
  const client=({app_id,token})=>{
    const headers={Host:memberHeaders.Host,Authorization:'Bearer '+token,'Content-Type':'application/json'};
    const root='/api/publisher/apps/'+app_id+'/builds/';
    const stage=async(id,sdk,files=[],managed=false)=>{
      const manifest={schema_version:1,app_id,title:app_id,play_modes:['solo'],solo_runtime:'client_only',sdk};
      const server=managed?{image:'sha256:'+'a'.repeat(64),container_port:8080,web:true}:undefined;
      if(managed)Object.assign(manifest,{solo_runtime:'shared_server',server_start:'on_demand',
        sessions:{policy:'multiple',max_players_per_session:2}});
      await json(root+id,{method:'PUT',headers,body:JSON.stringify({manifest,server})});
      await json(root+id+'/files/index.html',{method:'PUT',headers,body:'<!doctype html>Race'});
      for(const file of files)await json(root+id+'/files/'+file,{method:'PUT',headers,body:'test'});
    };
    const publish=async(id,body={},expected=200)=>{
      const r=await transport(root+id+'/publish',{method:'POST',headers,body:JSON.stringify(body)});
      const result=await r.json();
      assert.equal(r.status,expected,JSON.stringify(result));
      if(expected===422)assert.match(result.error,/sdk-upgrades.md/);
      return result;
    };
    return {stage,publish,headers};
  };
  if(mode==='before-require'){
    const saved=await reserve();
    await fs.writeFile(file,JSON.stringify(saved),{mode:0o600});
    const {stage,publish}=client(saved);
    await stage('earlier');await publish('earlier');
    await stage('old');await publish('old');
    await stage('private');await publish('private',{beta:true});
    await stage('held');await publish('held',{beta:true});
    const {sdk}=await open(false,false,null,saved.app_id);
    await sdk.saves.save('progress',{points:21},0);await sdk.leave();
    return;
  }
  assert.equal(setup.required_sdk_target,1);
  assert.equal(setup.recommended_sdk_target,1);
  const fresh=client(await reserve());
  await fresh.stage('old');
  await fresh.publish('old',{},422);
  // A pre-rules publisher sends the unmodified export. Original require
  // stays exact even though the Library now offers the owner an upgrade.
  await fresh.stage('godot',undefined,['run.wasm','run.pck']);
  await fresh.publish('godot',{},422);
  await fresh.stage('managed',{major:1,api_major:1,required_capabilities:['sessions.v1','connections.websocket.v1']},[],true);
  await fresh.publish('managed',{},mode==='require_web_v1'?422:200);
  if(mode==='require'){
    const game=(await json('/api/library',{headers:memberHeaders})).apps.find(g=>g.id===setup.app_id);
    assert.equal(game.sdk_update.status,'available');
    assert.equal(game.sdk_update.required,undefined);
  }
  await fresh.stage('wasm',undefined,['run.wasm']);
  if(mode==='require_web_v1'){
    const caps=await json('/api/publisher/capabilities',{headers:fresh.headers});
    assert.equal(caps.sdk_contract.required_target,1);
    assert.equal(caps.sdk_contract.eligibility.required_target_scope,'web_v1');
    assert.ok(caps.sdk_contract.eligibility.supported.includes('managed_sessions'));
    await fresh.publish('wasm',{},422);
    await fresh.stage('target',{target:1},['run.wasm']);
    await fresh.publish('target');
    return;
  }
  await fresh.publish('wasm');
  const wasm=(await json('/api/library',{headers:memberHeaders})).apps.find(g=>g.id===setup.app_id);
  assert.equal(wasm.sdk_level,'Legacy');
  assert.equal(wasm.sdk_update.status,'available');
  assert.equal(wasm.sdk_update.required,undefined);
  await fresh.stage('new',{target:1});
  await fresh.publish('new');
  const saved=JSON.parse(await fs.readFile(file));
  const {stage,publish,headers}=client(saved);
  const card=async()=>(await json('/api/library',{headers:memberHeaders})).apps.find(g=>g.id===saved.app_id);
  const caps=await json('/api/publisher/capabilities',{headers});
  assert.equal(caps.sdk_contract.required_target,1);
  assert.equal(caps.sdk_contract.eligibility.version,1);
  assert.ok(caps.sdk_contract.eligibility.supported.includes('browser_wasm'));
  assert.equal(caps.sdk_contract.eligibility.required_target_scope,'original');
  assert.equal((await card()).sdk_update.required,true);
  await json('/api/publisher/apps/'+saved.app_id+'/metadata',{method:'PATCH',headers,
    body:JSON.stringify({description:'Still playable'})});
  assert.equal((await card()).description,'Still playable');
  await stage('preview',{major:1,api_major:1});
  for(const body of [{},{beta:true},{allow_sdk_downgrade:true}])await publish('preview',body,422);
  assert.equal((await card()).build,'old');
  for(const version of [false,'current']){
    if(version){
      await stage('upgrade',{target:1});
      await publish('upgrade');
      assert.equal((await card()).sdk_level,'1.0');
      assert.equal((await card()).sdk_update.status,'current');
      assert.equal((await card()).beta.build,'held','a routine upgrade leaves the previous beta intact');
    }
    const {sdk}=await open(false,version,null,saved.app_id);
    assert.deepEqual((await sdk.saves.load('progress')).data,{points:21});
    await sdk.leave();
  }
  const unverified=await publish('earlier',{allow_sdk_downgrade:true},422);
  assert.match(unverified.error,/recorded as live/);
  await publish('private',{allow_sdk_downgrade:true},422);
  assert.equal((await card()).build,'upgrade');
  await publish('old',{},422);
  await publish('old',{allow_sdk_downgrade:true});
  assert.equal((await card()).build,'old');
}

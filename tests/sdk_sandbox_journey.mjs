// cargo build --locked --bin infuser && node tests/sdk_sandbox_journey.mjs
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtemp, rm, writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createInterface} from 'node:readline';
const {chromium} = await import(process.env.INFUSER_PLAYWRIGHT || '../services/peerjs/node_modules/playwright/index.mjs');
const browser = await chromium.launch({executablePath:process.env.INFUSER_CHROMIUM,
  args:['--no-proxy-server','--host-resolver-rules=MAP *.localhost 127.0.0.1, MAP * ~NOTFOUND, EXCLUDE 127.0.0.1']});
const errors = [];
async function sandbox(project, test, ...options) {
  const child = spawn(process.env.INFUSER_PUBLISHER_BIN || 'target/debug/infuser',
    ['sdk','sandbox',project,...options],{stdio:['ignore','pipe','inherit']});
  const exited = once(child,'exit');
  const context = await browser.newContext();
  context.on('page',page=>page.on('pageerror',error=>errors.push(error.message)));
  try {
    const lines = createInterface({input:child.stdout});
    const [line] = await Promise.race([once(lines,'line'),exited.then(()=>{throw Error('Sandbox exited before ready');})]);
    const url = new URL(JSON.parse(line).url);
    assert.equal(url.hostname,'127.0.0.1');
    const endpoint = new URL('/control',url);
    const headers = {'X-Sandbox':url.hash.slice(1)};
    const post = (data,extra={})=>fetch(endpoint,{method:'POST',headers:{...headers,...extra},body:JSON.stringify(data)});
    async function call(action,fields={}) {
      const result = await post({action,...fields});
      const value = await result.json();
      assert.equal(result.status,200,value.error);
      return value;
    }
    assert.equal((await post({action:'state'},{'X-Sandbox':''})).ok,false);
    assert.equal((await post({action:'launch'},{Origin:'https://evil.example'})).ok,false);
    assert.equal((await post({action:'launch',player:'operator'})).ok,false);
    assert.deepEqual((await call('state')).sessions,[]);
    await test(await context.newPage(),url,call);
  } finally {
    await context.close();
    child.kill('SIGINT');
    await exited;
  }
}

async function moonhop(page,url,call) {
  await page.goto(url.href);
  await page.getByRole('heading',{name:'Moonhop'}).waitFor();
  await page.selectOption('#initial','load');
  const [win] = await Promise.all([page.waitForEvent('popup'),page.click('#launch')]);
  const game = win.frameLocator('#game');
  await game.getByText(/Progress unconfirmed/).waitFor();
  const id = await page.inputValue('#session');
  const read = id=>call('read',{id,slot:'journey'});
  assert.equal((await read(id)).version,0);
  async function fault(value) {
    await Promise.all([page.waitForResponse(r=>r.request().postDataJSON()?.action==='fault'),page.selectOption('#fault',value)]);
  }
  await fault('none');
  await game.locator('#jump').click();
  await game.getByText(/Jump one stone/).waitFor();
  await fault('lost');
  for (const key of ['x','z','z','x']) await win.keyboard.press(key);
  await game.getByText(/Progress unconfirmed/).waitFor();
  const first = {schema:1,cleared:1};
  assert.deepEqual(await read(id),{version:1,data:first});
  await fault('none');
  await game.locator('#jump').click();
  await game.getByText('Lake 2').waitFor();
  assert.equal((await read(id)).version,1);
  const events = (await call('state')).events;
  assert.equal(events.filter(e=>e.path==='lifecycle/v1/interactive').length,1);
  assert.ok(events.some(e=>e.lost && e.status===503 && e.method==='PUT'));
  await page.fill('#slot','journey');
  await page.click('#read');
  await page.getByText('Loaded version 1').waitFor();
  assert.deepEqual(JSON.parse(await page.inputValue('#data')),first);
  await page.fill('#data','{"schema":1,"cleared":3}');
  await page.click('#save');
  await page.getByText('Wrote version 2').waitFor();
  const prefs = {muted:true,gain:0.25,textScale:1.35};
  assert.deepEqual(await win.frames()[1].evaluate(async value=>
    (await import('/_infuser/sdk/v1.js')).environment.configure(value),prefs), {persisted:true});
  const other = await call('launch',{player:'river'});
  async function settings(launch) {
    await page.goto(launch.url);
    return page.frames()[1].evaluate(async()=>{
      const {muted,gain,textScale}=await (await import('/_infuser/sdk/v1.js')).environment.prepare();
      return {muted,gain,textScale};
    });
  }
  assert.deepEqual(await settings(other),prefs);
  assert.equal((await read(other.id)).data.cleared,3);
  const guest = await call('launch',{player:'guest'});
  for (const launch of [guest,await call('launch',{player:'sky'})]) {
    assert.deepEqual(await settings(launch),{muted:false,gain:1,textScale:1});
  }
  await call('save',{id:guest.id,slot:'journey',data:first});
  for (const player of ['guest','sky']) {
    assert.equal((await read((await call('launch',{player})).id)).version,0);
  }
  assert.equal((await read(id)).version,2);
  await page.goto(guest.url);
  assert.deepEqual(await page.frames()[1].evaluate(async()=>{
    const {ready,avatars}=await import('/_infuser/sdk/v1.js');
    const {guest,avatar}=await ready;
    return [guest,avatar,avatars.url(avatar)];
  }),[true,null,null]);
}

async function checkpoints(page,url,call) {
  const {id,url:game} = await call('launch',{fault:'startup'});
  const ready = page.waitForResponse(r=>r.url().endsWith('/context'));
  await page.goto(game);
  assert.equal((await ready).status(),503);
  const frame = page.frames()[1];
  const fault = fault=>call('fault',{id,fault});
  await fault('none');
  assert.equal(await frame.evaluate(async ()=>(await (await import('/_infuser/sdk/v1.js')).retryReady()).name),'River');
  const portraits = await frame.evaluate(async () => {
    const {ready, supports, avatars} = await import('/_infuser/sdk/v1.js');
    const {avatar} = await ready;
    const sizes = [];
    for (const size of [128,256]) {
      const image = new Image();
      image.src = avatars.url(avatar,size);
      await image.decode();
      const canvas = document.createElement('canvas');
      const ctx = canvas.getContext('2d');
      ctx.drawImage(image,0,0);
      ctx.getImageData(0,0,1,1); // A cross-origin image would taint the canvas.
      sizes.push([image.naturalWidth,image.naturalHeight]);
    }
    return {
      avatar, supported:supports('avatars.v1'), sizes, url:avatars.url(avatar),
      invalid:[null,'','../river','foo/bar'].map(id=>avatars.url(id)).concat(avatars.url(avatar,64)),
      unknown:(await fetch(avatars.url('missing-preset'))).status,
      wrongSize:(await fetch(avatars.url(avatar).replace('128.webp','64.webp'))).status,
      fallback:avatars.fallback('  River Lake Sky ', 'a'), emoji:avatars.fallback('🎮x!').initials
    };
  });
  assert.deepEqual(portraits,{
    avatar:'loot-raccoon', supported:true, sizes:[[128,128],[256,256]],
    url:'/_infuser/assets/avatars/loot-raccoon/128.webp',
    invalid:[null,null,null,null,null], unknown:404, wrongSize:404,
    fallback:{initials:'RS',background:'#44405e'}, emoji:'🎮X'
  });
  const data = {'save.json':{level:1},'map.bin':{base64:'AAEC'}};
  const read = ()=>call('read',{id,group:'level'});
  const commit = () => frame.evaluate(async files=>{
    const {cloud} = await import('/_infuser/sdk/v1.js');
    try {return await cloud.commit('level',{expectedRevision:null,commitId:'test-receipt-001',files});}
    catch (error) {return error.status;}
  },data);
  await fault('write');
  assert.equal(await commit(),503);
  assert.equal((await read()).revision,null);
  await fault('lost');
  assert.equal(await commit(),503);
  const saved = await read();
  assert.deepEqual(saved.files,data);
  await fault('none');
  assert.equal((await commit()).revision,saved.revision);
  await call('save',{id,group:'level',data:{...data,'save.json':{level:3}}});
  const conflict = await frame.evaluate(async ({saved})=>{
    const {cloud} = await import('/_infuser/sdk/v1.js');
    return cloud.commit('level',{expectedRevision:saved.revision,commitId:'test-receipt-002',
      files:{...saved.files,'save.json':{level:2}}});
  },{saved});
  assert.equal(conflict.status,'conflict');
  assert.equal((await read()).files['save.json'].level,3);
  assert.equal((await read()).conflicts.length,1);
}

async function legacy(dir) {
  // A pre-existing server owns its protocol and never gets a game credential.
  const server = createServer((req,res)=>{
    res.setHeader('Set-Cookie','leak=1');
    res.end(JSON.stringify({url:req.url,auth:req.headers.authorization,cookie:req.headers.cookie}));
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  try {
    await writeFile(join(dir,'infuser.game.json'),JSON.stringify({
      title:'Legacy server',play_modes:['solo'],solo_runtime:'shared_server',server_start:'on_demand'
    }));
    await sandbox(dir,async (page,_,call)=>{
      const game = await call('launch');
      await page.goto(game.url);
      const frame = page.frames()[1];
      await frame.locator('script[src="/_infuser/sdk.js"]').waitFor({state:'attached'});
      const local = await frame.evaluate(async ()=>{
        const signal = AbortSignal.timeout(10000);
        const path = '/_infuser/runtime/v1';
        let status = await (await fetch(path,{method:'POST',signal})).json();
        while (status.state === 'starting') {
          await new Promise(resolve=>setTimeout(resolve,250));
          status = await (await fetch(path,{signal})).json();
        }
        return status.endpoint?.url;
      });
      assert.equal(local,new URL('/_infuser/server',game.url).href);
      const response = await frame.evaluate(async ()=>{
        document.cookie='private=value';
        return (await fetch('/_infuser/server/test?item=1')).json();
      });
      assert.deepEqual(response,{url:'/test?item=1'});
      assert.ok(!await frame.evaluate(()=>document.cookie.includes('leak=')));
    },'--server-port',String(server.address().port));
  } finally { server.close(); }
}

const dir = await mkdtemp(join(tmpdir(),'infuser-journey-'));
try {
  if (process.env.INFUSER_BEVY_BROWSER) {
    await sandbox('examples/stone-run',async (page,url,call)=>{
      const game = await call('launch',{fault:'load'});
      await page.goto(game.url);
      const frame = page.frames()[1];
      await frame.getByText(/Progress unconfirmed/).waitFor();
      assert.equal((await call('read',{id:game.id,slot:'run'})).version,0);
      await call('fault',{id:game.id,fault:'none'});
      await frame.locator('#retry').click();
      await frame.getByText('Stone 0').waitFor();
      await frame.locator('#walk').click();
      await frame.getByText('Stone 1').waitFor();
      await call('fault',{id:game.id,fault:'lost'});
      await page.keyboard.press('z');
      await frame.getByText(/Progress unconfirmed/).waitFor();
      await call('fault',{id:game.id,fault:'none'});
      await frame.locator('#retry').click();
      await frame.getByText('Stone 3').waitFor();
      await page.reload();
      await page.frameLocator('#game').getByText('Stone 3').waitFor();
      const future={schema:2,stone:3,collectibles:[1]};
      const saved={id:game.id,slot:'run'};
      await call('save',{...saved,data:future});
      await page.reload();
      await page.frameLocator('#game').getByText(/Progress unconfirmed/).waitFor();
      assert.ok(await page.frameLocator('#game').locator('#walk').isDisabled());
      assert.deepEqual((await call('read',saved)).data,future);
      console.log('PASS Bevy Wasm · input, failed read, lost reply and reload');
    });
  }
  await sandbox('examples/moonhop',moonhop);
  await writeFile(join(dir,'index.html'),'<!doctype html><title>Checkpoint lab</title>');
  await writeFile(join(dir,'infuser.game.json'),JSON.stringify({
    title:'Checkpoint lab',play_modes:['solo'],sdk:{major:1,api_major:1,required_capabilities:['identity.v1','cloud_checkpoints.v1']},
    cloud_saves:{groups:[{id:'level',label:'Level',files:[{path:'save.json',format:'json'},{path:'map.bin',format:'binary'}]}]}
  }));
  await sandbox(dir,checkpoints);
  await legacy(dir);
  await writeFile(join(dir,'probe.wasm'),Buffer.from('0061736d01000000','hex'));
  for (const [setting,pack,expected] of [[undefined,false,false],[true,false,true],[false,true,false],[undefined,true,true]]) {
    if (pack) await writeFile(join(dir,'level.pck'),'pack');
    await writeFile(join(dir,'infuser.game.json'),JSON.stringify({
      title:'Isolation test',play_modes:['solo'],sdk:{target:1},cross_origin_isolation:setting
    }));
    await sandbox(dir,async(page,url,call)=>{
      await page.goto(url.href);
      assert.equal(await page.evaluate(()=>crossOriginIsolated),true);
      await page.goto((await call('launch')).url);
      assert.equal(await page.evaluate(()=>crossOriginIsolated),expected);
      const state=await page.frames()[1].evaluate(async()=>{
        const response = await fetch('/probe.wasm');
        await WebAssembly.instantiateStreaming(response);
        const worker=new Worker(URL.createObjectURL(new Blob(['postMessage(crossOriginIsolated)'],{type:'text/javascript'})));
        const threaded=await new Promise((resolve,reject)=>{worker.onmessage=e=>resolve(e.data);worker.onerror=reject;});
        worker.terminate();
        return [response.headers.get('content-type'),crossOriginIsolated,typeof SharedArrayBuffer,threaded];
      });
      assert.deepEqual(state,['application/wasm',expected,expected?'function':'undefined',expected]);
    });
  }
  assert.deepEqual(errors,[]);
  console.log('PASS offline sandbox · Moonhop recovery, player isolation, preview checkpoints, replay, conflicts and legacy server');
} finally {
  await browser.close();
  await rm(dir,{recursive:true,force:true});
}

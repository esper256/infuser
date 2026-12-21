// Disposable Docker only. The controller fixture and HTTPS proxy bind to loopback.
import assert from 'node:assert/strict';
import {execFile,spawn} from 'node:child_process';
import {once} from 'node:events';
import {cp,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {promisify} from 'node:util';
import {setTimeout as delay} from 'node:timers/promises';
import {startProxy,chromium,browserOptions} from './support/dedicated_browser.mjs';

const run=promisify(execFile);
const root=await mkdtemp(join(tmpdir(),'hosted-duels-'));
const project=join(root,'game');
const ready=join(root,'ready.json');
const credentials=join(root,'credentials.json');
const fixture=spawn('target/debug/examples/dedicated_fixture',
  ['examples/sun-vault/dist',ready,'--hosted-executable'],{stdio:'inherit'});
const exit=once(fixture,'exit');
let browser,proxy;
async function until(check,label,timeout=45000){
  const end=Date.now()+timeout;
  while(Date.now()<end){
    if(fixture.exitCode!==null)throw Error('Fixture exited');
    const value=await check();
    if(value)return value;
    await delay(250);
  }
  throw Error('Timed out waiting for '+label);
}
try {
  const config=await until(async()=>JSON.parse(await readFile(ready,'utf8').catch(e=>{
    if(e.code==='ENOENT')return 'null';
    throw e;
  })),'disposable controller');
  proxy=await startProxy(config);
  const port=proxy.address().port;
  const origin='https://games.example.com:'+port;
  await writeFile(credentials,JSON.stringify({app_id:config.app_id,token:config.token,
    api_url:'https://127.0.0.1:'+port}),{mode:0o600});
  for(const part of ['infuser.game.json','web','server-dist']){
    await cp(join('examples/sun-vault/dist',part),join(project,part),{recursive:true});
  }
  async function publish(){
    const {stdout}=await run('target/debug/infuser',['publish',credentials,project,'--ca-cert',config.cert],{timeout:120000});
    const build=stdout.match(/Server packaging queued\. Build: ([a-z0-9-]+)/)?.[1];
    assert.ok(build,stdout);
    return build;
  }
  async function api(path,body){
    const response=await fetch(config.api+'/api/publisher/apps/'+config.app_id+path,{
      headers:{Authorization:'Bearer '+config.token,'Content-Type':'application/json'},
      ...(body?{method:'POST',body:JSON.stringify(body)}:{})});
    const data=await response.json();
    assert.ok(response.ok,JSON.stringify(data));
    return data;
  }
  const build=id=>api('/builds/'+id);
  const path=join(project,'infuser.game.json');
  const manifest=JSON.parse(await readFile(path,'utf8'));
  manifest.server.idle_seconds=1;
  const preview=structuredClone(manifest);
  delete preview.sdk.target;
  Object.assign(preview.sdk,{major:1,api_major:1});
  await writeFile(path,JSON.stringify(preview));
  await assert.rejects(publish(),err=>err.stderr?.includes('docs/sdk-upgrades.md')&&!err.stdout.includes('Server packaging queued'));
  await writeFile(path,JSON.stringify(manifest));
  const a=await publish();
  assert.equal((await build(a)).publication_state,'published');
  browser=await chromium.launch(browserOptions);
  const errors=[];
  async function launch(member,expected,joinFriend=false){
    const context=await browser.newContext({ignoreHTTPSErrors:true});
    await context.addCookies([{name:'member',value:member,url:origin}]);
    const main=await context.newPage();
    await main.addLocatorHandler(main.locator('#profile-dialog[open]'),()=>main.getByLabel('Close profile picture picker',{exact:true}).click(),{times:1});
    await main.goto(origin+'/library');
    const next=context.waitForEvent('page');
    if(joinFriend){
      await main.getByRole('button',{name:'About Sun Vault',exact:true}).click();
      const dialog=main.getByRole('dialog',{name:'Sun Vault',exact:true});
      await dialog.getByLabel('Play options for Sun Vault',{exact:true}).click();
      await dialog.locator('.play-menu-items').getByRole('button',{name:'Join River',exact:true}).click();
    }else{
      await main.locator('#visible-games').getByRole('button',{name:'Play',exact:true}).click();
    }
    const page=await next;
    page.on('pageerror',err=>errors.push(err.message));
    await page.waitForURL('**/_infuser/play');
    const frame=await (await page.locator('#game').elementHandle()).contentFrame();
    await frame.locator(joinFriend?'#hand button':'#create').first().waitFor();
    assert.equal(await frame.evaluate(async()=>(await (await import('/_infuser/sdk/v1.js')).ready).build_id),expected);
    return frame;
  }
  const river=await launch('river',a);
  await river.locator('#swap').click();
  await river.locator('#save').click();
  await river.getByText('Deck saved',{exact:true}).waitFor();
  await river.locator('#create').click();
  await river.getByText('Waiting for your rival').waitFor();
  const advertised=async frame=>{
    const id=await frame.evaluate(()=>sessionStorage.getItem('table'));
    await until(()=>frame.evaluate(async id=>{
      const {presence}=await import('/_infuser/sdk/v1.js');
      return (await presence.get()).sessions.some(s=>s.id===id&&s.joinable&&s.players.length);
    },id),'exact table advertised');
    return id;
  };
  const first=await advertised(river);
  const sky=await launch('sky',a,true);
  assert.equal(await sky.evaluate(()=>sessionStorage.getItem('table')),first);
  await river.getByText('Choose a card').waitFor();
  const river2=await launch('river',a);
  await river2.locator('#create').click();
  await river2.getByText('Waiting for your rival').waitFor();
  const second=await advertised(river2);
  assert.notEqual(first,second);
  const sky2=await launch('sky',a);
  await sky2.locator('#browse').click();
  await sky2.locator(`#friends button[data-room="${second}"]`).click();
  for(const f of [river2,sky2])await f.getByText('Choose a card').waitFor();
  console.log('PASS HTTPS upload, registered server, Library and exact Join Friend');
  // A valid health endpoint alone must never permit gameplay.
  await run('cc',['-static','-o',join(project,'server-dist/duel'),'tests/fixtures/executable/health_only.c']);
  manifest.server.startup_seconds=12;
  await writeFile(path,JSON.stringify(manifest));
  const b=await publish();
  assert.notEqual(a,b);
  assert.equal((await build(b)).publication_state,'queued');
  assert.equal((await build(a)).publication_state,'published');
  const navigated=river.page().waitForEvent('framenavigated',f=>f===river);
  await river.evaluate(()=>location.reload());
  await navigated;
  await until(async()=>(await river.evaluate(async()=>(await import('/_infuser/sdk/v1.js')).sessions.resumable())).some(s=>s.session_id===first),'suspended seat');
  await river.locator('#resume').click();
  await river.getByText('Choose a card').waitFor();
  assert.equal(await river.evaluate(()=>sessionStorage.getItem('table')),first);
  for(const pair of [[river,sky],[river2,sky2]]){
    assert.equal((await build(b)).publication_state,'queued');
    for(let remaining=2;remaining>=0;remaining--){
      if(pair[0]===river2 && remaining===1){
        // The other table has finished. Lose both browsers for longer than
        // the fixture's 30-second lease and one-second idle threshold.
        const original=await Promise.all(pair.map(f=>f.evaluate(()=>sessionStorage.getItem('table'))));
        await Promise.all(pair.map(f=>f.page().context().close()));
        await delay(34000);
        assert.equal((await build(b)).publication_state,'queued');
        const fresh=await Promise.all(['river','sky'].map(who=>launch(who,a)));
        const list=f=>f.evaluate(async()=>(await import('/_infuser/sdk/v1.js')).sessions.resumable());
        const [mine,theirs]=await Promise.all(fresh.map(list));
        for(const seats of [mine,theirs]){
          assert.deepEqual(seats.map(s=>s.session_id),[second]);
          assert.ok(seats[0].claim_expires<=seats[0].until);
        }
        const attempt=(f,claim)=>f.evaluate(async claim=>{
          try{await (await import('/_infuser/sdk/v1.js')).sessions.connect({action:'recover',claim});return 'accepted';}
          catch(e){return e.code;}
        },claim);
        assert.equal(await attempt(fresh[1],mine[0].claim),'resume_expired');
        assert.equal((await list(fresh[0]))[0].until,mine[0].until);
        await Promise.all(fresh.map(f=>f.locator('#resume').click()));
        for(const f of fresh)await f.getByText('Choose a card').waitFor();
        assert.deepEqual(await Promise.all(fresh.map(f=>f.evaluate(()=>sessionStorage.getItem('table')))),original);
        pair.splice(0,2,...fresh);
        console.log('PASS both seats offline past idle, wrong-profile denial and recovery during drain');
      }
      await Promise.all(pair.map(frame=>frame.locator('#hand button').first().click()));
      for(const frame of pair)await frame.waitForFunction(n=>document.querySelectorAll('#hand button').length===n,remaining);
    }
    for(const frame of pair){
      await frame.getByText('Draw',{exact:true}).waitFor();
      await frame.locator('#leave').click();
      await frame.locator('#solo').waitFor();
    }
  }
  await until(async()=>(await build(b)).publication_state==='published','paired activation');
  assert.equal((await build(a)).publication_state,'retained');
  const broken=await launch('river',b);
  await broken.locator('#create').click();
  const failure=await until(async()=>{
    const {runtime}=await api('/server-diagnostics');
    assert.notEqual(runtime.phase,'ready');
    return runtime.phase==='failed'&&runtime;
  },'registration failure');
  assert.match(failure.error,/register/);
  assert.ok(failure.retry_at>failure.started_at);
  assert.deepEqual((await build(a)).manifest.cloud_saves,(await build(b)).manifest.cloud_saves);
  // Only the server binary changed. Both clients have identical save readers.
  await api('/builds/'+a+'/publish',{listed:true});
  await until(async()=>(await build(a)).publication_state==='published'&&Date.now()>=failure.retry_at*1000,'rollback and end of failure backoff');
  const restored=await launch('river',a);
  assert.deepEqual(await restored.locator('#cards .card').allTextContents(),['2','3','4']);
  await restored.locator('#create').click();
  await restored.getByText('Waiting for your rival').waitFor();
  await restored.locator('#leave').click();
  await restored.locator('#solo').waitFor();
  assert.deepEqual(errors,[]);
  console.log('PASS live play while draining, failed registration, retained rollback and deck continuity');
} finally {
  await browser?.close();
  proxy?.close();
  fixture.kill('SIGINT');
  const result=await exit;
  await rm(root,{recursive:true,force:true});
  assert.deepEqual(result,[0,null]);
}

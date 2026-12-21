// Run after building Sun Vault, with the trusted sandbox base already staged.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {setTimeout as delay} from 'node:timers/promises';
import {createInterface} from 'node:readline';

const {chromium}=await import(process.env.INFUSER_PLAYWRIGHT || '../services/peerjs/node_modules/playwright/index.mjs');
const browser=await chromium.launch({executablePath:process.env.INFUSER_CHROMIUM,
  args:['--no-proxy-server','--host-resolver-rules=MAP *.localhost 127.0.0.1, MAP * ~NOTFOUND, EXCLUDE 127.0.0.1']});
const child=spawn(process.env.INFUSER_PUBLISHER_BIN || 'target/debug/infuser',
  ['sdk','sandbox','examples/sun-vault/dist','--executable-server'],{stdio:['ignore','pipe','inherit']});
const exited=once(child,'exit');
const errors=[];
try {
  const lines=createInterface({input:child.stdout});
  const [line]=await Promise.race([once(lines,'line'),exited.then(()=>{throw Error('Sandbox exited before readiness');})]);
  const url=new URL(JSON.parse(line).url);
  const context=await browser.newContext({viewport:{width:720,height:540}});
  const control=async(action,fields={})=>{
    const response=await fetch(new URL('/control',url),{method:'POST',headers:{'X-Sandbox':url.hash.slice(1)},
      body:JSON.stringify({action,...fields})});
    const data=await response.json();
    assert.equal(response.status,200,data.error);
    return data;
  };
  const open=async(player,fault='none')=>{
    const page=await context.newPage();
    page.on('pageerror',e=>errors.push(e.message));
    const launch=await control('launch',{player,fault});
    await page.goto(launch.url);
    const frame=await (await page.locator('#game').elementHandle()).contentFrame();
    if(fault==='load'){
      await frame.getByText(/Cannot read/).waitFor();
      await control('fault',{id:launch.id,fault:'none'});
      await frame.locator('#retry').click();
    }
    await frame.locator('#solo').waitFor();
    return frame;
  };
  const status=frame=>frame.evaluate(async()=>(await (await import('/_infuser/sdk/v1.js')).runtime.status()).state);
  const sky=await open('sky','load');
  const competing=await open('sky');
  await sky.locator('#swap').click();
  await sky.locator('#save').click();
  await sky.getByText('Deck saved',{exact:true}).waitFor();
  await competing.locator('#save').click();
  await competing.getByText(/Both versions preserved/).waitFor();
  await competing.locator('#current').click();
  await competing.locator('#solo').waitFor();
  assert.deepEqual(await competing.evaluate(async()=>
    (await (await import('/_infuser/sdk/v1.js')).cloud.load('pvp-decks')).conflicts),[]);
  const river=await open('river');
  const cards=frame=>frame.locator('#cards .card').allTextContents();
  assert.deepEqual(await cards(sky),['2','3','4']);
  assert.deepEqual(await cards(river),['1','3','5']);
  await river.locator('#solo').click();
  for(let i=0;i<3;i++)await river.locator('#hand button').first().click();
  await river.locator('#leave').click();
  await river.locator('#browse').click();
  await river.getByText(/No open tables/).waitFor();
  assert.equal(await status(river),'idle');
  assert.equal(await status(sky),'idle');
  const river2=await open('river');
  const sky2=await open('sky');
  assert.deepEqual(await cards(sky2),['2','3','4']);
  const guest=await open('guest');
  assert.equal(await guest.locator('#name .portrait').textContent(),'G1');
  assert.equal(await guest.locator('#name img').count(),0);
  assert.deepEqual(await cards(guest),['1','3','5']);
  console.log('PASS offline practice, deck isolation, guest and load recovery');

  const table=frame=>frame.evaluate(()=>sessionStorage.getItem('table'));
  async function start(a,b,legacy=false) {
    await a.locator('#create').click();
    await a.getByText('Waiting for your rival').waitFor();
    const id=await table(a);
    // The private welcome can precede the public directory snapshot.
    // Refresh through the actual UI until it lists this exact table.
    await b.waitForFunction(id=>{
      const browse=document.querySelector('#browse');
      if(browse.disabled)return false;
      if(document.querySelector(`#friends button[data-room="${id}"]`))return true;
      if(document.querySelector('#notice').textContent.startsWith('Could not'))throw Error('Discovery failed');
      browse.click();
      return false;
    },id,{polling:500});
    const join=b.locator(`#friends button[data-room="${id}"]`);
    if(legacy)assert.match(await join.textContent(),/Sun Vault · [0-9a-f]{5}$/);
    else assert.match(await join.textContent(),/duel · trio v1 · 60s$/);
    assert.match(await join.locator('img').getAttribute('src'),/loot-raccoon/);
    await join.click();
    for(const frame of [a,b])await frame.getByText('Choose a card').waitFor();
    assert.match(await a.locator('#rival img').getAttribute('src'),/ember-raven/);
    assert.match(await b.locator('#rival img').getAttribute('src'),/loot-raccoon/);
    assert.equal(await table(b),id);
    return id;
  }
  const first=await start(river,sky);
  // A host without match details still supplies the label. The same game
  // handshake validates the deck and turn settings on both tables.
  await sky2.evaluate(()=>{
    const original=window.fetch;
    window.fetch=async(...args)=>{
      const response=await original(...args);
      if(!response.ok || !response.url.endsWith('/presence/v1'))return response;
      const snapshot=await response.json();
      for(const room of snapshot.sessions)delete room.discovery;
      return Response.json(snapshot);
    };
  });
  const second=await start(river2,sky2,true);
  assert.notEqual(first,second);
  const pick=async frame=>frame.locator('#hand button').first().click();
  await pick(river);
  await river.getByText('Card sealed').waitFor();
  const navigated=river.page().waitForEvent('framenavigated',f=>f===river);
  await river.evaluate(()=>location.reload());
  await navigated;
  const held=f=>f.evaluate(async()=>(await import('/_infuser/sdk/v1.js')).sessions.resumable());
  async function disconnected(frame,id){
    const end=Date.now()+15000;
    do{
      const match=(await held(frame)).find(s=>s.session_id===id);
      if(match)return match;
      await delay(100);
    }while(Date.now()<end);
    throw Error('Missing disconnected seat');
  }
  await disconnected(river,first);
  assert.deepEqual(await held(guest),[]);
  assert.deepEqual(await held(sky),[]);
  await river.locator('#resume').click();
  await river.getByText('Card sealed').waitFor();
  assert.equal(await table(river),first);
  assert.equal(await sky.locator('#history').textContent(),'');
  await pick(sky);
  await sky.getByText('2 vs 1').waitFor();
  assert.equal(await sky2.locator('#history').textContent(),'');
  for(const [a,b,turns] of [[river2,sky2,3],[river,sky,2]]) {
    for(let i=0;i<turns;i++) {
      await Promise.all([pick(a),pick(b)]);
      for(const frame of [a,b])await frame.waitForFunction(n=>document.querySelectorAll('#hand button').length===n,turns-i-1);
    }
    await a.getByText('Draw',{exact:true}).waitFor();
    await b.getByText('Draw',{exact:true}).waitFor();
    for(const frame of [a,b]) {
      await frame.locator('#leave').click();
      await frame.locator('#solo').waitFor();
      assert.equal(await status(frame),'idle');
    }
  }
  const final=await start(river,sky);
  await sky.page().close();
  const fresh=await open('sky');
  const seat=await disconnected(fresh,final);
  assert.equal(seat.session_id,final);
  const claim=async (f,value)=>f.evaluate(async claim=>{
    try{
      const {sessions}=await import('/_infuser/sdk/v1.js');
      const ws=await sessions.connect({action:'recover',claim});
      return ws.infuser.session.id;
    }catch(err){return err.code;}
  },value);
  assert.equal(await claim(sky2,seat.claim),'resume_expired');
  assert.equal(await status(sky2),'idle');
  assert.deepEqual((await Promise.all([claim(fresh,seat.claim),claim(fresh,seat.claim)])).sort(),[final,'already_connected'].sort());
  await fresh.page().close();
  const replacement=await open('sky');
  await disconnected(replacement,final);
  await replacement.locator('#resume').click();
  await replacement.getByText('Choose a card').waitFor();
  assert.equal(await table(replacement),final);
  await river.locator('#leave').click();
  await replacement.getByText('Rival left').waitFor();
  await replacement.locator('#leave').click();
  for(const frame of [river,replacement]){
    await frame.locator('#solo').waitFor();
    assert.equal(await status(frame),'idle');
  }
  assert.deepEqual(errors,[]);
  console.log('PASS two independent server tables, private decisions and lease release');
} catch(error) {
  for(const page of browser.contexts().flatMap(c=>c.pages())){
    const game=page.frames().find(f=>f.parentFrame());
    if(game)console.error('Game screen:',await game.locator('main').innerText({timeout:1000}).catch(()=>'unavailable'));
  }
  console.error('Browser errors:',errors);
  throw error;
} finally {
  await browser.close();
  child.kill('SIGINT');
  assert.deepEqual(await exited,[0,null]);
}

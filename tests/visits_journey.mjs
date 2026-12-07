import {ordinaryThemeCalendar} from './support/theme_calendar.mjs';
// Optional real website/API journey, invoked by visits_journey.rs.
import assert from 'node:assert/strict';
import http from 'node:http';
import {readFile} from 'node:fs/promises';
const {chromium}=await import(process.env.INFUSER_PLAYWRIGHT||'../services/peerjs/node_modules/playwright/index.mjs');
const [base,app]=process.argv.slice(2),errors=[];
const browser=await chromium.launch({headless:true,...(process.env.INFUSER_CHROMIUM?{executablePath:process.env.INFUSER_CHROMIUM}:{})});
async function player(who){
  const context=await browser.newContext();
  await context.route('https://games.example.com/**',async route=>{
    const req=route.request(),url=new URL(req.url()),headers={...await req.allHeaders(),host:'games.example.com',cookie:who+'@example.com'};
    delete headers['content-length'];delete headers['accept-encoding'];
    const response=await new Promise((resolve,reject)=>{
      const request=http.request(base+url.pathname+url.search,{method:req.method(),headers},r=>{
        const chunks=[];r.on('data',b=>chunks.push(b));r.on('end',()=>resolve({status:r.statusCode,headers:r.headers,body:Buffer.concat(chunks)}));
      });request.on('error',reject);request.end(req.postDataBuffer()||undefined);
    });
    if(url.pathname==='/assets/themes.js'){response.body=ordinaryThemeCalendar(response.body.toString());delete response.headers['content-length'];}
    await route.fulfill(response);
  });
  const page=await context.newPage();page.setDefaultTimeout(10000);page.on('pageerror',e=>errors.push(e.message));
  await page.addLocatorHandler(page.locator('#profile-dialog[open]'),()=>page.locator('#close-profile').click());
  await page.goto('https://games.example.com/library');await page.locator('#games .game').first().waitFor();
  return page;
}
async function visits(page){await page.locator('#account-trigger').click();await page.locator('#visits-button').click();}
async function manageVisits(page){
  await page.locator('#account-trigger').click();await page.locator('#open-operator').click();
  const visits=page.locator('#operator-visits');
  if(await visits.evaluate(node=>!node.open))await visits.locator('summary').click();
}
try{
  const operator=await player('operator');
  await visits(operator);
  assert.equal(await operator.getByRole('button',{name:'Start visit',exact:true}).count(),0);
  await operator.getByRole('button',{name:'Close visits',exact:true}).click();
  await manageVisits(operator);
  await operator.getByText('Operator tools: affect the whole server and every group.',{exact:true}).waitFor();
  await operator.getByLabel('Visit name',{exact:true}).fill('Browser visit');
  await operator.getByLabel('Visitor · Away',{exact:true}).check();
  await operator.getByLabel(/^Visit game .+ · Away$/).check();
  await operator.getByRole('button',{name:'Start visit',exact:true}).click();
  await operator.getByRole('heading',{name:'Browser visit',exact:true}).waitFor();
  await operator.getByRole('button',{name:'Close operator tools',exact:true}).click();
  const visitor=await player('visitor');await visits(visitor);
  assert.equal(await visitor.getByRole('button',{name:'Start visit',exact:true}).count(),0);
  await visitor.getByRole('button',{name:'Visit',exact:true}).click();
  await visitor.locator('#visit-banner').waitFor();
  assert.equal(await visitor.locator('#games .game').count(),2);
  assert.match(await visitor.locator('#visit-banner').innerText(),/Browser visit.*Visitor/);
  // Visit choice belongs to this tab; a fresh tab starts in the home group.
  const home=await visitor.context().newPage();await home.goto('https://games.example.com/library');await home.locator('#games .game').waitFor();
  assert.equal(await home.locator('#games .game').count(),1);
  await visitor.setViewportSize({width:390,height:844});
  assert(await visitor.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await visitor.getByRole('button',{name:'Return home',exact:true}).click();
  await visitor.locator('#games .game').waitFor();assert.equal(await visitor.locator('#games .game').count(),1);
  await manageVisits(operator);await operator.getByRole('button',{name:'End visit',exact:true}).click();
  await operator.getByRole('heading',{name:'Browser visit',exact:true}).waitFor({state:'detached'});
  // Exercise the real player shell separately with deterministic time. Losing
  // visit authorization removes the game without leaving fullscreen.
  const shell=await browser.newContext(),frame=await shell.newPage();
  let available=true;
  const assets=new Map(await Promise.all(['html','js','css'].map(async ext=>[ext,await readFile(new URL('../web/game-player.'+ext,import.meta.url))])));
  await shell.route('https://game.example.com/**',async route=>{
    const path=new URL(route.request().url()).pathname;
    if(path==='/_infuser/context')return route.fulfill({json:{manifest:{title:'Visit fixture'},library_url:'https://games.example.com/library',visit:{expires_at:Date.now()/1000+3600}}});
    if(path==='/_infuser/api/v1/heartbeat')return available?route.fulfill({json:{visit:{expires_at:Date.now()/1000+3600}}}):route.fulfill({status:403,headers:{'infuser-session':'ended'},json:{error:{reason:'visit_ended',message:'This visit has ended.'}}});
    const companions={
      '/_infuser/player.js':['text/javascript','js'],
      '/_infuser/player.css':['text/css','css'],
      '/_infuser/player':['text/html','html'],
    };
    if(companions[path])return route.fulfill({contentType:companions[path][0],body:assets.get(companions[path][1])});
    const shipped={
      '/_infuser/sdk/v1/gamepads.js':'../web/gamepad-layout.js',
      '/_infuser/client-updates.js':'../web/client-updates.js',
      '/_infuser/activity-input.js':'../web/activity-input.js',
      '/_infuser/screenshot-capture.js':'../web/screenshot-capture.js',
      '/_infuser/screenshot-webp.js':'../web/screenshot-webp.js',
      '/_infuser/telemetry.js':'../web/telemetry.js',
    };
    if(shipped[path])return route.fulfill({contentType:'text/javascript',body:await readFile(new URL(shipped[path],import.meta.url))});
    return route.fulfill({contentType:'text/html',body:'<!doctype html><title>Running game</title><p>Game canvas</p>'});
  });
  await frame.clock.install();await frame.goto('https://game.example.com/_infuser/player');
  await frame.locator('#game').waitFor();await frame.getByRole('button',{name:'Enter fullscreen',exact:true}).click();
  assert(await frame.evaluate(()=>!!document.fullscreenElement));
  available=false;await frame.clock.runFor(31000);
  assert(await frame.locator('#game').isHidden());
  assert(await frame.evaluate(()=>!!document.fullscreenElement));
  assert.match(await frame.locator('#session-ended').innerText(),/visit has ended/i);
  assert.deepEqual(errors,[]);
  console.log('Visits browser: operator selection, visitor entry, tab isolation, mobile return and early end passed.');
}finally{await browser.close();}

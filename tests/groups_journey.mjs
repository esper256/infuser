import {ordinaryThemeCalendar} from './support/theme_calendar.mjs';
// Opt-in browser journey against the real Rust fixture in groups_journey.rs.
// INFUSER_GROUP_BROWSER_NODE=/path/to/node cargo test --test groups_journey -- --nocapture
import assert from 'node:assert/strict';
import http from 'node:http';
import {mkdir} from 'node:fs/promises';
const {chromium}=await import(process.env.INFUSER_PLAYWRIGHT||'../services/peerjs/node_modules/playwright/index.mjs');
const [base,group]=process.argv.slice(2), errors=[];
let page,presentGifts=false,failVisits=false;
const browser=await chromium.launch({headless:true,...(process.env.INFUSER_CHROMIUM?{executablePath:process.env.INFUSER_CHROMIUM}:{})});
try {
  const context=await browser.newContext();
  await context.addCookies([{name:'member',value:'frizz',url:'https://games.example.com'}]);
  await context.route('https://games.example.com/**',async route=>{
    const request=route.request(),url=new URL(request.url());
    if(failVisits && request.method()==='GET' && url.pathname==='/api/operator/visits'){
      await route.fulfill({status:500,contentType:'application/json',body:JSON.stringify({error:'Visits are unavailable.'})});
      return;
    }
    const headers={...await request.allHeaders(),host:'games.example.com'};
    delete headers['content-length'];delete headers['accept-encoding'];
    const response=await new Promise((resolve,reject)=>{
      const proxy=http.request(base+url.pathname+url.search,{method:request.method(),headers},r=>{
        const chunks=[];r.on('data',b=>chunks.push(b));r.on('end',()=>resolve({status:r.statusCode,headers:r.headers,body:Buffer.concat(chunks)}));
      });proxy.on('error',reject);proxy.end(request.postDataBuffer()||undefined);
    });
    if(url.pathname==='/assets/themes.js'){response.body=ordinaryThemeCalendar(response.body.toString());delete response.headers['content-length'];}
    if(presentGifts && request.method()==='GET' && (url.pathname==='/api/admin/gifts' || url.pathname==='/api/operator/gifts')){
      const payload=JSON.parse(response.body.toString());payload.enabled=true;
      response.body=Buffer.from(JSON.stringify(payload));delete response.headers['content-length'];
    }
    await route.fulfill(response);
  });
  page=await context.newPage();page.setDefaultTimeout(10000);page.on('console',m=>{if(m.type()==='error')console.error('Browser console:',m.text());});page.on('pageerror',error=>errors.push(error.message));
  await page.addInitScript(()=>{window.__rejections=[];window.addEventListener('unhandledrejection',event=>{window.__rejections.push(String(event.reason&&event.reason.message||event.reason));});});
  // Fresh fixture profiles may show the optional avatar chooser on sign-in.
  await page.addLocatorHandler(page.locator('#profile-dialog[open]'),()=>page.locator('#close-profile').click());
  await page.goto('https://games.example.com/library');
  await page.locator('#games .game').waitFor();
  assert.equal(await page.locator('#games .game').count(),1);
  assert.equal(await page.locator('#operator-groups').isVisible(),false);
  await page.locator('#account-trigger').click();await page.locator('#open-operator').click();
  await page.getByText('Operator tools: affect the whole server and every group.',{exact:true}).waitFor();
  await page.locator('#operator-gifts-status').getByText('Gifting is off. Set gifts = true next to visits = true.',{exact:true}).waitFor();
  await page.getByRole('heading',{name:'Server updates',exact:true}).waitFor();
  assert.equal(await page.locator('#admin #server-update').count(),0);
  assert.equal(await page.locator('#operator #server-update').count(),1);
  await page.locator('#operator-groups > summary').click();
  const homeRow=page.locator('.group-row').filter({has:page.getByRole('button',{name:'Home',exact:true})});
  await homeRow.getByRole('button',{name:'Rename'}).click();
  const homeName=page.getByRole('textbox',{name:'New name for Family Arcade'});
  await homeName.fill('Arcade Club');await homeName.press('Enter');
  await homeRow.getByText('Arcade Club',{exact:true}).waitFor();
  await homeRow.getByRole('button',{name:'Rename'}).click();
  const editing=page.getByRole('textbox',{name:'New name for Arcade Club'});
  await editing.fill('OTHER FAMILY');await editing.press('Enter');
  const dialog=page.locator('#operator');
  await dialog.getByText('Another group already uses that name.',{exact:true}).waitFor();
  assert(await editing.isEditable());
  assert(await dialog.getByRole('button',{name:'Save',exact:true}).isEnabled());
  assert(await dialog.getByRole('button',{name:'Cancel',exact:true}).isEnabled());
  await editing.press('Escape');
  await homeRow.getByText('Arcade Club',{exact:true}).waitFor();
  await page.getByText('Host health',{exact:true}).click();
  await page.getByText('Monitoring data is stale. Check the host health timer.',{exact:true}).waitFor();
  const family=page.locator('.group-row').filter({hasText:'Other family'});
  await family.getByRole('button',{name:'View',exact:true}).click();
  await page.locator('#group-inspection').waitFor();
  assert.match(await page.locator('#group-inspection').innerText(),/Other family.*Read only/);
  await page.locator('#games .game').waitFor();
  assert.equal(await page.getByRole('button',{name:'Play',exact:true}).isDisabled(),true);
  assert.equal(await page.locator('#add-game').isVisible(),false);
  assert.equal(await page.locator('#friends').innerText().then(v=>v.includes('Frizz')),false);
  const cover=page.locator('#games .game-art img');
  await page.waitForFunction(()=>document.querySelector('#games .game-art img')?.naturalWidth>0);
  // The card selects a responsive variant; the authenticated master is 1024px.
  assert.equal(await cover.evaluate(async img=>{
    const master=new Image();master.src=img.src;await master.decode();return master.naturalWidth;
  }),1024);
  await page.locator('#chat-toggle').click();
  await page.getByText('Other family only',{exact:true}).waitFor();
  assert.equal(await page.locator('#chat-form').isVisible(),false);
  await page.locator('#chat-log').press('Escape');
  await page.locator('#account-trigger').click();await page.locator('#open-operator').click();
  assert.equal(await page.locator('#open-admin').count(),0);
  assert.equal(await page.locator('#operator-groups').isVisible(),true);
  assert.equal(await page.locator('#invite-form').isVisible(),false);
  assert.equal(await page.locator('#credential-form').isVisible(),false);
  await page.locator('#operator-groups > summary').click();
  await page.locator('.group-row').first().waitFor();
  assert.equal(await page.locator('#operator').getByRole('button',{name:'Rename'}).count(),0);
  await page.locator('#close-operator').click();
  await page.waitForFunction(()=>document.activeElement===document.querySelector('#account-trigger'));
  // Narrow view must keep the return control usable, without horizontal overflow.
  await page.setViewportSize({width:390,height:844});
  assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await page.getByRole('button',{name:'Return home'}).click();
  await page.locator('#games .game').waitFor();
  assert.equal(await page.getByRole('button',{name:'Play',exact:true}).isDisabled(),false);
  assert.equal(await page.locator('#group-inspection').count(),0);
  assert.equal(await page.locator('#operator-groups').isVisible(),false);
  await page.locator('#account-trigger').click();await page.locator('#open-operator').click();
  await page.locator('#operator-groups > summary').click();
  await homeRow.getByText('Arcade Club',{exact:true}).waitFor();
  await page.getByText('Add a group',{exact:true}).click();
  await page.getByLabel('Group name',{exact:true}).fill('Browser family');
  await page.getByLabel('Admin’s Google email',{exact:true}).fill('browser-admin@example.com');
  await page.getByLabel('Admin’s display name',{exact:true}).fill('Browser admin');
  await page.getByRole('button',{name:'Create group',exact:true}).click();
  await page.locator('.group-row').filter({hasText:'Browser family'}).waitFor();
  for(const width of [1280,390,320]){
    await page.setViewportSize({width,height:850});
    const bounds=await page.locator('#operator').boundingBox();
    assert(bounds.width>=width-50&&bounds.height>=800,'operator tools use almost the full viewport');
    assert(bounds.x>=0&&bounds.y>=0&&bounds.x+bounds.width<=width&&bounds.y+bounds.height<=850);
    assert(await page.locator('#operator').evaluate(d=>d.scrollWidth<=d.clientWidth),'operator dialog has no horizontal overflow');
    const before=await page.locator('#close-operator').boundingBox();
    await page.locator('#operator .admin-panel').evaluate(e=>e.scrollTop=e.scrollHeight);
    assert.deepEqual(await page.locator('#close-operator').boundingBox(),before,'operator close control stays fixed while tools scroll');
    await page.locator('#operator .admin-panel').evaluate(e=>e.scrollTop=0);
  }
  await page.setViewportSize({width:1280,height:850});
  // Add a group and Gift a game report outside the Groups section, which stays closed.
  if(await page.locator('#operator-groups').evaluate(el=>el.open))await page.locator('#operator-groups > summary').click();
  assert.equal(await page.locator('#operator-groups').evaluate(el=>el.open),false);
  await page.getByText('Add a group',{exact:true}).click();
  await page.getByLabel('Group name',{exact:true}).fill('Browser family');
  await page.getByLabel('Admin’s Google email',{exact:true}).fill('again@example.com');
  await page.getByLabel('Admin’s display name',{exact:true}).fill('Again');
  await page.getByRole('button',{name:'Create group',exact:true}).click();
  await page.locator('#operator-status').getByText('Another group already uses that name.',{exact:true}).waitFor();
  assert(await page.locator('#operator-status').isVisible());
  assert.equal(await page.locator('#operator-groups').evaluate(el=>el.open),false);
  await page.getByLabel('Group name',{exact:true}).fill('Panel family');
  await page.getByLabel('Admin’s Google email',{exact:true}).fill('panel-admin@example.com');
  await page.getByLabel('Admin’s display name',{exact:true}).fill('Panel admin');
  await page.getByRole('button',{name:'Create group',exact:true}).click();
  await page.locator('#operator-status').getByText('Created. Their admin can sign in with that Google account. No email is sent.',{exact:true}).waitFor();
  assert(await page.locator('#operator-status').isVisible());
  assert.equal(await page.locator('#operator-groups').evaluate(el=>el.open),false);
  await page.locator('#close-operator').click();
  // A refresh of an already-open Visits region must show a failed reload in that region.
  await page.locator('#account-trigger').click();await page.locator('#open-operator').click();
  if(!await page.locator('#operator-visits').evaluate(el=>el.open))await page.locator('#operator-visits > summary').click();
  await page.locator('#operator-visits').getByText('Enable visits in the host configuration to begin.',{exact:true}).waitFor();
  await page.locator('#close-operator').click();
  const rejectionsBefore=await page.evaluate(()=>window.__rejections.length);
  failVisits=true;
  await page.locator('#account-trigger').click();await page.locator('#open-operator').click();
  await page.locator('#operator-visits [role="status"]').getByText('Visits are unavailable.',{exact:true}).waitFor();
  assert(await page.locator('#operator-visits [role="status"]').isVisible());
  await page.evaluate(()=>new Promise(resolve=>setTimeout(resolve,0)));
  assert.deepEqual(await page.evaluate(start=>window.__rejections.slice(start),rejectionsBefore),[]);
  failVisits=false;
  await page.locator('#close-operator').click();
  await page.locator('#account-trigger').click();await page.locator('#open-admin').click();
  await page.getByText('Admin tools: manage your group.',{exact:true}).waitFor();
  assert.equal(await page.locator('#admin').getByText('Groups',{exact:true}).count(),0);
  assert.equal(await page.locator('#admin #server-update').count(),0);
  assert.equal(await page.locator('#admin').getByText('Host health',{exact:true}).count(),0);
  await page.locator('#admin summary').filter({hasText:'Games'}).click();
  await page.getByText('Gifting is turned off on this server.',{exact:true}).waitFor();
  assert.equal(await page.locator('#admin').getByRole('button',{name:'Gift',exact:true}).count(),0);
  await page.locator('#close-admin').click();
  // The gifts list is rewritten only in the browser so both copies can be checked on one server.
  presentGifts=true;
  await page.reload();await page.locator('#games .game').waitFor();
  await page.locator('#account-trigger').click();await page.locator('#open-operator').click();
  assert.equal(await page.locator('#operator-groups').evaluate(el=>el.open),false);
  await page.getByText('Gift a game',{exact:true}).click();
  await page.getByRole('button',{name:'Gift to every group',exact:true}).click();
  await page.locator('#operator-status').getByText('Choose a game to gift.',{exact:true}).waitFor();
  assert(await page.locator('#operator-status').isVisible());
  assert.equal(await page.locator('#operator-groups').evaluate(el=>el.open),false);
  await page.locator('#close-operator').click();
  await page.locator('#account-trigger').click();await page.locator('#open-admin').click();
  await page.locator('#admin summary').filter({hasText:'Games'}).click();
  await page.locator('#admin').getByRole('button',{name:/^Gift /}).first().waitFor();
  assert.equal(await page.getByText('Gifting is turned off on this server.',{exact:true}).count(),0);
  await page.locator('#close-admin').click();
  presentGifts=false;
  await page.evaluate(g=>sessionStorage.setItem('infuser.group-inspection',JSON.stringify({group:g,expires:Date.now()-1})),group);
  await page.reload();await page.locator('#games .game').waitFor();
  assert.equal(await page.locator('#group-inspection').count(),0);
  // A family admin without the operator role has ordinary admin tools, no Groups.
  await context.clearCookies();await context.addCookies([{name:'member',value:'admin',url:'https://games.example.com'}]);
  await page.reload();await page.locator('#open-admin').waitFor({state:'attached'});
  assert.equal(await page.locator('#open-operator').count(),0);
  assert.equal(await page.locator('#operator-groups').count(),0);
  await page.locator('#account-trigger').click();await page.locator('#open-admin').click();
  await page.getByText('Admin tools: manage your group.',{exact:true}).waitFor();
  await page.locator('#admin summary').filter({hasText:'Games'}).click();
  await page.getByText('Gifting is turned off on this server.',{exact:true}).waitFor();
  await page.locator('#admin summary').filter({hasText:'Invite a player'}).click();
  await page.locator('#invite-form').waitFor();
  // The modal stays nearly full-screen, with an always-reachable close button.
  for(const theme of ['nightglass','cartridge-club'])for(const width of [1280,390,320]){
    await page.setViewportSize({width,height:850});await page.evaluate(t=>InfuserThemes.select(t),theme);
    const dialog=page.locator('#admin'),bounds=await dialog.boundingBox();
    assert(bounds.width>=width-50&&bounds.height>=800,'admin tools use almost the full viewport');
    assert(bounds.x>=0&&bounds.y>=0&&bounds.x+bounds.width<=width&&bounds.y+bounds.height<=850);
    assert(await dialog.evaluate(d=>d.scrollWidth<=d.clientWidth),'dialog has no horizontal overflow');
    const before=await page.locator('#close-admin').boundingBox();
    await dialog.locator('.admin-panel').evaluate(e=>e.scrollTop=e.scrollHeight);
    assert.deepEqual(await page.locator('#close-admin').boundingBox(),before,'close control stays fixed while tools scroll');
    await dialog.locator('.admin-panel').evaluate(e=>e.scrollTop=0);
    await mkdir(new URL('../.local/admin-dialog/',import.meta.url),{recursive:true});
    await page.screenshot({path:new URL(`../.local/admin-dialog/${theme}-${width}.png`,import.meta.url).pathname});
  }
  await page.locator('#invite-form input[name="name"]').fill('Unfinished invitation');
  await page.keyboard.press('Escape');await page.locator('#admin').waitFor({state:'hidden'});
  await page.waitForFunction(() => document.activeElement?.id === 'account-trigger');
  await page.locator('#account-trigger').click();await page.locator('#open-admin').click();
  assert.equal(await page.locator('#invite-form input[name="name"]').inputValue(),'Unfinished invitation','closing preserves unfinished work');
  await page.locator('#close-admin').click();
  assert.equal(await page.locator('header #admin').count(),0,'admin tools occupy no header space');
  async function headerInSameTheme(){
    await page.locator('#games .game').first().waitFor();
    await page.evaluate(async()=>{await InfuserThemes.select('nightglass');await document.fonts.ready;window.scrollTo(0,0);});
    return page.locator('body > header').boundingBox();
  }
  const headerBounds=await headerInSameTheme();
  // Ordinary players have neither admin navigation nor the operator entry.
  await context.clearCookies();await context.addCookies([{name:'member',value:'user',url:'https://games.example.com'}]);
  await page.reload();await page.locator('#clubhouse').waitFor();
  assert.equal(await page.locator('#admin').isVisible(),false);
  assert.equal(await page.locator('#open-admin').count(),0);
  assert.equal(await page.locator('#open-operator').count(),0);
  assert.equal(await page.locator('#operator').isVisible(),false);
  assert.deepEqual(await headerInSameTheme(),headerBounds,'admin and player headers have the same layout');
  assert.equal(await page.locator('#operator-groups').count(),0);
  assert.deepEqual(errors,[]);
  console.log('Browser: inspect, cover, read-only chat, return home, mobile, rename and create groups, expiry, operator tools separate from admin tools, and focus return passed.');
} catch(error){console.error('Page errors:',errors,'Login:',await page?.locator('body').innerText(),'URL:',page?.url());throw error;} finally {await browser.close();}

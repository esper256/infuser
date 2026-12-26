// Local mocked API, real assets and production CSP; no live household or host.
import assert from 'node:assert/strict';
import {readFile,mkdir} from 'node:fs/promises';
const {chromium}=await import(process.env.INFUSER_PLAYWRIGHT||'playwright');
const root=new URL('../',import.meta.url);
const browser=await chromium.launch({headless:true,executablePath:process.env.INFUSER_CHROMIUM});
const original={theme:'nightglass',schemes:{nightglass:'custom'},custom:{nightglass:{primary:'#123456',accent:'#fedcba',secondary:'#89abcd'}}};
const me={player_id:'self',name:'Alex',avatar:'',avatar_prompt_seen:true,admin:false,profile_count:1,group:{id:'home',name:'Home'},appearance:original,avatars:[]};
const app={id:'lantern-keep',title:'Lantern Keep',description:'A cozy adventure.',tags:['cozy'],updated:1795716000,author:{id:'self',name:'Alex'},reactions:[{id:'friend',name:'Sam',emoji:'👏',text:'Cozy adventure!',updated:1795716060}],players:[],join_targets:[]};
const csp="default-src 'self'; img-src 'self' data:; style-src 'self'; script-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const appearanceWrites=[];
try{
 await checkHoliday({
   theme:'newfuser',brand:'newfuser',icon:'star.webp',burst:'.new-year-fireworks',
   start:'2026-12-31',end:'2027-01-02',notice:'Happy New Year! Your usual theme and colors return January 2.',
   feed:['rgb(22, 30, 67)','rgb(33, 41, 87)'],feedback:'rgb(41, 50, 94)',
 });
 await checkHoliday({
   theme:'infusemas',brand:'infusemas',icon:'reindeer.webp',burst:'.sleigh-ride',
   start:'2026-12-24',end:'2026-12-26',notice:'Merry Infusemas! Your usual theme and colors return December 26.',
   feed:['rgb(18, 49, 43)','rgb(27, 64, 54)'],feedback:'rgb(33, 70, 59)',
 });
 await checkHoliday({
   theme:'thanksgiving',brand:'thankfuser',icon:'turkey.png',burst:'.turkey-stampede',
   start:'2026-11-26',end:'2026-11-27',notice:'Happy Thanksgiving! Your usual theme and colors return tomorrow.',
   feed:['rgb(54, 37, 28)','rgb(66, 45, 32)'],feedback:'rgb(67, 48, 39)',
 });
}finally{await browser.close();}

async function checkHoliday({theme,brand,icon,burst,start,end,notice,feed,feedback}){
 const christmas=theme==='infusemas',newYear=theme==='newfuser';
 const out=new URL('.local/'+theme+'/',root);
 await mkdir(out,{recursive:true});
 const context=await browser.newContext({viewport:{width:1280,height:900},timezoneId:'America/Los_Angeles',serviceWorkers:'block'});
 await context.route('https://library.test/**',async route=>{
   const path=new URL(route.request().url()).pathname;
   if(path==='/art/firefly')return route.fulfill({contentType:'image/webp',body:await readFile(new URL('docs/design-explorations/card-art-guide/firefly-drift.webp',root))});
   if(path==='/api/me')return route.fulfill({json:me});
   if(path==='/api/profile/appearance'){
     if(route.request().method()==='PUT')appearanceWrites.push(route.request().postDataJSON());
     return route.fulfill({json:{appearance:me.appearance}});
   }
   if(path==='/api/library')return route.fulfill({json:{apps:[christmas||newYear?{...app,title:'Firefly Drift',card_art_url:'/art/firefly'}:app],friends:[{id:'self',name:'Alex',status:'active'}],tags:[{id:'cozy',label:'Cozy',count:1}]}});
   if(path==='/api/chat')return route.fulfill({json:{messages:[]}});
   if(path==='/api/voice')return route.fulfill({json:{configured:false,available:false,participants:[],self:null,settings:{}}});
   if(path==='/api/visits')return route.fulfill({json:{enabled:false}});
   if(path==='/api/client-state')return route.fulfill({json:{version:'test',game_open:false}});
   if(path.startsWith('/api/'))return route.fulfill({json:{}});
   let file=path==='/library'?'web/index.html':path.startsWith('/assets/')?'web/'+path.slice(8):null;
   if(file){
     try{
       let body=await readFile(new URL(file,root));
       if(file==='web/clubhouse.js')body=body.toString()+'\nwindow.testHolidayConfetti=updateConfetti;';
       const type=file.endsWith('.js')?'text/javascript':file.endsWith('.css')?'text/css':file.endsWith('.webp')?'image/webp':file.endsWith('.png')?'image/png':file.endsWith('.svg')?'image/svg+xml':file.endsWith('.woff2')?'font/woff2':'text/html';
       return route.fulfill({body,contentType:type,headers:{'Content-Security-Policy':csp}});
     }catch{}
   }
   return route.fulfill({status:404,body:''});
 });
 const page=await context.newPage(),errors=[];page.on('pageerror',error=>errors.push(error.message));
 await page.addInitScript(()=>{window.cspViolations=[];document.addEventListener('securitypolicyviolation',event=>cspViolations.push(event.violatedDirective));});
 await page.clock.setFixedTime(new Date(start+'T12:00:00-08:00'));
 await page.goto('https://library.test/library');await page.locator('#account-trigger').waitFor();await page.locator('.game-open').waitFor();
 assert.equal(await page.evaluate(()=>InfuserThemes.current),theme);
 assert.deepEqual(await page.evaluate(()=>InfuserThemes.snapshot()),original);
 assert.equal(await page.locator('.brand-wordmark').getAttribute('aria-label'),brand+' Library');
 await page.locator('.brand-icon').evaluate(img=>img.decode());
 assert((await page.locator('.brand-icon').getAttribute('src')).endsWith('/'+theme+'/'+icon));
 assert.equal(await page.locator('.'+brand+'-wordmark').innerText(),brand);
 if(newYear){
   await page.emulateMedia({forcedColors:'active'});
   await page.evaluate(()=>testHolidayConfetti(document.querySelector('.game-open')));
   assert.equal(await page.locator(burst).count(),0);
   await page.emulateMedia({forcedColors:'none'});
 }
 if(christmas){
   const snow=()=>page.evaluate(()=>getComputedStyle(document.body,'::before').animationName);
   assert.equal(await snow(),'flurry');
   await page.emulateMedia({reducedMotion:'reduce'});
   assert.equal(await snow(),'none');
   await page.emulateMedia({reducedMotion:'no-preference'});
 }
 if(christmas||newYear){
   await page.evaluate(()=>{
     Object.defineProperty(document,'hidden',{configurable:true,value:true});
     document.dispatchEvent(new Event('visibilitychange'));
     testHolidayConfetti(document.querySelector('.game-open'));
   });
   assert.equal(await page.locator('.reaction-burst').count(),0);
   if(christmas)assert.equal(await page.evaluate(()=>getComputedStyle(document.body,'::before').animationPlayState),'paused');
   await page.evaluate(()=>{delete document.hidden;document.dispatchEvent(new Event('visibilitychange'));});
   await page.locator('.game-art.has-game-art').first().waitFor();
 }
 async function checkContrast(selector,background){
   const nodes=page.locator(selector);assert(await nodes.count()>0,selector+' is rendered');
   for(const node of await nodes.all()){
     await node.evaluate(async el=>{await Promise.all(el.getAnimations().map(a=>a.finished));});
     const colors=await node.evaluate(el=>{
       let surface=el;while(getComputedStyle(surface).backgroundColor==='rgba(0, 0, 0, 0)')surface=surface.parentElement;
       return {ink:getComputedStyle(el).color,paper:getComputedStyle(surface).backgroundColor};
     });
     const rgb=color=>color.match(/[\d.]+/g).slice(0,3).map(Number);
     const luminance=color=>rgb(color).map(v=>v/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4).reduce((sum,v,i)=>sum+v*[.2126,.7152,.0722][i],0);
     const [light,dark]=[luminance(colors.ink),luminance(colors.paper)].sort((a,b)=>b-a);
     assert((light+.05)/(dark+.05)>=4.5,selector+' text contrast: '+JSON.stringify(colors));
     assert([background].flat().includes(colors.paper),selector+' uses the seasonal surface: '+colors.paper);
   }
 }
 await page.locator('#recent-toggle').click();assert(await page.locator('#activity').isVisible());
 for(const selector of ['#feed .feed-row','#feed .feed-row small','#feed .feed-row p'])await checkContrast(selector,feed);
 await page.locator('#close-recent').click();
 await page.locator('.game-open').click();await page.locator('#game-detail').waitFor();
 for(const selector of ['.detail-star-btn','.reaction-choice','.feedback-bubble'])await checkContrast(selector,feedback);
 await page.locator('#close-game-detail').click();
 const saved=await page.evaluate(()=>localStorage.getItem('infuser.appearance.self'));
 await page.locator('#account-trigger').click();await page.locator('#open-settings').click();
 assert(await page.locator('#theme-scheme-group').isHidden(),'holiday cannot edit saved color schemes');
 assert(await page.locator('#theme-picker').isDisabled());assert.equal(await page.locator('#theme-picker').inputValue(),theme);
 assert(await page.getByText(notice).isVisible());
 await page.evaluate(async()=>{await InfuserThemes.select('castle-keep');InfuserThemes.setCustomColors({primary:'#ffffff'});InfuserThemes.resetCustomColors();});
 assert.equal(await page.evaluate(()=>InfuserThemes.current),theme);
 assert.deepEqual(await page.evaluate(()=>InfuserThemes.snapshot()),original);
 await page.locator('#close-settings').click();
 for(const width of [1280,390,320]){
   await page.setViewportSize({width,height:900});
   assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'no holiday horizontal overflow at '+width);
   await page.screenshot({path:new URL('library-'+width+'.png',out).pathname});
   await page.evaluate(()=>testHolidayConfetti(document.querySelector('.game-open')));
   const effect=page.locator(burst);await effect.waitFor();
   assert.equal(await page.locator('.update-confetti').count(),0);
   assert.equal(await effect.getAttribute('aria-hidden'),'true');
   assert.equal(await effect.evaluate(el=>getComputedStyle(el).pointerEvents),'none');
   if(newYear){
     assert.equal(await effect.locator('span').count(),3*(width<600?17:25));
     await page.waitForFunction(()=>document.querySelector('.new-year-fireworks>span:last-child')?.getAnimations()[0]?.currentTime>1200);
   }else if(christmas){
     assert.equal(await effect.locator('.dasher').count(),3);
     assert.equal(await effect.locator('.present').count(),width<600?6:12);
     assert.equal(await effect.locator('.straggler').count(),1);
     assert.equal(await page.locator('.turkey-stampede').count(),0);
     await page.waitForFunction(()=>document.querySelector('.sleigh')?.getAnimations()[0]?.currentTime>1250);
   }else{
     assert.equal(await effect.locator('.stampede-turkey').count(),width<600?12:20);
     await page.waitForFunction(()=>document.querySelector('.stampede-turkey')?.getAnimations()[0]?.currentTime>650);
   }
   await page.screenshot({path:new URL('burst-'+width+'.png',out).pathname});
   await effect.waitFor({state:'detached'});
   assert.equal(await page.locator('.reaction-burst').count(),0);
 }
 await page.emulateMedia({reducedMotion:'reduce'});
 await page.evaluate(()=>testHolidayConfetti(document.querySelector('.game-open')));
 assert.equal(await page.locator('.reaction-burst').count(),0,'reduced motion suppresses the holiday effect');
 await page.emulateMedia({reducedMotion:'no-preference'});
 // Repeated bursts replace one another rather than accumulating effects.
 await page.evaluate(()=>{for(let i=0;i<3;i++)testHolidayConfetti(document.querySelector('.game-open'));});
 assert.equal(await page.locator(burst).count(),1);
 await page.locator(burst).waitFor({state:'detached'});
 assert.equal(await page.evaluate(()=>localStorage.getItem('infuser.appearance.self')),saved);
 assert.deepEqual(appearanceWrites,[],'holiday never saves an appearance');
 await page.clock.setFixedTime(new Date(end+'T00:00:01-08:00'));await page.evaluate(()=>InfuserThemes.refreshSeason());
 assert.equal(await page.evaluate(()=>InfuserThemes.current),'nightglass');
 assert.equal(await page.evaluate(()=>InfuserThemes.currentScheme),'custom');
 assert.deepEqual(await page.evaluate(()=>InfuserThemes.snapshot()),original);
 assert.equal(await page.evaluate(()=>InfuserThemes.catalog.some(t=>t.status==='seasonal')),false);
 assert((await page.locator('.brand-icon').getAttribute('src')).startsWith('data:'));
 await page.locator('#account-trigger').click();await page.locator('#open-settings').click();
 assert.equal(await page.locator('#settings-appearance-scope').innerText(),'Saved for Home across your devices.');
 assert(await page.locator('#theme-picker').isEnabled());assert.equal(await page.locator('#theme-picker option[value='+theme+']').count(),0);await page.locator('#close-settings').click();
 await page.evaluate(()=>testHolidayConfetti(document.querySelector('.game-open')));
 await page.locator('.update-confetti').waitFor();assert.equal(await page.locator(burst).count(),0);
 await page.locator('.update-confetti').waitFor({state:'detached'});
 assert.deepEqual(await page.evaluate(()=>cspViolations),[]);
 // Reload outside the holiday cannot preserve the temporary choice.
 await page.reload();await page.locator('#account-trigger').waitFor();assert.equal(await page.evaluate(()=>InfuserThemes.current),'nightglass');
 assert.deepEqual(await page.evaluate(()=>InfuserThemes.snapshot()),original);
 assert.deepEqual(await page.evaluate(()=>cspViolations),[]);assert.deepEqual(errors,[]);
 // The production midnight timeout enters and exits without a reload or manual refresh.
 const rollover=await context.newPage();
 await rollover.clock.install({time:new Date(Date.parse(start+'T00:00:00-08:00')-60000)});
 await rollover.goto('https://library.test/library');await rollover.locator('#account-trigger').waitFor();
 assert.equal(await rollover.evaluate(()=>InfuserThemes.current),'nightglass');
 await rollover.clock.fastForward(61000);
 await rollover.waitForFunction(id=>InfuserThemes.current===id,theme);
 if(christmas||newYear){
   await rollover.clock.fastForward(86400000);
   assert.equal(await rollover.evaluate(()=>InfuserThemes.current),theme);
 }
 await rollover.clock.fastForward(86400000);
 await rollover.waitForFunction(()=>InfuserThemes.current==='nightglass');
 assert.deepEqual(await rollover.evaluate(()=>InfuserThemes.snapshot()),original);
 assert.deepEqual(appearanceWrites,[]);
 await context.close();
 console.log('PASS',brand,'branding, saved appearance, Recently, burst cleanup, reduced motion, midnight changes and CSP');
}

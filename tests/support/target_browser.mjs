// Preserve the host's actual CSP and cookies. Every request goes to the local
// axum fixture, including the player, game and device-settings frames.
import assert from 'node:assert/strict';

export async function browserJourney(url, transport, startStarter) {
  const {chromium} = await import(process.env.INFUSER_PLAYWRIGHT || 'playwright');
  const browser = await chromium.launch({executablePath:process.env.INFUSER_CHROMIUM});
  try {
    const page = await browser.newPage({serviceWorkers:'block'});
    const errors = [];
    let interruptContext = false;
    page.on('pageerror',error=>errors.push(error.message));
    await page.route('**/*',async route=>{
      const req = route.request();
      const dest = new URL(req.url());
      if (dest.hostname==='games.example.com' && dest.pathname==='/library') {
        return route.fulfill({contentType:'text/html',body:'Library'});
      }
      if (!dest.hostname.endsWith('.games.example.com') && dest.hostname!=='games.example.com') return route.abort();
      if (interruptContext && dest.pathname==='/_infuser/api/v1/context') {
        interruptContext=false;
        return route.fulfill({status:503,json:{error:'Temporary startup outage'}});
      }
      const headers = await req.allHeaders();
      headers.host = dest.host;
      delete headers['accept-encoding'];
      const response = await transport(dest.pathname+dest.search,{
        method:req.method(),headers,body:req.postDataBuffer()
      });
      const forwarded = Object.fromEntries(response.headers);
      delete forwarded['transfer-encoding'];
      return route.fulfill({status:response.status,headers:forwarded,body:Buffer.from(await response.arrayBuffer())});
    });
    const response = await page.goto(url);
    assert.ok(response.headers()['content-security-policy']);
    const frame = await (await page.waitForSelector('#game')).contentFrame();
    await frame.waitForFunction(()=>window.Infuser?.lifecycle);
    await frame.locator('body').focus();
    await frame.evaluate(()=>window.focus());
    const result = await frame.evaluate(async()=>{
      const api = window.Infuser;
      const context = await api.ready;
      const requests = [];
      for (const kind of ['pause','resume','save_now','closing']) {
        api.lifecycle.onRequest(kind,async ({reason})=>{
          requests.push(kind);
          if (reason === 'library') {
            const slot = await api.saves.load('exit');
            await api.saves.save('exit',requests,slot.version);
          }
          return 'completed';
        });
      }
      const pad = {mapping:'standard',id:'PS5 Controller'};
      let index = 0;
      const unbind = api.input.bind('jump',()=>({pad,index,label:'Custom'}));
      const first = api.input.prompt('jump',{device:'gamepad'});
      const image = new Image();
      image.src = first.glyph;
      await image.decode();
      if (!(await api.input.rasterize(first)).startsWith('data:image/png')) throw Error('missing raster');
      await api.environment.prepare();
      await api.environment.configure({muted:true,gain:0.25,textScale:1.25});
      const settings=api.environment.current();
      if (!settings.muted || settings.gain!==0.25 || settings.textScale!==1.25) throw Error('environment');
      const tracker=api.input.createTracker();
      const button={pressed:true};
      const sample=()=>tracker.sample({index:0,id:'pad',connected:true,buttons:[button]},1);
      window.focus();
      if (sample().length) throw Error('connect press');
      button.pressed=false; sample(); button.pressed=true;
      if (sample()[0]!==0 || tracker.device(1)!=='gamepad') throw Error('fresh press');
      window.dispatchEvent(new Event('blur'));
      if (sample().length || tracker.device(1)) throw Error('blur');
      tracker.dispose();
      index = 1;
      const second = api.input.prompt('jump',{device:'gamepad'});
      pad.mapping = '';
      const fallback = api.input.prompt('jump',{device:'gamepad'});
      unbind();
      window.changes = [];
      window.unsubscribe = api.environment.subscribe(value=>window.changes.push(value));
      const mark = await api.lifecycle.mark('interactive');
      const award = await api.achievements.list();
      // Neither the game nor another window can impersonate the parent.
      window.postMessage({type:'infuser-request',launch:context.diagnostic_launch,
        kind:'closing',reason:'library',deadline:Date.now()+3000,id:100},location.origin);
      return [mark.status,award.status,first.accessibleLabel,second.text,fallback,
        api.input.prompt('jump',{device:'gamepad'}),api.environment.current().rect.width];
    });
    assert.deepEqual(result.slice(0,6),['accepted','ok','Cross button','○',
      {text:'Custom',accessibleLabel:'Custom',glyph:null},null]);
    assert.ok(result[6]>0);
    await page.emulateMedia({reducedMotion:'reduce'});
    await frame.waitForFunction(()=>window.changes.some(value=>value.reducedMotion));
    await frame.evaluate(()=>window.unsubscribe());
    await page.locator('#library').evaluate(link=>link.click());
    await page.waitForURL('https://games.example.com/library');
    // Use the actual generated Web starter with the same CSP and save service.
    const launchStarter = await startStarter();
    for (const lights of [0,1]) {
      interruptContext = lights===1;
      const response = await page.goto(await launchStarter());
      assert.ok(response.headers()['content-security-policy']);
      const starter = page.frameLocator('#game');
      if (lights===1) {
        await starter.getByRole('button',{name:'Try again'}).click();
        assert.equal(interruptContext,false);
      }
      await starter.getByText('Laps · 0 · Lights · '+lights,{exact:true}).waitFor();
      if (!lights) {
        await starter.getByRole('button',{name:'Light a lantern'}).click();
        await starter.getByText('Laps · 0 · Lights · 1',{exact:true}).waitFor();
      }
      await page.locator('#library').evaluate(link=>link.click());
      await page.waitForURL('https://games.example.com/library');
    }
    console.log('Generated Web starter saved and resumed in a fresh launch.');
    assert.deepEqual(errors,[]);
  } finally {
    await browser.close();
  }
}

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
    let crossingWrites = 0;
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
      // Drop the first reply only after the real service saved the crossing.
      if (dest.pathname==='/_infuser/api/v1/saves/journey' && req.method()==='PUT') {
        if (++crossingWrites===1 && response.ok) return route.abort();
      }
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
    if(process.env.INFUSER_BEVY_BROWSER && !process.env.SDK_TEST_PHASE) {
      for (const isolated of [false,true]) {
        const launch=await startStarter('stone-run',isolated);
        const openGame=async guest=>{
          const response=await page.goto(await launch(guest));
          assert.ok(response.headers()['content-security-policy']);
          const game=await (await page.waitForSelector('#game')).contentFrame();
          await game.locator('#walk:enabled').waitFor();
          assert.equal(await game.evaluate(()=>crossOriginIsolated),isolated);
          return game;
        };
        const game=await openGame(false);
        await game.locator('#walk').click();
        await game.getByText('Stone 1').waitFor();
        await (await openGame(true)).getByText('Stone 0').waitFor();
        await (await openGame(false)).getByText('Stone 1').waitFor();
      }
      console.log('Bevy saved and relaunched under production CSP with isolation on and off.');
    }
    await moonhop(page,await startStarter('moonhop'));
    assert.equal(crossingWrites,1, 'recovery should see the saved crossing without rewriting it');
    assert.deepEqual(errors,[]);
  } finally {
    await browser.close();
  }
}

// The public example runs from the repository, with the real served SDK.
async function moonhop(page,launch) {
  await page.emulateMedia({reducedMotion:'reduce'});
  async function open(guest=false) {
    const response=await page.goto(await launch(guest));
    assert.ok(response.headers()['content-security-policy']);
    const frame=await (await page.waitForSelector('#game')).contentFrame();
    await frame.locator('#jump').waitFor();
    await frame.evaluate(()=>window.focus());
    return frame;
  }
  const game=await open();
  await game.locator('#jump img[alt="X"]').waitFor();
  const glyphs=await game.evaluate(async()=>{
    const {input}=window.Infuser;
    const pad={mapping:'standard',id:'Xbox'};
    let index=2;
    const off=input.bind('test',()=>({pad,index,label:'Button 3'}));
    const read=()=>input.prompt('test',{device:'gamepad'});
    const labels=[];
    for(const id of ['Xbox','DualSense','Nintendo Switch Pro']) {
      pad.id=id;
      const p=read();
      labels.push([p.text,p.accessibleLabel]);
    }
    pad.id='Xbox';
    const prompt=read();
    const png=await input.rasterize(prompt,96);
    const pixels=await Promise.all([prompt.glyph,png,await input.rasterize(prompt),await input.rasterize(prompt,16),await input.rasterize(prompt,512)].map(async src=>{
      const image=new Image();
      image.src=src;
      await image.decode();
      const canvas=document.createElement('canvas');
      canvas.width=canvas.height=96;
      const ctx=canvas.getContext('2d');
      ctx.drawImage(image,0,0,96,96);
      const alpha=(x,y)=>ctx.getImageData(x,y,1,1).data[3];
      return [alpha(0,0),alpha(48,48),image.naturalWidth,image.naturalHeight];
    }));
    index=5;
    const fallback=read();
    off();
    return {labels,pixels,svg:decodeURIComponent(prompt.glyph),png:png.slice(0,22),
      fallback,unbound:read(),missing:await input.rasterize(fallback),
      tooSmall:await input.rasterize(prompt,15),tooLarge:await input.rasterize(prompt,513)};
  });
  assert.deepEqual(glyphs.labels,[['X','X button'],['□','Square button'],['Y','Y button']]);
  assert.match(glyphs.svg,/^data:image\/svg\+xml,.*viewBox="0 0 64 64"/);
  assert.equal(glyphs.png,'data:image/png;base64,');
  assert.deepEqual(glyphs.pixels,[64,96,64,16,512].map(size=>[0,255,size,size]));
  assert.equal(glyphs.fallback.glyph,null);
  assert.equal(glyphs.fallback.text,'Button 3');
  for(const key of ['unbound','missing','tooSmall','tooLarge']) assert.equal(glyphs[key],null);

  // Connect with the jump button held. A fresh edge is required.
  await game.evaluate(()=>{
    const buttons=Array.from({length:4},(_,i)=>({pressed:i===2}));
    const pad={mapping:'standard',index:0,connected:true,id:'Xbox',buttons};
    Object.defineProperty(navigator,'getGamepads',{value:()=>[pad]});
    window.setButton=async (index,pressed)=>{
      buttons[index].pressed=pressed;
      await new Promise(requestAnimationFrame);
    };
  });
  await game.evaluate(()=>window.setButton(2,true));
  await game.locator('#path :first-child.rabbit').waitFor();
  const press=index=>game.evaluate(async i=>{
    await window.setButton(i,false);
    await window.setButton(i,true);
    await window.setButton(i,false);
  },index);
  await press(2);
  await game.getByRole('button',{name:'Press X button to jump'}).waitFor();
  await game.locator('#path :nth-child(2).rabbit').waitFor();
  await press(1);
  await game.getByText('Paused',{exact:true}).waitFor();
  await press(1);
  await press(0);
  await press(0);
  await press(2);
  await game.getByText('Progress unconfirmed.',{exact:false}).waitFor();
  await game.getByRole('button',{name:'Press X button to retry'}).waitFor();
  await press(2);
  await game.getByText('Lake 2',{exact:true}).waitFor();
  await game.press('body','p');
  await game.locator('#pause img[alt="P"]').waitFor();
  await game.locator('#pause').click();
  assert.equal(await game.locator('#jump').textContent(),'jump');
  await page.setViewportSize({width:360,height:740});
  assert.ok(await game.evaluate(()=>{
    const lake=document.querySelector('#lake').getBoundingClientRect();
    return lake.left>=0 && lake.right<=innerWidth && lake.right>=document.querySelector('.beacon').getBoundingClientRect().right;
  }), 'the goal stays visible on narrow screens');
  for(const guest of [true,false]) {
    await page.locator('#library').evaluate(link=>link.click());
    await page.waitForURL('https://games.example.com/library');
    const next=await open(guest);
    assert.equal(await next.locator('#score').textContent(),guest?'Lake 1':'Lake 2');
  }
  console.log('Moonhop glyphs, controls, lost reply, guest isolation and save resume passed.');
}

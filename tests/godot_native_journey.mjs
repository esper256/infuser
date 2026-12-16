// Run through tests/godot_linux_pilot.sh. Only the legacy preview export
// bundles the disposable TLS certificate. Play owns HTTPS in the pilot.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import http from 'node:http';
import https from 'node:https';
import {createHash} from 'node:crypto';
import {spawn} from 'node:child_process';
const hash=s=>createHash('sha256').update(s).digest('hex');
const dormant = process.env.INFUSER_RECORDS === 'off';
const pilot = process.env.INFUSER_GODOT_TARGET === '1';
const fixture = path.resolve(process.env.INFUSER_FIXTURE_ROOT || '.local');
const root = path.join(fixture,'native-acceptance');
const certificate = path.join(fixture,'godot/native-ca.pem');
const server='https://games.localhost:17878';
const ca=await fs.readFile(certificate);
const proxy=https.createServer({key:await fs.readFile(path.join(fixture,'godot/native-key.pem')),cert:ca},(req,res)=>{
  // The production router uses HTTPS's standard port. Translate only this
  // loopback fixture's headers/JSON so acceptance doesn't require root on 443.
  const headers={...req.headers,host:req.headers.host?.replace(':17878','')};
  if(headers.origin)headers.origin=headers.origin.replace(':17878','');
  const upstream=http.request({hostname:'127.0.0.1',port:17877,path:req.url,method:req.method,headers},r=>{
    if(req.headers.host?.endsWith(':17878') && r.headers['content-type']?.includes('application/json')){
      const chunks=[];r.on('data',c=>chunks.push(c));r.on('end',()=>{let body=Buffer.concat(chunks).toString().replace(/https:\/\/([a-z0-9.-]*localhost)(?!:)/g,'https://$1:17878').replace('server=https%3A%2F%2Fgames.localhost&','server=https%3A%2F%2Fgames.localhost%3A17878&');
        // Exercise the real Play visit warning using a synthetic cutoff only on loopback.
        if(pilot && r.statusCode===200 && ['/api/native/v1/claim','/_infuser/api/v1/heartbeat'].includes(req.url)){
          body=JSON.stringify({...JSON.parse(body),visit:{expires_at:Math.floor(Date.now()/1000)+45}});
        }
        const headers={...r.headers};delete headers['content-length'];res.writeHead(r.statusCode,headers);res.end(body);});
    }else{res.writeHead(r.statusCode,r.headers);r.pipe(res);}
  });
  upstream.on('error',()=>{res.writeHead(502);res.end();});req.pipe(upstream);
});
await new Promise((resolve,reject)=>{proxy.once('error',reject);proxy.listen(17878,'127.0.0.1',resolve);});
async function api(route,body,member=false,extra={},status=200){
  return new Promise((resolve,reject)=>{
    const r=https.request(server+route,{ca,method:'POST',headers:{'Content-Type':'application/json',...extra,...(member?{cookie:'member=admin',Origin:server}:{})}},r=>{
      const chunks=[];r.on('data',c=>chunks.push(c));r.on('end',()=>{try{assert.equal(r.statusCode,status,route);resolve(JSON.parse(Buffer.concat(chunks)));}catch(e){reject(e);}});
    });r.on('error',reject);r.end(JSON.stringify(body));
  });
}
try{
  await fs.mkdir(root,{recursive:true,mode:0o700});
  const verifier='c'.repeat(64),pair=await api('/api/native/v1/device/start',{challenge:hash(verifier)});
  await api('/api/native/v1/device/approve',{request_id:pair.request_id},true);
  const device=await api('/api/native/v1/device/token',{request_id:pair.request_id,verifier});
  await fs.mkdir(path.join(root,'connections'),{recursive:true,mode:0o700});
  await fs.writeFile(path.join(root,'connections',hash(server)+'.json'),JSON.stringify({server,token:device.token,name:'Test Player'}),{mode:0o600});
  async function play(guest,expected){
    const launch=await api('/api/native/v1/play/lantern-lake',{platform:'linux-x86_64',guest},true);
    if(pilot && !guest && !expected){
      // Old Play must get a useful error without consuming the single-use request.
      const rejected = await api('/api/native/v1/claim',{
        platform:'linux-x86_64',request_id:new URL(launch.url).searchParams.get('request')
      },false,{Authorization:'Bearer '+device.token,'X-Infuser-Play-Capabilities':'visits.v1'},409);
      assert.match(JSON.stringify(rejected), /Update Infuser Play/);
    }
    const report=path.join(root,'report.json');await fs.rm(report,{force:true});
    await new Promise((resolve,reject)=>{
      const child=spawn('desktop/target/debug/examples/acceptance',[root,path.resolve(certificate),launch.url],{env:{...process.env,XDG_DATA_HOME:path.join(root,'data'),INFUSER_ACCEPTANCE_REPORT:report},stdio:['ignore','pipe','pipe']});
      let output='';child.stdout.on('data',b=>{output+=b;});child.stderr.on('data',b=>{output+=b;});
      const timer=setTimeout(()=>{child.kill();reject(Error('Native launch timed out: '+output));},45000);
      child.on('error',reject);child.on('exit',code=>{clearTimeout(timer);if(code===0)resolve();else reject(Error('Native launch failed: '+output));});
    });
    const result=JSON.parse(await fs.readFile(report,'utf8'));
    assert.equal(result.guest,guest);assert.equal(result.before,expected);assert.equal(result.after,expected+3);assert.ok(result.revision);
    if(pilot){
      assert.equal(result.checks.private_context,true);
      assert.equal(result.checks.save_request,true);
      assert.equal(result.checks.mark.status,'accepted');
      assert.equal(result.checks.award.status,guest||dormant?'unavailable':'recorded');
      assert.equal(result.checks.best.status,guest||dormant?'unavailable':'recorded');
      if(!guest && !dormant){
        assert.equal(result.checks.best.value,expected+3);
        if(expected>0)assert.deepEqual(result.checks.award.added,[]);
      }
    }
    if(guest){assert.equal(result.previous_local,null);await assert.rejects(fs.stat(result.user_dir),{code:'ENOENT'});}
    return result;
  }
  const first = process.env.INFUSER_RECORDS === 'on'
    ? JSON.parse(await fs.readFile(path.join(root,'report.json'),'utf8'))
    : await play(false,0);
  assert.equal(first.previous_local,null);
  if(dormant){
    console.log('Target 1: progress saved with both optional services unavailable.');
  }else{
    await resume(first);
  }
  if(pilot && process.env.INFUSER_RECORDS){
    const {DatabaseSync}=await import('node:sqlite');
    const database=new DatabaseSync(path.join(fixture,'state/platform.sqlite'),{readOnly:true});
    try {
      const rows=database.prepare("SELECT id,source FROM sdk_progress WHERE kind='award'").all();
      assert.deepEqual(rows.map(row=>[row.id,row.source]),dormant?[]:[['first_lantern','restore']]);
    } finally { database.close(); }
  }
  async function resume(first){
    const second=await play(false,3);assert.equal(second.user_dir,first.user_dir);assert.equal(second.previous_local.best,3);
    const guest=await play(true,0);assert.notEqual(guest.user_dir,first.user_dir);
    const last=await play(false,6);assert.equal(last.previous_local.best,6);
    if(pilot){
      const {chromium}=await import(process.env.INFUSER_PLAYWRIGHT || 'playwright');
      const browser=await chromium.launch({executablePath:process.env.INFUSER_CHROMIUM,args:[
        '--enable-unsafe-swiftshader','--use-angle=swiftshader','--no-proxy-server',
        '--host-resolver-rules=MAP *.games.localhost 127.0.0.1:17878, MAP games.localhost 127.0.0.1:17878'
      ]});
      try {
        const page=await browser.newPage({ignoreHTTPSErrors:true});
        const launch=await api('/api/apps/lantern-lake/launch',{guest:false},true);
        await page.goto(launch.url.replace(':17878',''));
        await page.frameLocator('#game').locator('canvas').waitFor();
        const frame=await (await page.locator('#game').elementHandle()).contentFrame();
        await frame.waitForFunction(()=>window.roundTrip);
        const result=await frame.evaluate(()=>window.roundTrip);
        assert.equal(result.before,9);
        assert.equal(result.after,13);
        assert.deepEqual(result.earned.ids,['first_lantern']);
        assert.equal(result.best.value,9);
        const decisions=[];
        await page.exposeFunction('observeDecision',kind=>decisions.push(kind));
        await page.locator('#library').evaluate(link=>link.click());
        await page.waitForURL('https://games.localhost/library');
        assert.deepEqual(decisions,['save_now','closing']);
      } finally { await browser.close(); }
      await play(false,13);
      console.log('Target 1: Play upgrade guard, private context, milestones, awards, bests and Linux → Web → Linux saves passed.');
    }
    console.log('Native Godot: verified download, launch, cloud save/reload, persistent owner directory, blank guest and guest cleanup passed.');
  }
}finally{await new Promise(resolve=>proxy.close(resolve));}

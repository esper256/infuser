// Embedded in the publisher. Only explicitly requested trusted Web exports run.
import fs from 'node:fs/promises';
import path from 'node:path';
import {brotliDecompressSync,gunzipSync} from 'node:zlib';
import {createServer} from 'node:http';
const {chromium} = await import(process.env.INFUSER_PLAYWRIGHT || 'playwright');
let data='';
for await (const chunk of process.stdin) data+=chunk;
const {root,manifest,modules,files,isolated}=JSON.parse(data);
const headers=isolated ? {'Cross-Origin-Opener-Policy':'same-origin','Cross-Origin-Embedder-Policy':'require-corp'} : {};
const allowed=new Set(files);
const browser=await chromium.launch({executablePath:process.env.INFUSER_CHROMIUM,
  args:['--no-proxy-server','--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1','--enable-unsafe-swiftshader']});
// Chromium fetches Godot's AudioWorklet scripts outside Playwright routing.
// Expose only those two export assets, only on loopback, during this check.
const worklets = new Map();
for(const name of ['index.audio.position.worklet.js','index.audio.worklet.js']) {
  if(allowed.has(name))worklets.set('/'+name,await fs.readFile(path.join(root,name)));
}
const server=createServer((req,res)=>{
  if(req.headers.host!==serverHost || !worklets.has(req.url))return res.writeHead(404).end();
  res.writeHead(200,{'Content-Type':'text/javascript'}).end(worklets.get(req.url));
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
const serverHost='127.0.0.1:'+server.address().port;
const origin='http://'+serverHost;
async function check(failedLoad){
  const page=await browser.newPage({serviceWorkers:'block'});
  const errors=[];
  let interactive=false, reads=0, writes=0;
  page.on('pageerror',error=>errors.push(error.message));
  await page.routeWebSocket('**/*',socket=>socket.close());
  await page.context().route('**/*', async route=>{
    const url=new URL(route.request().url());
    if(url.origin!==origin)return route.abort();
    const name=decodeURIComponent(url.pathname.slice(1));
    const json=value=>route.fulfill({json:value});
    // Match the player's same-origin frame so the optional SDK helper
    // takes the hosted path even for games that also work standalone.
    if(name==='')return route.fulfill({headers,contentType:'text/html',
      body:'<script>window.infuserHosted=true</script><iframe id="game" src="/index.html" style="position:fixed;inset:0;width:100%;height:100%"></iframe>'});
    if(name.startsWith('_infuser/sdk/')){
      const key=name.slice('_infuser/sdk/'.length);
      if(!Object.hasOwn(modules,key))return route.abort();
      return route.fulfill({body:modules[key],contentType:'text/javascript'});
    }
    if(name.startsWith('_infuser/api/v1/')){
      const endpoint=name.slice('_infuser/api/v1/'.length);
      if(endpoint==='context')return json({app_id:'local',player_id:'test',name:'Test',guest:false,manifest,
        capabilities:{sdk:{capabilities:['identity.v1','saves.v1','cloud_checkpoints.v1','lifecycle.v1']}}});
      if(endpoint==='heartbeat')return json({});
      if(endpoint==='lifecycle/v1/interactive'){interactive=true;return json({status:'accepted'});}
      const slot=endpoint.startsWith('saves/');
      if(slot || endpoint.startsWith('cloud/v1/groups/')){
        if(route.request().method()==='GET'){
          reads++;
          if(failedLoad)return route.fulfill({status:503,json:{error:'Simulated unavailable save'}});
          return json(slot?{version:0,data:null}:{revision:null,files:{},conflicts:[]});
        }
        writes++;
        return route.abort();
      }
      return route.fulfill({status:404,json:{error:'Outside local check coverage'}});
    }
    if(!allowed.has(name))return route.abort();
    const file=await fs.realpath(path.join(root,name));
    if(!file.startsWith(root+path.sep))return route.abort();
    // Playwright fulfillment bypasses Chromium's HTTP content decoder.
    // Mirror the explicit compressed URLs recognized by encoded_web_asset.
    const compressed=/[.](wasm|js|data|bundle)[.](gz|br)$/.exec(name);
    if(compressed){
      const decode=compressed[2]==='gz'?gunzipSync:brotliDecompressSync;
      const contentType=compressed[1]==='wasm'?'application/wasm':
        compressed[1]==='js'?'application/javascript':'application/octet-stream';
      const body=decode(await fs.readFile(file),{maxOutputLength:512*1024*1024});
      return route.fulfill({headers,contentType,body});
    }
    return route.fulfill({path:file,headers});
  });
  const marked=page.waitForResponse(r=>r.url()===origin+'/_infuser/api/v1/lifecycle/v1/interactive',{timeout:30000});
  await Promise.all([marked,page.goto(origin+'/')]);
  if(!interactive || errors.length)throw Error('Export failed before interactive. '+errors.join(' '));
  if(failedLoad && (!reads || writes))throw Error('Expected a save load with no writes during failed startup.');
  console.log(failedLoad?'Unavailable save reached recovery without overwriting progress.':'Reached interactive with a disposable profile.');
  await page.close();
  return reads;
}
try {
  const reads=await check(false);
  if(reads || manifest.cloud_saves)await check(true);
} finally { server.close(); await browser.close(); }

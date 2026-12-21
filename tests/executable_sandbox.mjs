// Run via tests/executable_worker.sh on a disposable Docker daemon.
import assert from 'node:assert/strict';
import {execFileSync,spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import {copyFile,mkdir,mkdtemp,rm,writeFile} from 'node:fs/promises';
import {request} from 'node:http';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createInterface} from 'node:readline';
import {setTimeout as delay} from 'node:timers/promises';

const root=await mkdtemp(join(tmpdir(),'infuser-executable-'));
const env={...process.env,INFUSER_EXECUTABLE_BASE:process.env.INFUSER_TEST_EXECUTABLE_BASE};
const bin=env.INFUSER_PUBLISHER_BIN || 'target/debug/infuser';
const cmd=['sdk','sandbox',root];
const flag='--executable-server';
function refused(options,expected,environment=env) {
  const result=spawnSync(bin,[...cmd,...options],{env:environment,encoding:'utf8',timeout:30000});
  assert.ok(result.status>0,result.stderr);
  assert.match(result.stderr,expected);
  assert.equal(result.stdout,'');
}
const objects=()=>['container','image'].map(kind=>execFileSync('docker',
  [kind,'ls','-aq','--filter','label=org.infuser.package.job=sandbox/local'],{encoding:'utf8'}).trim());

async function start(interrupt) {
  const child=spawn(bin,[...cmd,flag],{env,detached:true,stdio:['ignore','pipe','pipe']});
  const exit=once(child,'exit');
  let logs='';
  child.stderr.setEncoding('utf8').on('data',line=>{logs+=line;});
  const signal=AbortSignal.timeout(60000);
  try {
    if(interrupt) {
      while(!logs.includes('Checking readiness')) {
        assert.equal(child.exitCode,null,logs);
        await delay(25,undefined,{signal});
      }
      process.kill(-child.pid,'SIGTERM');
      assert.deepEqual(await exit,[0,null],logs);
      return;
    }
    const lines=createInterface({input:child.stdout});
    const [line]=await Promise.race([once(lines,'line',{signal}),exit.then(()=>{throw Error(logs);})]);
    const url=new URL(JSON.parse(line).url);
    const launch=await fetch(new URL('/control',url),{method:'POST',signal,
      headers:{'X-Sandbox':url.hash.slice(1)},body:JSON.stringify({action:'launch',player:'river'})});
    const game=new URL((await launch.json()).url);
    const call=method=>new Promise((resolve,reject)=>{
      const req=request(new URL('/_infuser/runtime/v1',url),{method,headers:{host:game.host},signal},res=>{
        let data='';
        res.on('data',chunk=>{data+=chunk;});
        res.on('end',()=>(res.statusCode===200 || (method==='POST' && res.statusCode===202)) ? resolve(JSON.parse(data)) : reject(Error(data)));
      });
      req.on('error',reject);
      req.end();
    });
    assert.equal((await call('GET')).state,'idle');
    let state=await call('POST');
    while(state.state==='starting') {
      await delay(200,undefined,{signal});
      state=await call('GET');
    }
    assert.equal(state.state,'ready',JSON.stringify(state));
    assert.equal(state.endpoint,null);
    assert.ok(objects().every(Boolean));
    process.kill(-child.pid,'SIGINT');
    assert.deepEqual(await exit,[0,null],logs);
  } finally {
    if(child.exitCode===null && child.signalCode===null)child.kill('SIGTERM');
    await exit;
    assert.deepEqual(objects(),['','']);
  }
}

try {
  await mkdir(join(root,'web'));
  await mkdir(join(root,'server/bin'),{recursive:true});
  await writeFile(join(root,'web/index.html'),'<!doctype html><title>Sandbox</title>');
  await writeFile(join(root,'server/catalog'),'rules');
  await copyFile(env.INFUSER_TEST_STATIC_SERVER,join(root,'server/bin/duel'));
  await writeFile(join(root,'infuser.game.json'),JSON.stringify({
    title:'Sandbox',web_dir:'web',play_modes:['solo','multiplayer'],solo_runtime:'client_only',
    server_start:'on_demand',sessions:{policy:'multiple',max_players_per_session:2},
    sdk:{major:1,api_major:1,required_capabilities:['identity.v1','runtime_sessions.v1','connections.websocket.v1','sessions.v1']},
    multiplayer:{mode:'dedicated',transport:'websocket',max_players:2,join_policy:'anytime'},
    server:{runtime:'executable',platform:process.arch==='arm64'?'linux-arm64':'linux-x86_64',dir:'server',entry:'bin/duel',health_path:'/ready'}
  }));
  refused([],/explicit --executable-server/);
  refused([flag,'--node-server'],/alone/);
  refused([flag],/INFUSER_EXECUTABLE_BASE/,{...env,INFUSER_EXECUTABLE_BASE:undefined});
  await copyFile(join(root,'server/catalog'),join(root,'web/private'));
  refused([flag],/private server file/);
  await rm(join(root,'web/private'));
  if(env.INFUSER_EXPECT_UNCONFINED) {
    refused([flag],/executable isolation check failed/);
  } else {
    assert.deepEqual(objects(),['','']);
    await start(true);
    await start(false);
  }
  console.log('Executable sandbox checks passed');
} finally {
  await rm(root,{force:true,recursive:true});
}

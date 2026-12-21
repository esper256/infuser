// Wire-level contract for the shipped helper and the immutable preview copy.
// The Rust gateway and real ws upgrade are covered in connections_journey and
// dedicated_sessions_journey. Here we can interrupt exact control responses.
import assert from 'node:assert/strict';
import {test} from 'node:test';
import {EventEmitter} from 'node:events';
import {generateKeyPairSync,sign} from 'node:crypto';
import {createInfuserServer as current} from '../sdk/server/hosting.mjs';
import {createInfuserServer as frozen} from './fixtures/sdk-preview-1/server/hosting.mjs';

const {publicKey,privateKey}=generateKeyPairSync('ed25519');
const origin='https://games.example.test';
const env={
  INFUSER_GAME_ID:'pond',INFUSER_INSTANCE_ID:'runtime',INFUSER_DEPLOYMENT_ID:'away',
  INFUSER_CONNECTION_PUBLIC_KEY:publicKey.export({format:'jwk'}).x,
  INFUSER_CONNECTION_ISSUER:origin,INFUSER_INSTANCE_TOKEN:'bootstrap',INFUSER_API_URL:origin
};
const scope={app_id:'pond',instance_id:'runtime',deployment_id:'away',group_id:'visitors',build_id:'one'};
const room={id:'a'.repeat(32),label:'Table',activity:'multiplayer',max_players:2,joinable:true};
function proof(id,changes) {
  const now=Math.floor(Date.now()/1000);
  const identity={...scope,iss:origin,aud:'infuser-server-connection',iat:now,exp:now+60,
    connection_id:id,launch_id:'first',guest:false,name:'River',player_id:'river',
    request:{action:'create',activity:'multiplayer'},...changes};
  const input=[{alg:'EdDSA',typ:'infuser-connection+jwt',v:1},identity]
    .map(x=>Buffer.from(JSON.stringify(x)).toString('base64url')).join('.');
  return input+'.'+sign(null,Buffer.from(input),privateKey).toString('base64url');
}

async function fixture(t,create,options={}) {
  const server=new EventEmitter();
  const calls=[], decisions=[], reports=[];
  let epoch='first',number=0;
  const send=(body,status=200)=>Response.json(body,{status});
  t.mock.method(globalThis,'fetch',async (url,request)=>{
    assert.equal(url.origin,origin);
    assert.equal(request.redirect,'error');
    const body=request.body && JSON.parse(request.body);
    if(url.pathname==='/api/server/v1/register') {
      assert.equal(request.headers.Authorization,'Bearer bootstrap');
      assert.deepEqual(body,{app_id:'pond',instance_id:'runtime'});
      const exp=Math.floor(Date.now()/1000)+120;
      return send({scope:{...scope,...options.changedScope,exp},token:'token'+(++number),expires_at:exp,
        results_v1:options.results,connection:{path:'/socket'},coordinator:epoch,draining:false});
    }
    assert.equal(request.headers.Authorization,'Bearer token'+number);
    if(url.pathname==='/api/server/v1/control')return send({state:'running',coordinator:epoch});
    if(url.pathname==='/api/server/v1/sessions'){
      assert.equal(request.method,'PUT');
      if(options.unauthorized){options.unauthorized=false;return send({},401);}
      if(body.coordinator!==epoch)return send({error:{code:'coordinator_restarted'}},409);
      reports.push(body);
      return send({accepted:true,seq:body.seq,coordinator:epoch});
    }
    if(url.pathname==='/api/server/v1/connections/one/result'){
      assert.equal(request.method,'PUT');
      options.sent=body;
      return send({status:'recorded'});
    }
    assert.match(url.pathname,/^\/api\/server\/v1\/connections\/[^/]+\/admission$/);
    decisions.push({path:url.pathname,body});
    if(options.deny && body.session)return send({error:{code:options.deny}},409);
    if(options.drop){options.drop=false;throw new TypeError('Lost reply');}
    return send({accepted:true});
  });
  const sockets={options:{noServer:true},handleUpgrade(req,raw,head,callback){
    if(options.rejectTransport)return raw.end();
    const socket=Object.assign(new EventEmitter(),{readyState:1,close(){this.emit('close',1000);},terminate(){this.emit('close',1006);}});
    if(options.asyncUpgrade) setImmediate(callback,socket);
    else callback(socket);
  }};
  const hosting=create({server,sockets,env,onError:error=>calls.push(error.code),
    admit:async({identity})=>{
      calls.push('reserve '+identity.player_id);
      options.reserved?.();
      await options.wait;
      if(options.malformed)return {release:()=>calls.push('release')};
      return {session:room,release:()=>calls.push('release'),attach(socket,{signal,reportResult}){
        options.reportResult=reportResult;
        if(options.resolveOnAbort)return new Promise(resolve=>signal.addEventListener('abort',resolve,{once:true}));
        if(options.failAttach)throw Error('attach failed');
        if(options.failAsyncAttach)return Promise.reject(Error('attachment failed'));
        calls.push('attach');
      }};
    }});
  t.after(()=>hosting.close());
  await hosting.ready;
  return {calls,reports,decisions,hosting,restart(){epoch='second';},registrations:()=>number,
    open(id,changes={}){
      const raw=Object.assign(new EventEmitter(),{end(){this.writableEnded=true;this.emit('close');},destroy(){this.destroyed=true;}});
      server.emit('upgrade',{url:'/socket',headers:{'x-infuser-connection':proof(id,changes)}},raw,Buffer.alloc(0));
      return raw;
    }};
}

for(const [version,create] of Object.entries({current,frozen})) {
  test(version+' renews scoped authorization, resets the report sequence and retires a session',async t=>{
    const options={};
    const f=await fixture(t,create,options);
    options.unauthorized=true;
    await f.hosting.report();
    assert.equal(f.registrations(),2);
    f.restart();
    await f.hosting.report();
    assert.deepEqual(f.reports.at(-1),{sessions:[],seq:1,coordinator:'second'});
    f.open('one');
    await f.hosting.report();
    assert.deepEqual(f.decisions,[{path:'/api/server/v1/connections/one/admission',body:{session:room}}]);
    assert.deepEqual(f.reports.at(-1).sessions,[{...room,connections:['one']}]);
    await f.hosting.endSession(room.id);
    assert.deepEqual(f.reports.at(-1).sessions,[]);
    assert.deepEqual(f.calls,['reserve river','attach','release']);
  });
}
test('only a supported member seat can report results, with refreshed authorization',async t=>{
  const options={results:true};
  const f=await fixture(t,current,options);
  f.open('one');
  await f.hosting.report();
  options.unauthorized=true;
  await f.hosting.report();
  const batch={achievements:['win'],bests:{points:42}};
  assert.deepEqual(await options.reportResult(batch),{status:'recorded'});
  assert.deepEqual(options.sent,batch);
  f.open('two',{guest:true,player_id:'guest-two',launch_id:'second'});
  await f.hosting.report();
  assert.deepEqual(await options.reportResult(batch),{status:'unavailable'});
});

test('old coordinators need no new routes',async t=>{
  const options={};
  const f=await fixture(t,current,options);
  f.open('one');
  await f.hosting.report();
  assert.deepEqual(await options.reportResult({achievements:['win']}),{status:'unavailable'});
  assert.equal(options.sent,undefined);
});
test('wrong signed scope never reaches the game or an admission endpoint',async t=>{
  const f=await fixture(t,current);
  for(const field of Object.keys(scope))f.open(field,{[field]:'other'});
  f.open('home',{deployment_id:undefined});
  await f.hosting.report();
  assert.deepEqual(f.calls,[]);
  assert.deepEqual(f.decisions,[]);
});
test('a lost admission reply repeats the exact decision without reserving another seat',async t=>{
  const f=await fixture(t,current,{drop:true,asyncUpgrade:true});
  f.open('one');
  await f.hosting.report();
  assert.deepEqual(f.calls,['reserve river','attach']);
  assert.equal(f.decisions.length,2);
  assert.deepEqual(f.decisions[0],f.decisions[1]);
});
for(const fault of ['failAttach','failAsyncAttach','rejectTransport','resolveOnAbort'])test(fault+' releases the reservation exactly once',async t=>{
  const f=await fixture(t,current,{[fault]:true});
  f.open('one');
  await f.hosting.report();
  assert.deepEqual(f.reports.at(-1).sessions,[]);
  await f.hosting.close();
  assert.equal(f.calls.filter(x=>x==='release').length,1);
});

for(const malformed of [false,true])test('cancelled admission releases once, malformed='+malformed,async t=>{
  let reserved,finish;
  const started=new Promise(resolve=>{reserved=resolve;});
  const wait=new Promise(resolve=>{finish=resolve;});
  const f=await fixture(t,current,{reserved,wait,malformed});
  const raw=f.open('one');
  await started;
  raw.destroy();
  raw.emit('close');
  finish();
  await f.hosting.report();
  assert.deepEqual(f.calls,['reserve river','release']);
  assert.deepEqual(f.decisions,[]);
  assert.deepEqual(f.reports.at(-1).sessions,[]);
});

test('a friend leaving between reserve and commit preserves the exact denial',async t=>{
  const f=await fixture(t,current,{deny:'friend_left'});
  f.open('one',{request:{action:'join',target:{session_id:room.id,player_id:'sky'}}});
  await f.hosting.report();
  assert.deepEqual(f.calls,['reserve river','release']);
  assert.deepEqual(f.decisions.map(d=>d.body),[{session:room},{error:'friend_left'}]);
  assert.deepEqual(f.reports.at(-1).sessions,[]);
});

for(const field of ['build_id','group_id','deployment_id'])
  test('renewal cannot switch '+field,async t=>{
    const options={};
    const f=await fixture(t,current,options);
    options.changedScope={[field]:'different'};
    options.unauthorized=true;
    await assert.rejects(f.hosting.report(),/registration scope/);
    // A rejected renewal must leave the previous credential installed.
    assert.equal(f.reports.length,1);
  });

// One external v1 coordinator and WebSocket client for all shipped adapters.
// Only disposable credentials and local listeners. Requires TCP 7777 on loopback.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {generateKeyPairSync,sign,randomUUID} from 'node:crypto';
import {setTimeout as delay} from 'node:timers/promises';
import {WebSocket,WebSocketServer} from '../services/peerjs/node_modules/ws/wrapper.mjs';
import * as node from '../sdk/server/hosting.mjs';
import * as frozen from './fixtures/sdk-preview-1/server/hosting.mjs';

const {privateKey,publicKey}=generateKeyPairSync('ed25519');
const issuer='https://games.example.test';
const scope={app_id:'pond',deployment_id:'away',instance_id:'runtime',group_id:'guest-group',build_id:'one'};
const env={INFUSER_GAME_ID:'pond',INFUSER_INSTANCE_ID:'runtime',INFUSER_DEPLOYMENT_ID:'away',
  INFUSER_CONNECTION_PUBLIC_KEY:publicKey.export({format:'jwk'}).x,INFUSER_CONNECTION_ISSUER:issuer,
  INFUSER_API_URL:'http://127.0.0.1:7777',INFUSER_INSTANCE_TOKEN:'bootstrap',INFUSER_HEALTH_PATH:'/healthz'};
const id=()=>randomUUID().replaceAll('-','');
const now=()=>Math.floor(Date.now()/1000);
const binary=process.argv[2] || 'sdk/server-rust/target/x86_64-unknown-linux-musl/debug/examples/echo';
const connection={path:'/play',max_message_bytes:65536,protocols:[]};
const listen=async (server,port=0)=>{
  server.listen(port,'127.0.0.1');await once(server,'listening');
  return server.address().port;
};
function signed(player,request,changes={}) {
  const claims={...scope,iss:issuer,aud:'infuser-server-connection',iat:now(),exp:now()+60,
    guest:false,player_id:player,name:player,launch_id:player,connection_id:id(),request,...changes};
  const input=[{alg:'EdDSA',typ:'infuser-connection+jwt',v:1},claims]
    .map(x=>Buffer.from(JSON.stringify(x)).toString('base64url')).join('.');
  return input+'.'+sign(null,Buffer.from(input),privateKey).toString('base64url');
}
async function until(check,what) {
  const deadline=Date.now()+12000;
  while(!await check()) {
    assert.ok(Date.now()<deadline,'Timed out waiting for '+what);
    await delay(25);
  }
}
const details={format:'echo',revision:1,match_type:'friendly',clock_seconds:0};
async function start(adapter,interrupt=false) {
  const server=createServer();
  const port=await listen(server);
  if(!adapter) {
    await new Promise(r=>server.close(r));
    const child=spawn(binary,[],{env:{...env,PORT:String(port)},stdio:'inherit'});
    const exit=once(child,'exit');
    return {port,close:async()=>{child.kill('SIGTERM');assert.deepEqual(await exit,[0,null]);}};
  }
  let room,occupied=0;
  const sockets=new WebSocketServer({noServer:true});
  const hosting=adapter.createInfuserServer({env:{...env,INFUSER_DEV:'1'},server,sockets,
    sessions:()=>occupied?[room]:[],
    discovery:()=>({...details,private_state:'never serialized'}),
    admit({request}) {
      if(request.target && (!occupied || request.target.session_id!==room.id))throw new adapter.AdmissionError('session_ended');
      if(occupied>=2)throw new adapter.AdmissionError('session_full');
      if(!occupied)room={id:id(),activity:'multiplayer',label:'Echo',joinable:true,max_players:2};
      occupied++;
      return {session:{...room},attach(socket,{resumed,reportResult}){
        if(interrupt && resumed){interrupt=false;return once(socket,"close");}
        room.joinable=occupied<2;
        socket.on('message',(data,binary)=>{
          if(!binary && data.toString()==='retire')void hosting.endSession(room.id);
          else if(!binary && data.toString()==='round')void reportResult({achievements:['win'],bests:{points:42}});
          else socket.send(data,{binary});
        });
      }, release(){occupied--;room.joinable=true;}};
    }
  });
  await hosting.ready;
  return {port,close:async()=>{await hosting.close();sockets.close();server.close();}};
}

for(const [name,adapter] of [['legacy',frozen],['Node',node],['Rust',null],['Recover Node',node],['Recover Rust',null]]) {
  const recovery=name.startsWith('Recover');let seats;
  let epoch='one',seq=0,token=0,rooms,expire=true,lost,repeat=false;
  let discovery=recovery,downgrade=false;
  let lostReport,recorded;
  const accepted=[];
  const api=createServer(async (req,res)=>{
    const path=req.url.slice('/api/server/v1/'.length);
    let data='';
    for await (const chunk of req)data+=chunk;
    const body=data && JSON.parse(data);
    const respond=(result,status=200)=>{res.writeHead(status,{'Content-Type':'application/json'});res.end(JSON.stringify(result));};
    if(path==='register'){
      assert.equal(req.headers.authorization,'Bearer bootstrap');
      assert.deepEqual(body,{app_id:'pond',instance_id:'runtime'});
      const exp=now()+120;
      return respond({results_v1:true,limits:discovery?{discovery_versions:[2,1]}:{},recovery_seconds:recovery?300:0,token:'token'+(++token),scope:{...scope,exp},expires_at:exp,coordinator:epoch,connection,draining:false});
    }
    assert.equal(req.headers.authorization,'Bearer token'+token);
    if(path.endsWith('/result')){
      assert.equal(req.method,'PUT');
      assert(rooms[0].connections.some(id=>path==='connections/'+id+'/result'));
      recorded=body;
      return respond({status:'recorded'});
    }
    if(path==='control')return respond({state:'running',instance_id:scope.instance_id,coordinator:epoch});
    if(path==='sessions'){
      if(downgrade && body.sessions.some(r=>r.discovery)){
        assert(discovery,'metadata was resent after a downgrade');
        discovery=false;
        return respond({},401);
      }
      if(expire){expire=false;return respond({},401);}
      if(body.coordinator!==epoch)return respond({error:{code:'coordinator_restarted'}},409);
      if(name==='Rust' && seq===body.seq) {
        assert.equal(data,lostReport);
        return respond({accepted:false,seq,coordinator:epoch});
      }
      if(!seq)assert.equal(body.seq,1);
      assert.ok(body.seq>seq);
      seq=body.seq;
      if(name==='Rust' && !lostReport){lostReport=data;res.destroy();return;}
      rooms=body.sessions;seats=body.seats;
      return respond({accepted:true,seq,coordinator:epoch});
    }
    assert.match(path,/^connections\/[a-f0-9]+\/admission$/);
    if(lost && !repeat){
      assert.deepEqual({path,data},lost);repeat=true;
      return respond({accepted:true});
    }
    if(body.session)accepted.push(body.session);
    // Commit once, then lose only the acknowledgement.
    if(name!=='legacy' && !lost){lost={path,data};res.destroy();return;}
    respond({accepted:true});
  });
  await listen(api,7777);
  const server=await start(adapter,recovery);
  const clients=[];
  const open=async proof=>{
    const ws=new WebSocket('ws://127.0.0.1:'+server.port+'/play',{headers:{'x-infuser-connection':proof},handshakeTimeout:6000});
    clients.push(ws);
    try {await once(ws,'open');return ws;}catch(err){assert.match(err.message,/Unexpected server response: 409/);return null;}
  };
  const create={action:'create',activity:'multiplayer'};
  try {
    await until(()=>rooms,'first snapshot');
    assert.equal(token,2);
    if(name!=='legacy') {
      for(const field of Object.keys(scope))assert.equal(await open(signed('a',create,{[field]:'wrong'})),null);
    }
    assert.equal(await open(signed('a',create,{exp:now()})),null);
    assert.equal(accepted.length,0);
    if(recovery) {
      const seat_id=id();
      const a=await open(signed('a',create,{seat_id}));
      assert(a);
      await until(()=>rooms.length,'public match details');
      for(const room of [accepted[0],rooms[0]])assert.deepEqual(room.discovery,{version:1,...details});
      const request={action:'resume',target:{session_id:accepted[0].id}};
      const newLaunch={seat_id,launch_id:'another-device'};
      assert.equal(await open(signed('a',request,newLaunch)),null);
      downgrade=true;
      a.terminate();await once(a,'close');
      await until(()=>seats?.[seat_id]>now()+270,'private seat held');
      assert.equal(discovery,false);
      assert(!Object.hasOwn(rooms[0],'discovery'));
      const deadline=seats[seat_id];
      for(const change of [{player_id:'wrong'},{seat_id:id()},{guest:true}])
        assert.equal(await open(signed('a',request,{...newLaunch,...change})),null);
      assert.equal(seats[seat_id],deadline);
      if(adapter) {
        const previous=seq;
        const interrupted=await open(signed('a',request,newLaunch));
        interrupted.terminate();
        await until(()=>seq>previous && seats[seat_id]===deadline,'failed handoff retained original deadline');
      }
      const back=await open(signed('a',request,newLaunch));
      assert(back);
      await until(()=>seats[seat_id]===0,'seat transferred');
      back.close(1000);await once(back,'close');
      await until(()=>!Object.hasOwn(seats,seat_id),'held seat released');
      assert.equal(await open(signed('a',request,newLaunch)),null);
      console.log('PASS '+name+' · only a disconnected seat with the correct owner may transfer');
      continue;
    }
    const proof=signed('a',create);
    const a=await open(proof);
    assert(a);
    assert.equal(await open(proof),null);
    if(name!=='legacy')assert(repeat);
    assert.equal(accepted.length,1);
    const session_id=accepted[0].id;
    const join={action:'join',target:{session_id,player_id:'a'}};
    assert.equal(await open(signed('z',{...join,target:{session_id:id()}})),null);
    const racing=await Promise.all(['b','c'].map(player=>open(signed(player,join))));
    assert.equal(racing.filter(Boolean).length,1);
    const player=racing[0]?'b':'c';
    const b=racing.find(Boolean);
    await until(()=>rooms[0]?.connections.length===2,'full table');
    assert.equal(rooms[0].joinable,false);
    for(const room of [accepted[0],rooms[0]])assert(!Object.hasOwn(room,'discovery'));
    if(name==='Rust' && process.env.INFUSER_QUIET_TURN) {
      const before=token;
      console.log('Quiet turn starts',new Date().toISOString());
      const end=Date.now()+45*60*1000;
      while(Date.now()<end){
        await delay(10000);
        for(const ws of [a,b]){
          ws.ping();
          await once(ws,'pong',{signal:AbortSignal.timeout(4000)});
        }
      }
      assert.ok(token>before);
      console.log('Original Rust sockets survived 45 minutes and credential renewal');
    }
    if(name!=='legacy'){
      b.send('round');
      await until(()=>recorded,'server result');
      assert.deepEqual(recorded,{achievements:['win'],bests:{points:42}});
    }
    const previous=token;
    epoch='two';seq=0;
    b.ping();await once(b,'pong',{signal:AbortSignal.timeout(4000)});
    const bytes=Buffer.from([0,255,31]);
    b.send(bytes);
    assert.deepEqual((await once(b,'message',{signal:AbortSignal.timeout(4000)}))[0],bytes);
    b.terminate();await once(b,'close',{signal:AbortSignal.timeout(5000)});
    await until(()=>seq && rooms[0]?.connections.length===1,'disconnection and epoch change');
    assert.equal(token,previous+1);
    const resume={action:'resume',target:{session_id}};
    assert.equal(await open(signed(player,resume,{launch_id:'other'})),null);
    if(name==='Rust'){
      for(const change of [{guest:true},{player_id:'not-the-owner'}])assert.equal(await open(signed(player,resume,change)),null);
    }
    const back=await open(signed(player,resume));
    assert(back);
    back.close(1000);assert.equal((await once(back,'close',{signal:AbortSignal.timeout(5000)}))[0],1000);
    await until(()=>rooms[0]?.joinable,'clean release');
    assert.equal(await open(signed(player,resume)),null);
    if(name==='Rust'){
      const guest={guest:true,launch_id:'opaque'};
      const other=await open(signed('guest-opaque',join,guest));
      assert(other);
      const closed=once(other,'close',{signal:AbortSignal.timeout(5000)});
      const replacement=await open(signed('guest-opaque',resume,guest));
      assert(replacement);
      await closed;
      replacement.send('still here');
      assert.equal((await once(replacement,'message',{signal:AbortSignal.timeout(4000)}))[0].toString(),'still here');
    }
    a.send('retire');
    await until(()=>!rooms.length,'retirement');
    console.log('PASS '+name+' · real WebSocket, final seat, reconnect, coordinator change and retirement');
  } finally {
    for(const ws of clients)ws.terminate();
    await server.close();
    api.closeAllConnections();api.close();
  }
}

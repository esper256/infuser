// Infuser dedicated-server adapter. No gameplay framing or second login.
import {createConnectionVerifier} from './connection.mjs';
import {randomUUID} from 'node:crypto';

export const sessionId = () => randomUUID().replaceAll('-','');

export class AdmissionError extends Error {
  constructor(code, message = code) {super(message); this.code = code;}
}
const codes = new Set(['session_ended','session_full','friend_left','session_unavailable','server_draining',
  'capacity_unavailable','resume_expired','already_connected','admission_rejected','session_exists']);

// Instantiate once. sockets is a ws.WebSocketServer({noServer:true}); admit reserves
// a seat atomically and returns {session, attach(socket), release(reason), suspend?}.
export function createInfuserServer({server, sockets, admit, sessions, discovery, onControl = () => {}, onError = error => console.warn('Infuser:', error.code || 'error', error.message), env = process.env}) {
  const verify = createConnectionVerifier(env);
  if (!verify) {
    if(env.INFUSER_INSTANCE_TOKEN || env.INFUSER_API_URL)throw new Error('Incomplete Infuser server configuration');
    return null;
  }
  if (!env.INFUSER_INSTANCE_TOKEN || !env.INFUSER_API_URL) throw new Error('Incomplete Infuser server credentials');
  const origin = new URL(env.INFUSER_API_URL);
  const dev = env.INFUSER_DEV === '1' && origin.protocol === 'http:' && ['127.0.0.1','localhost','[::1]'].includes(origin.hostname);
  if (!dev && (origin.protocol !== 'https:' || origin.origin !== env.INFUSER_CONNECTION_ISSUER)) throw new Error('Infuser API origin does not match its issuer');
  if (origin.pathname !== '/' || origin.search || origin.hash || origin.username || origin.password) throw new Error('Infuser API URL must be an origin');
  if (!sockets?.options?.noServer) throw new Error('Use a WebSocketServer with noServer:true');
  const outsideScope = (identity, scope) => ['app_id','instance_id','group_id','build_id','deployment_id']
    .some(field => identity[field] !== scope[field]);
  let registration, registering, coordinator, seq = 0, queue = Promise.resolve(), stopped = false;
  let controlState = 'starting', lastContact = Date.now();
  const reservations = new Map(); // launch/session -> held seat, including reconnect grace.
  const serial = fn => {const result = queue.then(fn); queue = result.catch(()=>{}); return result;};
  const seconds = () => Math.floor(Date.now()/1000);
  async function fetchJson(path, token, body, method) {
    const response = await fetch(new URL(path, origin), {method:method || (body === undefined ? 'GET' : 'POST'),
      redirect:'error', signal:AbortSignal.timeout(4000), headers:{Authorization:'Bearer '+token,
        ...(body === undefined ? {} : {'Content-Type':'application/json'})},
      ...(body === undefined ? {} : {body:JSON.stringify(body)})});
    const value = await response.json();
    if (!response.ok) {const error = new AdmissionError(value.error?.code || 'platform_unreachable', value.error?.message || (typeof value.error==='string'?value.error:'Infuser request failed')); error.status = response.status; throw error;}
    lastContact = Date.now();
    return value;
  }
  async function register(force = false) {
    if (!force && registration?.expires_at > seconds()+30) return registration;
    if (registering) return registering;
    registering = (async()=>{
      const result = await fetchJson('/api/server/v1/register',env.INFUSER_INSTANCE_TOKEN,{app_id:env.INFUSER_GAME_ID,instance_id:env.INFUSER_INSTANCE_ID});
      const scope = result.scope;
      if (![0,300].includes(result.recovery_seconds ?? 0) ||
          (registration && result.recovery_seconds!==registration.recovery_seconds) || !scope || scope.app_id !== env.INFUSER_GAME_ID || scope.instance_id !== env.INFUSER_INSTANCE_ID
          || (scope.deployment_id ?? scope.app_id) !== (env.INFUSER_DEPLOYMENT_ID ?? env.INFUSER_GAME_ID)
          || !scope.build_id || !scope.group_id || !result.token || !result.coordinator
          || !Number.isSafeInteger(result.expires_at) || result.expires_at <= seconds()
          || scope.exp !== result.expires_at || (registration && outsideScope(scope,registration.scope))) {
        throw new Error('Invalid Infuser registration scope');
      }
      if (coordinator !== result.coordinator) {coordinator=result.coordinator;seq=0;}
      registration = result;
      if (controlState === 'starting') controlState = result.draining ? 'draining' : 'running';
      return result;
    })();
    try {return await registering;} finally {registering=undefined;}
  }
  async function api(path, body, method) {
    // A new coordinator can advertise fewer versions on credential renewal.
    const send=auth=>{
      if(!auth.limits?.discovery_versions?.includes(1)){
        if(body?.session)delete body.session.discovery;
        for(const room of body?.sessions || [])delete room.discovery;
      }
      return fetchJson(path,auth.token,body,method);
    };
    const auth=await register();
    try {return await send(auth);}
    catch(error) {
      if (error.status !== 401) throw error;
      return send(await register(true));
    }
  }
  const descriptor = value => {
    const room={id:value.id,label:value.label,activity:value.activity,joinable:value.joinable,max_players:value.max_players};
    if(room.activity==='multiplayer' && registration?.limits?.discovery_versions?.includes(1)){
      const details=discovery?.(value);
      if(details){
        const {format,revision,match_type,clock_seconds}=details;
        room.discovery={version:1,format,revision,match_type,clock_seconds};
      }
    }
    return room;
  };
  async function release(entry, reason) {
    if (entry.released) return;
    entry.released = true; clearTimeout(entry.timer);
    reservations.delete(entry.key);
    if (entry.socket?.readyState < 2) entry.socket.close(1001,'Session ended');
    await entry.reservation.release?.(reason);
  }
  async function snapshot(recover = true) {
    const rooms = new Map((sessions ? await sessions() : []).map(s => [s.id,{...descriptor(s),connections:[]}]));
    for (const entry of reservations.values()) {
      if (entry.released) continue;
      if(entry.disconnectedAt && entry.reservation.canResume?.()===false){await release(entry,'reconnect_expired');continue;}
      // An explicit game session list may end a run while its socket is open.
      if (sessions && !rooms.has(entry.reservation.session.id)) {await release(entry,'session_ended');continue;}
      const room = rooms.get(entry.reservation.session.id) || {...descriptor(entry.reservation.session),connections:[]};
      if (entry.socket?.readyState === 1) room.connections.push(entry.identity.connection_id);
      rooms.set(room.id,room);
    }
    const body = {coordinator,seq:++seq,sessions:[...rooms.values()]};
    if(registration?.recovery_seconds)body.seats=Object.fromEntries([...reservations.values()]
      .filter(e=>e.identity.seat_id).map(e=>[e.identity.seat_id,e.disconnectedAt?Math.floor(e.disconnectedAt/1000)+registration.recovery_seconds:0]));
    try {
      const result = await api('/api/server/v1/sessions',body,'PUT');
      seq = Math.max(seq,result.seq);
      if(result.accepted && result.release_seats?.length){
        for(const e of reservations.values()){
          if(e.identity.seat_id && e.disconnectedAt && result.release_seats.includes(e.identity.seat_id))
            await release(e,'reconnect_expired');
        }
      }
    } catch(error) {
      if (!recover || error.code !== 'coordinator_restarted') throw error;
      await register(true);
      return snapshot(false);
    }
  }
  async function sync() {
    if (stopped) return;
    await register();
    const control = await api('/api/server/v1/control');
    if (control.coordinator !== coordinator) {await register(true);}
    if (control.state !== controlState) {controlState=control.state;await onControl(control);}
    if (controlState === 'stopping') {
      for (const entry of [...reservations.values()]) await release(entry,'server_stopping');
    }
    await snapshot();
  }
  const ready = serial(sync);
  ready.catch(onError);
  const timer = setInterval(()=>serial(sync).catch(onError),10000);
  timer.unref?.();
  const outage = setInterval(()=>{
    if (Date.now()-lastContact <= 45000) return;
    // Bound stale authority if the process can no longer contact its controller.
    for (const entry of reservations.values()) entry.socket?.terminate();
  },2000);
  outage.unref?.();
  function deny(raw, code) {
    if (raw.destroyed) return;
    raw.end('HTTP/1.1 409 Conflict\r\nConnection: close\r\nContent-Length: 0\r\n\r\n');
    const deadline=setTimeout(()=>raw.destroy(),1000);deadline.unref?.();
  }
  // The admission route commits a single result per connection. A dropped
  // response can be recovered by repeating the identical body once.
  async function confirm(path, body) {
    try { return await api(path, body); }
    catch (error) {
      if (error.status || !(error instanceof TypeError || error instanceof SyntaxError || error.name === 'TimeoutError')) throw error;
      return api(path, body);
    }
  }
  // ws may defer its callback for an asynchronous verifyClient hook.
  // A rejected upgrade closes the raw socket without invoking the callback.
  async function accept(request, raw, head, signal) {
    let timer, cancel;
    try {
      return await new Promise((resolve,reject)=>{
        let done=false;
        cancel=()=>{done=true;reject(new AdmissionError('admission_rejected'));};
        timer=setTimeout(cancel,4000);
        signal.addEventListener('abort',cancel,{once:true});
        sockets.handleUpgrade(request,raw,head,socket=>{
          if(done || signal.aborted){socket.terminate();return;}
          done=true;
          socket.on('error',()=>{});
          resolve(socket);
        });
      });
    } finally {
      clearTimeout(timer);
      signal.removeEventListener('abort',cancel);
    }
  }
  async function upgrade(request, raw, head) {
    if (stopped || raw.destroyed) { deny(raw,'admission_rejected'); return; }
    let identity;
    try {identity=verify(request);} catch {deny(raw,'identity_expired');return;}
    let entry, attached = false, resumed = false, confirming = false, attachFailed = false, admissionTimer;
    const abort = new AbortController();
    const disconnected = () => abort.abort();
    raw.once('close',disconnected);
    try {
      await register();
      // An instance token can be renewed, but no game may receive a proof
      // for another build or a different deployment of the same source app.
      if (outsideScope(identity,registration.scope)) {
        deny(raw,'identity_expired');
        return;
      }
      if (abort.signal.aborted || raw.destroyed) return;
      if (request.url !== registration.connection.path) throw new AdmissionError('admission_rejected');
      const recoverable=!!registration.recovery_seconds && !identity.guest;
      if(recoverable ? !/^[a-f0-9]{32}$/.test(identity.seat_id) : identity.seat_id!==undefined)
        throw new AdmissionError('admission_rejected');
      const grace=recoverable?registration.recovery_seconds*1000:30000;
      let intent = identity.request;
      if (!intent || !['play','create','join','resume'].includes(intent.action)) throw new AdmissionError('admission_rejected');
      if (controlState !== 'running' && intent.action !== 'resume') throw new AdmissionError('server_draining');
      if (Date.now()-lastContact > 45000) throw new AdmissionError('platform_unreachable');
      if (intent.action === 'play' && intent.activity === 'multiplayer') {
        const rooms = sessions ? await sessions() : [...reservations.values()].map(e=>e.reservation.session);
        const existing = rooms.filter(room=>room.activity==='multiplayer');
        if (existing.length) {
          const room = existing.find(room=>room.joinable);
          if (!room) throw new AdmissionError('session_unavailable');
          intent={...intent,action:'join',target:{session_id:room.id}};
        }
      }
      if (intent.action === 'resume') {
        const found = reservations.get((identity.seat_id ?? identity.launch_id)+'/'+intent.target?.session_id);
        if (!found || found.released || (found.disconnectedAt && found.reservation.canResume?.()===false) || found.identity.player_id!==identity.player_id || found.identity.guest!==identity.guest
            || (recoverable && (!found.disconnectedAt || found.socket || found.identity.seat_id!==identity.seat_id))
            || (found.disconnectedAt && Date.now()-found.disconnectedAt >= grace)) throw new AdmissionError('resume_expired');
        entry=found;
        resumed = true;
      } else {
        const pending = Promise.resolve(admit({identity, request:intent, signal:abort.signal}));
        const expired = new Promise((_,reject)=>{admissionTimer=setTimeout(()=>{abort.abort();reject(new AdmissionError('admission_rejected'));},4000);});
        let reservation;
        try {
          reservation = await Promise.race([pending,expired]);
        } catch(error) {
          // Only the timeout owns a possible late result. A resolved race
          // transfers sole ownership to this admission, even on cancellation.
          if (abort.signal.aborted) pending.then(value=>value?.release?.('admission_cancelled'),()=>{}).catch(onError);
          throw error;
        } finally { clearTimeout(admissionTimer); }
        if (abort.signal.aborted) {
          await reservation?.release?.('admission_cancelled');
          throw new AdmissionError('admission_rejected');
        }
        if (!reservation?.session || typeof reservation.attach !== 'function' || typeof reservation.release !== 'function') {
          await reservation?.release?.('invalid_reservation');throw new AdmissionError('admission_rejected');
        }
        entry = {key:(identity.seat_id ?? identity.launch_id)+'/'+reservation.session.id,reservation,identity,released:false};
        if (reservations.has(entry.key)) {entry=undefined;await reservation.release('already_connected');throw new AdmissionError('already_connected');}
        if (intent.target && reservation.session.id !== intent.target.session_id) {entry=undefined;await reservation.release('wrong_session');throw new AdmissionError('session_ended');}
        reservations.set(entry.key,entry);
      }
      confirming = true;
      const decision = await confirm('/api/server/v1/connections/'+identity.connection_id+'/admission',
        {session:descriptor(entry.reservation.session)});
      if (decision.accepted !== true) throw new AdmissionError('admission_rejected');
      if (abort.signal.aborted || raw.destroyed) throw new AdmissionError('admission_rejected');
      if(resumed && entry.disconnectedAt && Date.now()-entry.disconnectedAt>=grace)throw new AdmissionError('resume_expired');
      // handleUpgrade commits only after Infuser accepts the exact reserved room.
      const socket = await accept(request,raw,head,abort.signal);
      const old = entry.socket;
      const previousLoss=recoverable && resumed ? entry.disconnectedAt : 0;
      clearTimeout(entry.timer);entry.identity=identity;entry.disconnectedAt=0;entry.socket=socket;
      if (old && old !== socket) old.terminate();
      const suspend=code=>{
        if (entry.socket !== socket || entry.released) return;
        entry.socket=null;
        entry.disconnectedAt=(!attached && previousLoss) || Date.now();
        if(code===1000){serial(async()=>{await release(entry,'left_session');await snapshot();}).catch(onError);return;}
        const remaining=Math.max(0,entry.disconnectedAt+grace-Date.now());
        entry.timer=setTimeout(()=>serial(async()=>{if(entry.identity!==identity || entry.socket)return;await release(entry,'reconnect_expired');await snapshot();}).catch(onError),remaining);
        entry.timer.unref?.();
        serial(async()=>{
          if(entry.identity!==identity || entry.socket || entry.released)return;
          await entry.reservation.suspend?.();
          await snapshot();
        }).catch(onError);
      };
      socket.once('close',suspend);
      try {
        const reportResult = async batch => {
          if (identity.guest || !registration.results_v1) return {status:'unavailable'};
          return api('/api/server/v1/connections/'+identity.connection_id+'/result',batch,'PUT');
        };
        const result = entry.reservation.attach(socket,{identity,resumed,signal:abort.signal,reportResult});
        if (result?.then) {
          const expired = new Promise((_,reject)=>{
            admissionTimer=setTimeout(()=>{abort.abort();reject(new AdmissionError('admission_rejected'));},4000);
          });
          await Promise.race([result,expired]);
          clearTimeout(admissionTimer);
        }
        // An abort listener can resolve the game's promise before the
        // timeout rejects. Only a still-open transport owns a live seat.
        if (abort.signal.aborted || raw.destroyed || socket.readyState !== 1) {
          throw new AdmissionError('admission_rejected');
        }
        attached=true;
      } catch(error) {
        // A failed attach must not start a new reconnect grace period.
        if(previousLoss && (raw.destroyed || socket.readyState!==1))suspend(1006);
        else {attachFailed=true;entry.socket=null;}
        socket.terminate();
        throw error;
      }
      await snapshot().catch(onError);
    } catch(error) {
      const code = codes.has(error.code) ? error.code : 'admission_rejected';
      if (entry && !attached && (!resumed || attachFailed)) {
        await release(entry,code).catch(onError);
      }
      if (!raw.destroyed && !raw.writableEnded) {
        // A typed rejection precedes the gateway commit. Preserve its code
        // for the browser, but never contradict a possibly accepted decision.
        if (!confirming || ([409,429].includes(error.status) && codes.has(error.code))) {
          try {await api('/api/server/v1/connections/'+identity.connection_id+'/admission',{error:code});} catch {}
        }
        deny(raw,code);
      }
      if (!(error instanceof AdmissionError)) onError(new AdmissionError('admission_rejected','Game admission failed'));
    } finally {clearTimeout(admissionTimer);raw.removeListener('close',disconnected);}
  }
  const handleUpgrade = (request,raw,head) => {
    raw.on('error',()=>{});
    // Serial admission avoids last-seat races, including asynchronous game callbacks.
    serial(()=>upgrade(request,raw,head)).catch(()=>raw.destroy());
  };
  server.on('upgrade',handleUpgrade);
  const apiObject = {
    ready,
    get draining() {return controlState !== 'running';},
    report: () => serial(snapshot),
    endSession: id => serial(async()=>{for(const entry of [...reservations.values()]) if(entry.reservation.session.id===id) await release(entry,'session_ended');await snapshot();}),
    close: async()=>{stopped=true;clearInterval(timer);clearInterval(outage);server.off('upgrade',handleUpgrade);await serial(async()=>{for(const entry of [...reservations.values()]) await release(entry,'server_stopping');});},
  };
  server.once('close',()=>apiObject.close().catch(onError));
  return apiObject;
}

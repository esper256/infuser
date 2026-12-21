import {connectedPads} from '/_infuser/sdk/v1/gamepads.js';
import { clientUpdateAction } from '/_infuser/client-updates.js';
import { watchInput } from '/_infuser/activity-input.js';
import { initScreenshotCapture } from '/_infuser/screenshot-capture.js';
// Capture fetch and consume the per-page voice token before the game iframe loads.

const voiceTokenMeta = document.querySelector('meta[name="infuser-voice-token"]');
const playerVoiceToken = voiceTokenMeta?.content || '';
voiceTokenMeta?.remove();
const title=document.getElementById('title'),game=document.getElementById('game'),status=document.getElementById('status'),button=document.getElementById('fullscreen');
const viewport=document.getElementById('viewport'),resolutionButton=document.getElementById('resolution');
const MAX_RENDER_PIXELS=1920*1080;
let hdCap=true,gameManaged=null,currentAppId=null,diagnostics,resolutionTouched=false;
window.infuserHdCap=()=>!gameManaged&&hdCap;
window.infuserGameManagedRendering=()=>gameManaged;
window.infuserHosted=true;
try{const {recorder}=await import('/_infuser/telemetry.js');diagnostics=recorder({source:'player',endpoint:'/_infuser/telemetry',scope:document.documentElement.dataset.diagnosticLaunch});}catch{}
const playerFetch=window.fetch.bind(window);
function resolutionChoiceMatters(){
  if(gameManaged!==false)return false;
  const rect=viewport.getBoundingClientRect(),area=rect.width*rect.height;
  if(!(area>0))return true;
  const factor=Math.max(1,window.devicePixelRatio||1);
  return area*factor*factor>MAX_RENDER_PIXELS;
}
function syncResolutionButton(){
  if(!resolutionButton)return;
  resolutionButton.hidden=!resolutionChoiceMatters();
  resolutionButton.textContent=hdCap?'HD':'MAX';
  resolutionButton.dataset.mode=hdCap?'hd':'max';
  resolutionButton.removeAttribute('aria-pressed');
  const label=hdCap?'Rendering HD (1080p) — switch to MAX':'Rendering MAX (native) — switch to HD';
  resolutionButton.setAttribute('aria-label',label);
  resolutionButton.title=label;
}
function tuneGraphics(win){
  if(gameManaged||!win||win.infuserGraphicsTuned)return;
  try{
    win.infuserGraphicsTuned=true;
    const dpr=Object.getOwnPropertyDescriptor(win,'devicePixelRatio')||Object.getOwnPropertyDescriptor(Object.getPrototypeOf(win),'devicePixelRatio');
    const getDpr=dpr?.get?()=>dpr.get.call(win):()=>window.devicePixelRatio||1;
    Object.defineProperty(win,'devicePixelRatio',{
      configurable:true,
      get(){
        const raw=getDpr()||1;
        if(!hdCap)return raw;
        const area=Math.max(1,(win.innerWidth||1920)*(win.innerHeight||1080));
        return Math.min(raw,Math.max(0.5,Math.sqrt(MAX_RENDER_PIXELS/area)));
      }
    });
    const getContext=win.HTMLCanvasElement?.prototype.getContext;
    if(getContext&&!getContext.infuserWrapped){
      const wrapped=function(type,attributes){
        if((type==='webgl'||type==='webgl2')&&(!attributes||attributes.powerPreference===undefined)){
          attributes={...attributes,powerPreference:'high-performance'};
        }
        return getContext.call(this,type,attributes);
      };
      wrapped.infuserWrapped=true;
      win.HTMLCanvasElement.prototype.getContext=wrapped;
    }
  }catch{/* Same-origin only; ignore transient navigation states. */}
}
let lastScaled=false;
function fitViewport(){
  const rect=viewport.getBoundingClientRect(),vw=rect.width,vh=rect.height;
  if(!gameManaged&&hdCap&&vw>0&&vh>0&&vw*vh>MAX_RENDER_PIXELS){
    const scale=Math.sqrt(MAX_RENDER_PIXELS/(vw*vh));
    const w=Math.max(1,Math.round(vw*scale)),h=Math.max(1,Math.round(vh*scale));
    game.style.width=`${w}px`;game.style.height=`${h}px`;
    game.style.transformOrigin='0 0';game.style.transform=`scale(${vw/w},${vh/h})`;
    lastScaled=true;
  }else if(lastScaled){
    game.style.width='';game.style.height='';game.style.transformOrigin='';game.style.transform='';
    lastScaled=false;
  }
}
resolutionButton?.addEventListener('click',()=>toggleResolution());
function onViewportResize(){syncResolutionButton();fitViewport();}
if(typeof ResizeObserver!=='undefined')new ResizeObserver(onViewportResize).observe(viewport);
addEventListener('resize',onViewportResize);
let sessionEnded=false;
let deviceFrame=null,deviceOrigin=null,relayLive=false,deviceMemory=null,deviceProfile=null;
const deviceQueue=[],deviceLocal=new Set(),deviceForwarded=new Map(),deviceWrites=new Map();
let deviceResolutionWrite=null,deviceEnvironmentWrite=null;
let deviceSeq=0,onDeviceReady=null;
const DEVICE_OPS=new Set(['get','set','remove','all','persisted','environment-get','environment-set']);
function postToRelay(message){
  if(!deviceFrame?.contentWindow||!deviceOrigin)return false;
  deviceFrame.contentWindow.postMessage(message,deviceOrigin);
  return true;
}
function answerFromMemory(item){
  try{
    if(item.op==='get')replyToGame(item.gameId,{ok:true,value:deviceMemory.get(item.key),persisted:false});
    else if(item.op==='set'){
      deviceMemory.set(item.key,item.value);
      deviceWrites.set(item.key,{op:'set',value:item.value});
      replyToGame(item.gameId,{ok:true,persisted:false});
    }else if(item.op==='remove'){
      deviceMemory.remove(item.key);
      deviceWrites.set(item.key,{op:'remove'});
      replyToGame(item.gameId,{ok:true,persisted:false});
    }else if(item.op==='all')replyToGame(item.gameId,{ok:true,value:deviceMemory.all(),persisted:false});
    else if(item.op==='persisted')replyToGame(item.gameId,{ok:true,persisted:false});
    else if(item.op==='environment-get')replyToGame(item.gameId,{ok:true,value:deviceMemory.environment(),persisted:false});
    else if(item.op==='environment-set'){
      deviceMemory.setEnvironment(item.value);
      deviceEnvironmentWrite=deviceMemory.environment();
      replyToGame(item.gameId,{ok:true,persisted:false});
    }else if(item.op==='resolution-set'){
      deviceMemory.setResolution(item.value);
      deviceResolutionWrite=item.value;
    }
  }catch(error){
    if(!item.local)replyToGame(item.gameId,{ok:false,error:{message:error.message||'Device settings failed.',code:error.code||'device_unavailable'}});
  }
}
function postRelayItem(item){
  const id=(item.local?'player-':'game-')+(++deviceSeq);
  if(item.local)deviceLocal.add(id);else deviceForwarded.set(id,item.gameId);
  const message={type:'infuser-device',id,op:item.op};
  if(item.key!==undefined)message.key=item.key;
  if(item.value!==undefined)message.value=item.value;
  postToRelay(message);
}
function replayMemory(){
  // Straight to the relay. The pending queue stops at 32, and a full bag plus
  // platform writes can exceed that limit.
  for(const [key,write] of deviceWrites)postRelayItem({local:true,op:write.op,key,value:write.value});
  if(deviceResolutionWrite)postRelayItem({local:true,op:'resolution-set',value:deviceResolutionWrite});
  if(deviceEnvironmentWrite)postRelayItem({local:true,op:'environment-set',value:deviceEnvironmentWrite});
  deviceEnvironmentWrite=null;
  deviceWrites.clear();
  deviceResolutionWrite=null;
}
function flushDeviceQueue(){
  if(!relayLive&&!deviceMemory)return;
  for(const item of deviceQueue.splice(0)){
    if(!relayLive){answerFromMemory(item);continue;}
    postRelayItem(item);
  }
}
async function startMemoryFallback(){
  if(relayLive||deviceMemory||!currentAppId||!deviceProfile)return;
  try{
    const {createDeviceStore,memoryStorage}=await import('/_infuser/sdk/v1/device-store.js');
    if(relayLive||deviceMemory)return;
    deviceMemory=createDeviceStore(memoryStorage(),{app:currentAppId,profile:deviceProfile,persisted:false});
  }catch{
    const unavailable=()=>{const error=new Error('Device settings are unavailable in this player.');error.code='device_unavailable';throw error;};
    deviceMemory={get:unavailable,set:unavailable,remove:unavailable,all(){return {};},setResolution(){return {persisted:false};}};
  }
  flushDeviceQueue();
}
function replyToGame(id,result){
  const message={type:'infuser-device-result',id,ok:result.ok===true,persisted:result.persisted===true};
  if(result.ok)message.value=result.value??null;
  else message.error={
    message:typeof result.error?.message==='string'?result.error.message:'Device settings failed.',
    code:typeof result.error?.code==='string'?result.error.code:'device_unavailable'
  };
  try{game.contentWindow?.postMessage(message,location.origin);}catch{}
}
function enqueueDevice(item){
  if(deviceQueue.length>=32){
    if(!item.local)replyToGame(item.gameId,{ok:false,error:{message:'Device settings are unavailable in this player.',code:'device_unavailable'}});
    return;
  }
  deviceQueue.push(item);
  flushDeviceQueue();
}
function persistResolution(){
  if(!deviceFrame)return;
  enqueueDevice({local:true,op:'resolution-set',value:hdCap?'hd':'max'});
}
function toggleResolution(){
  if(!resolutionChoiceMatters())return;
  resolutionTouched=true;
  hdCap=!hdCap;
  syncResolutionButton();
  fitViewport();
  try{game.contentWindow?.dispatchEvent(new Event('resize'));}catch{}
  if(!game.hidden)game.contentWindow?.focus();
  persistResolution();
}
function legacyResolution(){
  if(!currentAppId)return null;
  try{
    const saved=localStorage.getItem('infuser.hd.'+currentAppId);
    if(saved==='1')return 'hd';
    if(saved==='0')return 'max';
  }catch{}
  return null;
}
function deviceRelayUrl(session){
  if(!currentAppId||typeof session.library_url!=='string')return null;
  if(!/^[a-z][a-z0-9-]*$/.test(currentAppId)||currentAppId.endsWith('-')||currentAppId.length>48)return null;
  const profile=session.guest?'guest':session.player_id;
  if(profile!=='guest'&&(typeof profile!=='string'||!/^[a-f0-9]{64}$/.test(profile)))return null;
  let library;
  try{library=new URL(session.library_url);}catch{return null;}
  if(library.protocol!=='https:'&&library.protocol!=='http:')return null;
  deviceProfile=profile;
  const url=new URL('/device-settings',library.origin);
  url.hash=new URLSearchParams({app:currentAppId,profile,parent:location.origin}).toString();
  return url;
}
function applyStoredResolution(resolution){
  if(gameManaged||sessionEnded||resolutionTouched||(resolution!=='hd'&&resolution!=='max'))return;
  hdCap=resolution!=='max';
  syncResolutionButton();
  fitViewport();
  try{game.contentWindow?.dispatchEvent(new Event('resize'));}catch{}
}
function openDeviceRelay(url){
  deviceOrigin=url.origin;
  deviceFrame=document.createElement('iframe');
  deviceFrame.id='device-settings';
  deviceFrame.title='Device settings';
  deviceFrame.tabIndex=-1;
  deviceFrame.setAttribute('aria-hidden','true');
  deviceFrame.referrerPolicy='no-referrer';
  const pending=new Promise(resolve=>{
    let settled=false;
    const finish=info=>{if(!settled){settled=true;resolve(info);}};
    setTimeout(()=>{
      if(!relayLive)void startMemoryFallback();
      finish(null);
    },800);
    onDeviceReady=finish;
  });
  deviceFrame.src=url.href;
  document.body.append(deviceFrame);
  return pending;
}
addEventListener('message',event=>{
  if(sessionEnded||event.origin!==location.origin||event.source!==game.contentWindow)return;
  const data=event.data;
  if(!data||data.type!=='infuser-device')return;
  if(typeof data.id!=='string'||data.id.length<1||data.id.length>64||!DEVICE_OPS.has(data.op)){
    if(typeof data.id==='string')replyToGame(data.id,{ok:false,error:{message:'Unknown device settings request.',code:'device_unavailable'}});
    return;
  }
  if(!deviceFrame){
    replyToGame(data.id,{ok:false,error:{message:'Device settings are unavailable in this player.',code:'device_unavailable'}});
    return;
  }
  enqueueDevice({local:false,gameId:data.id,op:data.op,key:data.key,value:data.value});
});
addEventListener('message',event=>{
  if(!deviceFrame||event.source!==deviceFrame.contentWindow||event.origin!==deviceOrigin)return;
  const data=event.data;
  if(!data||typeof data!=='object')return;
  if(data.type==='infuser-device-ready'){
    if(sessionEnded)return;
    const resolution=data.resolution==='hd'||data.resolution==='max'?data.resolution:null;
    applyStoredResolution(resolution);
    relayLive=true;
    if(!gameManaged&&!resolution&&!resolutionTouched){
      const legacy=legacyResolution();
      if(legacy){
        applyStoredResolution(legacy);
        enqueueDevice({local:true,op:'resolution-set',value:legacy});
      }
    }
    if(deviceMemory)replayMemory();
    else{
      onDeviceReady?.({persisted:data.persisted===true,resolution});
      flushDeviceQueue();
    }
    return;
  }
  if(data.type!=='infuser-device-result'||typeof data.id!=='string')return;
  if(deviceLocal.delete(data.id))return;
  const gameId=deviceForwarded.get(data.id);
  if(!gameId)return;
  deviceForwarded.delete(data.id);
  replyToGame(gameId,data);
});
let updateMessage='',visitMessage='';
function message(text){
  if(sessionEnded)return;
  const notice=visitMessage||text||updateMessage;
  status.textContent=notice;status.hidden=!notice;
}
const header = document.getElementById('player-header');
const edge = document.getElementById('controls-edge');
const playerFullscreen = () => document.fullscreenElement === document.documentElement;
let hideTimer;
let swipe;
let keyboardControls = false;
let voiceMenuOpen = false;

function hideControls() {
  clearTimeout(hideTimer);
  if (sessionEnded) { showControls(); return; }
  if (voiceMenuOpen) return;
  header.removeAttribute('data-open');
  header.inert = playerFullscreen();
  if (playerFullscreen() && header.contains(document.activeElement)) game.focus();
}
function showControls() {
  if (!playerFullscreen()) return;
  clearTimeout(hideTimer);
  header.inert = false;
  header.toggleAttribute('data-open', true);
  if (!sessionEnded && !keyboardControls && !voiceMenuOpen && !game.hidden) hideTimer = setTimeout(hideControls, 3500);
}
// Capture just the top edge. The game iframe owns gestures everywhere else.
edge.addEventListener('pointerdown', event => {
  if (!event.isPrimary || event.button !== 0) return;
  swipe = {id:event.pointerId, x:event.clientX, y:event.clientY};
  edge.setPointerCapture(event.pointerId);
});
edge.addEventListener('pointermove', event => {
  if (swipe?.id !== event.pointerId) return;
  const down = event.clientY - swipe.y;
  if (down >= 24 && down > Math.abs(event.clientX - swipe.x)) {
    swipe = null;
    showControls();
  }
});
edge.addEventListener('lostpointercapture', () => { swipe = null; });
edge.addEventListener('pointerenter', event => {
  if (event.pointerType === 'mouse' && !event.buttons) showControls();
});
edge.addEventListener('click', event => {
  if (event.detail !== 0) return;
  keyboardControls = true;
  showControls();
  document.getElementById('library').focus();
});
header.addEventListener('keydown', () => { keyboardControls = true; clearTimeout(hideTimer); });
header.addEventListener('focusout', event => {
  if (keyboardControls && !header.contains(event.relatedTarget)) {
    keyboardControls = false;
    if (header.hasAttribute('data-open')) showControls();
  }
});
header.addEventListener('pointerdown', () => { keyboardControls = false; showControls(); });
header.addEventListener('pointermove', showControls);
document.addEventListener('fullscreenchange', () => {
  keyboardControls = false;
  edge.hidden = !playerFullscreen();
  hideControls();
});
initScreenshotCapture({
  button:document.getElementById('screenshot'), viewport:document.getElementById('viewport'),
  message: text => { message(text); showControls(); }
});
const mobile = matchMedia('(pointer: coarse)');
const rotateHint = document.getElementById('rotate-hint');
let gameOrientation;
let requestedLock = false;
let waitingForTurn = false;
let turnHandled = false;

function currentOrientation() {
  const type = screen.orientation?.type;
  if (type) return type.split('-')[0];
  if (typeof window.orientation === 'number') return Math.abs(window.orientation) === 90 ? 'landscape' : 'portrait';
  return matchMedia('(orientation: portrait)').matches ? 'portrait' : 'landscape';
}
function lockOrientation() {
  if (!gameOrientation || !mobile.matches || !screen.orientation?.lock) return;
  requestedLock = true;
  screen.orientation.lock(gameOrientation).catch(() => {});
}
function releaseOrientation() {
  rotateHint.hidden = true;
  if (requestedLock) {
    requestedLock = false;
    try { screen.orientation?.unlock?.(); } catch { /* Browser already released it. */ }
  }
}
function syncOrientation(turned = false) {
  if (!gameOrientation || !mobile.matches || document.hidden || turnHandled) return;
  if (document.fullscreenElement) {
    turnHandled = true;
    lockOrientation();
    return;
  }
  if (currentOrientation() !== gameOrientation) {
    waitingForTurn = true;
    rotateHint.textContent = gameOrientation === 'portrait' ? 'Rotate your device upright' : 'Rotate your device sideways';
    rotateHint.hidden = false;
    return;
  }
  rotateHint.hidden = true;
  if (waitingForTurn && turned) {
    turnHandled = true;
    if (document.documentElement.requestFullscreen && document.fullscreenEnabled) {
      // Call directly in the rotation event so browsers can accept the gesture.
      document.documentElement.requestFullscreen().catch(() => {
        if (!gameOrientation || document.fullscreenElement || document.hidden) return;
        rotateHint.textContent = 'Tap Fullscreen to finish.';
        rotateHint.hidden = false;
        lockOrientation();
      });
    } else lockOrientation();
  } else if (!waitingForTurn) lockOrientation();
}
const onTurn = () => syncOrientation(true);
if (screen.orientation?.addEventListener) screen.orientation.addEventListener('change', onTurn);
else window.addEventListener('orientationchange', onTurn);
addEventListener('pagehide', event => {
  releaseOrientation();
  const page = document.documentElement.dataset.playerPage;
  if (!event.persisted && page) {
    // Keep the same-origin POST alive as the tab closes. The player response
    // suppresses referrers by default; the endpoint verifies the request Origin.
    playerFetch('/_infuser/player-pages/'+page+'/close', {
      method:'POST', keepalive:true, credentials:'same-origin', referrerPolicy:'same-origin'
    }).catch(()=>{}); // The heartbeat timeout covers missed departures.
  }
});
addEventListener('pageshow', event => { if (event.persisted) syncOrientation(); });
document.addEventListener('visibilitychange', () => { if (!document.hidden) syncOrientation(); });
mobile.addEventListener('change', () => mobile.matches ? syncOrientation() : releaseOrientation());
button.addEventListener('click',async()=>{
  try{
    if(document.fullscreenElement)await document.exitFullscreen();
    else if(document.documentElement.requestFullscreen)await document.documentElement.requestFullscreen();
    else{message('Fullscreen isn’t available in this browser.');return;}
    message('');game.contentWindow.focus();
  }catch{message('This browser blocked fullscreen. Try opening the game in Chrome.');}
});
document.addEventListener('fullscreenchange',()=>{
  turnHandled = true;
  rotateHint.hidden = true;
  if (document.fullscreenElement) lockOrientation();
  else releaseOrientation();
  button.querySelector('span').textContent=document.fullscreenElement?'Exit fullscreen':'Fullscreen';
  button.setAttribute('aria-label',document.fullscreenElement?'Exit fullscreen':'Enter fullscreen');
});
try{
  const response=await playerFetch('/_infuser/context',{credentials:'same-origin'});
  const session=await response.json();
  if(!response.ok)throw Error(session.error?.message||session.error||'Open this game again from your Library.');
  diagnostics?.link('launch').set('up');
  currentAppId=session.app_id||null;
  // Set the build policy before starting the device relay or navigating the iframe.
  const graphicsResolution=session.graphics_resolution??session.manifest?.resolution;
  gameManaged=graphicsResolution==='game_managed';
  syncResolutionButton();
  const deviceUrl=deviceRelayUrl(session);
  const deviceSettled=deviceUrl?openDeviceRelay(deviceUrl):Promise.resolve(null);

  let requests;
  if(session.manifest?.sdk?.target===1 && session.diagnostic_launch){
    try{
      const {connectRequests}=await import('/_infuser/sdk-requests.js');
      requests=connectRequests(game,session.diagnostic_launch);
    }catch{/* An unavailable optional bridge cannot prevent play. */}
  }
  async function prepareExit(reason){
    await requests.request('save_now',reason,3000);
    if(!sessionEnded)await requests.request('closing',reason,750);
  }
  const muteChat=document.getElementById('chat-mute');
  let chatFrame;
  function startChatOverlay(){
    if(!session.chat_launch || session.guest)return;
    const url=new URL('/game-chat',session.library_url);
    url.hash=new URLSearchParams({launch:session.chat_launch,profile:session.player_id});
    chatFrame=document.createElement('iframe');
    chatFrame.id='chat-overlay';chatFrame.title='Group chat previews';chatFrame.tabIndex=-1;
    chatFrame.src=url.href;
    const syncMute=()=>chatFrame.contentWindow?.postMessage({
      type:'infuser-chat-mute',muted:muteChat.getAttribute('aria-pressed')==='true'
    },url.origin);
    window.addEventListener('message',event=>{
      if(event.source!==chatFrame.contentWindow||event.origin!==url.origin||event.data!=='infuser-chat-ready'||sessionEnded)return;
      chatFrame.dataset.ready='';
      muteChat.hidden=false;
      syncMute();
    });
    muteChat.onclick=()=>{
      const muted=muteChat.getAttribute('aria-pressed')!=='true';
      muteChat.setAttribute('aria-pressed',String(muted));
      muteChat.title=muted?'Show group chat popups':'Mute group chat popups';
      chatFrame.hidden=muted;
      syncMute();
      game.contentWindow?.focus();
    };
    viewport.append(chatFrame);
  }

  gameOrientation = session.manifest.orientation === 'portrait' ? 'portrait' : 'landscape';
  syncOrientation();
  title.textContent=session.manifest.title;document.title=session.manifest.title+' · Infuser';
  const libraryLink=document.getElementById('library');
  libraryLink.href=session.library_url;
  if(requests)libraryLink.addEventListener('click',async event=>{
    if(sessionEnded||event.button||event.ctrlKey||event.altKey||event.shiftKey||event.metaKey)return;
    event.preventDefault();
    if(reloading)return;
    reloading=true;
    await prepareExit('library');
    location.assign(session.library_url);
  });
  document.getElementById('guest').hidden=!session.guest;
  const pathLabel=document.getElementById('path');
  const showPath=label=>{
    const text=typeof label==='string'?label:'';
    pathLabel.hidden=!text;
    pathLabel.textContent=text;
  };
  showPath(session.network_path);
  const gameFrame=document.getElementById('game');
  addEventListener('message',event=>{
    if(event.origin!==location.origin||event.source!==gameFrame.contentWindow)return;
    if(event.data&&event.data.type==='infuser-path')showPath(event.data.label);
  });
  // A separate viewport keeps fixed canvases and 100vh layouts below the bar.
  // Both documents stay on the existing isolated game origin; no portal cookies.
  if(!session.guest){
    if(playerVoiceToken){
      void import('/_infuser/player-voice.js').then(({ initGameVoice }) => {
        initGameVoice({
          header,
          anchorBefore: resolutionButton,
          voiceToken: playerVoiceToken,
          fetchFn: playerFetch,
          onPopoverChange(isOpen) {
            voiceMenuOpen = isOpen;
            if (isOpen) {
              clearTimeout(hideTimer);
              if (playerFullscreen()) showControls();
            } else if (playerFullscreen() && header.hasAttribute('data-open')) {
              showControls();
            }
          },
          onCloseFocus() {
            if (!game.hidden) game.contentWindow?.focus();
          },
        });
      }).catch(() => { /* Voice controls are optional and must never block game launch. */ });
    }
    const report=async()=>{if(!sessionEnded)await playerFetch('/_infuser/input',{method:'POST',credentials:'same-origin'});};
    const padActive=watchInput(document,report);
    game.addEventListener('load',()=>{
      const doc=game.contentDocument;
      if(doc)watchInput(doc,report);
    });
    // Gamepad input does not produce DOM key or pointer events.
    let padTimer;
    function checkPads(){
      if(document.hidden||!document.hasFocus())return;
      const pads=connectedPads();
      if(!pads.length){clearInterval(padTimer);padTimer=null;}
      if(pads.some(p=>p.buttons.some(b=>b.pressed)||p.axes.some(a=>Math.abs(a)>.25)))padActive();
    }
    window.addEventListener('gamepadconnected',()=>{if(!padTimer)padTimer=setInterval(checkPads,1000);});
    if(connectedPads().length)padTimer=setInterval(checkPads,1000);
  }
  const initialDoc=game.contentDocument;
  const hookTimer=setInterval(()=>{if(game.contentDocument&&game.contentDocument!==initialDoc){diagnostics?.hook(game.contentWindow,'game');tuneGraphics(game.contentWindow);}},5);
  const tabNotice=document.getElementById('other-tabs');
  let dismissedTabs=false;
  tabNotice.querySelector('button').onclick=()=>{
    dismissedTabs=true;
    tabNotice.hidden=true;
  };
  function showTabNotice({others,unsaved}){
    if(!Number.isSafeInteger(others)||others<0||typeof unsaved!=='boolean')return;
    if(others===0)dismissedTabs=false;
    tabNotice.hidden=sessionEnded||others===0||dismissedTabs;
    if(!tabNotice.hidden){
      const text='This game is also open in another tab.'+
        (unsaved?' You have unsaved work here. Save it before switching tabs.':'');
      const label=tabNotice.querySelector('span');
      if(label.textContent!==text)label.textContent=text;
    }
  }
  let checkTimer;
  // A missing or unrecognized launch (401/404) can already have been cleaned up.
  // Keep the observed status without guessing why it disappeared.
  const heartbeatEndReasons=new Map([[401,undefined],[403,session.visit?'visit_end':'access_lost'],
    [404,undefined],[409,'server_ended'],[410,'timeout']]);
  const denialLinkReasons=new Map([
    ['stale','timeout'],['visit_ended','visit_end'],['signed_out','access_lost'],
    ['profile_disabled','access_lost'],['access_revoked','access_lost'],['device_unpaired','access_lost']
  ]);
  function endSession({status:httpStatus, reason, message}){
    const linkReason=reason?denialLinkReasons.get(reason):heartbeatEndReasons.get(httpStatus);
    if(sessionEnded)return;
    sessionEnded=true;requests?.close();tabNotice.hidden=true;
    chatFrame?.remove();muteChat.hidden=true;
    deviceFrame?.remove();deviceFrame=null;relayLive=false;
    diagnostics?.link('launch').set('ended',linkReason,{status:httpStatus});
    clearInterval(hookTimer);clearInterval(checkTimer);
    gameOrientation=null;releaseOrientation();game.inert=true;
    if(session.visit){game.hidden=true;game.removeAttribute('src');}
    button.disabled=true;document.getElementById('screenshot').disabled=true;
    status.hidden=true;
    const ended=document.getElementById('session-ended');
    ended.querySelector('h1').textContent=message||(session.visit?'This visit has ended.':'This game session ended.');
    const back=ended.querySelector('a');back.href=session.library_url;
    ended.hidden=false;showControls();back.focus();
  }
  const stamp=document.querySelector('meta[name="infuser-client-version"]');
  let reloading=false,gameUpdate=false,platformUpdate=false;
  function updateNotice(){
    const showingUpdate=status.hidden || status.textContent===updateMessage;
    const title=session.manifest.title;
    if(gameUpdate && platformUpdate)updateMessage=`Infuser and ${title} have been updated. Reopen the game at your next break.`;
    else if(gameUpdate)updateMessage=`A new version of ${title} is ready. Reopen it at your next break.`;
    else if(platformUpdate)updateMessage='Infuser has been updated. Reopen this game at your next break.';
    else updateMessage='';
    if(showingUpdate)message('');
  }
  function clientUpdate(state){
    if(!state || reloading)return;
    const action=clientUpdateAction(stamp,state);
    if(action==='reload'){
      reloading=true;diagnostics?.markUpdate();
      if(requests)void prepareExit('update').then(()=>{if(!sessionEnded)location.reload();});
      else location.reload();
    }else if(platformUpdate!==(action==='available')){
      platformUpdate=action==='available';updateNotice();
    }
  }
  function updateAvailable(){
    if(gameUpdate)return;
    gameUpdate=true;updateNotice();
  }
  clientUpdate(session.runtime?.client_update);
  if(session.runtime?.update_available)updateAvailable();
  window.addEventListener('message',event=>{
    if(event.origin!==location.origin || event.source!==game.contentWindow)return;
    if(event.data?.type==='infuser-tabs'){showTabNotice(event.data);return;}
    if(event.data?.type==='infuser-client-update'){clientUpdate(event.data);return;}
    if(event.data?.type==='infuser-update-available'){updateAvailable();return;}
    if(event.data?.type!=='infuser-session-error')return;
    endSession(event.data);
  });
  game.addEventListener('load',()=>{
    clearInterval(hookTimer);
    if(sessionEnded)return;
    diagnostics?.hook(game.contentWindow,'game');diagnostics?.loaded();
    tuneGraphics(game.contentWindow);fitViewport();
    document.getElementById('screenshot').disabled=false;
    game.contentWindow.focus();
    startChatOverlay();
  },{once:true});
  function openGame(stored){
    if(sessionEnded)return;
    if(!gameManaged&&!resolutionTouched){
      const mode=stored?.resolution||legacyResolution()||(graphicsResolution==='native'?'max':'hd');
      hdCap=mode!=='max';
    }
    syncResolutionButton();
    game.hidden=false;fitViewport();game.src='/'+location.search;
  if(session.visit){
    let checking=false,saveRequested=false;
    async function check(){
      if(sessionEnded||checking)return;checking=true;
      try{
        const r=await playerFetch('/_infuser/api/v1/heartbeat',{method:'POST',credentials:'same-origin',signal:AbortSignal.timeout(5000)});
        if(r.headers.get('Infuser-Session')==='ended'){
          const body=await r.json().catch(()=>null);
          endSession({status:r.status, reason:body?.error?.reason, message:body?.error?.message});
          return;
        }
        if(r.ok){
          const state=await r.json();if(sessionEnded)return;
          if(state.visit){
            const left=Math.ceil((state.visit.expires_at-Date.now()/1000)/60);
            if(requests && !saveRequested && left<=1 && state.visit.expires_at*1000-Date.now()>4000){
              saveRequested=true;void requests.request('save_now','visit',3000);
            }
            visitMessage=left<=5?`Visit ends in ${Math.max(0,left)} min. Save your progress.`:'';
            message('');
          }
          clientUpdate(state.client_update);
          if(state.update_available)updateAvailable();
        }
      }catch{/* Offline is not a server denial. */}finally{checking=false;}
    }
    checkTimer=setInterval(check,5000);
    document.addEventListener('visibilitychange',()=>{if(!document.hidden)void check();});
  }
  }
  openGame(await deviceSettled);
}catch(error){diagnostics?.loadFailed(error);title.textContent='Game unavailable';message(error.message);}
const connection=document.createElement('span');connection.id='connection';connection.hidden=true;
connection.setAttribute('role','img');button.before(connection);
window.addEventListener('message',event=>{
  if(event.origin!==location.origin||event.source!==game.contentWindow||event.data?.type!=='infuser-network')return;
  const descriptions={connected:'Connected',connecting:'Connecting',ended:'Multiplayer disconnected'};
  const state=event.data.status;if(!descriptions[state])return;
  diagnostics?.multiplayer(state);connection.hidden=false;connection.textContent=state==='connected'?'●':state==='connecting'?'◌':'○';
  connection.dataset.state=state;connection.title=descriptions[state];connection.setAttribute('aria-label',descriptions[state]);
});

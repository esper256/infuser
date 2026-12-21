import * as sdk from '/_infuser/sdk/v1.js';

const ui=id=>document.getElementById(id);
const tell=text=>{ui('notice').textContent=text;};
const decks=[[1,3,5],[2,3,4]];
let rules,context,deck,revision,pending,conflict,friend,marked=false;
let socket,view,solo,timer,resume;
function portrait({name,avatar,player_id}) {
  const badge=document.createElement('span');
  badge.className='portrait';
  badge.setAttribute('aria-hidden','true');
  const fallback=sdk.avatars?.fallback(name,player_id);
  badge.textContent=fallback?.initials??Array.from(name)[0];
  if(fallback)badge.style.backgroundColor=fallback.background;
  const url=sdk.supports('avatars.v1') && sdk.avatars.url(avatar);
  if(url){
    const image=new Image();
    image.alt='';
    image.onerror=()=>image.remove();
    image.src=url;
    badge.append(image);
  }
  return badge;
}
function showCards(container,cards,choose) {
  ui(container).replaceChildren(...cards.map(card=>{
    const item=document.createElement(choose?'button':'span');
    item.className='card';
    item.dataset.mark=['','☾','✧','♜','♛','☀'][card];
    item.textContent=card;
    if(choose)item.onclick=()=>choose(card);
    return item;
  }));
}
function remember(id) {
  resume=id;
  try {
    if(id)sessionStorage.setItem('table',id);
    else sessionStorage.removeItem('table');
  } catch { /* The current page can still reconnect. */ }
}
function activity(value) {
  if(sdk.supports('presence.v1'))void sdk.presence.setActivity(value).catch(()=>{});
}
function menu(message) {
  activity('title_screen');
  clearInterval(timer);
  ui('table').hidden=true;
  ui('menu').hidden=false;
  ui('friends').replaceChildren();
  ui('resume').hidden=context.guest && !resume;
  ui('save').disabled=!!pending;
  ui('swap').disabled=!!pending;
  showCards('cards',deck);
  tell(message);
}
function recovery(text,retry) {
  tell(text);
  ui('retry').hidden=false;
  ui('retry').onclick=()=>{ui('retry').hidden=true;void retry();};
}
function interactive(){
  if(!marked && sdk.supports('lifecycle.v1')){
    marked=true;void sdk.lifecycle.mark('interactive');
  }
}
function cardsOf(snapshot) {
  const saved=snapshot.files['decks.json'];
  if(snapshot.revision===null)return decks[0];
  if(saved?.schema!==1 || !Array.isArray(saved.cards) || saved.cards.length!==3
      || !saved.cards.every(Number.isSafeInteger) || !saved.cards.every(c=>c>=1&&c<=5)
      || !rules.legal(...saved.cards))throw Error('Unsupported deck');
  return saved.cards;
}
async function load() {
  ui('menu').hidden=true;
  try {
    const snapshot=await sdk.cloud.load('pvp-decks');
    deck=cardsOf(snapshot);
    revision=snapshot.revision;
    pending=null;
    conflict=snapshot.conflicts?.[0]?.candidate_revision;
    if(conflict){
      const other=cardsOf(await sdk.cloud.read('pvp-decks',conflict));
      tell('Both versions preserved. Choose the deck to keep.');
      for(const [id,label,cards] of [['current','Saved',deck],['candidate','Alternative',other]]){
        ui(id).textContent=label+' · '+cards.join(' ');
        ui(id).onclick=()=>{ui('resolve').hidden=true;deck=cards;void save();};
      }
      ui('resolve').hidden=false;
      interactive();
      return;
    }
    sdk.saves.setDirty(false);
    try {resume=sessionStorage.getItem('table');} catch {}
    menu(context.guest?'Guest deck · temporary':'Choose your deck');
    if(friend===false)tell('Could not read the invitation. Find a friend to try again.');
    if(friend){
      const intent=friend;friend=null;
      await online({intent});
    }
  } catch {
    recovery('Cannot read this deck. Your saved cards are safe.',load);
  }
  interactive();
}
async function save() {
  ui('menu').hidden=true;
  tell('Saving deck…');
  pending??={expectedRevision:revision,commitId:crypto.randomUUID(),
    files:{'decks.json':{schema:1,cards:deck}},candidateRevision:conflict};
  sdk.saves.setDirty(true);
  try {
    const result=await (conflict?sdk.cloud.resolve:sdk.cloud.commit)('pvp-decks',pending);
    pending=null;
    if(result.status==='conflict'||conflict)return load();
    revision=result.revision;
    conflict=null;
    sdk.saves.setDirty(false);
    menu(context.guest?'Guest deck saved for this visit':'Deck saved');
  } catch(error){
    if(error.code==='conflict_already_resolved'){conflict=null;return load();}
    recovery('Save unconfirmed. Retry the same checkpoint.',save);
  }
}
ui('swap').onclick=()=>{
  deck=deck.includes(1)?decks[1]:decks[0];
  sdk.saves.setDirty(true);
  menu('New deck · save to keep it');
};
ui('save').onclick=save;

function display(data) {
  view=data;
  ui('menu').hidden=true;
  ui('table').hidden=false;
  const {score,opponent,stage,history,rival}=data;
  const label=ui('rival');
  if(rival && label.dataset.id!==rival.player_id){
    label.dataset.id=rival.player_id;
    label.replaceChildren(portrait(rival),rival.name);
  }
  label.hidden=!rival;
  ui('score').textContent='You '+score+'   /   Rival '+(opponent??'–');
  ui('history').textContent=history.map(([a,b])=>a+' vs '+b).join('   ·   ');
  const result=data.result==='complete' ? (score===opponent?'Draw':score>opponent?'You won!':'Rival won') :
    data.result==='timeout'?'Time is up':'Rival left';
  tell({deck:'Checking deck…',waiting:'Waiting for your rival',pick:'Choose a card',locked:'Card sealed',finished:result}[stage]);
  showCards('hand',data.hand,stage==='pick'?pick:null);
  clearInterval(timer);
  ui('clock').textContent='';
  if(!solo && stage!=='finished'){
    const end=Date.now()+data.remaining_ms;
    const update=()=>{ui('clock').textContent=Math.max(0,Math.ceil((end-Date.now())/1000))+'s';};
    update();timer=setInterval(update,1000);
  }
  if(!solo && stage==='finished')remember(null);
}
function pick(card) {
  if(solo) {
    const other=solo.splice(Math.floor(Math.random()*solo.length),1)[0];
    const outcome=rules.compare(card,other);
    view.hand=view.hand.filter(c=>c!==card);
    view.history.push([card,other]);
    if(outcome>0)view.score++;
    if(outcome<0)view.opponent++;
    if(!solo.length){view.stage='finished';view.result='complete';}
    display(view);
  } else if(socket?.readyState===WebSocket.OPEN && view.stage==='pick'){
    socket.send(JSON.stringify({type:'pick',game:view.game,decision:view.decision,card}));
  }
}
ui('solo').onclick=()=>{
  activity('single_player');
  solo=[...decks[1]];
  display({stage:'pick',score:0,opponent:0,hand:[...deck],history:[]});
};
async function release(id,message) {
  ui('table').hidden=true;
  clearInterval(timer);
  tell('Leaving table…');
  let deadline;
  try {
    id??=(await sdk.runtime.status({signal:AbortSignal.timeout(5000)})).session_id;
    if(id)await Promise.race([sdk.runtime.release(id),new Promise((_,reject)=>{
      deadline=setTimeout(()=>reject(Error('Timeout')),5000);
    })]);
    menu(message);
  } catch {
    recovery('Could not confirm leaving. Try again.',()=>release(id,message));
  } finally {clearTimeout(deadline);}
}
async function online(options) {
  if(ui('menu').hidden)return;
  solo=null;
  ui('menu').hidden=true;
  tell('Opening table…');
  try {
    const ws=await sdk.sessions.connect(options);
    socket=ws;
    remember(ws.infuser.session.id);
    ws.onmessage=event=>{
      if(socket!==ws)return;
      const data=JSON.parse(event.data);
      if(data.stage==='deck')ws.send(JSON.stringify({type:'deck',format:'trio',catalog:1,seconds:60,cards:deck}));
      display(data);
    };
    ws.onclose=()=>{
      if(socket!==ws)return;
      socket=null;
      if(resume)menu('Connection lost. Try reconnecting to the same table.');
      else void release(ws.infuser.lease_id,'Table closed');
    };
  } catch(error) {
    if(options.action==='resume' && ['resume_expired','session_ended'].includes(error.code))remember(null);
    const message='Could not join · '+(error.code||'unavailable').replaceAll('_',' ');
    if(!context.guest && options.action!=='recover'){
      // A failed fresh join may have acquired a different, ordinary lease.
      const state=await sdk.runtime.status().catch(()=>null);
      if(['ready','starting'].includes(state?.state))return release(state.session_id,message);
    }
    if(!resume && options.action!=='recover')await release(undefined,message);
    else menu(message);
  }
}
ui('create').onclick=()=>online({action:'create',activity:'multiplayer'});
ui('resume').onclick=async()=>{
  if(context.guest)return online({action:'resume',target:{session_id:resume}});
  const button=ui('resume');
  button.disabled=true;
  try {
    const held=await sdk.sessions.resumable();
    if(ui('menu').hidden)return;
    const previous=held.find(match=>match.session_id===resume);
    const recover=match=>online({action:'recover',claim:match.claim});
    if(previous || held.length===1)return recover(previous || held[0]);
    ui('friends').replaceChildren(...held.map(match=>{
      const choice=document.createElement('button');
      choice.textContent=match.label;
      choice.onclick=()=>recover(match);
      return choice;
    }));
    tell(held.length?'Choose your table':'No disconnected tables yet. Try again in a moment.');
  } catch {tell('Could not check your tables. Try again.');}
  finally {button.disabled=false;}
};
ui('leave').onclick=async()=>{
  const soloPractice=!!solo;
  ui('leave').disabled=true;
  if(socket) {
    const old=socket;socket=null;
    remember(null);
    try {await sdk.sessions.disconnect(old);}catch{old.close(1000);}
    await release(old.infuser.lease_id,'Choose a table');
  }
  solo=null;
  ui('leave').disabled=false;
  if(soloPractice)menu('Choose a table');
};
ui('browse').onclick=async()=>{
  ui('browse').disabled=true;
  const list=ui('friends');
  list.replaceChildren();
  try {
    const {self_id,sessions}=await sdk.presence.get();
    for(const room of sessions) {
      if(!room.joinable)continue;
      for(const player of room.players){
        if(player.player_id===self_id)continue;
        const join=document.createElement('button');
        join.dataset.room=room.id;
        const info=room.discovery;
        const details=info?.version===1 ?
          ' · '+info.match_type+' · '+info.format+' v'+info.revision+' · '+(info.clock_seconds?info.clock_seconds+'s':'untimed'):'';
        join.textContent='Join '+player.name+' · '+room.label+details;
        join.prepend(portrait(player));
        join.onclick=()=>online({action:'join',target:{session_id:room.id,player_id:player.player_id}});
        list.append(join);
      }
    }
    if(!ui('menu').hidden)tell(list.children.length?'Choose your rival':'No open tables. Check again or open one.');
  } catch {if(!ui('menu').hidden)tell('Could not load tables. Try again.');}
  finally {ui('browse').disabled=false;}
};
try {
  context=await sdk.ready;
  ui('name').replaceChildren(portrait(context),context.name);
  rules=(await WebAssembly.instantiateStreaming(fetch('rules.wasm'))).instance.exports;
  if(sdk.supports('launch_intents.v1')){
    try {friend=(await sdk.launchIntent.consume()).intent;}
    catch {friend=false;}
  }
  await load();
} catch {recovery('Could not open Sun Vault. Retry or return to the Library.',()=>location.reload());}

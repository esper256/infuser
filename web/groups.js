// Inspection belongs to one browser tab, never to the operator's group membership.
const KEY='infuser.group-inspection';
export let inspection=null;
try {
  const saved=JSON.parse(sessionStorage.getItem(KEY)||'null');
  if(saved&&typeof saved.group==='string'&&saved.expires>Date.now())inspection=saved;
  else sessionStorage.removeItem(KEY);
} catch { /* Home remains usable when session storage is unavailable. */ }
function home(){sessionStorage.removeItem(KEY);location.assign('/library');}
// Inspection starts at /library. Change the query too so this reloads the home
// membership instead of only changing the current tab's fragment.
export function openHomeChat(){sessionStorage.removeItem(KEY);sessionStorage.removeItem('infuser.visit');location.assign('/library?chat#chat');}
function inspect(group){sessionStorage.removeItem('infuser.visit');sessionStorage.setItem(KEY,JSON.stringify({group,expires:Date.now()+15*60*1000}));location.assign('/library');}
export function inspectionHeaders(){return inspection?{'X-Infuser-Inspect-Group':inspection.group}:{};}
function giftStatus(enabled){return enabled?'Gifting is on (gifts = true next to visits = true).':'Gifting is off. Set gifts = true next to visits = true.';}
export function initGroups({me,api,onRename}) {
  if(!me.operator)return async()=>{};
  const panel=document.getElementById('operator-panel');
  if(!panel)return async()=>{};
  const el=(tag,text,className)=>{const n=document.createElement(tag);if(text)n.textContent=text;if(className)n.className=className;return n;};
  function region(title,body){
    const details=el('details',undefined,'admin-region');
    body.classList.add('admin-region-body');
    details.append(el('summary',title),body);
    return details;
  }
  function place(node){
    const anchor=document.getElementById('operator-visits');
    if(anchor)anchor.before(node);else panel.append(node);
  }
  const list=el('div');list.className='group-list';
  const renameStatus=el('p');renameStatus.id='operator-groups-status';renameStatus.setAttribute('role','status');
  const groupsBody=el('div');groupsBody.append(list,renameStatus);
  function actionStatus(message){
    const status=document.getElementById('operator-status');
    if(status)status.textContent=message;
  }
  const groupsRegion=region('Groups',groupsBody);groupsRegion.id='operator-groups';
  place(groupsRegion);
  const healthBody=el('div');
  const health=region('Host health',healthBody);health.id='operator-health';
  place(health);
  health.addEventListener('toggle',async()=>{
    if(!health.open)return;
    healthBody.replaceChildren(el('p','Checking…'));
    try {
      const status=await api('/api/operator/health');healthBody.replaceChildren();
      if(status.sdk_starts?.length){
        const details=el('details');
        details.append(el('summary','SDK 1.0 game starts'));
        for(const {build,interactive,launches} of status.sdk_starts){
          details.append(el('p',build+' · '+interactive+' of '+launches+' launches reported interactive'));
        }
        healthBody.append(details);
      }
      if(!status.configured){healthBody.append(el('p','Host monitoring is not configured.'));return;}
      healthBody.append(el('p',status.stale?'Monitoring data is stale. Check the host health timer.':'Checked '+new Date(status.report.at*1000).toLocaleString()));
      if(!status.report.backup_configured)healthBody.append(el('p','Backup monitoring is not configured.'));
      for(const check of status.report.checks){
        const row=el('p',(check.ok?'✓ ':'⚠ ')+check.detail);
        if(!check.ok)row.append(el('br'),document.createTextNode(check.action));
        healthBody.append(row);
      }
    }catch(problem){healthBody.replaceChildren(el('p',problem.message));}
  });
  let giftBody=null;
  function renderGifts(gifts){
    const status=document.getElementById('operator-gifts-status');
    if(status)status.textContent=giftStatus(!!gifts.enabled);
    if(!giftBody)return;
    giftBody.replaceChildren();
    if(!gifts.enabled){giftBody.append(el('p','Gifting is off. Set gifts = true next to visits = true.'));return;}
    for(const gift of gifts.gifts){
      const source=gifts.groups[gift.source_group]||gift.source_group;
      const row=el('div'),label=el('span',gift.title+' · '+source),withdraw=el('button','Withdraw');
      row.className='group-row';withdraw.type='button';withdraw.setAttribute('aria-label','Withdraw '+gift.title);
      withdraw.onclick=async()=>{try{await api('/api/operator/gifts/'+encodeURIComponent(gift.id),{method:'DELETE'});await load();}catch(problem){actionStatus(problem.message);}};
      row.append(label,withdraw);giftBody.append(row);
    }
    const form=el('form'),games=el('fieldset'),submit=el('button','Gift to every group');
    form.className='group-form';games.append(el('legend','Games'));submit.type='submit';
    const gifted=new Set(gifts.gifts.map(gift=>gift.app));
    const blocked=[];
    for(const game of gifts.games){
      if(game.unavailable){blocked.push(game);continue;}
      if(gifted.has(game.id))continue;
      const label=el('label'),box=el('input');
      box.type='checkbox';box.value=game.id;
      label.append(box,document.createTextNode(game.title+' · '+(gifts.groups[game.group]||game.group)));
      games.append(label);
    }
    for(const game of blocked)games.append(el('p',game.title+' · '+game.unavailable));
    if(!games.querySelector('input'))games.append(el('p','No other published games are ready to gift.'));
    form.append(games,submit);
    form.onsubmit=async event=>{
      event.preventDefault();
      const chosen=[...games.querySelectorAll('input:checked')].map(input=>input.value);
      if(!chosen.length){actionStatus('Choose a game to gift.');return;}
      submit.disabled=true;actionStatus('');
      try{for(const app of chosen)await api('/api/operator/gifts',{method:'POST',body:JSON.stringify({app})});await load();}
      catch(problem){actionStatus(problem.message);}
      finally{submit.disabled=false;}
    };
    giftBody.append(form);
  }
  async function load(){
    const result=await api('/api/operator/groups');list.replaceChildren();renameStatus.textContent='';
    for(const group of result.groups){
      const row=el('div'),label=el('span',group.name),view=el('button',group.home?'Home':'View');
      row.className='group-row';
      view.type='button';view.onclick=()=>{try{if(group.home)home();else inspect(group.id);}catch{renameStatus.textContent='This browser needs session storage to open a temporary view.';}};
      row.append(label,view);
      if(!me.inspecting){
        const rename=el('button','Rename');
        rename.type='button';rename.setAttribute('aria-label','Rename '+group.name);rename.onclick=()=>editName(group,row,label,view,rename);
        row.insertBefore(rename,view);
      }
      list.append(row);
    }
    if(giftBody)giftBody.replaceChildren(el('p','Loading gifts…'));
    try{
      const gifts=await api('/api/operator/gifts');
      renderGifts(gifts);
    }catch(problem){
      const status=document.getElementById('operator-gifts-status');
      if(status)status.textContent=problem.message;
      if(giftBody)giftBody.replaceChildren(el('p',problem.message));
    }
  }
  function editName(group,row,label,view,rename){
    const form=el('form'),input=el('input'),save=el('button','Save'),cancel=el('button','Cancel');
    input.required=true;input.value=group.name;input.setAttribute('aria-label','New name for '+group.name);
    form.className='group-rename';cancel.type='button';
    function finish(){renameStatus.textContent='';row.replaceChildren(label,rename,view);rename.focus();}
    cancel.onclick=finish;
    input.onkeydown=event=>{if(event.key==='Escape'){event.preventDefault();finish();}};
    form.onsubmit=async event=>{
      event.preventDefault();if(save.disabled)return;
      save.disabled=cancel.disabled=input.disabled=true;renameStatus.textContent='';
      try{
        const updated=await api('/api/operator/groups/'+encodeURIComponent(group.id),{method:'PUT',body:JSON.stringify({name:input.value})});
        group.name=updated.name;label.textContent=updated.name;rename.setAttribute('aria-label','Rename '+updated.name);onRename(updated);finish();
      }catch(problem){renameStatus.textContent=problem.message;save.disabled=cancel.disabled=input.disabled=false;input.focus();}
    };
    form.append(input,save,cancel);row.replaceChildren(form);renameStatus.textContent='';input.focus();input.select();
  }
  if(!me.inspecting){
    const form=el('form');form.className='group-form';
    for(const [name,label,type,max] of [['name','Group name','text'],['admin_email',"Admin’s Google email",'email',253],['admin_name',"Admin’s display name",'text',40]]){
      const field=el('label',label),input=el('input');input.name=name;input.type=type;input.required=true;if(max)input.maxLength=max;field.append(input);form.append(field);}
    const create=el('button','Create group');form.append(create);
    const add=region('Add a group',form);place(add);
    giftBody=el('div');
    const giftDetails=region('Gift a game',giftBody);place(giftDetails);
    form.onsubmit=async event=>{event.preventDefault();create.disabled=true;actionStatus('');
      try{await api('/api/operator/groups',{method:'POST',body:JSON.stringify(Object.fromEntries(new FormData(form)))});form.reset();add.open=false;await load();actionStatus('Created. Their admin can sign in with that Google account. No email is sent.');}
      catch(problem){actionStatus(problem.message);}finally{create.disabled=false;}};
  }
  if(me.inspecting){
    document.body.dataset.inspecting='true';
    const banner=el('aside');banner.id='group-inspection';banner.setAttribute('aria-label','Operator inspection');
    banner.append(el('span','Viewing '+me.group.name+' · Read only · You are not shown as online'));
    const leave=el('button','Return home');leave.type='button';leave.onclick=home;banner.append(leave);
    document.querySelector('body > header').after(banner);
    document.getElementById('add-game').hidden=true;
    document.getElementById('open-profile').disabled=true;
    const expiry=inspection?.expires||Date.now();setTimeout(home,Math.max(0,expiry-Date.now()));
  }
  return load;
}

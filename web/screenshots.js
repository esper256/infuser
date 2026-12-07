// All reads use the page's pinned profile/visit API. Image data has no public URL.
import { encodeWebpShot, webpBase64 } from './screenshot-webp.js';
export const attachmentIcon='<svg viewBox="0 0 28 28" aria-hidden="true" focusable="false"><rect x="11" y="2" width="15" height="13" rx="2"/><path d="m12 13 5-6 4 4 3-2"/><circle cx="11" cy="16" r="10" class="attachment-face"/><path d="M6 18c1 5 9 5 10 0M7 13h.01M15 13h.01"/></svg>';
const node=(tag,text)=>{const n=document.createElement(tag);if(text)n.textContent=text;return n;};
const path=(id,context={},thumbnail=false)=>'/api/screenshots/'+encodeURIComponent(id)+'?'+new URLSearchParams({...context,thumbnail:String(thumbnail)});
let viewer;
export function screenshotTile({id,api,context={},pick,onLoad=()=>{},houseCall,uploaded=false}){
  const button=node('button');button.type='button';button.className='screenshot-tile';button.setAttribute('aria-label',houseCall?(pick?'Send ':'Open ')+houseCall.label:pick?'Attach screenshot':'Open screenshot');
  if(houseCall){button.classList.add('house-call-card');button.title=houseCall.label;}
  const image=node('img');image.alt=houseCall?'':uploaded?'Uploaded screenshot':'Game screenshot';image.hidden=true;button.append(image);
  if(houseCall)button.append(node('span',houseCall.label));
  let available=false;
  (houseCall?Promise.resolve({image:houseCallImage(houseCall.id)}):api(path(id,context,true))).then(data=>{if(!button.isConnected)return;image.onload=()=>{image.hidden=false;onLoad();};image.src=data.image;available=true;}).catch(error=>{button.replaceChildren(node('span',error.status===404?'Screenshot expired':'Screenshot unavailable'));button.disabled=true;onLoad();});
  button.onclick=()=>{if(available){if(pick)pick(id);else showScreenshot({id,api,context,houseCall});}};
  return button;
}
export const houseCallImage=id=>'/assets/house-calls/'+encodeURIComponent(id)+'.png';
async function showScreenshot({id,api,context,houseCall}){
  if(!viewer){
    viewer=node('dialog');viewer.className='screenshot-viewer';viewer.setAttribute('aria-label','Screenshot');
    const close=node('button','×');close.type='button';close.className='close';close.setAttribute('aria-label','Close screenshot');close.onclick=()=>viewer.close();
    viewer.append(close,node('div'));document.body.append(viewer);
    viewer.addEventListener('click',event=>{if(event.target===viewer)viewer.close();});
    viewer.addEventListener('close',()=>{viewer.dataset.request='';viewer.lastChild.replaceChildren();});
  }
  viewer.setAttribute('aria-label',houseCall?'House call':'Screenshot');viewer.querySelector('.close').setAttribute('aria-label',houseCall?'Close house call':'Close screenshot');
  const request=crypto.randomUUID();viewer.dataset.request=request;viewer.lastChild.replaceChildren(node('p','Loading screenshot…'));if(!viewer.open)viewer.showModal();
  try{const data=houseCall?{image:houseCallImage(houseCall.id)}:await api(path(id,context));if(viewer.dataset.request!==request)return;const image=node('img');image.alt=houseCall?.label||'Game screenshot';image.src=data.image;viewer.lastChild.replaceChildren(image);}
  catch(error){if(viewer.dataset.request===request)viewer.lastChild.replaceChildren(node('p',error.status===404?'Screenshot expired.':error.message));}
}
async function decodeUpload(file){
  if(typeof createImageBitmap==='function'){
    try{return {bitmap:await createImageBitmap(file,{imageOrientation:'from-image'})};}catch{/* Fall through when this browser only decodes through an img element. */}
  }
  const url=URL.createObjectURL(file);
  try{const image=new Image();image.src=url;await image.decode();return {bitmap:image,release:()=>URL.revokeObjectURL(url)};}
  catch{URL.revokeObjectURL(url);throw Error('Could not read that image. Try a photo or screenshot.');}
}
function uploadControl(container,api,pick){
  const bar=node('div'),button=node('button','Upload screenshot'),input=node('input'),status=node('p');
  bar.className='screenshot-upload';button.type='button';button.className='secondary';
  input.type='file';input.accept='image/*';input.hidden=true;input.setAttribute('aria-label','Choose a screenshot to upload');
  status.setAttribute('role','status');
  button.onclick=()=>{if(!button.disabled)input.click();};
  input.onchange=()=>{const file=input.files?.[0];input.value='';if(file)void send(file);};
  async function send(file){
    button.disabled=true;input.disabled=true;button.setAttribute('aria-busy','true');status.textContent='Preparing screenshot…';
    let decoded;
    try{
      decoded=await decodeUpload(file);
      const bitmap=decoded.bitmap,width=bitmap.width||bitmap.naturalWidth,height=bitmap.height||bitmap.naturalHeight;
      status.textContent='Uploading screenshot…';
      const shot=await encodeWebpShot(bitmap,width,height,{tooLarge:'That image is too large. Try a smaller photo.'});
      await api('/api/screenshots',{method:'POST',body:JSON.stringify({id:crypto.randomUUID(),image:await webpBase64(shot.image),thumbnail:await webpBase64(shot.thumbnail)})});
      if(container.isConnected)await fillScreenshotPicker(container,api,pick);
    }catch(error){
      if(!button.isConnected)return;
      status.textContent=error.message||'Could not upload that screenshot.';
      button.disabled=false;input.disabled=false;button.removeAttribute('aria-busy');
    }finally{decoded?.release?.();decoded?.bitmap?.close?.();}
  }
  bar.append(button,input);
  return {bar,status};
}
export async function fillScreenshotPicker(container,api,pick){
  const request=crypto.randomUUID();container.dataset.request=request;container.replaceChildren(node('p','Loading screenshots…'));
  try{
    const data=await api('/api/screenshots');if(container.dataset.request!==request)return;
    const controls=uploadControl(container,api,pick);
    container.replaceChildren(controls.bar,controls.status);
    if(!data.screenshots.length){container.append(node('p','Upload a screenshot, or take one with the camera beside Fullscreen in a web game. Your latest 10 appear here.'));return;}
    const grid=node('div');grid.className='screenshot-grid';container.append(grid);
    for(const shot of data.screenshots)grid.append(screenshotTile({id:shot.id,api,pick,uploaded:shot.app===null}));
    container.append(node('p','Latest 10 · Oldest images expire, including chat attachments.'));
  }catch(error){if(container.dataset.request===request)container.replaceChildren(node('p',error.message));}
}
export function attachmentDraft(container,id,api,remove,context={}){
  container.replaceChildren();container.hidden=!id;if(!id)return;
  container.append(screenshotTile({id,api,context}));const button=node('button','×');button.type='button';button.setAttribute('aria-label','Remove screenshot attachment');button.onclick=remove;container.append(button);
}

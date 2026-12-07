// Shared by game capture and clubhouse uploads. Drawing through a canvas drops EXIF and GPS.
const webpBlob=(canvas,quality)=>new Promise((resolve,reject)=>canvas.toBlob(value=>value?.type==='image/webp'?resolve(value):reject(Error('This browser cannot encode screenshots.')),'image/webp',quality));
export const webpBase64=value=>new Promise((resolve,reject)=>{const reader=new FileReader();reader.onload=()=>resolve(String(reader.result).split(',')[1]);reader.onerror=reject;reader.readAsDataURL(value);});
export function frameCanvas(source,rawWidth,rawHeight,tooLarge='That image is too large. Try a smaller photo.'){
  if(!rawWidth||!rawHeight||rawWidth>8192||rawHeight>8192||rawWidth*rawHeight>33554432)throw Error(tooLarge);
  const ratio=Math.min(1,4096/rawWidth,4096/rawHeight,Math.sqrt(8294400/(rawWidth*rawHeight)));
  const width=Math.max(1,Math.floor(rawWidth*ratio)),height=Math.max(1,Math.floor(rawHeight*ratio));
  const canvas=document.createElement('canvas');canvas.width=width;canvas.height=height;
  canvas.getContext('2d',{alpha:false}).drawImage(source,0,0,width,height);
  return canvas;
}
export async function encodeFrame(canvas,tooHeavy='That screenshot is too large to save.'){
  let image;
  for(const quality of [.8,.65,.5,.35]){image=await webpBlob(canvas,quality);if(image.size<=6*1024*1024)break;}
  if(image.size>6*1024*1024)throw Error(tooHeavy);
  const thumb=document.createElement('canvas'),scale=Math.min(1,320/canvas.width,320/canvas.height);
  thumb.width=Math.max(1,Math.round(canvas.width*scale));thumb.height=Math.max(1,Math.round(canvas.height*scale));
  thumb.getContext('2d',{alpha:false}).drawImage(canvas,0,0,thumb.width,thumb.height);
  return {image,thumbnail:await webpBlob(thumb,.65)};
}
export async function encodeWebpShot(source,rawWidth,rawHeight,options={}){
  const canvas=frameCanvas(source,rawWidth,rawHeight,options.tooLarge);
  return encodeFrame(canvas,options.tooHeavy);
}

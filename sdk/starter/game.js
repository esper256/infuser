import {checkpoint} from './checkpoint.js';
const byId = id => document.getElementById(id);
const light = byId('light'), retry = byId('retry'), status = byId('status');
const chooser = document.querySelector('fieldset');
const api = await import('/_infuser/sdk/v1.js');
async function start(attempt = api.ready) {
  await attempt;
  const settings = await api.environment.prepare();
  document.documentElement.style.fontSize = (120 * settings.textScale) + '%';
  return saves.retry();
}
const score = files => files['race.json']?.lights ?? 0;
const saves = checkpoint(api.cloud,'race',files => {
  const record = files?.['race.json'];
  return !!files && (!Object.keys(files).length || (record?.schema === 1 &&
    Number.isSafeInteger(record.lights) && record.lights >= 0));
});
let lights = 0, interactive = false;
async function play(operation, source = 'restore') {
  retry.hidden = chooser.hidden = light.disabled = true;
  status.textContent = 'Checking progress…';
  try {
    const state = await operation();
    if (state.choices) {
      chooser.hidden = false;
      byId('head').textContent = 'Cloud · ' + score(state.choices[0]);
      byId('candidate').textContent = 'Other copy · ' + score(state.choices[1]);
      status.textContent = 'Choose the progress to keep.';
      return;
    }
    lights = score(state.files);
    document.querySelector('progress').value = lights % 10;
    status.textContent = 'Laps · ' + Math.floor(lights/10) + ' · Lights · ' + lights;
    light.disabled = false;
    if (lights >= 10) void api.achievements.reportEarned(['lap'],{source});
    if (lights) void api.bests.report('lights',lights,{source});
  } catch {
    status.textContent = 'Progress not confirmed. Retry before playing.';
    retry.hidden = false;
  } finally {
    if (!interactive && api.supports('lifecycle.v1')) { interactive = true; void api.lifecycle.mark('interactive'); }
  }
}
light.onclick = () => play(()=>saves.save({'race.json':{schema:1,lights:lights+1}}),'play');
retry.onclick = () => play(()=>start(api.retryReady()));
byId('head').onclick = () => play(()=>saves.choose(0));
byId('candidate').onclick = () => play(()=>saves.choose(1));
api.lifecycle.onRequest('save_now',()=>saves.confirmed?'completed':'declined');
await play(start);

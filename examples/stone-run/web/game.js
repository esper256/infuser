import * as sdk from '/_infuser/sdk/v1.js';

const walk = document.querySelector('#walk'), leap = document.querySelector('#leap');
const retry = document.querySelector('#retry'), status = document.querySelector('#status');
let step, slot, marked = false, paused = false;

function render() {
  const stone = slot?.data?.stone ?? 0;
  const tiles = ['●','●',' ','●','●',' ','●','⚑'];
  tiles[stone] = '◆';
  document.querySelector('#track').textContent = tiles.join(' ');
  pause.disabled = !slot;
  pause.textContent = paused ? 'Resume (P)' : 'Pause (P)';
  walk.disabled = leap.disabled = !slot || paused || stone === 7;
  if (slot) status.textContent = paused ? 'Paused' : stone === 7 ? 'You made it!' : 'Stone ' + stone;
}

async function turn(distance) {
  const previous = slot;
  slot = undefined;
  retry.hidden = true;
  status.textContent = previous ? 'Saving…' : 'Loading…';
  render();
  try {
    if (previous) {
      const stone = step(previous.data?.stone ?? 0, distance === 2);
      sdk.saves.setDirty(true);
      const data = {schema:1, stone};
      const saved = await sdk.saves.save('run', data, previous.version);
      slot = {version:saved.version, data};
    } else {
      const saved = await sdk.saves.load('run');
      if (saved.version && (saved.data?.schema !== 1 || ![0,1,3,4,6,7].includes(saved.data.stone))) {
        throw Error('Unknown save');
      }
      slot = saved;
    }
    sdk.saves.setDirty(false);
  } catch {
    status.textContent = 'Progress unconfirmed. Read the saved position before moving.';
    retry.hidden = false;
  }
  render();
  if (!marked && sdk.supports('lifecycle.v1')) {
    marked = true;
    void sdk.lifecycle.mark('interactive');
  }
}

walk.onclick = () => turn(1);
leap.onclick = () => turn(2);
retry.onclick = () => turn();
const pause = document.querySelector('#pause');
pause.onclick = () => { paused = !paused; render(); };
window.addEventListener('keydown', event => {
  if (event.repeat || event.ctrlKey || event.altKey || event.metaKey) return;
  if (event.code === 'KeyX') (retry.hidden ? walk : retry).click();
  if (event.code === 'KeyZ') leap.click();
  if (event.code === 'KeyP') pause.click();
});

try {
  await sdk.ready;
  function preferences({textScale, highContrast}) {
    document.documentElement.style.fontSize = (textScale * 100) + '%';
    document.body.style.backgroundColor = highContrast ? 'black' : '';
  }
  preferences(await sdk.environment.prepare());
  sdk.environment.subscribe(preferences);
  const {instance} = await WebAssembly.instantiateStreaming(fetch('./run.wasm'));
  step = instance.exports.step;
  await turn();
} catch {
  status.textContent = 'Could not start. Reopen the game or check that web/run.wasm is built.';
}

for (const action of ['pause','resume']) {
  sdk.lifecycle.onRequest(action, () => {
    if (!slot || paused === (action === 'pause')) return 'declined';
    paused = !paused;
    render();
    return 'completed';
  });
}
sdk.lifecycle.onRequest('save_now', () => slot ? 'completed' : 'declined');

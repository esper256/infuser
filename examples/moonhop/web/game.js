import * as sdk from '/_infuser/sdk/v1.js';
import {controls} from './controls.js';
import {progress} from './progress.js';

const routes = ['oo.o.oo', 'o.oo.oo', 'o.o.ooo', 'ooo.o.o'];
const path = document.querySelector('#path');
const status = document.querySelector('#status');
const saves = progress(sdk);
let lake = 0, position = 0, mode = 'busy', marked = false;
let hostPaused = false;
let settings, audio, message = '';
const button = controls(sdk.input, act, render);

function preferences(value) {
  settings = value;
  document.documentElement.style.fontSize = value.textScale * 100 + '%';
  document.body.classList.toggle('still', !!value.reducedMotion);
  document.body.classList.toggle('contrast', !!value.highContrast);
  render();
}

function chime() {
  if (settings.muted !== false || !settings.gain || !window.AudioContext) return;
  audio ??= new AudioContext();
  if (audio.state === 'suspended') void audio.resume();
  const note = audio.createOscillator(), volume = audio.createGain();
  note.frequency.value = 330 * 2 ** (position / 6);
  volume.gain.setValueAtTime(0.06 * settings.gain, audio.currentTime);
  volume.gain.exponentialRampToValueAtTime(0.0001, audio.currentTime + 0.18);
  note.connect(volume).connect(audio.destination);
  note.start();
  note.stop(audio.currentTime + 0.2);
}

function render() {
  const route = routes[lake % routes.length];
  const playing = mode === 'play';
  document.querySelector('#score').textContent = 'Lake ' + (lake + 1);
  path.replaceChildren(...Array.from(route, (tile, index) => {
    const stone = document.createElement('span');
    stone.className = tile === '.' ? 'water' : 'stone';
    if (index === position) stone.classList.add('rabbit');
    if (index === route.length - 1) stone.classList.add('beacon');
    stone.setAttribute('aria-label', index === position ? 'Rabbit' :
      tile === '.' ? 'Water' : index === route.length - 1 ? 'Goal' : 'Stone');
    return stone;
  }));
  status.textContent = mode === 'paused' ? 'Paused' : message;
  button('jump', playing ? 'jump' : mode === 'retry' ? 'retry' : null);
  button('leap', playing && 'leap');
  button('pause', playing ? 'pause' : mode === 'paused' ? 'resume' : null);
  button('sound', settings && (settings.muted === false ? 'mute' : 'enable sound'));
}

async function advance(finishing) {
  mode = 'busy';
  message = finishing ? 'Saving crossing…' : 'Checking progress…';
  render();
  try {
    const context = await sdk.retryReady();
    if (!settings) {
      preferences(await sdk.environment.prepare());
      sdk.environment.subscribe(preferences);
    }
    lake = finishing ? await saves.finish(lake + 1) : await saves.recover();
    position = 0;
    mode = 'play';
    message = (context.guest ? 'Guest · ' : '') + 'Jump one stone or leap two. Reach the lantern!';
  } catch (error) {
    if (error.name === 'DataError' || [401, 403, 410].includes(error.status)) {
      mode = 'stopped';
      message = error.name === 'DataError' ? error.message : 'Session ended. Return to the Library.';
    } else {
      mode = 'retry';
      message = error.status === 409 ? 'Progress changed elsewhere. Retry to keep the furthest crossing.' :
        'Progress unconfirmed. Retry or return to the Library.';
    }
  }
  render();
  if (!marked && sdk.supports('lifecycle.v1')) {
    marked = true;
    void sdk.lifecycle.mark('interactive');
  }
}

function act(action) {
  if (action === 'sound' && settings) {
    void sdk.environment.configure({muted: settings.muted === false});
    return;
  }
  if (mode === 'retry' && action === 'jump') return void advance(false);
  if (mode !== 'play' && mode !== 'paused') return;
  if (action === 'pause') {
    hostPaused = false;
    mode = mode === 'paused' ? 'play' : 'paused';
  } else if (mode === 'play') {
    const route = routes[lake % routes.length];
    position += action === 'jump' ? 1 : 2;
    if (route[position] !== 'o') {
      position = 0;
      message = 'Splash! Try again from the shore.';
    } else {
      chime();
      if (position === route.length - 1) return void advance(true);
      message = 'Jump one stone or leap two.';
    }
  }
  render();
}

sdk.lifecycle.onRequest('pause', () => {
  if (mode !== 'play') return 'declined';
  hostPaused = true;
  mode = 'paused';
  render();
  return 'completed';
});
sdk.lifecycle.onRequest('resume', () => {
  if (!hostPaused || mode !== 'paused') return 'declined';
  hostPaused = false;
  mode = 'play';
  render();
  return 'completed';
});
sdk.lifecycle.onRequest('save_now', () => saves.confirmed ? 'completed' : 'declined');
await advance(false);

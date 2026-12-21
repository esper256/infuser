// Shared v1 module. Target 1 services are discovered from the launch context.
let discovery;
const inFlight = new Set();
sessionDenials.addEventListener('denied', () => {
  for (const controller of inFlight) controller.abort();
});
startup.push(context => { discovery = context.capabilities?.sdk; });
export function supports(name) {
  return !stopped && discovery?.capabilities?.includes(name) === true;
}
async function optionalCall(feature, path, body) {
  if (stopped) return {status:'rejected',code:'session_ended'};
  if (!supports(feature)) return {status:'unavailable'};
  const controller = new AbortController();
  inFlight.add(controller);
  const timeout = setTimeout(() => controller.abort(),5000);
  try {
    const options = {signal:controller.signal, redirect:'error'};
    if (body) Object.assign(options, {
      method:'PUT', headers:{'Content-Type':'application/json'}, body:JSON.stringify(body)
    });
    return await request(path, options);
  } catch (error) {
    // An interrupted write may have committed. Retrying the same fact is safe.
    if (stopped) return {status:'rejected',code:'session_ended'};
    if ([401,403].includes(error.status)) return {status:'rejected',code:'access_denied'};
    if ([400,413,422].includes(error.status)) return {status:'rejected',code:'invalid_input'};
    return {status:'retryable',code:error.status === 429 ? 'rate_limit' : 'unconfirmed'};
  } finally {
    clearTimeout(timeout);
    inFlight.delete(controller);
  }
}
export const achievements = Object.freeze({
  list: () => optionalCall('achievements.v1', 'achievements/v1/earned'),
  reportEarned: async (ids, {source = 'play'} = {}) =>
    Array.isArray(ids) && !ids.length ? {status:'skipped'} :
    optionalCall('achievements.v1', 'achievements/v1/earned', {ids, source})
});
export const bests = Object.freeze({
  async get(id) {
    if (!supports('bests.read.v1')) return {status:'unavailable'};
    if (typeof id !== 'string' || !Object.hasOwn(discovery.best_rules, id))
      return {status:'rejected',code:'invalid_input'};
    return optionalCall('bests.read.v1', 'bests/v1/' + encodeURIComponent(id));
  },
  async report(id, value, {source = 'play'} = {}) {
    if (!supports('bests.v1')) return stopped ? {status:'rejected',code:'session_ended'} : {status:'unavailable'};
    const rules = discovery.best_rules?.[id];
    if (!Number.isInteger(rules) || !Number.isSafeInteger(value)) return {status:'rejected',code:'invalid_input'};
    return optionalCall('bests.v1', 'bests/v1/' + encodeURIComponent(id), {value, rules, source});
  }
});
const handlers = new Map();
const actions = ['pause','resume','save_now','closing'];
startup.push(context => {
  const launch = context.diagnostic_launch;
  if (!launch || !window.parent || window.parent === window || context.manifest?.sdk?.target !== 1) return;
  let latest = 0, visibilityPause;
  window.addEventListener('message', async event => {
    if (stopped || event.source !== window.parent || event.origin !== location.origin) return;
    const data = event.data;
    if (data?.type !== 'infuser-request' || data.launch !== launch ||
        !Number.isSafeInteger(data.id) || data.id <= latest || !actions.includes(data.kind) ||
        !['visibility','library','update','visit'].includes(data.reason)) return;
    if (!Number.isSafeInteger(data.deadline)) return;
    const remaining = data.deadline - Date.now();
    if (!Number.isFinite(remaining) || remaining <= 0 || remaining > 5000) return;
    latest = data.id;
    // A background tab can lose a reply after actually pausing. Pair
    // visibility requests locally, even if the parent timed out.
    const visibility = data.reason === 'visibility';
    const handler = handlers.get(data.kind);
    let status = 'unsupported';
    if (handler) {
      const signal = AbortSignal.timeout(remaining);
      try {
        if (visibility && data.kind === 'resume') {
          const pause = visibilityPause;
          visibilityPause = undefined;
          if (await pause !== 'completed') status = 'declined';
          else if (!stopped && !signal.aborted && Date.now() < data.deadline)
            status = await handler({reason:data.reason, remaining:data.deadline-Date.now(), signal});
        } else {
          const result = handler({reason:data.reason, remaining, signal});
          if (visibility && data.kind === 'pause') visibilityPause = result;
          status = await result;
        }
        if (!['completed','declined','unsupported','failed'].includes(status)) status = 'failed';
      } catch { status = 'failed'; }
      if (signal.aborted || stopped || Date.now() >= data.deadline) return;
    }
    window.parent.postMessage({type:'infuser-request-result',launch,id:data.id,status},location.origin);
  });
  window.parent.postMessage({type:'infuser-requests-ready',launch},location.origin);
});
export const lifecycle = Object.freeze({
  onRequest(kind, handler) {
    if (!actions.includes(kind) || typeof handler !== 'function') throw new TypeError('Invalid lifecycle handler');
    handlers.set(kind, handler);
    return () => { if (handlers.get(kind) === handler) handlers.delete(kind); };
  },
  async mark(phase) {
    if (!['interactive','gameplay'].includes(phase)) return {status:'rejected',code:'invalid_input'};
    return optionalCall('lifecycle.v1', 'lifecycle/v1/' + phase, {});
  }
});
Object.assign(Infuser, {supports, achievements, bests, lifecycle});

// Read the game's actual binding on every request, including after a remap.
// A glyph is an image source. The game owns presentation and input handling.
const bindings = new Map();
const faceNames = new Map([['×','Cross'],['○','Circle'],['□','Square'],['△','Triangle']]);
const glyphs = new Map();
function glyphFor(device, text) {
  if (!/^[a-zA-Z0-9×○□△]{1,5}$/.test(text)) return null;
  const key = device + '/' + text;
  if (!glyphs.has(key)) {
    const rim = device === 'gamepad' ? '<circle cx="32" cy="32" r="28"/>' :
      '<rect x="3" y="9" width="58" height="46" rx="10"/>';
    const size = Math.min(36, Math.floor(70 / text.length));
    const svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64">' +
      '<g stroke="#ffffff" stroke-width="4" fill="#192630">' + rim + '</g>' +
      '<text x="32" y="33" text-anchor="middle" dominant-baseline="central" font-family="sans-serif" ' +
      'font-weight="bold" font-size="' + size + '" fill="#ffffff">' + text + '</text></svg>';
    if (glyphs.size >= 128) glyphs.clear();
    glyphs.set(key,'data:image/svg+xml,' + encodeURIComponent(svg));
  }
  return glyphs.get(key);
}
// Sample from the game's existing input loop. A new or refocused pad must
// release a held button before it can produce an edge.
function createTracker({onReset = () => {}} = {}) {
  const pads = new Map();
  const seats = new Map();
  const owner = new AbortController();
  const options = {signal:owner.signal};
  function reset() {
    pads.clear();
    seats.clear();
    onReset();
  }
  for (const name of ['blur','pagehide','gamepaddisconnected','gamepadconnected']) window.addEventListener(name, reset, options);
  for (const name of ['freeze','resume','visibilitychange']) document.addEventListener(name, reset, options);
  window.addEventListener('keydown', e => {
    if (!e.repeat && !e.isComposing) seats.set(0,'keyboard');
  }, options);
  window.addEventListener('pointerdown', e => seats.set(0,e.pointerType === 'touch' ? 'touch' : 'mouse'), options);
  return {
    device: (seat = 0) => seats.get(seat) ?? null,
    sample(pad, seat = 0) {
      if (owner.signal.aborted || document.hidden || !document.hasFocus() || !pad?.connected) return [];
      const before = pads.get(pad.index);
      const buttons = Array.from(pad.buttons, button => button.pressed);
      pads.set(pad.index,{id:pad.id,buttons,seat});
      if (!before || before.id !== pad.id || before.seat !== seat) return [];
      const pressed = [];
      buttons.forEach((value,i) => { if (value && !before.buttons[i]) pressed.push(i); });
      if (pressed.length) seats.set(seat,'gamepad');
      return pressed;
    },
    dispose() { owner.abort(); reset(); }
  };
}
export const input = Object.freeze({
  createTracker,
  bind(action, resolveBinding) {
    if (typeof action !== 'string' || !action || typeof resolveBinding !== 'function') throw new TypeError('Expected action and binding resolver');
    bindings.set(action,resolveBinding);
    return () => { if (bindings.get(action) === resolveBinding) bindings.delete(action); };
  },
  async rasterize(prompt, size = 64) {
    if (!prompt?.glyph || !Number.isInteger(size) || size < 16 || size > 512) return null;
    const image = new Image();
    image.src = prompt.glyph;
    await image.decode();
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = size;
    canvas.getContext('2d').drawImage(image,0,0,size,size);
    return canvas.toDataURL('image/png');
  },
  prompt(action, {device,seat = 0} = {}) {
    const binding = bindings.get(action)?.({device,seat});
    if (!binding) return null;
    const face = device === 'gamepad' ? gamepads.faceButton(binding.pad,binding.index) : null;
    const text = face || binding.label;
    if (typeof text !== 'string' || !text) return null;
    const accessibleLabel = face ? (faceNames.get(face) || face) + ' button' : (binding.accessibleLabel || text);
    const glyph = face || ['keyboard','mouse'].includes(device) ? glyphFor(device,text) : null;
    return {glyph, text, accessibleLabel};
  }
});

// Read preferences explicitly before starting audio. These are device settings,
// independent of voice and chat. Never use them for durable player progress.
let preferences = {muted:null,gain:1,textScale:1};
function applyPreferences(value) {
  const {muted,gain,textScale} = value;
  if (typeof muted !== 'boolean' || !Number.isFinite(gain) || gain < 0 || gain > 1 ||
      !Number.isFinite(textScale) || textScale < 0.5 || textScale > 3) throw new TypeError('Invalid audio or text settings');
  preferences = {muted,gain,textScale};
  window.dispatchEvent(new Event('infuser-preferences'));
}
let initialPreferences;
function prepare() {
  if (!initialPreferences) initialPreferences = (async () => {
    try {
      const {value, persisted} = await environmentStore.read();
      if (value || persisted) applyPreferences(value ?? {...preferences,muted:false});
    } catch { /* Unknown remains explicit when local storage cannot be read. */ }
  })();
  return initialPreferences.then(snapshot);
}
async function configure(patch) {
  await prepare();
  applyPreferences({...preferences,muted:preferences.muted ?? false,...patch});
  try { return {persisted:(await environmentStore.write(preferences)).persisted === true}; }
  catch { return {persisted:false}; }
}
const motion = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)');
const contrast = globalThis.matchMedia?.('(prefers-contrast: more)');
let suspended = false;
function snapshot() {
  return {
    visible:globalThis.document ? !document.hidden : null,
    focused:globalThis.document?.hasFocus?.() ?? null,
    suspended, ...preferences,
    locale:globalThis.navigator?.language || null,
    reducedMotion:motion?.matches ?? null, highContrast:contrast?.matches ?? null,
    rect:{x:0,y:0,width:window.innerWidth ?? 0,height:window.innerHeight ?? 0}
  };
}
export const environment = Object.freeze({
  current:snapshot, prepare, configure,
  subscribe(listener) {
    if (typeof listener !== 'function') throw new TypeError('Expected a change listener');
    let previous = JSON.stringify(snapshot());
    const owner = new AbortController();
    const {signal} = owner;
    const change = () => {
      const current = snapshot();
      const key = JSON.stringify(current);
      if (key === previous) return;
      previous = key;
      listener(current);
    };
    for (const name of ['resize','focus','blur','languagechange','infuser-suspension','infuser-preferences']) window.addEventListener(name,change,{signal});
    document.addEventListener('visibilitychange',change,{signal});
    motion?.addEventListener('change',change,{signal});
    contrast?.addEventListener('change',change,{signal});
    return () => owner.abort();
  }
});
globalThis.document?.addEventListener('freeze', () => { suspended = true; window.dispatchEvent(new Event('infuser-suspension')); });
globalThis.document?.addEventListener('resume', () => { suspended = false; window.dispatchEvent(new Event('infuser-suspension')); });
Object.assign(Infuser, {environment,input});

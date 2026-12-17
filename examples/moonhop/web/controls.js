// One table drives gameplay and the labels. Standard button 2 is west.
const actions = {
  jump:  {key: 'x', index: 2},
  leap:  {key: 'z', index: 0},
  pause: {key: 'p', index: 1},
  sound: {key: 'm', index: 3}
};

export function controls(input, act, onReset) {
  const tracker = input.createTracker({onReset: reset});
  let pad;
  for (const [action, binding] of Object.entries(actions)) {
    input.bind(action, ({device}) => {
      if (device === 'keyboard') return {label: binding.key.toUpperCase()};
      if (device === 'gamepad' && pad) {
        return {pad, index: binding.index, label: 'Button ' + (binding.index + 1)};
      }
    });
    document.getElementById(action).onclick = () => act(action);
  }

  function reset() {
    pad = undefined;
    onReset();
  }

  window.addEventListener('keydown', event => {
    if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return;
    const key = event.key.toLowerCase();
    const action = Object.keys(actions).find(name => actions[name].key === key);
    if (!action) return;
    event.preventDefault();
    if (!event.repeat) act(action);
  });

  // This turn-based game has no held movement. Consume one fresh press
  // per frame so a chord cannot dismiss a screen that just opened.
  function poll() {
    requestAnimationFrame(poll);
    if (document.hidden || !document.hasFocus()) return;
    let pads;
    try { pads = navigator.getGamepads?.(); } catch { return; }
    for (const candidate of pads ?? []) {
      if (candidate?.mapping !== 'standard') continue;
      const pressed = tracker.sample(candidate);
      const action = Object.keys(actions).find(name => pressed.includes(actions[name].index));
      if (action) {
        pad = candidate;
        act(action);
        return;
      }
    }
  }
  requestAnimationFrame(poll);

  // Each button remains clickable even if no image or input device exists.
  return function button(action, verb) {
    const target = document.getElementById(action);
    target.hidden = !verb;
    if (!verb) return;
    const device = tracker.device() ?? 'keyboard';
    const prompt = input.prompt(action, {device});
    if (!prompt) {
      target.textContent = verb;
      return;
    }
    const icon = new Image();
    icon.alt = prompt.accessibleLabel;
    icon.onerror = () => icon.replaceWith(prompt.text);
    if (prompt.glyph) icon.src = prompt.glyph;
    target.replaceChildren('Press ', prompt.glyph ? icon : prompt.text, ' to ' + verb);
  };
}

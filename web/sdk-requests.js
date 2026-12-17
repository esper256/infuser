// The player's side of the target 1 bridge. No platform secrets cross it.
export function connectRequests(game, launch) {
  let serial = 0, connected = false, disposed = false;
  const pending = new Map();
  const owner = new AbortController();
  function request(kind, reason, budget = 1500) {
    if (!connected || disposed || pending.size >= 4) return Promise.resolve('unsupported');
    return new Promise(resolve => {
      const id = ++serial;
      const timer = setTimeout(() => finish('expired'), budget);
      function finish(status) {
        clearTimeout(timer);
        pending.delete(id);
        resolve(status);
      }
      pending.set(id, finish);
      try {
        game.contentWindow.postMessage({type:'infuser-request', launch, id, kind, reason,
          deadline:Date.now() + budget}, location.origin);
      } catch { finish('failed'); }
    });
  }
  // Serialize visibility changes so a slow pause cannot land after resume.
  let paused = false, syncing = false;
  async function visibility() {
    if (!connected || disposed || syncing || paused === document.hidden) return;
    syncing = true;
    const hidden = document.hidden;
    const result = await request(hidden ? 'pause' : 'resume', 'visibility');
    // A lost pause acknowledgement still needs a matching resume. The
    // SDK checks whether the game actually accepted our pause.
    paused = hidden && (result === 'completed' || result === 'expired');
    syncing = false;
    if (document.hidden !== hidden) void visibility();
  }
  window.addEventListener('message', event => {
    if (event.origin !== location.origin || event.source !== game.contentWindow) return;
    const data = event.data;
    if (data?.launch !== launch) return;
    if (data.type === 'infuser-requests-ready') {
      connected = true;
      void visibility();
    } else if (data.type === 'infuser-request-result' &&
        ['completed','declined','unsupported','failed'].includes(data.status)) {
      pending.get(data.id)?.(data.status);
    }
  }, {signal:owner.signal});
  document.addEventListener('visibilitychange', visibility, {signal:owner.signal});
  return {
    request,
    close() {
      disposed = true;
      owner.abort();
      for (const finish of pending.values()) finish('expired');
    }
  };
}

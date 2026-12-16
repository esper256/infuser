// Appended to v1.js only by pilot hosts. No new eager imports for older games.
let discovery;
ready.then(context => { discovery = context.capabilities?.sdk; }, () => {});
export function supports(name) {
  return !stopped && discovery?.capabilities?.includes(name) === true;
}
async function optionalCall(feature, path, body) {
  if (stopped) return {status:'rejected',code:'session_ended'};
  if (!supports(feature)) return {status:'unavailable'};
  try {
    const options = {signal:AbortSignal.timeout(5000), redirect:'error'};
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
  }
}
export const achievements = Object.freeze({
  list: () => optionalCall('achievements.v1', 'achievements/v1/earned'),
  reportEarned: async (ids, {source = 'play'} = {}) =>
    Array.isArray(ids) && !ids.length ? {status:'skipped'} :
    optionalCall('achievements.v1', 'achievements/v1/earned', {ids, source})
});
export const bests = Object.freeze({
  async report(id, value, {source = 'play'} = {}) {
    if (!supports('bests.v1')) return stopped ? {status:'rejected',code:'session_ended'} : {status:'unavailable'};
    const rules = discovery.best_rules?.[id];
    if (!Number.isInteger(rules) || !Number.isSafeInteger(value)) return {status:'rejected',code:'invalid_input'};
    return optionalCall('bests.v1', 'bests/v1/' + encodeURIComponent(id), {value, rules, source});
  }
});
export const lifecycle = Object.freeze({
  async mark(phase) {
    if (!['interactive','gameplay'].includes(phase)) return {status:'rejected',code:'invalid_input'};
    return optionalCall('lifecycle.v1', 'lifecycle/v1/' + phase, {});
  }
});
Object.assign(Infuser, {supports, achievements, bests, lifecycle});

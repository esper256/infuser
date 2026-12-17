// Copy/bundle this helper with the game. Standalone launches make no Infuser requests.
// The player sets window.infuserHosted and cannot be framed, so a same-origin
// game reads that flag from window.top. An author script tag is not required.
function hostedLaunch() {
  try {
    return window.top !== window && !!window.top.infuserHosted;
  } catch {
    return false;
  }
}
export async function connectInfuser() {
  if (!hostedLaunch()) return null;
  const sdk = await import(/* @vite-ignore */ '/_infuser/sdk/v1.js');
  // A hosted launch with a failed/expired session must fail, never silently switch
  // to public matchmaking or the owner's standalone saves.
  await (sdk.retryReady?.() ?? sdk.ready);
  return sdk.Infuser;
}

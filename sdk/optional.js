// Copy/bundle this helper with the game. Standalone launches make no Infuser requests.
// The player page sets window.infuserHosted. A same-origin game reads it from
// window.parent, the same way it reads infuserHdCap. An author script tag is not required.
function hostedLaunch() {
  try {
    return window.parent !== window && !!window.parent.infuserHosted;
  } catch {
    return false;
  }
}
export async function connectInfuser(loadSdk) {
  if (!hostedLaunch()) return null;
  const sdk = await (typeof loadSdk === 'function' ? loadSdk() : import(/* @vite-ignore */ '/_infuser/sdk/v1.js'));
  // A hosted launch with a failed/expired session must fail, never silently switch
  // to public matchmaking or the owner's standalone saves.
  await sdk.ready;
  return sdk.Infuser;
}

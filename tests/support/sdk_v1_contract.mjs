// Frozen public names and minimum wire shapes. Additive fields are compatible.
// Exercise the actual module and handlers served by the disposable host.
import assert from 'node:assert/strict';

const methods = {
  avatars:['url','fallback'],
  saves:['load','save','setDirty'], gamepads:['layout','faceButton'],
  cloud:['load','read','history','commit','resolve','encodeBinary','decodeBinary'],
  device:['get','set','remove','all','persisted'], runtime:['acquire','status','release'],
  peers:['create','join'], peerjs:['create','join'], sessions:['connect','disconnect'],
  launchIntent:['consume'], presence:['get','setActivity'],
  achievements:['list','reportEarned'], bests:['report','get'], lifecycle:['mark','onRequest'],
  input:['createTracker','bind','prompt','rasterize'],
  environment:['current','prepare','configure','subscribe']
};
export async function assertV1(sdk, context, records) {
  for (const name of ['version','ready','retryReady','supports','leave','onBeforeLeave','tabs',...Object.keys(methods)]) {
    assert.ok(sdk[name], name);
    assert.equal(sdk.Infuser[name],sdk[name],name);
  }
  for (const name of ['retryReady','supports','leave','onBeforeLeave','InfuserError'])
    assert.equal(typeof sdk[name],'function',name);
  for (const [name, keys] of Object.entries(methods))
    for (const key of keys) assert.equal(typeof sdk[name][key],'function',name+'.'+key);
  assert.equal(typeof sdk.tabs.others,'number');
  assert.equal(sdk.version.major,1);
  assert.equal(sdk.version.apiMajor,1);
  assert.equal(sdk.version.status,'stable');
  for (const key of ['app_id','build_id','deployment_id','player_id','diagnostic_launch'])
    assert.equal(typeof context[key],'string',key);
  assert.equal(typeof context.name,'string');
  assert.ok(context.avatar === null || typeof context.avatar === 'string');
  if (context.guest) assert.equal(context.avatar,null);
  assert.equal(typeof context.guest,'boolean');
  const heartbeat = await fetch('/_infuser/api/v1/heartbeat',{method:'POST'});
  assert.equal(heartbeat.status,200);
  for (const runtime of [context.runtime,await heartbeat.json()]) {
    assert.equal(runtime.state,'ready');
    assert.equal(runtime.endpoint,null);
    assert.equal(typeof runtime.update_available,'boolean');
    assert.equal(typeof runtime.client_update.version,'string');
    assert.ok(Number.isInteger(runtime.client_update.force_reload));
  }
  const declaration=context.manifest.sdk;
  assert.deepEqual([declaration.target,declaration.major,declaration.api_major],[1,1,1]);
  assert.equal(context.capabilities.sdk.status,'stable');
  for (const name of ['identity.v1','avatars.v1','saves.v1','device_settings.v1','gamepad_layouts.v1',
    'cloud_checkpoints.v1','runtime_sessions.v1','presence.v1','launch_intents.v1',
    'sessions.v1','connections.websocket.v1','lifecycle.v1'])
    assert.equal(sdk.supports(name),true,name);
  for (const name of ['achievements.v1','bests.v1','bests.read.v1']) assert.equal(sdk.supports(name),records,name);
}

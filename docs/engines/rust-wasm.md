# Rust and wasm saves

Audience: game authors and their agents.

Solo browser games and managed WebSocket games can use [SDK 1.0](../sdk/README.md#choose-the-target).
See [Stone Run](../../examples/stone-run/README.md) for a working example.
In JavaScript,
[`sdk/v1/infuser.js`](../../sdk/v1/infuser.js) sets `window.Infuser`. The other
in-tree adapter is the [Unity bridge](../../sdk/unity/Assets/Infuser/Web/bridge.mjs).
The block below is example glue for browser saves. The
[Rust server crate](../../sdk/server-rust/README.md) handles dedicated
sessions on the server side.

Bevy's publish steps are in the [Bevy web recipe](bevy.md). The same save rules
apply to any `wasm32-unknown-unknown` game that runs in the Infuser page.

## Two ways to save

Use **slot saves** for one JSON blob per slot. `Infuser.saves.load(slot)`
resolves to `{version, data}`. An empty slot is `{version: 0, data: null}`.
`Infuser.saves.save(slot, data, version)` sends `{data, version}` and resolves
to `{version}` only: the new version, not the data. Keep that number. A stale
version rejects the promise with `InfuserError` and `status === 409`
(`{"error": "save changed on another device; reload before saving"}`). Keep the
local edits, load the slot again, and let the player choose. Do not retry with
a guessed version.

Slot ids are slugs: a lowercase letter, then lowercase letters, digits, or
hyphens, at most 48 characters, not ending in `-`. The SDK default is
`progress`. The stored JSON of `data` is at most **1 MiB**, and a player has at
most **16 slots** in one game. Put the game's schema version inside `data`. If
an older build does not understand the schema, it must refuse to overwrite it.

Use **cloud checkpoints** when several files must move together, or when Infuser
should keep both copies of a conflict. Declare the files in `infuser.game.json`
and require `cloud_checkpoints.v1`. See [Declared cloud checkpoints](../cloud-save-design.md).
`Infuser.cloud.load(group)`, `read(group, revision)`, `history(group)`,
`commit(group, checkpoint)`, and `resolve(group, choice)` are the methods.
`commit` takes `{expectedRevision, commitId, files, summary, resolveCandidate}`.
Pass `expectedRevision: null` for an empty group, and reuse the same `commitId`
when retrying the same payload. A success resolves to `{status: "saved", revision}`.
A stored conflict also **resolves** (it does not throw), as
`{status: "conflict", current_revision, candidate_revision}`, including when the
HTTP status is 409. Other failures throw `CloudSaveError` with `code` and
`status`. `encodeBinary(uint8Array)` returns `{base64}`, and `decodeBinary` turns
that object back into a `Uint8Array`. JSON files are not detected as binary.
Build a `Uint8Array` in wasm and pass it to `encodeBinary`; do not invent a
second encoding. The 1 MiB limit is the serialized `files` object, so base64
leaves a bit less than 768 KiB of raw bytes.

Binary inside a **slot** is just JSON the game writes, for example
`{"schema": 1, "blob": "<base64>"}`. Slots have no `encodeBinary`. Count the
JSON text, including base64 expansion, against 1 MiB.

## When to call

Wait for `Infuser.ready` before the first load. It is the promise for
`GET /_infuser/api/v1/context` (`player_id`, `name`, `guest`, `build_id`, …).
The game does not choose the save owner. A guest gets an empty, temporary slot.
Never copy the owner's progress into it.

Call `Infuser.saves.setDirty(true)` when progress changes, and `setDirty(false)`
only after `save` has resolved and nothing newer is pending. The argument is a
boolean. `window` then receives `infuser-tabs` with `detail` `{others, unsaved}`;
`unsaved` describes **this** tab. `Infuser.tabs.others` is the other count.
Games may start while that count is non-zero. See
[Other tabs and saving before leaving](../public-api.md#other-tabs-and-saving-before-leaving).

Register `Infuser.onBeforeLeave(callback)` once. It calls the callback with
`"hidden"` when the document becomes hidden and with `"pagehide"` when the page
exits. Both can run for one departure. Save from that callback, and also save
at checkpoints during play: a browser can kill the page before the callback
finishes. `saves.save` sets `keepalive` only when the page is already hidden or
hiding **and** the JSON body is at most 65,536 bytes. A larger save has to be
sent while the page is visible. Reuse an in-flight save instead of starting a
second one.

Do not call `save`, `cloud.commit`, or `presence.get` from a frame or physics
system.

## Hosted play does not fall back to local saves

[`sdk/optional.js`](../../sdk/optional.js) is the JavaScript form of this rule.
Standalone is **only** when `window.top` is not the Infuser player. The player
sets `window.infuserHosted` and cannot be framed, so a game frame, including a
child frame around the engine, reads `window.top.infuserHosted`. A local trunk
build has no such top window, so there is no Infuser session, and the game's
own local save is fine. An author script tag is not the signal.

When the parent marker is set, wait for `Infuser.ready`. A rejection is a hosted
error. Show it and offer retry or a return to the Library. Do not catch it and
open a local save, another player's progress, or public matchmaking. A missing
`window.Infuser` on a hosted launch is the same kind of failure, not a
standalone launch.

Progress that must survive an update belongs in an Infuser slot or checkpoint.
Each build is a new origin, so `localStorage`, IndexedDB, bevy_pkv, and similar
wrappers start empty. Graphics quality, volume, and a couple of developer
switches use [device settings](#device-settings) instead. That store is not a
cloud save.

## Example glue

Depends on the `wasm-bindgen`, `js-sys`, and `wasm-bindgen-futures` versions
Bevy already uses, plus `serde` (with `derive`) and `serde_json`. `JsValue` is
not `Send`, so the async task holds the SDK object and the Bevy resource only
sees a channel of plain data. `std::sync::mpsc::Receiver` is not `Sync`; the
`Mutex` around it is so the resource can be `Sync` on `wasm32-unknown-unknown`.

```rust
//! Example glue, not a supported Infuser library. A Rust crate may come later.

use bevy::prelude::*;
use js_sys::{Array, Function, Promise, Reflect};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::sync::{Mutex, mpsc};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};

#[derive(Clone, Serialize, Deserialize)]
struct Progress { schema: u32, level: u32 }
struct Loaded { version: u64, progress: Progress }
struct Pending { progress: Progress, version: u64, dirty: bool, busy: bool, conflict: bool }
enum Boot { Standalone(Progress), Hosted(Loaded), Failed(String), Saved { version: u64, still_dirty: bool }, Conflict, Resolved { version: u64, progress: Progress, dirty: bool } }
#[derive(Resource)]
struct Cloud { rx: Mutex<mpsc::Receiver<Boot>>, version: u64, progress: Progress, dirty: bool, hosted: bool, conflict: bool }
thread_local! { // JsValue stays in the task: it is not Send.
    static TX: RefCell<Option<mpsc::Sender<Boot>>> = const { RefCell::new(None) };
    static SLOT: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

pub fn plugin(app: &mut App) {
    let (tx, rx) = mpsc::channel();
    TX.with(|slot| *slot.borrow_mut() = Some(tx.clone()));
    app.insert_resource(Cloud { rx: Mutex::new(rx), version: 0, progress: Progress { schema: 1, level: 1 }, dirty: false, hosted: false, conflict: false })
        .add_systems(Update, poll_saves);
    spawn_local(async move { let _ = tx.send(start().await); });
}
fn infuser_hosted() -> bool {
    let global = js_sys::global();
    let Ok(window) = Reflect::get(&global, &"window".into()) else { return false };
    if window.is_null() || window.is_undefined() { return false; }
    let Ok(top) = Reflect::get(&window, &"top".into()) else { return false };
    if top.is_null() || top.is_undefined() || top == window { return false; }
    Reflect::get(&top, &"infuserHosted".into()).ok().and_then(|v| v.as_bool()).unwrap_or(false)
}
async fn call(this: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let fun: Function = Reflect::get(this, &method.into())?.dyn_into()?;
    let list = Array::new();
    for arg in args { list.push(arg); }
    JsFuture::from(fun.apply(this, &list)?.dyn_into::<Promise>()?).await
}
fn infuser() -> Result<JsValue, JsValue> {
    let value = Reflect::get(&js_sys::global(), &"Infuser".into())?;
    if value.is_null() || value.is_undefined() { Err("no Infuser".into()) } else { Ok(value) }
}
fn send(message: Boot) { TX.with(|tx| { if let Some(tx) = tx.borrow().as_ref() { let _ = tx.send(message); } }); }
fn newest() -> Option<Progress> { SLOT.with(|slot| slot.borrow().as_ref().map(|pending| pending.progress.clone())) }

async fn start() -> Boot {
    if !infuser_hosted() { return Boot::Standalone(Progress { schema: 1, level: 1 }); }
    match hosted().await { Ok(loaded) => Boot::Hosted(loaded), Err(error) => Boot::Failed(error) }
}
async fn fetch_slot() -> Result<(Progress, u64), String> {
    let infuser = infuser().map_err(|_| "load failed; local saves stay unused".to_string())?;
    let saves = Reflect::get(&infuser, &"saves".into()).map_err(|_| "saves")?;
    let loaded = call(&saves, "load", &["progress".into()]).await.map_err(|_| "load failed; local saves stay unused".to_string())?;
    let version = Reflect::get(&loaded, &"version".into()).map_err(|_| "version")?.as_f64().ok_or("version")? as u64;
    let data = Reflect::get(&loaded, &"data".into()).map_err(|_| "data")?;
    let progress = if data.is_null() || data.is_undefined() { Progress { schema: 1, level: 1 } } else {
        serde_json::from_str(&String::from(js_sys::JSON::stringify(&data).map_err(|_| "json")?)).map_err(|err| err.to_string())?
    };
    if progress.schema != 1 { return Err("unsupported save; refusing to overwrite".into()); }
    Ok((progress, version))
}
async fn hosted() -> Result<Loaded, String> {
    let infuser = infuser().map_err(|_| "hosted session failed; local saves stay unused".to_string())?;
    JsFuture::from(Reflect::get(&infuser, &"ready".into()).and_then(|v| v.dyn_into::<Promise>()).map_err(|_| "ready")?).await
        .map_err(|_| "hosted session failed; local saves stay unused".to_string())?;
    let (progress, version) = fetch_slot().await?;
    SLOT.with(|slot| *slot.borrow_mut() = Some(Pending { progress: progress.clone(), version, dirty: false, busy: false, conflict: false }));
    let leave = Closure::<dyn FnMut(JsValue)>::new(|reason: JsValue| {
        if matches!(reason.as_string().as_deref(), Some("hidden" | "pagehide")) { kick(); }
    });
    Reflect::get(&infuser, &"onBeforeLeave".into()).and_then(|v| v.dyn_into::<Function>())
        .and_then(|fun| fun.call1(&infuser, leave.as_ref())).map_err(|_| "onBeforeLeave")?;
    leave.forget();
    Ok(Loaded { version, progress })
}
fn kick() {
    let Some((progress, version)) = SLOT.with(|slot| {
        let mut borrowed = slot.borrow_mut();
        let pending = borrowed.as_mut()?;
        if pending.conflict || !pending.dirty || pending.busy { return None; }
        pending.busy = true;
        pending.dirty = false;
        Some((pending.progress.clone(), pending.version))
    }) else { return };
    spawn_local(async move { save(progress, version).await; });
}
async fn save(progress: Progress, version: u64) {
    let outcome = match attempt(&progress, version).await {
        Ok(outcome) => outcome,
        Err(message) => { mark_unsaved(false); Boot::Failed(message) }
    };
    let again = matches!(outcome, Boot::Saved { still_dirty: true, .. });
    send(outcome);
    if again { kick(); }
}
fn mark_unsaved(conflict: bool) {
    SLOT.with(|slot| {
        if let Some(pending) = slot.borrow_mut().as_mut() {
            pending.busy = false;
            pending.dirty = true;
            pending.conflict = conflict || pending.conflict;
        }
    });
}
async fn attempt(progress: &Progress, version: u64) -> Result<Boot, String> {
    let infuser = infuser().map_err(|_| "save failed; progress kept".to_string())?;
    let saves = Reflect::get(&infuser, &"saves".into()).map_err(|_| "saves")?;
    let data = js_sys::JSON::parse(&serde_json::to_string(progress).map_err(|err| err.to_string())?).map_err(|_| "json")?;
    match call(&saves, "save", &["progress".into(), data, JsValue::from_f64(version as f64)]).await {
        Ok(ack) => {
            let next = Reflect::get(&ack, &"version".into()).map_err(|_| "version")?.as_f64().ok_or("version")? as u64;
            let still_dirty = SLOT.with(|slot| slot.borrow_mut().as_mut().map(|pending| { pending.version = next; pending.busy = false; pending.conflict = false; pending.dirty }).unwrap_or(true));
            if !still_dirty { let _ = set_dirty(&saves, false); }
            Ok(Boot::Saved { version: next, still_dirty })
        }
        Err(error) => {
            let status = Reflect::get(&error, &"status".into()).ok().and_then(|v| v.as_f64()).unwrap_or(0.0) as u16;
            // Leave SLOT.progress alone: a newer edit may have landed during this request.
            if status == 409 { mark_unsaved(true); Ok(Boot::Conflict) } else { mark_unsaved(false); Ok(Boot::Failed(format!("save failed ({status}); progress kept"))) }
        }
    }
}
fn set_dirty(saves: &JsValue, dirty: bool) -> Result<(), JsValue> {
    Reflect::get(saves, &"setDirty".into()).and_then(|v| v.dyn_into::<Function>()).and_then(|fun| fun.call1(saves, &JsValue::from_bool(dirty))).map(|_| ())
}
fn poll_saves(mut cloud: ResMut<Cloud>) {
    let Ok(message) = cloud.rx.lock().expect("save channel").try_recv() else { return };
    match message {
        Boot::Standalone(progress) => cloud.progress = progress,
        Boot::Hosted(loaded) => { cloud.hosted = true; cloud.conflict = false; cloud.version = loaded.version; cloud.progress = loaded.progress; }
        Boot::Failed(error) => { if cloud.hosted { cloud.dirty = true; if let Some(progress) = newest() { cloud.progress = progress; } } error!("{error}"); }
        Boot::Saved { version, still_dirty } => { cloud.version = version; cloud.dirty = still_dirty; cloud.conflict = false; }
        Boot::Conflict => { cloud.dirty = true; cloud.conflict = true; if let Some(progress) = newest() { cloud.progress = progress; } error!("conflict: reload the slot and let the player choose"); }
        Boot::Resolved { version, progress, dirty } => { cloud.version = version; cloud.progress = progress; cloud.dirty = dirty; cloud.conflict = false; }
    }
}
/// Saves on every call. Call it at a checkpoint, not every frame.
/// While `conflict` is set it only records the edit; `resolve_conflict` saves.
fn note_progress(cloud: &mut Cloud, level: u32) {
    if !cloud.hosted { return; }
    cloud.progress.level = level;
    cloud.dirty = true;
    SLOT.with(|slot| { if let Some(pending) = slot.borrow_mut().as_mut() { pending.progress.level = level; pending.dirty = true; } });
    if let Ok(infuser) = infuser() {
        if let Ok(saves) = Reflect::get(&infuser, &"saves".into()) { let _ = set_dirty(&saves, true); }
    }
    kick();
}
/// Reload the slot, keep the player's choice, then save with the loaded version.
fn resolve_conflict(keep_local: bool) {
    spawn_local(async move {
        let Ok((remote, version)) = fetch_slot().await else { return };
        let Some(progress) = SLOT.with(|slot| {
            let mut borrowed = slot.borrow_mut();
            let pending = borrowed.as_mut()?;
            pending.version = version;
            pending.busy = false;
            pending.conflict = false;
            if keep_local { pending.dirty = true; } else { pending.progress = remote; pending.dirty = false; }
            Some(pending.progress.clone())
        }) else { return };
        send(Boot::Resolved { version, progress, dirty: keep_local });
        if keep_local { kick(); }
        else if let Ok(infuser) = infuser() {
            if let Ok(saves) = Reflect::get(&infuser, &"saves".into()) { let _ = set_dirty(&saves, false); }
        }
    });
}
```

`load` and `save` return promises. `ready` is a promise property. `setDirty` and
`onBeforeLeave` return immediately; do not wrap them in `JsFuture`. `save`
resolves to `{version}` only. Versions are JSON numbers and round-trip through
`f64`. `kick` does nothing while a save is in flight or `conflict` is set, so a
409 is not sent again from `"hidden"` or `"pagehide"`. Call `resolve_conflict`:
it reloads the slot, the `keep_local` argument is the player's choice, and a
kept edit is saved with the version just loaded. A failed save does not copy
the in-flight snapshot over `cloud.progress`; the resource keeps the newest
edit in `SLOT`. `note_progress` saves on every call, so call it at checkpoints,
not every frame.

## Device settings

`Infuser.device` keeps a few small preferences on this browser across builds.
Beta and live share one bag, so version the key (`settings.v1`) or put a schema
version in the value. A build that does not understand the value must leave it
in place. Two tabs share the bag. Each write reads it again first, and the
write that finishes last replaces the bag: concurrent writes are
last-writer-wins. Names starting with `infuser.` are reserved, and so are
`__proto__`, `constructor`, and `prototype`.

Guest settings last across guest launches when the browser gives the Library
iframe the Library's own storage. A browser that partitions storage by the
top-level site gives each guest launch an empty bag, because every guest
launch is a new origin. Signed-in players are unaffected.

Apply defaults first. Do not block startup on `Infuser.device` for more than
about a second. The player shows the game after at most 800 ms, then applies a
saved graphics choice when the Library page answers. `get` resolves to the JSON
value or `null`. `set` resolves to `{persisted}`. `persisted === false` means
this page is using memory; keep the value for this visit and expect it to be
gone on reload. A rejected call carries `message` and `code`. `device_quota`
means the bag is over 32 keys or 8192 bytes. The helper below is the same
`call` shape as the save example. `JsValue` stays in the async task.

```rust
use js_sys::{Array, Function, Promise, Reflect};
use serde::{Deserialize, Serialize};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};

#[derive(Clone, Serialize, Deserialize)]
struct Settings { schema: u32, graphics: String, ambience: bool }

fn apply(settings: &Settings) { /* Set the game's graphics and volume. */ }
fn device_error(error: JsValue) -> (String, String) {
    let code = Reflect::get(&error, &"code".into()).ok().and_then(|value| value.as_string()).unwrap_or_default();
    let message = Reflect::get(&error, &"message".into()).ok().and_then(|value| value.as_string())
        .unwrap_or_else(|| "could not use device settings".into());
    (code, message)
}
async fn call(this: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let fun: Function = Reflect::get(this, &method.into())?.dyn_into()?;
    let list = Array::new();
    for arg in args { list.push(arg); }
    JsFuture::from(fun.apply(this, &list)?.dyn_into::<Promise>()?).await
}
fn device() -> Result<JsValue, JsValue> {
    let infuser = Reflect::get(&js_sys::global(), &"Infuser".into())?;
    Reflect::get(&infuser, &"device".into())
}
async fn load_settings() -> Result<Settings, (String, String)> {
    let device = device().map_err(|_| ("device_unavailable".into(), "device settings are unavailable".into()))?;
    let loaded = call(&device, "get", &["settings.v1".into()]).await.map_err(device_error)?;
    if loaded.is_null() || loaded.is_undefined() {
        return Ok(Settings { schema: 1, graphics: "medium".into(), ambience: true });
    }
    let json = js_sys::JSON::stringify(&loaded).map_err(|_| ("device_value".into(), "json".into()))?;
    serde_json::from_str(&String::from(json)).map_err(|err| ("device_value".into(), err.to_string()))
}
async fn save_settings(settings: &Settings) -> Result<bool, (String, String)> {
    let device = device().map_err(|_| ("device_unavailable".into(), "device settings are unavailable".into()))?;
    let value = js_sys::JSON::parse(&serde_json::to_string(settings).map_err(|err| ("device_value".into(), err.to_string()))?)
        .map_err(|_| ("device_value".into(), "json".into()))?;
    let saved = call(&device, "set", &["settings.v1".into(), value]).await.map_err(device_error)?;
    Ok(Reflect::get(&saved, &"persisted".into()).ok().and_then(|value| value.as_bool()).unwrap_or(false))
}
pub fn boot_settings() {
    let defaults = Settings { schema: 1, graphics: "medium".into(), ambience: true };
    apply(&defaults);
    spawn_local(async {
        match load_settings().await {
            Ok(settings) if settings.schema == 1 => apply(&settings),
            Ok(_) => {} // Leave a newer schema in place.
            Err((code, message)) => {
                let _ = (code, message); // device_quota keeps the defaults.
            }
        }
    });
}
```

Call `boot_settings` while the game is starting, not from a frame system. Do
not put progress in this store.

## Panics

A Rust panic in wasm reaches the page as a `RuntimeError`, often with the
message `unreachable`. The Rust file and line are only in that message.
Install a panic hook so the browser console on your machine shows the
location. Call it at startup, before the game runs.

`console_error_panic_hook::set_once()` logs the panic, including its location.
A custom hook can log the file and line itself:

```rust
std::panic::set_hook(Box::new(|info| {
    let place = info
        .location()
        .map(|location| format!("{}:{}", location.file(), location.line()))
        .unwrap_or_else(|| "unknown location".to_owned());
    web_sys::console::error_1(&format!("panic at {place}").into());
}));
```

That output is for local debugging. It is not a stored Infuser field.

Infuser records the exception class, a fingerprint, and up to five frames as
`basename:line:column`. `RuntimeError` is a stored class. Message text is not
stored; it only changes the fingerprint. A frame is kept only when the basename
is an allowed code file (JavaScript, `.wasm`, or HTML, not `.rs`) and the line
and column are decimal numbers. Function names are not stored even when the
module still has them. A typical wasm frame (`wasm-function` and a hex offset,
such as `adventure_bg.wasm` plus a byte offset) does not match, so it is
dropped. A decimal frame such as `game_bg.wasm:19:4` is a wasm coordinate, not
a Rust source line. `ErrorEvent` line and column are the browser's script
coordinates, not a line read from the panic message. `console.error` of the
hook's string is stored as class `Error` at the hook's own script location,
still without the message.

Infuser cannot capture a panic's file:line.

# SDK 1.0 from GDScript

[Set up Godot Web](../engines/godot-web.md#single-player-web-game-on-sdk-10) · [Play Pearl Drift](../../examples/pearl-drift/README.md) · [Player requirements](requirements.md)

Use the `Infuser` autoload from the Godot starter. It imports the hosted
Web SDK and holds the callbacks for the launch. Keep game rules in GDScript.
Use `await` for results you need and keep network calls outside frame loops.

## Connect and read preferences

Call this from your startup screen. Enable play only after a successful
load and validation. [Pearl Drift](../../examples/pearl-drift/progress.gd#L59-L67)
shows how to keep identity and settings across retries.

```gdscript
func start_game() -> void:
    var launch := await Infuser.call_api("ready")
    if not launch.ok:
        if launch.get("status", 0) in [401, 403, 410]:
            show_return_to_library()
        else:
            show_retry(start_game)
        return

    var prefs := await Infuser.prepare_environment()
    AudioServer.set_bus_mute(0, prefs.get("muted") != false)
    AudioServer.set_bus_volume_linear(0, prefs.gain)
    await load_progress(launch.value.guest, prefs)
```

For a [Web portrait](api.md#profile-pictures), check for `avatars.v1` in
`launch.value.capabilities.sdk.capabilities`. Read `launch.value.get("avatar")`.
For a preset, fetch `/_infuser/assets/avatars/{id}/128.webp` from the game
origin and decode the response with `Image.load_webp_from_buffer` before
calling `ImageTexture.create_from_image`. Keep initials on null or failure.

Supply the three screen functions in your game. Retry calls `ready` again
after a transient error. Keep an expired or denied launch on the hosted
path and point the player to the Library button in the player header.
The Web adapter handles heartbeats and departure automatically. There is
no GDScript `leave()` call to add when changing scenes.

- `call_api` returns a dictionary. Check `ok` before reading `value`. On
  failure, `error` describes the problem, `status` is the HTTP status or
  zero for an unconfirmed request, and `code` may identify a specific error.
- `launch.value` includes `player_id`, `name`, `guest`, `manifest` and
  `capabilities`. Guest saves are temporary and already isolated. Use the
  same group name. Never import a local owner's save into a guest launch.
- `prepare_environment()` returns settings directly. Apply `muted` before
  the first sound, `gain` (0–1) to volume and `textScale` (0.5–3) to text.
  Only an explicit `false` allows sound. Check `reducedMotion` and
  `highContrast` for `true` because either can be unknown.
- The Godot helper returns a snapshot without a subscription. Refresh it when a
  menu opens or focus returns. To save a change, use
  `await Infuser.configure_environment(muted, gain, text_scale)`. The
  boolean result tells you whether it persisted. Apply the change to
  your mixer and UI even if storage is unavailable.

## Save and recover

The supplied Godot bridge uses [declared cloud checkpoints](../cloud-save-design.md).
In [Pearl Drift's settings](../../examples/pearl-drift/infuser.game.json),
`reef` names the group and `route.json` names a file inside it. Neither
is a local path to scan. The Web SDK's JSON slot calls are a separate API.

1. **Read.** Call `await Infuser.call_api("load", {"group": "reef"})`.
   A new group has a null `revision` and empty `files`. A failed read
   leaves saving disabled. Check `conflicts` before resuming.
2. **Validate.** Check each file's schema, type and range before accepting
   it. Godot parses JSON numbers as floats. Verify a count is integral
   before converting it with `int()`. See [the validator](../../examples/pearl-drift/progress.gd#L20-L27).
3. **Commit.** Build one complete checkpoint at a gameplay boundary. The
   [game keeps this dictionary](../../examples/pearl-drift/progress.gd#L38-L43)
   until it has a definite outcome.

```gdscript
# revision came from load. Create pending only once for this reef.
var pending := {
    "expectedRevision": revision,
    "commitId": Infuser.uuid(),
    "files": {"route.json": {"schema": 1, "cleared": 1}},
    "summary": "1 of 8 reefs cleared"
}
var reply := await Infuser.call_api("commit", {"group": "reef", "checkpoint": pending})
```

| Outcome | Next action |
| --- | --- |
| `reply.ok` and `reply.value.status == "saved"` | Keep the returned revision or reload the head. Only now may you report the new achievement. |
| `reply.ok` and `reply.value.status == "conflict"` | The server preserved both copies. Reload and offer both. Show success only after the server confirms the choice. |
| No confirmation | Keep the original ID, expected revision, summary and files unchanged. Offer Retry for transient failures. Regenerating the ID could create a second write. |

For a conflict, [attach the supplied chooser](../../examples/pearl-drift/progress.gd#L79-L95).
Pass it the group, the conflict's `candidate_revision` and your validator.
It reads both copies, shows their summaries and UTC times, and commits
the player's choice. A cancellation leaves the conflict pending. Check
the returned result again. Use the [wire reference](../cloud-save-design.md#wire-format-and-outcomes)
if you need your own UI or test data.

## Report the first usable screen

Call `Infuser.mark("interactive")` once after a successful `ready` when
the player can act. [Why this matters](api.md#startup-health-reporting).
If a conflict is the first screen, connect the chooser's `prepared` signal
**before** calling `choose`. The signal fires when the choices or Retry
are available. Use **Tab** to move between copies and **Enter** to select.
The chooser is a separate Godot window, so check focus in that window.

The window opens while both copies are still loading. Waiting for `choose`
to return delays the mark until the player has decided. Use [one guarded function](../../sdk/starter/main.gd#L68-L78)
for the game, the chooser and Retry.

For [host requests](api.md#requests-from-the-player), register
`Infuser.on_request(kind, handler)`. The handler receives `reason` and
milliseconds remaining. Return `"completed"`, `"declined"`, `"failed"` or
`"unsupported"`. See [Pearl Drift's save boundary](../../examples/pearl-drift/main.gd#L36-L41).
Keep the returned callable and call it when removing a temporary handler.

## Optional services

| Task | GDScript call |
| --- | --- |
| Label a control from Input Map | [`Infuser.action_label(&"jump", joypad)`](button-prompts.md#godot-web) returns text. |
| Check earned achievements | `var result := await Infuser.earned()` gives `result.ids` when `result.status == "ok"`. |
| Report an achievement after a confirmed save | `Infuser.report_earned(["deep_diver"], "play")` |
| Restore a saved fact quietly | `Infuser.report_earned(["deep_diver"], "restore")` |
| Read a personal best on Web | `Infuser.read_best("lights")` returns `status: "ok"` with the value or null for no record. |
| Report a personal best | `Infuser.report_best("lights", lights, "play")` |

Declare [records](api.md#records) using the same IDs in the manifest.
The reporting helpers return a status dictionary directly if awaited.
Play and saving must work even when a provider returns `unavailable`.

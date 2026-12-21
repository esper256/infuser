# SDK 1.0 publishing policy and recovery

For server operators. See the [game author guide](../sdk/README.md) for
eligible exports and the [deployment guide](../deployment.md) for updates.

## Release and rollback

Infuser can read target 1 games with the default configuration. No target 1 build can be submitted or promoted until an operator opts in.

The following are defaults in the existing `[controller]` section of
`/etc/infuser/infuser.toml`. Changes take effect after checking the
configuration and restarting `infuser.service` during a quiet period.
Use the updated controller to check these fields.

```toml
[controller]
sdk_target_1 = "off"
sdk_records = false
```

**Check the fallback before allowing the first target 1 update.** When
Infuser starts tracking live releases, it can verify only the build live
at that point. Older releases and private betas can share the same storage
history. Record the live build ID, retain its files and verify that it can
read saves written by the update. If an earlier, unverified release is
your only safe fallback, postpone the update until you have a compatible
recovery build.

1. Before the first upload, verify a backup and restore into disposable
   storage. Keep a release with target 1 readers for recovery. Check authorized
   game copies on a test installation before changing production.
2. Set `sdk_target_1 = "accept"` to permit target 1 submissions and promotions
   without recommending the target or showing Library upgrade prompts.
   This applies to **every publisher on that host**. Test with a disposable
   game. Set `sdk_records = true` independently to enable private achievements
   and bests for eligible players. Check save restoration with both settings.
3. Set `sdk_target_1 = "recommend"` when ready to offer the Web target to new
   games and show eligible owners their upgrade prompts. Existing builds
   retain their SDK. In Operator tools → Host health, SDK game starts shows
   cumulative launches and first interactive marks per retained target 1
   build, excluding private betas. Compare changes in both counters around
   an update. An unmarked launch can also mean an early exit or a game that
   never calls `mark`. These counts cannot replace private catalog replay.
4. Set `sdk_target_1 = "require"` to advertise `sdk_contract.required_target: 1`
   alongside the recommendation. Only the [original scope](../sdk-versioning.md#support) needs target 1 to
   publish, including updates and private betas. Owners see the requirement
   on older games. Existing launches, metadata edits and separate held betas
   continue normally. Older queued updates wait for replacement or relaxation
   of the policy. [Explicit rollback](../publishing-http.md#sdk-rollback) can
   restore a retained build recorded as live.

5. Select `sdk_target_1 = "require_web_v1"` only when you also intend to
   require browser-only Wasm and managed WebSocket games to target 1 on
   their next publication. The [three categories](../sdk-versioning.md#support)
   are fixed. Update publishers first so they report the requirement
   before uploading. Older publishers may get a 422 at promotion.
   This setting does not enable any hosting recipe.

Return to `"recommend"` to make upgrades optional again. Relaxing the
policy does not waive the live-history check for an SDK downgrade.
To stop recommendations return to `"accept"`. To pause publication select
`"off"`. Existing games can still launch. Set `sdk_records = false` to
return `unavailable` without deleting records. None of these changes needs
a new binary.

**Even an unpromoted target 1 upload requires compatible readers.** A code
revert to a pre-target binary cannot read that database. Keep the reader
and disable the affected service instead. Returning to an incompatible
binary requires restoring matching configuration and a pre-target backup,
losing later writes. Older strict configurations reject the new keys too.

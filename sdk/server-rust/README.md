# Infuser server for Rust

This optional crate adapts [managed sessions v1](../../docs/dedicated-sessions.md)
to a Rust rules engine. It runs in the Linux ARM64 or x86-64 executable container.
The protocol also works with other languages. The crate uses the private
loopback gateway provided by Infuser.

For development, depend on a local checkout. For a shipped server, pin
the checkout to a reviewed revision and commit the game's Cargo.lock.
The crate has its own version independent of browser SDK targets.

```toml
[dependencies]
infuser-server = { path = "../infuser/sdk/server-rust" }
```

[Echo](examples/echo.rs) shows the smallest two-seat table. Implement
[Game](src/lib.rs) on your server state and call `infuser_server::run(game)`
from a synchronous main function. The adapter owns the Tokio runtime,
HTTP health check, signed upgrade, pings, token renewal and session reports.

1. In `reserve`, validate the signed request and mutate seat occupancy
   atomically. Reject an invalid target with a typed `Denial`. On error
   leave the game unchanged. Return the public descriptor as it was when
   the join was allowed, including the final join. Generate fresh IDs with
   `session_id()`. Use the same room for an exact join.
2. In `attach`, keep the new bounded `Sender` under `seat.id`. Send only
   that seat's view, including after reconnect. Handle a full output queue.
   Return an error to release a seat if attachment fails.
3. In `message`, validate gameplay against server-owned state. The player
   identity comes from `seat.player`. Treat every byte of the frame as
   untrusted. Reject stale match and decision IDs. A text or binary frame
   goes through unchanged. For [portraits](../../docs/sdk/api.md#profile-pictures),
   `seat.player.avatar` holds an optional preset ID. When constructing a
   `Player` in your tests, add `avatar: None` for initials.
4. In `sessions`, include pending and suspended seats' rooms. Report
   joinability from game state. Use [discovery](../../docs/dedicated-sessions.md#show-match-rules-before-joining)
   for optional public rules. Omit a room to close it permanently.
   `control` tells the game when to stop offering new games and rematches.
5. On `suspend`, discard that connection's sender and retain private state.
   By default a player has 30 seconds to resume from the same launch.
   For [cross-launch recovery](../../docs/dedicated-sessions.md#resume-from-a-new-browser-or-device),
   use `can_resume` to end a hold when a turn expires. `release`
   frees the seat once, including cancelled reservations that never attached.
   A clean code 1000 leave releases immediately.

Callbacks run serially. Use short synchronous work and absolute deadlines
in `tick`. Blocking a callback stalls other players, health and reports.
Do expensive work before starting the server or on a separate worker and
validate any returned result against current state.

## Try the fixture

With Rust 1.89 or later, the musl target and a suitable C compiler,
build from this directory on Linux ARM64 or x86-64. Match the
[advertised platform](../../docs/dedicated-sessions.md#deploy-a-dedicated-server).
This example uses the native compiler for ring's assembly and C objects.

```sh
target="$(uname -m)-unknown-linux-musl"
rustup target add "$target"
env "CC_$(uname -m)_unknown_linux_musl=gcc" cargo build --locked --release --example echo --target "$target"
```

Copy only `target/$target/release/examples/echo` into
a private server directory. Declare that entry and use the
[executable sandbox](../../docs/sdk/sandbox.md#run-an-executable-server).
A bare binary without Infuser credentials can answer readiness probes only.
Production publishing requires the matching recipe on the host.

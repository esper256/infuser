# Changes Infuser made to the vendored TURN crate

Thank you to Rain Liu and the [WebRTC.rs](https://webrtc.rs) contributors.
The TURN server in this directory is their [`turn` crate](https://github.com/webrtc-rs/webrtc/tree/master/turn),
version 0.17.3. A pure-Rust TURN server is a large piece of protocol work,
and Infuser's relay is built on it.

The crate is dual-licensed under the MIT license or the Apache License 2.0.
Infuser uses it under the MIT option. `LICENSE-MIT` and `LICENSE-APACHE` are
the upstream license texts, kept as published. The Apache-2.0 text stays in
this directory as well.

This copy was compared with the crate published on crates.io:
<https://static.crates.io/crates/turn/turn-0.17.3.crate>.
Every file that differs is listed below. The published `Cargo.lock` is not in
this directory. `turn` is a member of the Infuser workspace, and the lockfile
at the repository root covers it.

## `src/server/mod.rs`

Infuser added the nonce key, a relay hook, a peer filter, and two ways to drop
allocations.

`set_nonce_key` stores one process-wide key. An empty key is rejected. Setting
the same key again is accepted, and setting a different key is an error.
`ensure_nonce_key` installs a key only when the process does not have one yet.
Callers that arrive together keep the key that landed, and both succeed.
`Server::new` fails when no key is set. Infuser's TURN start in
`src/turn/server.rs` fills 32 random bytes and calls `ensure_nonce_key` before
it builds a server. `src/server/request.rs` signs nonces with that key.

`set_relay_hook` registers the callback that `relay_account` runs for a packet
received on a relay socket. Infuser registers `account_relay` from
`src/turn/relay.rs`. On Infuser's relay `Meter`, an unaccepted peer increments
the denied counter. An accepted peer is charged; a failed charge returns false,
and a successful charge records the packet and returns true. A socket that is
not a `Meter` is left to the `forward` flag. The relay read loop in
`src/allocation/mod.rs` does not forward an accepted packet when the hook
returns false.

`set_peer_filter` registers the callback behind `peer_is_denied`. Infuser's
`src/turn/deny.rs` installs it at startup. The filter refuses the private and
special-use ranges documented there, and it refuses the server's public address
outside the relay port range. CreatePermission, Send, and ChannelBind treat a
denied address as forbidden, together with the crate's existing Teredo and
6to4 check.

`delete_allocations_from` drops every allocation whose client socket is the
given address. Infuser calls it when a TCP control connection finishes:
`src/turn/tcp.rs` sends that client address, and `src/turn/server.rs` passes it
to the server. `delete_allocations_by_peer` drops every allocation whose
username ends in `:{peer}`. Infuser REST usernames are `{expires}:{peer}`
(`src/turn/auth.rs`). `src/turn/ipc.rs` sends a peer id when that peer leaves
the admitted set, and `src/turn/server.rs` deletes that peer's allocations.
Each method sends `DeleteFrom` or `DeletePeer` on the server command channel.
The command task inside `read_loop` calls the matching allocation-manager
method.

## `src/server/request.rs`

The nonce lifetime is 600 seconds. The constant's comment names coturn's
`stale-nonce`. A nonce is the RFC 8489 security-feature cookie `obMatJos2gAAA`,
the expiry in Unix seconds, and an HMAC-SHA256 of that expiry under the
process nonce key. `nonce_is_fresh` accepts it when the cookie matches, the
expiry is still inside the 600 second window, and the MAC matches in constant
time (`subtle::ConstantTimeEq`). `authenticate_request` uses that check.
`respond_with_nonce` issues the nonce and does not store it. The `nonces` map
is still built on `Server` and passed to each `Request`; issuing and checking
a nonce does not read or write it.

`forbidden_peer` is true when `peer_is_denied` is true, and otherwise when the
address is a Teredo or 6to4 tunnel endpoint (`forbidden_tunnel`, RFC 8656
section 21.4). `handle_create_permission_request`, `handle_send_indication`,
and `handle_channel_bind_request` call `forbidden_peer`.

## `src/allocation/allocation_manager.rs`

`delete_allocations_from` removes allocations whose five-tuple source address
is the given socket, then closes them. `delete_allocations_by_peer` removes
allocations whose username, split on the last colon, has that peer id, then
closes them. The server methods above call these two.

## `src/allocation/mod.rs`

The relay read loop calls `relay_account` before it forwards a packet to the
TURN client. A channel-bound peer is passed with `forward` set to true, and
the packet is not sent when the hook returns false. A peer with no permission
is passed with `forward` set to false, and the packet is not forwarded. A
permitted peer that is not channel-bound is passed with `forward` set to true,
and a false return skips the Data indication. Infuser's hook is
`account_relay`, described with `src/server/mod.rs`.

## `examples/turn_server_udp.rs`

The example calls `set_nonce_key` with a fixed 32-byte key before
`Server::new`. `Server::new` returns an error when no nonce key is set.

## Tests that set the nonce key

Each of these calls `set_nonce_key` with that same fixed key before every
`Server::new`, so the server can start:

- `src/allocation/allocation_manager/allocation_manager_test.rs`
- `src/auth/auth_test.rs`
- `src/client/client_test.rs`
- `src/server/server_test.rs` (both server setups)
- `tests/authentication_errors.rs`
- `tests/even_port_reservations.rs` (both server setups)
- `tests/rfc_conformance.rs` (each server setup)

## `src/server/request/request_test.rs`

The allocate tests call `set_nonce_key` and attach a nonce from `build_nonce`.
The inserts into the `nonces` map are gone.
`a_nonce_lives_ten_minutes_and_a_bad_mac_is_rejected` checks that a nonce from
`build_nonce` is fresh, that a MAC over an expiry 601 seconds earlier is
rejected, that a MAC over an expiry one second later than the built nonce is
rejected, and that changing the last character of the MAC is rejected.

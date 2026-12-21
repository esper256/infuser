# Sun Vault

A complete two-player example for the [executable sandbox](../../docs/sdk/sandbox.md#run-an-executable-server).
Choose a three-card deck. Each round both players secretly choose a card.
Higher wins, except that 1 beats 5. Most wins after three rounds takes the table.

## Run from a clean checkout

Use Linux ARM64 or x86-64, GCC, jq, a trusted Infuser checkout, an isolated development
Docker daemon with cgroup limits and Rust 1.89 or newer. From the repo root,
prepare the targets, publisher, trusted base and game. The first build needs
access to the Rust dependencies. Play is local.

```sh
rustup target add "$(uname -m)-unknown-linux-musl" wasm32-unknown-unknown
cargo build --locked --bin infuser
INFUSER_EXECUTABLE_BASE=$(bash deploy/executable-base/build.sh)
export INFUSER_EXECUTABLE_BASE
bash examples/sun-vault/build.sh
target/debug/infuser validate-game examples/sun-vault/dist/infuser.game.json
target/debug/infuser sdk check examples/sun-vault/dist --offline
target/debug/infuser sdk sandbox examples/sun-vault/dist --executable-server
```

Open the printed URL and launch River and Sky. Edit a deck or try **Solo
practice** before starting a server. In River choose **Open a table**.
In Sky choose **Find a friend** and select River. For a second table,
launch two more windows and repeat. Press Ctrl+C to clean up.

The [automated journey](../../tests/sun_vault_journey.mjs) exercises both
tables. After installing Playwright and Chromium as described in
[development](../../docs/development.md), stop the interactive sandbox
and run `node tests/sun_vault_journey.mjs` in the same shell.

## Follow a turn through the source

| Concern | Implementation |
| --- | --- |
| What ships | [Manifest](infuser.game.json) declares mixed play, on-demand sessions, Join Friend, a private executable and a separate Web export. The browser targets SDK 1.0. The server implements session protocol v1. |
| Solo and hosted rules | [Rules](src/lib.rs) compile to WebAssembly for solo practice and link into the private Rust server. A client cannot select the winner of an online round. |
| Progress | [Browser](web/game.js) reads the `pvp-decks` checkpoint before saving. It retains the same commit on retry and offers an explicit choice on conflict. Keep a game's existing solo save IDs when adding this group. |
| Discovery | The browser reads presence without a lease. It consumes a launch intent once and sends both IDs. A failed exact join returns to the menu. Creating a separate room requires a click. |
| Private state | [Server](src/main.rs) implements [Game](../../sdk/server-rust/src/lib.rs). The creator submits a legal deck, catalog revision, clock and format before advertising. A successful final join closes the table. Invalid setup times out. |
| Finding a table | The [room listing](../../docs/dedicated-sessions.md#show-match-rules-before-joining) shows the mode, format, catalog revision and turn clock when supported. The server checks each deck against the same rules. |
| Decisions | Each choice needs the current game and decision IDs and a card still in that hand. Only completed rounds enter public history. A reconnect gets a new private view with the original deadline. |
| Exit | Leave disconnects the socket and then releases the lease. Each new duel gets fresh IDs and cards. The example stores active tables in memory and lets signed-in players [recover from a new launch](../../docs/dedicated-sessions.md#resume-from-a-new-browser-or-device) while the turn clock still runs. Guests can reconnect from the original launch for 30 seconds. |

## Publish your own copy

Check [the destination platform](../../docs/dedicated-sessions.md#deploy-a-dedicated-server)
first. Edit the title in `infuser.game.json` and adapt the rules. Rerun
`bash examples/sun-vault/build.sh` on matching Linux hardware. The script
replaces `dist/` on every build and sets `server.platform` in the staged
manifest. Keep Web assets in `web/` and edit the source manifest outside `dist/`.

To target ARM64 from x86-64 Linux with a working AArch64 C cross-compiler,
use the following build instead. Run the executable sandbox on ARM64.

```sh
rustup target add aarch64-unknown-linux-musl wasm32-unknown-unknown
CC_aarch64_unknown_linux_musl=aarch64-linux-gnu-gcc \
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
SERVER_ARCH=aarch64 bash examples/sun-vault/build.sh
```

On a host
advertising both `managed_sessions` in `sdk_contract.eligibility.supported`
and the matching executable recipe, publish the whole project in
one operation with your own credentials.

```sh
target/debug/infuser publish .local/GAME.credentials.json examples/sun-vault/dist
```

The publisher checks host support before creating a draft. Keep the private
server directory outside the Web export. The Cargo dependency uses the
adjacent checked-out adapter. Pin that checkout when moving the game to
another repository.

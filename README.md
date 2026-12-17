# Infuser

A private library for family-friendly games. Users make games with their agents, publish
them, and press Play together. Google sign-in and admin-managed invitations keep
each private group's games, players, and chat together.

**Infuser** is the website. It provides cloud saves, fresh guest play, friends'
online status, reactions, tags, and game artwork. **Infuser Play** is the native
app for downloading, updating, and running supported Windows and Linux games,
including on immutable Linux.

## Make or publish a game

To make a new game for an Infuser website, give its URL to your agent and start
with [Create a game for Infuser](docs/create-game.md). That guide explains the
features, supported engines, and multiplayer choices. No publishing token is
needed to design or build the game.

Start with [SDK 1.0 for game authors](docs/sdk/README.md) to see which
games it covers, [what players should expect](docs/sdk/requirements.md)
and [how to integrate it](docs/sdk/getting-started.md).
For an existing game, open its full Library card as the uploader. If an
upgrade is available, copy the prompt for your agent. The card says when an
[upgrade](docs/sdk-upgrades.md) is required for your next update.
Existing games keep running.

When the game is ready, sign in to your Infuser website, click **Add a game**, and
copy its prompt into the game's existing agent chat. The agent follows the
[game integration guide](docs/agents.md), keeps the project's name and tools,
and stores its publishing connection for later updates.

The [engine recipes](docs/agents.md#choose-the-integration) explain which
exports and multiplayer options work. Game authors can use a
[prebuilt publisher](docs/publisher-install.md) or [HTTP](docs/publishing-http.md)
without a Rust toolchain or an Infuser checkout.

## Find your guide

- [Players and group admins](docs/README.md#players-and-admins)
- [Game authors and their agents](docs/README.md#game-authors-and-their-agents)
- [Server installation and operations](docs/README.md#server-operators)
- [Contributing to Infuser](docs/README.md#infuser-developers)

## Acknowledgements

The embedded TURN server is [webrtc-rs's `turn` crate](https://github.com/webrtc-rs/webrtc/tree/master/turn)
0.17.3, by Rain Liu and the WebRTC.rs contributors. Thank you for that work.
Infuser vendors the crate and uses it under the MIT license. The changes are
listed in [vendor/turn/INFUSER-CHANGES.md](vendor/turn/INFUSER-CHANGES.md).

Licensed under the [MIT License](LICENSE).

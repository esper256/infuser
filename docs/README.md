# Infuser guides

| I want to… | Start here |
| --- | --- |
| Play or manage a Library | [Profiles and groups](profiles.md) · [Chat and notifications](library-chat.md) · [Infuser Play](play-updates.md) · [Feedback](feedback.md) |
| Understand SDK 1.0 | [What Infuser provides](sdk/README.md) · [What a game must do and why](sdk/requirements.md) |
| Make a game | [Choose an engine and features](create-game.md) |
| Put an existing game on Infuser | [Connect and publish](agents.md) · [Update the same game](agents.md#later-updates) |
| Run a server | [Installation order](operations.md#installation-order) · [Troubleshooting](operations.md#diagnosing-game-failures) |
| Change Infuser | [Development checks](development.md) · [Architecture](architecture.md) · [Open work](roadmap.md) |

## Players and admins

**Players** can keep playing an existing game when an SDK upgrade is
available. If you uploaded it, open its full card and expand the SDK section.
Copy the upgrade prompt into your game's agent chat. A required update
applies to the next build. It does not erase current progress.

- [Switch profiles](profiles.md) or [invite another member](profiles.md#add-another-profile)
- [Voice chat](library-chat.md#voice-chat), [screenshots](library-chat.md#game-screenshots), [house calls](library-chat.md#house-calls) and [phone installation](library-chat.md#install-on-your-phone)
- [Game credits](private-groups.md#game-author-credits), [visits](private-groups.md#visits), [gifts](private-groups.md#gifts) and [feedback review](feedback.md#review-as-an-admin)

## Game authors and their agents

Follow the [publishing checklist](agents.md) and use the references for your game.

| Task | Guides |
| --- | --- |
| Choose an SDK | [Target selection and features](sdk/README.md) · [Player requirements](sdk/requirements.md) |
| Integrate SDK 1.0 | [First integration](sdk/getting-started.md) · [Game API](sdk/api.md) · [Test a build](sdk/testing.md) · [Migrate an existing game](sdk-upgrades.md) |
| Choose an export | [Engine recipes and support limits](agents.md#choose-the-integration) |
| Upload a build | [Prebuilt publisher](publisher-install.md) · [HTTP walkthrough](publishing-http.md) · [API reference](public-api.md) |
| Add platform features | [Controls](game-controls.md) · [Cloud checkpoints](cloud-save-design.md) · [Device settings](public-api.md#device-settings) |
| Connect players | [Presence](presence.md) · [Join Friend](launch-intents.md) · [WebRTC](peer-hosting.md) · [PeerJS](peerjs.md) |
| Run a game server | [Node packaging](server-packaging.md) · [On-demand servers](runtime-sessions.md) · [Dedicated sessions](dedicated-sessions.md) |
| Edit a listing | [Metadata](game-metadata.md) · [URLs](game-urls.md) · [Cover art](card-art-guide.md) · [Art-agent API](art-agent.md) |
| Investigate a problem | [Diagnostics](server-diagnostics.md) · [Report a platform issue](agents.md#reporting-platform-problems) |

See [Moonhop in JavaScript](../examples/moonhop/README.md) and
[Pearl Drift in Godot](../examples/pearl-drift/README.md) for SDK 1.0.
For other integrations see [Node/WebSocket](../examples/dedicated-node/README.md),
[Godot multiplayer preview](../examples/godot-web/README.md) and [adapting an existing Godot game](../examples/godot-existing/README.md).
The [Unity Web reference project](../examples/unity-web/README.md) is experimental.

## Server operators

Use [Install and run Infuser](operations.md) for a new host. For an existing
installation, go directly to the relevant task.

- **Access** · [Website and login](clubhouse-operations.md) · [Identity recovery](identity-operations.md) · [Private groups](private-groups.md) · [Publisher passes](clubhouse-operations.md#publisher-passes) · [Art-agent keys](clubhouse-operations.md#art-agent-keys) · [Feedback posting](clubhouse-operations.md#public-feedback-posting)
- **Game services** · [SDK publishing policy and recovery](operations/sdk.md) · [Firewall](network-admission.md) · [TURN and PeerJS](relay-operations.md) · [Node hosting](server-packaging-operations.md) · [Voice service](voice-chat.md)
- **Maintenance** · [Automatic updates](deployment.md) · [Rollback](update-rollback.md) · [Backups](backup-operations.md) · [Shared hosts](host-maintenance.md) · [Ansible](ansible-operations.md)
- **Diagnostics** · [Monitoring and alerts](monitoring-operations.md) · [Private timeline](client-diagnostics.md) · [Publication capture](publication-capture.md) · [Lifecycle API](api.md)

## Infuser developers

- [Development setup](development.md) · [Feature tests](developer-testing.md) · [CI, merges and releases](ci.md)
- [Architecture and storage](architecture.md) · [SDK compatibility](sdk-contract.md) · [Roadmap](roadmap.md)
- [SDK release criteria and test procedures](development/sdk-release.md) · [Design scope and open verification](development/sdk-1-scope.md)
- [Library design and themes](themes.md) · [Branding](../assets/branding/README.md) · [Desktop UI](../desktop/README.md)
- [Website API](public-api.md#player-website) · [Chat and notifications API](chat-api.md)

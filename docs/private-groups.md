# Private groups

Audience: server operators.

One Infuser installation can host separate families. An account can hold one
profile per private group, each with its own handle, picture, appearance, games,
saves, chat, reactions, stars, and voice volumes. Members see only their active
group’s games, players, chat, reactions, and tags. A family’s admins manage only
its invitations, game visibility, author credits, and agent connections. They
cannot browse or administer other groups.

Existing accounts, games, saves, and publishing connections belong to **Home**.
No republishing or credential replacement is needed. Inviting an email already
used in another group creates a separate profile in the new group (see
[profiles](profiles.md)); temporary visits can still share selected games
between groups without creating permanent membership.

In a web game, new messages from other players in the current group appear briefly
over the game. Use the chat bubble in the game header to mute these silent previews
for that window. Each new game window starts unmuted. Guest play and profiles with
limited communication do not receive previews.

## Operator setup

Deploy a version with private-group support first. In the private host config:

```toml
[controller]
private_groups = true
```

Restart Infuser, then grant the operator role to an existing enabled account:

```sh
sudo -u infuser infuser operator /etc/infuser/infuser.toml admin@example.com
```

Append `--revoke` to remove the role. This local command is the only way to grant
operator access. Being a family admin does not grant it. The role does not change
the account’s home group or its ordinary player behavior.

Operators open their profile picture menu, then **Operator tools**. The line under
the title says these controls affect the whole server and every group. That screen
holds **Server updates**, **Groups**, **Host health**, **Add a group**, **Gift a game**,
**Visits**, and, when the operator is also a group admin, **Sign-in and pictures**.
**Operator tools** is hidden from other players, including family admins without
the operator role. An operator who is also a group admin also sees **Admin tools**.
That screen only manages the signed-in group: invitations, members, games, and
incoming gifts. Its line says it manages your group. During read-only inspection,
the menu shows **Operator tools** and not **Admin tools**. Rename, add, and gift
stay hidden while inspecting.
**Rename** changes the display name of any group, including the initial **Home** group. Members, games, and chat stay with the same group ID.
Group names must be unique (ignoring case) and cannot be blank or contain invisible characters. Other signed-in members see the new name on their next page load.
**Add a group** creates an empty group and invites its first admin by Google email. That admin
signs in normally and invites their family through Admin tools. Infuser does not
send invitation emails. If Google OAuth is still in testing mode, add their
accounts to its test-user list too.

An email already used in another group gets a separate profile in the new group.
Existing games, progress and permissions stay with the original profile. See
[profiles](profiles.md) for the chooser and Switch Profile behavior.

**View** opens a read-only inspection in that browser tab. The operator can see
the selected group’s Library, activity, and chat, including hidden previews.
Inspection does not announce the operator online, create a membership, launch
games, post messages, or modify anything. **Return home** restores normal use;
the tab also returns home after 15 minutes. Existing home-group games and other
tabs continue normally.

## Game author credits

Admins open **profile picture → Admin tools → Game authors**, choose an uploaded
game (including hidden games), and add or remove profiles from their library.
The arrow buttons set the credit order; **Save authors** applies it. At least one
author is required. Cards show overlapping portraits, while the full game popup
shows each portrait and name in order. Searching by any credited author finds
the game.

Credits are display metadata only. They do not change the original owner,
publishing tokens, tag-editing permissions, or update access. Games without
explicit credits use their original owner. Saved credits survive game updates.
The Library API returns the ordered `authors` array and keeps `author` as its
first entry for older clients. Admin endpoints are `GET /api/admin/game-authors`
and `PUT /api/admin/apps/{app}/authors` with an `authors` array of profile IDs.
Visitors cannot edit credits, and operator inspection remains read-only.

## Visits

After deploying a version with visit support, refresh the separate updater if
automatic server updates are installed:

```sh
sudo install -m 0755 /opt/infuser/current/infuser /usr/local/libexec/infuser-updater
```

The updater reads the controller configuration too; an older copy cannot parse
the new setting. Then add `visits = true` under the same `[controller]` section
and restart Infuser. Keep both flags enabled afterward;
older binaries must not serve a database with visits. Back up the full state
directory before upgrading. Do not remove the flags to bypass a rollback failure.

Open **Operator tools → Visits**. Only the installation operator can start a visit:
select its host group, individual visitors, games to bring, and an end time within
seven days. All selected visitors are admitted immediately. One group can host
one active visit; a person can visit one group at a time. Selected visitors choose
**Visit** from **profile menu → Visits**. That menu joins a visit; it does not
start, extend, or end one. This choice affects only that browser tab.
**Return home** restores their normal Library. Hosts see brought games in their
ordinary Library automatically.

From **Operator tools → Visits**, the operator can extend an active visit, end it, or remove individual visitors.
Removing the last visitor ends the visit. To return later, start another visit
with the desired people and games. Each brought game always resumes its previous
progress at that host group; its first visit starts fresh. The game's home
progress stays separate. Guest mode still starts with fresh temporary saves.

Visitors can play host games, see people online, react and chat. They cannot
administer the host group. Their newly created games remain home-owned and join
the visit automatically once published. When the visit ends, visitors lose host
access and hosts lose brought games. Saved visit progress is retained, and
borrowed servers shut down. Residents can continue playing their own games.

The Library banner identifies visitors and the end time. Visitors see chat only
from admission onward, and only during the visit. A later visit starts a new chat
window. Hosts retain visitor messages in their normal timeline, subject to the
usual seven-day/size retention.

Web games and managed WebSocket server games can participate. Legacy direct-port
servers need the managed adapter first; the Library explains this when play is
unavailable. Peer play requires the supplied Infuser adapters and their periodic
authorization checks. Updated **Infuser Play** supports visits for the existing
single-player native preview; older versions ask to update before claiming a
visit launch. Native multiplayer remains unsupported.

Visit API routes use an operator's Google session for management:

- `GET /api/operator/visits` returns groups, eligible players and games, and visits.
- `POST /api/operator/visits` takes `{name, host_group, participants, games,
  expires_at}`. Use player IDs and game IDs from that inventory; expiry is Unix
  seconds. The result contains the new visit `id`.
- `PUT /api/operator/visits/{id}` takes `{expires_at}` for an active visit.
- `DELETE /api/operator/visits/{id}` ends the visit.
- `DELETE /api/operator/visits/{id}/participants/{player_id}` removes a visitor.
- `GET /api/visits` returns the signed-in player's active accessible visits.
- `X-Infuser-Visit: VISIT_ID` selects one for member APIs. Game launches then carry
  their own verified context. The header never changes ownership or publishing
  authority, and cannot be combined with operator inspection.

Participant/game selections are fixed at creation, apart from removing visitors
and automatically including newly created games. Start a later visit to choose a
different selection; it reuses the same saved progress.

## Gifts

Gifts use the same rollback protection as visits. After deploying a version
with gift support, refresh the updater if automatic server updates are
installed, then add `gifts = true` next to `visits = true`. Gifts require
visits and private groups. Older binaries reject the new setting, so they
refuse to start instead of hiding gifted games and their saves. Keep the flag
enabled afterward. Do not remove it to make an older binary start.

An operator opens **Operator tools → Gift a game**, chooses published
games, and gifts each one to every other group. That list names the source
group. **Withdraw** is on the same list and names the source group too.
A group's admin can gift that group's own published games from **Admin tools → Games**.
**Gift** offers the game to every other group. The admin screen does not list
or name those groups. **Withdraw** beside a game takes that gift back. An
admin cannot gift or withdraw another group's game, including a game their
group accepted as a gift. The operator can still gift any published game and
withdraw any gift.

Operator tools always says whether gifting is on or off, with the host setting
`gifts = true` next to `visits = true`. The website does not change that setting.
When gifting is off, **Admin tools → Games** says gifting is turned off and does
not offer **Gift** or **Withdraw**.

Nothing is added to those libraries automatically. Each group's admins see the
gift under **Admin tools → Gifted games** and tick to accept it, or dismiss
it. A group created after the gift still sees it as pending, because pending
means that group has not decided yet.

An accepted game appears in that group's Library as authored by **Infuser
Community**, with a bundled picture. Reactions, saves, and servers for that
copy start empty. The source group keeps its real authors, reactions, and
saves. Withdrawing a gift, or a group removing one it accepted, hides the game
there and leaves those reactions and saves in place. Dismiss and remove apply
to that one gift in that one group. The admin cannot undo them. Withdrawing
the gift and gifting the game again asks every group once more, including
groups that had already accepted. Accepting again reuses the saved copy.
Deleting or unlisting the source game hides the gift everywhere, including
when an operator is inspecting the receiving group.

If the same game is also part of an active visit, the visit wins for what
people see and for new play. Members of the receiving group keep a game they
already opened. Visitors still need the visit. Ending the visit leaves an
accepted gift in place. Updated Infuser Play is required before a desktop
launch of a gifted game, the same as for a visit. Legacy direct-port server
games cannot be gifted; a game that later needs that adapter is shown as
unavailable instead of offering Accept.

Gift API routes:

- `GET /api/operator/gifts` returns the operator's games, groups, and gifts.
  Group names are included here. Only an operator can call this route.
- `POST /api/operator/gifts` takes `{"app":"GAME_ID"}` and gifts that published
  game to every other group. Only an operator can call this route, and it can
  name any group's game.
- `DELETE /api/operator/gifts/{id}` withdraws any gift without deleting
  receiving groups' reactions or saves. Only an operator can call this route.
- `POST /api/admin/gifts` takes `{"app":"GAME_ID"}` and gifts that published
  game to every other group when the signed-in admin's group owns it. The
  offer is the same gift as the operator route. A game owned by another group,
  including a gifted copy this group accepted, is refused. Gifting a game that
  already has an active gift is refused, so a second request does not create
  another gift. Withdraw it before gifting again.
- `DELETE /api/admin/gifts/{id}` withdraws a gift of the signed-in admin's own
  group's game. It does not withdraw another group's gift.
- `GET /api/admin/gifts` lists the signed-in admin's pending and accepted gifts
  in `gifts`, and gifts of this group's own games in `outgoing` (`id`, `app`,
  and `title`). Outgoing does not include other groups' names or which groups
  accepted.
- `POST /api/admin/gifts/{id}/accept` adds the game to that group.
- `POST /api/admin/gifts/{id}/dismiss` hides a gift that has not been accepted.
- `POST /api/admin/gifts/{id}/remove` hides an accepted gift and keeps its
  saved progress.

These admin routes use the caller's own group. They are refused during a visit
or while an operator is inspecting another group. Creating and withdrawing a
gift share one check: the caller is the operator, or an admin of the group
that owns the game.

## API and agents

Normal requests infer the group from the authenticated member or publishing key.
A game manifest cannot select a group. The SDK stays unchanged. Game IDs are
unique across the installation; readable slugs and aliases are unique within a
group. Guessing an ID or copying another family’s link does not grant access.

Operator routes use the normal Google session and Origin checks:

- `GET /api/operator/groups` lists `{id,name,home}` records.
- `PUT /api/operator/groups/{id}` accepts `{"name":"Family Arcade"}` and returns the existing ID and new display name. A name used by another group returns `409 Conflict`.
- `POST /api/operator/groups` takes `{name,admin_email,admin_name}` and returns
  `{id,name}`. An email already used in another group gets a separate profile here.
- `X-Infuser-Inspect-Group: GROUP_ID` selects the read-only group for an operator’s
  member API reads. The server checks the role on every request and rejects
  writes carrying this header. It never changes group membership. The 15-minute
  return is a browser convenience, not an expiring API credential.
- Cover URLs in inspection carry `?inspect_group=GROUP_ID` because image requests
  cannot set that header. The server still checks the signed-in operator role.

`infuser publisher-pass CONFIG APP OUTPUT --group GROUP_ID` creates a manual
publishing pass in that group. Omitting `--group` selects Home. Normal Add Game
prompts already do this correctly without additional choices for users or agents.
`infuser revoke-publisher-pass CONFIG PASS_ID` removes that pass by the exact
`id` written in the credentials file. The id is already unique, so the revoke
command does not take `--group`.

[Art-agent keys](art-agent-operations.md) default to Home; use `--group GROUP_ID` for another
group or explicit `--all-groups` for installation-wide artwork maintenance.
Existing all-games keys retain their access. Never give an installation-wide
key to a game-making agent. The controller’s host control token also remains an
installation-wide operator credential.

## Shared hosting and upgrades

The groups share one controller, database, web frontend, PeerServer, and TURN
service. Games retain their existing containers and idle shutdown behavior.
There are no new per-group CPU, RAM, or storage budgets. Private groups enforce
application access boundaries; they do not provide separate machines or separate
network firewalls. Dedicated game servers must still validate Infuser tickets.

Back up the complete state directory. Keep
`private_groups = true` once another group exists. Infuser refuses to serve a
multi-group database with it disabled. Older binaries reject the new config
field, preventing an automatic rollback from silently exposing other groups.
Do not remove this field to make an old binary start against multi-group data;
restore a group-aware version instead.

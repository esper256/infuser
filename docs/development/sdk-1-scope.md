# SDK 1.0 scope and verification

Internal design inventory. The 211 feature IDs record design decisions
and outstanding checks. They do not establish current support. Use the
[author guide](../sdk/README.md) for availability and
[release criteria](sdk-release.md) for evidence. W01–W10 identify groups of
checks in the [verification matrix](#verification-matrix).

[Proposed decisions](#proposed-decisions) · [Existing commitments](#existing-commitments) · [Agreed deferrals](#agreed-deferrals) · [Permanent exclusions](#permanent-exclusions) · [Verification matrix](#verification-matrix)

## Proposed decisions

These 41 proposals record the original design boundaries. Check the current contract before implementing a change.

| ID | Feature | Proposed boundary | Work |
| --- | --- | --- | --- |
| F015 | Optional source escrow and rebuild recipe | Keep matching executables, dependencies and hashes. Optional source deposit can wait. Prove restore without the source. | W03 |
| F028 | Data export, deletion and ownership transfer | Include awards and personal bests in scoped deletion and export handling. Keep author credit separate. Defer self-service transfers. | W06 |
| F034 | Visibility, focus, suspend and resume hints | Expose focus, visibility and suspend changes. Clear held actions and request fresh input on return. Never rely on a final callback. | W07 |
| F035 | Audio unlock, ducking and mute hints | Apply initial mute and gain before playback. Respect gesture unlock. Duck only on explicit platform guidance. | W07 |
| F036 | Locale and language fallback | Read a language tag and provide exact, base-language and game-default fallback. IDs stay independent of language. | W07 |
| F037 | Safe areas, viewport and orientation | Expose usable logical bounds and inset changes. Fall back to the full viewport. Verify resize, fullscreen, portrait and touch. | W07 |
| F038 | Loading, interactive and gameplay milestones | Require the game to mark interactive on target 1 when input works. Game-specific gameplay marks stay optional. Reuse the signal in release replay. | W05 |
| F045 | Offline installation and playable cache | Record network dependence per export. A cached archive does not imply offline authorization. No offline launch claim. | W04 |
| F046 | Instant resume, suspend snapshots and handoff | Handle `pause`, `resume`, `save_now` and `closing` requests. Offer a compatible checkpoint or exact live destination. Defer suspended process snapshots and seamless handoff. | W08 |
| F052 | Uniform button glyph library | Package consistent scalable artwork and raster fallbacks with accessible text. Missing art never hides an action. | W07 |
| F053 | Action-to-prompt lookup | Resolve the live binding by action ID. Invalidate labels after a rebind. Use the same mapping the game actually reads. | W07 |
| F054 | Hot plug, disconnect and active device | Track deliberate input per seat. Test two controllers, initial held input, hot-swap, blur and stale device removal. | W07 |
| F055 | Keyboard names and mouse button prompts | Use readable localized key and mouse names and text fallback. Never display a controller glyph for keyboard input. | W07 |
| F056 | Reduced motion, contrast and text preferences | Offer motion, contrast and text hints with system defaults. Verify the game still works with motion off and larger text. | W07 |
| F064 | Platform remapping and community presets | Provide action IDs and an actual resolver. Defer platform-wide remapping and community presets. | W07 |
| F065 | Local multiplayer device assignment | Local seats bind devices. Only a separately authenticated player can own private progress. Prevent accidental writes by guests. | W07 |
| F078 | Device-local preferences | Keep preferences scoped to the game, player and device. Preserve beta sharing on web. Report memory fallback honestly. | W07 |
| F079 | Save summary, timestamp and recovery UI | Use the server timestamp, revision and optional 80-character summary. Provide a chooser. A generic fallback needs no story details. | W08 |
| F082 | Offline journal and eventual synchronization | Keep unsaved bytes during uncertainty. Reuse the same commit and payload. Defer offline journaling and eventual sync. | W08 |
| F083 | Named campaigns, save covers and history browser | Support named groups and summaries where declared. Defer save covers and a platform history browser. | W08 |
| F086 | Cross-platform account transfer and cross-save | Read the same save on eligible exports under the same profile and deployment. Cross-installation transfers wait. | W08 |
| F099 | Lobbies, browser, invite codes and private rooms | Keep explicit targets and final seat checks. Defer invite codes and a general lobby browser. | W09 |
| F100 | Parties, ready checks, teams and rematches | A party conveys no session authority. Defer party APIs and ready checks. Match admission stays atomic. | W09 |
| F118 | Contextual rich presence and party size | Use truthful activity, room counts and expiry. Defer new rich details until a permission-aware consumer exists. | W09 |
| F121 | Activity feeds, reactions to milestones and sharing | No automatic feed activity. A future audience needs fresh authorization. Restored facts stay quiet. | W06 |
| F124 | Clips, highlights and replay markers | No generic highlight marker in 1.0. A launch marker cannot recover old footage. Future capture needs private-overlay protection. | W02 |
| F128 | Permanent achievement definitions | Preserve IDs, names, optional descriptions and icons, and spoiler flags. Retain validated artwork after pruning. Activate the registry atomically with promotion. | W04 |
| F129 | Unlock, list and synchronize earned achievements | Union and list earned IDs. Re-report confirmed save evidence on load. Keep beta records private and discard them on promotion, replacement or discard. | W06 |
| F130 | Achievement presentation and accessible notices | Return newly added live IDs only to the proper caller. Suppress restored celebrations. Defer platform display and require accessible notices when added. | W06 |
| F131 | Hidden achievements and spoiler-safe reveals | Filter secret labels before public or Library responses. Keep hidden data out of diagnostics. Artwork shipped in a game is discoverable. | W04 |
| F132 | Incremental progress and counters | Use a best-value binding for absolute monotonic progress only. Defer additive counters, aggregate totals and generic synchronization. | W06 |
| F133 | Completion percentages, rarity and collections | Use active definitions including hidden awards. Exclude retired entries and unsupported titles. Defer rarity and collection UI. | W06 |
| F134 | Retroactive achievements and historical imports | Separate first recorded time from historical earning. Re-report earned sets. No invented dates, inference from play or bulk import. | W06 |
| F135 | Player stats, bests and milestones | Ship durable personal bests with labels, versioned rules, units and atomic min or max. Exercise the live service in the pilot and use isolated beta records. Defer general statistics. | W06 |
| F136 | Group leaderboards and score submissions | Keep personal best submissions distinct from public scores. No competitive boards, anti-cheat or inferred match histories. | W06 |
| F137 | Daily, weekly, seasonal and friend boards | Start future periods with eligible observations after tracking begins. Do not assign a season to an undated restored best. | W06 |
| F141 | Cross-title XP, badges and trophy systems | Preserve game ownership and privacy. Unsupported games never count as failed completion. No cross-title ranking or XP in 1.0. | W06 |
| F168 | Cross-platform ports, managed runtimes and emulation | Archive dependencies and runtime requirements. Any later port must prove it reads the old data. Defer emulation. | W03 |
| F184 | Last played, play history and continue playing | Derive last opened from launch. Offer Continue only with a compatible destination. Do not turn diagnostics into play history. | W05 |
| F186 | Demos, trials and progress carryover | Keep namespaces separate. A later carryover must establish ownership and protect destination progress before import. | W08 |
| F200 | Household sharing and concurrent-use rules | Keep membership, launch, session and progress ownership distinct. No new household licensing or concurrency policy. | W02 |

## Existing commitments

Preserve current behavior while testing the claims below. Each adapter needs its own evidence before it earns stable status.

### Contracts to protect (39)

| ID | Feature | Work |
| --- | --- | --- |
| F001 | SDK entry points, bootstrap and readiness | W02 |
| F002 | SDK target level per immutable build | W02 |
| F003 | Wire API and SDK package majors | W02 |
| F004 | Required feature admission | W04 |
| F005 | Optional capability discovery | W02 |
| F006 | Stability labels and support matrix | W02 |
| F007 | Old SDKs, aliases and copied helpers | W01 |
| F008 | Errors, cancellation and retry rules | W02 |
| F009 | Identity, data and entitlement continuity | W03 |
| F010 | Release and rollback compatibility | W03 |
| F017 | Profile identity, display name and preset portrait | W05 |
| F018 | Guest play and session lifetime | W05 |
| F019 | Session renewal, expiry and revocation | W05 |
| F020 | Group, deployment and visit boundaries | W05 |
| F021 | Permission and privacy decisions | W05 |
| F022 | Credential scopes and server verification | W04 |
| F023 | Hosted versus standalone identity | W02 |
| F032 | Play, resume and deep-link intents | W09 |
| F033 | Session renewal and clean exit | W05 |
| F050 | Input method declarations and complete paths | W04 |
| F051 | Controller family and layout overrides | W07 |
| F070 | Versioned save slots | W08 |
| F071 | Atomic multi-file checkpoints | W08 |
| F072 | JSON and binary interoperability | W08 |
| F073 | Idempotent commits and lost acknowledgments | W08 |
| F074 | Concurrent devices and conflicting revisions | W08 |
| F075 | Schema ownership and backwards reads | W08 |
| F076 | Save limits, failure and bounded retention | W08 |
| F077 | Progress separation and shared worlds | W08 |
| F088 | Presence, activity and explicit joinability | W09 |
| F089 | Join Friend and one-shot launch intents | W09 |
| F090 | Exact target and final seat admission | W09 |
| F091 | Runtime acquisition, status and release | W09 |
| F092 | Build pairing, draining and reconnect boundaries | W09 |
| F093 | Disconnect and terminal error semantics | W09 |
| F094 | Peer-room identities and host departure | W09 |
| F144 | Immutable build and release metadata | W04 |
| F145 | Manifest validation and scoped publication | W04 |
| F146 | Queued activation and atomic replacement | W04 |

### Quality checks (49)

| ID | Feature | Work |
| --- | --- | --- |
| F012 | Catalog dependency census | W01 |
| F013 | Recovery bundle and integrity manifest | W01 |
| F024 | Profile chooser and fast user switching | W10 |
| F025 | Data minimization and diagnostics consent | W10 |
| F026 | Access controls and account recovery | W10 |
| F039 | Fullscreen, focus and return to Library | W07 |
| F040 | Memory, frame pacing and startup budgets | W07 |
| F041 | Browser isolation, threaded Wasm and storage | W04 |
| F042 | Slow boot and failure recovery | W07 |
| F043 | Graphics, resolution and performance presets | W07 |
| F057 | Full controller navigation | W07 |
| F058 | Touch targets, multitouch and gesture alternatives | W07 |
| F059 | Focus order, keyboard-only and switch access | W07 |
| F060 | Color, flashing and cue redundancy | W07 |
| F061 | Subtitles, audio mixing and narration | W07 |
| F062 | Difficulty, adjustable timing and assists | W07 |
| F063 | Text input, IME and onscreen keyboard | W07 |
| F080 | Backups, restore drills and data rollback | W03 |
| F081 | Cross-format progress continuation | W08 |
| F111 | Friends, online list and what people are playing | W10 |
| F112 | Chat, notifications and in-game previews | W10 |
| F113 | Voice, microphone, mute and device controls | W10 |
| F114 | Screenshots, reactions and player feedback | W10 |
| F115 | Communication restrictions and moderation | W10 |
| F116 | Guest, visitor and private-group discovery | W10 |
| F117 | Deep links, application links and invites | W10 |
| F147 | CLI validation, preflight and capability report | W04 |
| F149 | Runnable starter projects and local simulator | W08 |
| F150 | Contract fixtures, golden traces and fault injection | W08 |
| F151 | Device and accessibility certification checklist | W10 |
| F152 | Multi-format web and desktop packages | W04 |
| F153 | Install integrity, prerequisites, caching and updates | W10 |
| F155 | Unpublished beta, preview and promotion | W04 |
| F156 | Safe rollback and matched server dependencies | W03 |
| F157 | Publishing roles, audit history and key rotation | W04 |
| F158 | Server packaging, health and diagnostics | W09 |
| F159 | Engine bridge and generated binding tests | W08 |
| F161 | External resource and offline dependency audit | W08 |
| F162 | Crash reports, performance traces and status | W10 |
| F163 | Compatibility support, sunset notices and recovery | W10 |
| F170 | Store listing, cover, description and credits | W10 |
| F171 | Stable links, aliases and share destinations | W10 |
| F173 | Input, player count and online requirements | W04 |
| F174 | Device and platform compatibility badges | W04 |
| F175 | Accessibility feature listings | W10 |
| F176 | Web or installed launch and fallback | W10 |
| F177 | Orientation, play area and embed behavior | W07 |
| F179 | Age guidance and content descriptors | W10 |
| F180 | Visibility, unlisting, recall and reinstatement | W10 |

### Paths to certify independently (4)

| ID | Feature | Work |
| --- | --- | --- |
| F044 | Native install, pairing and automatic updates | W10 |
| F095 | Dedicated Node and WebSocket integration | W09 |
| F096 | WebRTC, signaling, NAT traversal and TURN | W09 |
| F097 | PeerJS compatibility bridge | W09 |

## Agreed deferrals

Keep existing behavior in these areas. Future platform improvements can benefit existing games. Future opt-in features may require game-specific integration.

### Platform improvements (22)

- F011 · Compatibility test mode and change IDs
- F014 · Deprecation and support reports
- F027 · Account linking and provider portability
- F029 · Family permissions and play schedules
- F084 · Portable save export and import
- F109 · Fleets, autoscaling and multi-region placement
- F119 · Friends, blocks, reports and player sanctions
- F120 · Direct messages, clans and temporary channels
- F125 · Profiles, badges, cosmetics and showcases
- F148 · Agent migration report and sample patches
- F154 · Content budgets, compression and differential delivery
- F160 · Playtest distribution and feedback capture
- F164 · Hosted build automation and source integrations
- F172 · Search, tags, genres and collections
- F178 · Screenshots, trailers and preview media
- F181 · Recently updated, patch notes and announcements
- F182 · Favorites, wishlists and follow notifications
- F183 · Ratings, recommendations and reviews
- F185 · Localization of names, descriptions and art
- F188 · Editorial showcases, events and game jams
- F189 · Personalized discovery and hidden preferences
- F196 · Community guides, translations and curation

### Game-specific additions (36)

- F047 · Remote Play, streaming and shared controllers
- F048 · Battery saver, thermal and connectivity hints
- F049 · TV, second-screen and phone as controller
- F066 · Rumble, trigger effects, LEDs and haptics
- F067 · Gyro, motion, touchpad, wheels and adaptive devices
- F068 · Pointer lock, raw mouse and stylus
- F069 · XR, spatial audio and alternate displays
- F085 · Automatic folder sync and large-world storage
- F098 · Native or additional engine multiplayer
- F101 · Quick play, backfill and matchmaking queues
- F102 · Skill, region, latency and cross-play pools
- F103 · Turn-based, asynchronous and correspondence games
- F104 · Ghosts, replays and time-trial challenges
- F105 · Spectators, live viewing and broadcasting
- F106 · Host migration and persistent sessions
- F107 · LAN discovery and offline co-op
- F108 · Datagrams, reliable channels and transport selection
- F122 · Game notifications and reminders
- F123 · Game hints, walkthroughs and contextual help
- F138 · Verified scores, replays and challenge proofs
- F139 · Challenge invitations, tournaments and leagues
- F140 · Quests, daily seeds and group goals
- F165 · Modular downloads, language packs and optional assets
- F166 · Remote configuration and scheduled content
- F167 · Game-specific cloud functions and event jobs
- F187 · Early access channels, branches and public tests
- F190 · In-game editors and user-created levels
- F191 · Workshop publishing, subscriptions and updates
- F192 · Mod dependencies, compatibility and load order
- F193 · Remixes, templates, attribution and forks
- F194 · Content reports, takedowns and revisions
- F195 · Private level sharing and asset storage
- F198 · Entitlement query for extra content
- F199 · Free expansions, optional campaigns and DLC
- F201 · Inventory, item definitions and cosmetic grants
- F202 · Trusted time, calendars and timed events

## Permanent exclusions

These 20 areas stay outside Infuser. The exclusions leave ordinary authentication, privacy controls and game-owned admission checks intact.

- F016 · Annual target deadlines or automatic delisting
- F030 · Global real-name or cross-game tracking
- F031 · Guest-to-member auto-merge
- F087 · Universal merge of arbitrary game state
- F110 · Universal simulation, physics or rollback netcode
- F126 · Game access to raw messages, microphone or contacts
- F127 · Open stranger discovery and unsolicited invites
- F142 · Global competitive ranking and real prizes
- F143 · Platform anti-cheat, scanning and ban network
- F169 · Behavioral targeting, ad attribution and A/B growth loops
- F197 · Unreviewed third-party executable plugins
- F203 · Purchase flow, checkout and receipt validation
- F204 · Subscriptions, renewals and catalog rotation
- F205 · Pricing, discounts, bundles and gifting
- F206 · Activation keys, DRM wrappers and machine locks
- F207 · Microtransactions, currencies and consumables
- F208 · Trading, marketplaces and cash-out
- F209 · Loot boxes, paid passes and randomized purchases
- F210 · Advertising, rewarded video and sponsorship APIs
- F211 · Attribution, affiliate links and creator payouts

## Verification matrix

Track evidence separately for each check. Apply the [core and certification criteria](sdk-release.md#evidence-needed-for-each-claim) separately. Record the host revision, export digest, device and observed result for each run. See [development checks](../development.md) for current commands. Preview checks gate only the specific support claim.

| Work | Check | Procedure | Evidence |
| --- | --- | --- | --- |
| W01 | Existing SDK baseline | Run the compatibility journey and all SDK unit tests on disposable data. Freeze current hosted dependencies and copied server helpers. | Attach fixture checksums, the dependency inventory and test logs. |
| W02 | Behavior targets | Load a legacy game, preview v1 and explicit level 1. Derive both majors from target alone. Try conflicting overrides, old tags and missing imports. | Correct startup and defaults. Unsupported combinations fail safely. No duplicate SDK heartbeat in one game instance. |
| W03 | Data and rollback | Restore a backup and run a compatible older writer. Prune a retired build and attempt an unsafe downgrade. | Definitions and ID history survive. The downgrade is blocked before data loss. |
| W04 | Mixed tooling | Try old CLI, old host, unknown keys, missing optional storage and absent required capability. Inspect the effective manifest. | Never silently discard an authored target. Preserve format claims and the last playable build. |
| W04 | Release integrity | Publish and discard a beta. Race queued promotion with a live session. Simulate a failed archive and incompatible server. | No beta definition reaches live by accident. Old client and server remain paired and playable. |
| W04 | Catalog retention | Validate paths and limits. Promote and then prune the originating build. | Retained icons still resolve. Hidden metadata stays private. Beta-only IDs stay unreserved. |
| W05 | Play pipe | Exercise ordinary Linux Godot exports, interrupted frames, cancellation, a full checkpoint and child exit. Defer the Windows run to Windows certification. Test old HTTPS builds through certificate rotation. | No launch bearer or device token reaches the game. Only SDK operations traverse Play. No blocked frame loop or silent transport fallback. |
| W05 | Host requests | Pause and resume, decline during live play, save before cutoff, duplicate a request, expire a deadline and revoke during a write. | No forced resume, false save success or extended access. Graceful native stop when time permits. |
| W05 | Catalog replay | Compare isolated copies on each candidate with the previous compatible host. Run frozen representatives on each PR. | Context, expected saves, interactive and session outcomes per digest. Report known failures separately from regressions. |
| W05 | Inactive provider | Freeze the game bytes and disable awards. Earn forest_win and save. Record browser and native requests. | Unavailable returned. No award row. Ordinary progress saved and playable. |
| W06 | Unchanged upgrade | Upgrade only the host. Load on another device, restore twice, simulate a lost reply and race duplicate reports. | Exactly one durable award per eligible player. No restored celebration. Record all hashes. |
| W06 | Record isolation | Repeat using a different player, a web beta, a guest and a second deployment. Revoke the visit. Exercise profile deletion. | No cross-credit or unauthorized read. Revocation and deletion take effect. No award for a game that never reports. |
| W06 | Inactive again | Disable and re-enable storage. Return to the previous compatible host. Validate unknown ID rejection and best-value direction. | Old game still runs. Awards persist through provider changes. No partial invalid batch. Live bests preserve zero and the right min or max across retries, races and restores. Reject stale rules. |
| W06 | Beta rehearsal | Earn and restore an award and submit a best twice in a web beta. Replace, discard and promote separate betas. | Private reads reflect the real writes. No beta records transfer to live or survive cleanup. |
| W07 | Player guarantees | Run built-export checks with failed loads, uncertain writes and input interruptions. Playtest each advertised input end to end. | No overwrite or hidden failures. Mute precedes audio. Verify reachable exit, accessible controls and fresh input after reconnect. |
| W07 | Controller and action mapping | Physically test Xbox, PlayStation and Nintendo styles, unknown mapping, two pads, remap, dropped focus and reconnection. | Text, glyph and control agree. No phantom actions. Keyboard, mouse and touch remain usable. |
| W07 | Environment and access | Test mute before playback, gesture unlock, reduced motion, scaling, resize, narrow viewports, keyboard navigation and missing local storage. | Complete the game’s primary loop on each declared input. Record failures honestly. |
| W08 | Godot dual export | Freeze the web and native game artifacts before the host upgrade. Save on web, load and commit on native, then reopen web. | Same eligible deployment and data. Guest, conflict, old schema and unknown write status handled safely. |
| W08 | Agent usability | Give an independent author only the starter and the recipe for a second game. Test init, preflight, offline fixtures and update. | No manual transport code, token handling or copying unpublished integration details. |
| W09 | Preview • Unity Web | Exercise Unity 6.3 LTS IL2CPP, stripping, callbacks on scene exit and hosted guest play. | Independent game evidence for the specific operations claimed. |
| W09 | Preview • dedicated | Exercise an independent Node game, seat race, stale lease, dropped coordinator, cancellation, shared and independent room policies. | No replacement worlds, leaked seats or duplicate admissions. |
| W09 | Preview • peers | Use an existing PeerJS game, relay-only WebRTC, two browsers, physical sleep and a full TURN renewal. | Record results by adapter. Relay success and termination behavior verified independently. |
| W10 | Per-platform desktop certification | Test the Windows x86-64 installer and Linux x86-64 Flatpak. Verify install, pairing, visits, expiry, cache corruption, guest cleanup and update. | Preserve exact version and owner. No device token reaches the export. No substitution on error. |
| W10 | Web and service delivery | Test Chromium and Firefox, mobile viewport, existing CSP, embedded games, controlled service worker, offline failure, cold and warm startup. | Capture launch and idle performance against W01. No new busy loop, unbounded retained growth or blocked game startup. |
| W10 | Release readiness | Run both Cargo format checks, clippy and locked suites, JS SDK tests, browser journeys and all new compatibility gates. Verify restored backups. | Confirm no host regressions. Link evidence and support status, including pending hardware checks and recovery instructions. |

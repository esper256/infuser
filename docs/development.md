# Contributing to Infuser

For game publishing use [the integration guide](agents.md). To work on
Infuser itself, use Rust 1.89+ and Node 24. Run commands from the repository
root. Keep private configs and test artifacts under ignored `.local/`.

## Format before submitting

Follow [the repository formatting instructions](../AGENTS.md#format-before-submitting)
before committing or submitting any change. Run rustfmt and its checks on
both Cargo packages, including the separate desktop app.

## Fast checks

```sh
cargo clippy --locked --all-targets --features fixtures -- -D warnings
cargo clippy --manifest-path desktop/Cargo.toml --locked --all-targets -- -D warnings
cargo test --locked
cargo test --manifest-path desktop/Cargo.toml --locked
node --test tests/*_sdk.mjs tests/themes.mjs tests/voice_chimes.mjs tests/voice_audio.mjs tests/chat_reads.mjs tests/leak_soak.mjs tests/dashboards.mjs
```

Set `INFUSER_TEST_NODE` to the Node executable if it is outside PATH.
The API journeys use disposable state and local servers. Leave the
[frozen SDK fixtures](developer-testing.md#sdk-compatibility) unchanged.

## Browser journeys

Run `cargo build --locked --bin infuser` and
`node tests/sdk_sandbox_journey.mjs` to exercise the offline authoring
sandbox with Chromium, including lost replies and checkpoint conflicts.

Set up Playwright once, or point `INFUSER_PLAYWRIGHT` at an existing
`index.mjs` and `INFUSER_CHROMIUM` at a Chromium executable.

```sh
npm ci --prefix services/peerjs
services/peerjs/node_modules/.bin/playwright install chromium
export INFUSER_PLAYWRIGHT="$PWD/services/peerjs/node_modules/playwright/index.mjs"
```

Run the Library checks from [PR checks](../.github/workflows/pr-checks.yml).
The last two commands start local Rust fixtures for their browser tests.

```sh
node tests/gamepad_layout_journey.mjs
node tests/library_detail_journey.mjs
INFUSER_GROUP_BROWSER_NODE=node cargo test --locked --test groups_journey -- --nocapture
INFUSER_GAME_CHAT_BROWSER_NODE=node cargo test --locked --test platform_journey -- --nocapture
```

See [feature tests](developer-testing.md) for opt-in services, browsers,
hardware and engine checks. Keep [outstanding acceptance work](roadmap.md)
separate from passing fixture results.

## Dependency checks

Run these when changing dependencies or doing a maintenance pass, without adding
a release gate or updating unrelated packages:

```sh
cargo install cargo-machete --locked
cargo install cargo-audit --locked
cargo machete
cargo audit
cargo audit --file desktop/Cargo.lock
npm audit --prefix services/peerjs --omit=dev
```

Read advisories before changing versions. A finding can concern an unused API;
maintenance warnings are separate from known vulnerabilities. Prefer a targeted
update with the relevant journeys over a blanket dependency refresh.

## Documentation audiences

Maintain one reference for each contract or procedure. Put a link to it in
the [index](README.md) and link from related tasks. Give players steps they
can use, authors the supported integration, operators the setup and recovery
path, and contributors the reasons a change can break existing games.

- Prefer links to validators, tests and registries over copying implementation
  details. Keep exact values where a caller needs them.
- When a feature ships, move lasting decisions and limitations into the
  appropriate guide. Remove completed plans and test transcripts. Keep only
  open questions on the [roadmap](roadmap.md).
- Check local links and heading fragments, including links from examples,
  generated prompts, workflow files and operator runbooks, before moving pages.
- Describe people by role. Avoid assuming age or gender in docs, UI copy,
  agent prompts and examples.

## Unity adapter checks

These checks are for modifying Infuser's adapter. Game authors use their existing
Unity Editor and the [Unity recipe](engines/unity-web.md); they do not install .NET
or run this repository's development harness to publish.

```sh
node --test tests/unity_sdk.mjs
dotnet run --project tests/unity_csharp/UnityChecks.csproj
dotnet run --project tests/unity_csharp/UnityChecks.csproj -p:WebPlayer=true
```

The C# harness uses .NET 10, C# 9, and explicit Unity test doubles, without NuGet
test packages. It compiles the adapter's runtime/Editor code and checks save
retries, conflicts, local validation, typed events, package path resolution,
and export copying. Both Editor and WebGL conditional branches must compile.
It does **not** validate Unity APIs, Unity's serializer, IL2CPP, or browser callbacks.

With Unity 6 and its Test Framework installed, enable the package's Editor tests
by adding `"testables": ["org.infuser.unity-web"]` to the project's package
manifest, preserving existing testables. Run `Infuser.Unity.Tests` in Test Runner.
These tests use real JsonUtility and resolve the installed bridge. The copied
Assets installation also includes the tests, gated by `UNITY_INCLUDE_TESTS`.

Continue with the [browser and compiled-player checks](developer-testing.md#unity-web-foundation).

## Library heap and interaction soaks

Use the [browser setup](#browser-journeys). Run the unchanged-refresh and
detail checks first. Keep zero mutations on unchanged refresh and the 320px
Cartridge Club title/Play alignment as prerequisites.

```sh
node tests/library_refresh_journey.mjs
node tests/library_detail_journey.mjs
node tests/leak_soak_journey.mjs
```

The [soak](../tests/leak_soak_journey.mjs) runs against a mocked Library.
Isolate a scenario with `--scenario=polling`, `chat`, `grid` or `voice`.
Use `--cycles=2000` to investigate sustained growth. Allow tens of minutes
for all scenarios. Voice exercises real audio resources with synthetic input
and a mock transport. Use the [LiveKit journey](developer-testing.md#voice-chat)
for real media delivery.

Keep foreground and background warmups fixed so delayed compilation does
not masquerade as retained application objects. The [measurement checks](../tests/support/leak_soak.mjs)
compare post-GC resources with the baseline and test both absolute heap growth
and sustained increases across blocks. Use the recorded [polling](../tests/fixtures/leak-soak-2000.json)
and [grid](../tests/fixtures/leak-grid-calibration.json) data to justify any
recalibration. Never widen a limit just to turn a failure green.

Inspect `.local/leak-soak/<scenario>/run-*/` for the checkpoint snapshots,
`results.json` on success or `failure.json` and `failure.heapsnapshot` on failure.
Compare constructor counts and retained storage, including arrays that grow
in place. A strong retainer path is a lead. Inspector and harness paths are
reported separately and still count toward the limits. Run
`node --test tests/leak_soak.mjs` to check the diagnostics.

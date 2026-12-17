# Checks, merges and releases

## Pull requests

Use [development checks](development.md) locally. The
[PR workflow](../.github/workflows/pr-checks.yml) defines the current jobs.
Check individual results even on a green run. The Rust/Node matrix uses
`continue-on-error`. Other jobs, including the Library browser journeys,
can fail the workflow.

Run [Docker and Caddy integration](../.github/workflows/integration.yml)
manually through Actions for real container lifecycle, routing, packaging and
backup tests. See the [local commands](developer-testing.md#docker-and-caddy).
This workflow does not deploy.

[Dependabot](../.github/dependabot.yml) handles scheduled update proposals.
Review host Python compatibility before upgrading Ansible series. The
[dependency audit](../.github/workflows/dependency-audit.yml) checks both
Cargo lockfiles and reports advisory findings and operational failures.
Container OS packages, Actions code and GitHub security settings need
separate review.

## Automatic merging of owner PRs

Start with a dry run of [Merge owner PRs](../.github/workflows/auto-merge.yml)
on `main`. Leave `dry_run` checked to inspect candidates without merging or
dispatching a release. Enabling the Actions variable `OWNER_AUTO_MERGE=true`
includes **existing eligible PRs**. Remove it or set it to `false` to stop
future merges. Cancel any running merge job for an immediate stop.

The [policy](../.github/scripts/auto-merge.cjs) trusts same-repository owner
PRs, including commits pushed to those branches by collaborators. It runs
from main without checking out candidate code. Drafts are skipped. A run
merges at most one eligible PR. Available checks and statuses must pass the
policy, but an absence of checks is allowed. The head SHA is guarded at
merge time. The base, draft state and check results can still change after
inspection. Use repository rules for stronger guarantees.

A [workflow token merge](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/trigger-a-workflow)
does not trigger ordinary push workflows. The job dispatches **Build and
release** on the current main after merging. If dispatch fails or the job is
cancelled after merge, run **Build and release** manually on main. Rerunning
the merger could merge another PR. Test the policy without writes with
`node --test .github/scripts/auto-merge.test.cjs`.

## Release builds

`Build and release` tests and builds both Linux server architectures and both
Infuser Play platforms. It publishes a complete `build-<commit>` release with
same-commit binaries, installers, manifests and checksums. Existing updater URLs
and installer aliases are retained. No Mac job is on this critical path.

The amd64 build runs the [SDK changeover](../tests/sdk_changeover.sh)
with Chromium before packaging. A failure blocks the entire release.
This checks frozen public fixtures and a generated Web starter. The
[Godot export pair](developer-testing.md#native-godot) and private catalog
replay remain separate checks.

Each server release also gets a changelog of the merged pull requests and
commits since the previous `build-<sha>`. The text is the GitHub release
notes and a `changelog.json` asset. It is compiled into the server binary
rather than added to `release.json`, because an updater that is already
installed rejects unknown manifest fields. Pull request titles are the
lines families may read. The path rules and the optional `family:` /
`internal:` title prefixes are in the repository
[agent instructions](../AGENTS.md). Internal-only releases stay in the notes
and off the Recently feed.

A running build finishes while new pushes replace only the pending run, so a
burst consumes one running build plus the newest pending candidate rather than
continually cancelling useful work. A tested ancestor of main may publish even
if main advances. Publication checks ancestry and the current latest release;
an older rerun cannot replace a newer release. Missing assets, failed tests,
unknown ancestry or upload failure leave the release unpublished. Published
assets are never replaced. A queued candidate can still fail and require a retry.

`Mac publisher release` checks daily at **06:23 UTC**, using a cheap Linux job.
It selects the latest published `build-<commit>` server release and verifies that
commit belongs to main. It builds only when Mac inputs differ from the nearest
completed Mac release in that commit's ancestry (or no such release exists).
The conservative input set includes the shared Rust source, Cargo dependencies,
native protocol, SDK/examples, publisher journey fixtures and release tooling.
Docs, web UI and desktop-only changes do not trigger a Mac pair. Failed or draft
Mac releases are not a baseline, so the next daily check retries them. GitHub
may delay scheduled jobs; this is a daily batch, not an exact delivery deadline.

For an urgent publisher fix or retry, open **Actions → Mac publisher release →
Run workflow**, select **main**, and run it after the server release publishes.
Manual dispatch builds the latest published server commit even if the input
filter finds no change. Both triggers skip an already complete exact Mac
release. Dispatches on other branches are skipped. The independent queue never
cancels a running pair; bursts can replace the pending run.

Both tested Mac architectures publish together as `macos-<actual-commit>` with
their own same-commit manifest and checksums. These remain pre-releases and never
become server/Play `latest`. Existing installer/updater URLs are unchanged; Mac
downloads use the releases list, not `latest/download`. Mac versions can trail
the server between batches: check publisher capabilities before using new
features, or dispatch manually. Mac capacity delays affect only Mac availability.
Published assets are immutable; there is no relabelling of old binaries with a
new server version. Scheduled workflows may need re-enabling after 60 days of
repository inactivity.

Both tracks use standard GitHub-hosted runners and no paid service. Linux
server publication still waits for Windows/Linux Play packaging to preserve
compatibility with existing clients that share GitHub's single latest channel.
Publication does not prove host installation: the updater may defer for active
games or roll back a failed activation. Verify the host build separately.

Server operators enable [automatic updates](deployment.md) separately.

---
name: publish-release
description: Publish a requested ShareX release from ShareX-GPUI. Update the changelog with sharex-changelog, bump Cargo.toml version, tag vX.Y.Z, monitor CI, verify ShareX-named release assets and the release manifest, apply channel policy, and publish the changelog. Local builds or packaging do not authorize publishing.
---

# ShareX Publish Release

Use this skill only when explicitly asked to publish a ShareX release. One clear owner go-ahead (such as "ship it") covers the full release loop, from preparation through publishing and verification. Local builds or packaging requests do not authorize a release.

Release asset names use `ShareX-<version>-setup-<arch>.exe` and `ShareX-<version>-portable-<arch>.zip` on Windows (Phase 1) and `ShareX-<version>-<os>-<arch>` on macOS and Linux, and the GitHub Release body embeds the ShareX GPUI changelog directly from `CHANGELOG.md` above the SHA-256 checksum table (never linking to the C# changelog on `getsharex.com/changelog`). See [references/artifact-naming.md](references/artifact-naming.md) for the complete asset matrix and Windows PowerShell fallback.

> [!NOTE]
> `.github/workflows/release.yml` (`name: Release`) builds and packages Windows, macOS ARM64, and Linux release assets on `v*` tags (matching `--workflow Release` by default) and creates a **draft** GitHub Release once every platform job succeeds. When hosted macOS fails before acquiring a runner or running steps while Windows and Linux pass (and the run was not manually cancelled), `run-release-sequence.sh --monitor` automatically triggers `gh run rerun <run-id> --failed` with backoff until macOS passes and the draft release is assembled. `.github/workflows/ci.yml` (`name: CI`) runs the PR/branch/nightly CI checks (with hosted macOS best-effort/optional). A manual dispatch of `release.yml` (choose `profile` and `platforms`) only stages run artifacts; it never signs or publishes a GitHub release.

## macOS signing before tagging

Set up the `macos-signing` GitHub Actions environment. Limit deployments to release tags and protect tag
creation. Use a required environment reviewer where available. Store the credentials as environment secrets.

| Name | Value |
| --- | --- |
| `MACOS_TEAM_ID` (environment variable) | Approved 10-character Apple Developer Team ID. |
| `MACOS_CERTIFICATE` | Base64-encoded Developer ID Application PKCS#12 export with its private key and certificate chain. |
| `MACOS_CERTIFICATE_PASSWORD` | Password for that export. |
| `MACOS_NOTARY_KEY` | Base64-encoded App Store Connect team API private key (`.p8`) authorized for notarization under the same team. |
| `MACOS_NOTARY_KEY_ID` | Key ID for that team API key. |
| `MACOS_NOTARY_ISSUER` | App Store Connect issuer ID for that team. |

Confirm the certificate is current, the private key is available, and the team key's role and all-app scope
are approved before provisioning. Confirm a signed validation build from the release candidate on a private, approved
path before tagging. Use the same packaging and verification scripts. Public workflow dispatches use ad hoc signing.
The hosted tag workflow only uploads the DMG and ZIP after Apple accepts the submission and the runner verifies the
Developer ID, stapled tickets, and Gatekeeper assessment. Check the successful macOS package job before publishing.

## Overview

Run the release sequence in strict order. Write the changelog section (Step 2, using `../sharex-changelog/SKILL.md`) **before** passing `--assume-changelog-done` to `run-release-sequence.sh`; the script refuses to bump or tag until `CHANGELOG.md` contains the `vX.Y.Z` section.

1. **Step 1 - Maintenance & git safety:** Verify HEAD is not detached, checkout is on the release branch (`rust` by default), working tree is clean aside from an uncommitted `CHANGELOG.md` edit (refuses other dirty files unless `--auto-commit` is passed), fetch tags from `origin`, and fast-forward pull (`git pull --ff-only`).
2. **Step 2 - Changelog via `sharex-changelog` (`.agents/skills/sharex-changelog/SKILL.md`):**
   - Resolve the target release version (`Cargo.toml` `[workspace.package] version` + `--bump auto|x|y|z`, `--version X.Y.Z`, or `--no-bump`). Under [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/#specification), `--bump auto` infers `x` (major) on `!` or uppercase `BREAKING CHANGE:` / `BREAKING-CHANGE:`, `y` (minor) on `feat`, and `z` (patch) otherwise.
   - Follow `.agents/skills/sharex-changelog/SKILL.md` to draft and insert `## [ShareX X.Y.Z](https://github.com/<owner>/<repo>/releases/tag/vX.Y.Z) - YYYY-MM-DD` into root `CHANGELOG.md` (override with `--changelog-path`). Do **not** write ShareX GPUI entries to `../sharex.github.io/changelog.md` (that is the C# ShareX changelog).
   - Step 3 stages and commits `CHANGELOG.md` alongside `Cargo.toml` and `Cargo.lock` so the tagged commit always contains the changelog that `.github/workflows/release.yml` embeds in the GitHub Release description.
   - `run-release-sequence.sh` checks `CHANGELOG.md` for `ShareX X.Y.Z` and aborts if missing (pass `--skip-changelog` only for an explicit bypass).
3. **Step 3 - Build pre-check, version bump, commit, and tag (`bump-version-commit-tag.sh`):**
   - After maintenance, lock the full target commit SHA before pre-checks. For a pushed release, the fetched remote branch must match the locked SHA. Recheck local HEAD and fetch the remote branch again immediately before bumping. The bump script also checks the lock before editing and committing.
   - With Windows signing enabled, arrange manual approval in the protected `windows-signing` GitHub Environment around 20 minutes after tag push. The script checks the repository's `SIGNING_ENDPOINT` variable when it can read it.
   - Check Actions storage before tagging. Review the latest daily organization storage average, this repository's share, monthly net charges, and the count and size of active repository artifacts. If organization billing is unavailable due to access or account type, the repository check still runs. Release artifacts expire after 7 days and Windows and macOS build intermediates after 3 days.
   - For UI, global hotkey, or tray changes, complete the [Windows pre-tag smoke test](#windows-pre-tag-and-live-upgrade-checklist).
   - Run pre-checks (`cargo test --workspace --lib --tests --bins --locked --profile ci` and `cargo check --release -p sharex -p sharex-launcher -p sharex-trigger -p sharex-native-messaging-host --locked` and `python3 scripts/third-party-notices.py --check`, which checks the notices can be written, skip with `--skip-precheck`).
   - Update `[workspace.package] version = "X.Y.Z"` in root `Cargo.toml` and sync `Cargo.lock`.
   - Verify `vX.Y.Z` does not already exist locally or on the push remote.
   - Commit `Cargo.toml`, `Cargo.lock`, and `CHANGELOG.md` (when inside the repository) with `chore(release): vX.Y.Z` (validated against Conventional Commits 1.0.0), push the branch, and create + push annotated tag `vX.Y.Z`.
4. **Step 4 - Monitor tag workflow (`--monitor`):**
   - Locate the tag-triggered run for `vX.Y.Z` and poll every 120 seconds (`--monitor-interval`) until completion.
   - During polling, report x64/arm64 sibling jobs when one succeeded within 120 seconds and the other has been queued or stuck at setup or checkout for more than 600 seconds. The warning includes the job ID, URL, and manual recovery commands. Check the run and its deployment approvals before using them. GitHub cancels the entire run.
   - With `--auto-recover-wedged-job`, cancellation is allowed only when there is exactly one wedged candidate, every other job has completed, no job has failed, been cancelled, timed out, or failed to start, deployment review history shows no rejection, and no deployments await approval. An unreadable review or deployment result blocks recovery. The monitor rechecks the jobs, then waits for cancellation and reruns only the candidate by ID with its dependents. An external cancellation stops the release.
   - If the run fails strictly because a hosted macOS job hit a transient GitHub runner acquisition outage (the run's own conclusion is not `cancelled`, no non-macOS job failed/cancelled/timed out, every bad macOS job had no runner assigned or zero steps executed with zero failed steps, and deployment review history confirms no environment approval was rejected), `run-release-sequence.sh` automatically waits `--macos-retry-backoff` seconds (default `60`), runs `gh run rerun <run-id> --failed`, waits for the run attempt to advance, and keeps retrying until macOS succeeds (capped only if `--max-macos-retries` > `0`). Any rejected deployment review or unavailable review-history lookup aborts immediately without retrying.
5. **Step 5 - Failure recovery:**
   - On a non-retryable failure (any Windows/Linux failure, manual cancellation, or real macOS compile/test/packaging step failure), `run-release-sequence.sh` downloads the first failing/cancelled/timed-out job's log to `release-run-<run-id>-job-<job-id>.log` and exits non-zero.
   - Fix the root cause in code or workflow, commit and push the fix, and retry with the **next patch version** (`--bump z`). Never reuse a failed tag.
6. **Step 6 - Verify release assets, the manifest & release body:**
   - Wait for GitHub release `vX.Y.Z` (`--release-wait 30` minutes).
   - Verify all expected `ShareX-X.Y.Z-*` assets for the requested target set (`--assets all|windows|windows-x64|linux|macos`, default `all`).
   - Verify the release manifest `sharex-release.json` is on the release: 0.4.1 and earlier cannot update themselves to a release of `ShareX/ShareX-GPUI` without it. Later versions use the asset names and the digests of the GitHub API instead.
   - Ensure the release body embeds the inline changelog section from `CHANGELOG.md` above the `### Checksums (SHA-256)` table (`scripts/build-release-body.py`, never linking to `getsharex.com/changelog`).
7. **Step 7 - Apply release channel policy & publish changelog:**
   - **Channel policy (default):**
     - `ShareX/ShareX-GPUI` → **Release / latest** for a stable tag `vX.Y.Z` (`--prerelease=false --latest`), so the people on the Release channel get the update
     - A tag that names a pre-release (`vX.Y.Z-rc1`, `vX.Y.Z-alpha2`, `vX.Y.Z-beta1`) → **Pre-release** on every repository (`--prerelease --latest=false`)
     - `ShareX/ShareX` → **Release / latest** (`--prerelease=false --latest`)
     - Override with `--set-prerelease` or `--no-prerelease`. Publishes draft releases (`--draft=false`) unless `--keep-draft` is passed, and verifies latest via `gh api repos/<owner>/<repo>/releases/latest`.
   - **External changelog repo (only if `--changelog-path` points outside this repo):** commits and pushes the external changelog file (skip with `--no-changelog-push`). For the default in-repo `CHANGELOG.md`, it was already committed and pushed in Step 3.

## Primary Command

From the `ShareX-GPUI` repository root, after writing the `sharex-changelog` entry in `CHANGELOG.md`:

```bash
./.agents/skills/publish-release/scripts/run-release-sequence.sh \
  --assume-changelog-done \
  --monitor \
  --bump auto \
  --yes
```

Interactive run (prints commit range for `sharex-changelog`, waits for `done`, then prompts if needed):

```bash
./.agents/skills/publish-release/scripts/run-release-sequence.sh --monitor
```

Dry-run preview (makes no edits, commits, tags, or GitHub/changelog pushes):

```bash
./.agents/skills/publish-release/scripts/run-release-sequence.sh \
  --skip-maintenance \
  --skip-changelog \
  --skip-precheck \
  --bump y \
  --dry-run \
  --yes
```

Target a specific workflow and asset subset (e.g. Windows x64 first release):

```bash
./.agents/skills/publish-release/scripts/run-release-sequence.sh \
  --assume-changelog-done \
  --monitor \
  --workflow "Release" \
  --assets windows-x64 \
  --bump z \
  --yes
```

## Useful Flags

- `--bump <auto|x|y|z|major|minor|patch>` / `--version <X.Y.Z>` / `--no-bump`: choose how the release version is determined from root `Cargo.toml` (`auto` infers SemVer bump from Conventional Commits since the last `v*` tag).
- `--branch <name>`: required branch name (default: `rust`).
- `--repo <owner/name>` / `--push-remote <name>`: override GitHub target repo (resolved from `origin` URL by default, supporting `git@github-<alias>:Owner/Repo.git`) and git push remote (`origin`).
- `--assume-changelog-done` / `--skip-changelog` / `--changelog-path <path>` / `--no-changelog-push`: control `sharex-changelog` verification (default `CHANGELOG.md`) and optional external changelog repo publishing.
- `--skip-maintenance` / `--auto-commit`: skip git pull/fetch prep, or auto-commit pending tree changes before pulling.
- `--skip-storage-check`: bypass the pre-tag storage check. The check also skips `--no-tag` and `--no-push`, and previews without API calls in `--dry-run`.
- `--storage-warn-gb <n>` / `--max-repo-artifacts-gb <n>`: warn above the active artifact threshold (default 20 GiB) or abort before tagging above the optional hard limit (default 0, disabled). Positive organization Actions charges also warn.
- `--skip-precheck`: skip `cargo test` and `cargo check --release` before bumping.
- `--monitor` / `--monitor-interval <sec>` / `--release-wait <min>` / `--workflow <name>`: control tag-workflow polling and release wait timeout.
- `--assets <all|windows|windows-x64|linux|macos>`: select which asset set to require.
- `--auto-recover-wedged-job`: opt in to run-wide cancellation and single-job recovery under the checks in Step 4. The default only reports wedged jobs.
- `--wedged-job-timeout <sec>` / `--wedged-sibling-max-sec <sec>` / `--max-wedged-reruns <n>`: set the startup timeout (default 600 seconds), successful sibling runtime ceiling (default 120 seconds), and rerun cap per job name (default 2). Set the timeout to 0 to disable detection or the cap to 0 to keep reporting without reruns.
- `--macos-retry-backoff <sec>` / `--max-macos-retries <n>`: control backoff (default `60`s) and retry limit (default `0`, unlimited) when retrying transient hosted macOS runner outages via `gh run rerun --failed`.
- `--set-prerelease` / `--no-prerelease` / `--keep-draft`: override channel policy or leave the release as a draft.
- `--no-tag` / `--no-push` / `--allow-empty` / `--dry-run` / `--yes`: partial or preview execution.

## Guardrails

- Never run `publish-release` unless the user explicitly asked to publish a release.
- Never link ShareX GPUI releases to `https://getsharex.com/changelog` or push GPUI entries to `../sharex.github.io/changelog.md`; embed the GPUI changelog inline from `CHANGELOG.md`.
- Never rewrite existing maintainer lines in `CHANGELOG.md` (`sharex-changelog` rule).
- Never modify dependency versions in `Cargo.toml` - `bump-version-commit-tag.sh` updates only `[workspace.package] version`.
- Never use bare `gh repo view` without `--repo` to infer the target repository; `resolve-github-repo.sh` resolves from the `origin` remote URL first.
- Never publish a release of `ShareX/ShareX-GPUI` without `sharex-release.json` on it: the updater of 0.4.1 and earlier requires it.
- Abort on detached HEAD, non-`X.Y.Z` versions, or existing local/remote `vX.Y.Z` tags.
- Report the final version, commit hash, branch/tag push status, workflow run URL, release URL, verified asset count, release channel, and changelog push status.

## Windows pre-tag and live upgrade checklist

- **Before tagging UI, global hotkey, or tray changes:** On a Windows test machine, run `./packaging/windows/package-windows.ps1 -Arch x64 -SkipSetup`. Unpack the portable ZIP, launch ShareX, check the tray icon, and trigger a capture with a global hotkey.
- **During a live Windows upgrade:** Ask the old `sharex.exe` to exit and wait briefly. If it is still running, confirm its executable path matches the installation being upgraded and force-stop that process by its ID. Verify it has exited before launching the new binary. Never stop a process by the name `ShareX.exe` alone.

## Known Foot-Guns

- **Old Windows process still running after an upgrade:** Follow the [live upgrade checklist](#windows-pre-tag-and-live-upgrade-checklist) before launching the replacement.

- **Workspace version in `Cargo.toml`:** `crates/sharex/Cargo.toml` and `crates/sharex-app/Cargo.toml` use `version.workspace = true`, so `env!("CARGO_PKG_VERSION")` across `sharex` and `sharex-app` (`update_check::CURRENT_VERSION`) comes from `[workspace.package] version` in root `Cargo.toml`. Always sync `Cargo.lock` after bumping so `--locked` CI builds pass.
- **`update_check.rs` checks `ShareX/ShareX-GPUI` releases:** A stable tag `vX.Y.Z` of `ShareX/ShareX-GPUI` is published as a stable release and as the latest one (`--prerelease=false --latest`), so the app of the stable channel finds it. Only a tag that names a pre-release (`vX.Y.Z-rc1`, `vX.Y.Z-alpha2`, `vX.Y.Z-beta1`) is a pre-release, and the app leaves the pre-releases alone unless it is asked for them. Pass `--set-prerelease` or `--no-prerelease` to settle the channel by hand.
- **Uncommitted `CHANGELOG.md` before Step 1:** `run-release-sequence.sh` allows `CHANGELOG.md` to be the only modified file during Step 1 maintenance and stages it alongside `Cargo.toml` and `Cargo.lock` in Step 3 so the release tag includes it. Any other dirty file still aborts Step 1 unless `--auto-commit` is passed.

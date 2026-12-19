---
name: publish-release
description: Publish a requested ShareX release from ShareX-GPUI: update the changelog with sharex-changelog, bump Cargo.toml version, tag vX.Y.Z, monitor CI, verify ShareX-named release assets and the release manifest, sign the manifest when asked, apply channel policy, and publish the changelog. Local builds or packaging do not authorize publishing.
---

# ShareX Publish Release

Use this skill only when explicitly asked to publish a ShareX release. Local builds or packaging requests do not authorize bumping versions, pushing tags, or publishing GitHub releases.

Release asset names, titles, and release-body format follow `https://github.com/ShareX/ShareX.git` (`.github/workflows/build.yml` and `.github/workflows/platform.yml`). See [references/artifact-naming.md](references/artifact-naming.md) for the complete asset matrix and Windows PowerShell fallback.

> [!NOTE]
> `.github/workflows/release.yml` (`name: Release`) builds and packages Windows, macOS, and Linux release assets on `v*` tags (matching `--workflow Release` by default), and `.github/workflows/ci.yml` (`name: CI`) runs the PR/branch/nightly CI checks. A manual dispatch of `release.yml` (choose `profile` and `platforms`) only stages run artifacts; it never signs or publishes a GitHub release.

## Overview

Run the release sequence in strict order. Write the changelog section (Step 2, using `../sharex-changelog/SKILL.md`) **before** passing `--assume-changelog-done` to `run-release-sequence.sh`; the script refuses to bump or tag until `../sharex.github.io/changelog.md` contains the `vX.Y.Z` section.

1. **Step 1 — Maintenance & git safety:** Verify HEAD is not detached, checkout is on the release branch (`rust` by default), working tree is clean (refuses dirty trees unless `--auto-commit` is passed), fetch tags from `origin`, and fast-forward pull (`git pull --ff-only`).
2. **Step 2 — Changelog via `sharex-changelog` (`.agents/skills/sharex-changelog/SKILL.md`):**
   - Resolve the target release version (`Cargo.toml` `[workspace.package] version` + `--bump auto|x|y|z`, `--version X.Y.Z`, or `--no-bump`). Under [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/#specification), `--bump auto` infers `x` (major) on `!` or uppercase `BREAKING CHANGE:` / `BREAKING-CHANGE:`, `y` (minor) on `feat`, and `z` (patch) otherwise.
   - Follow `.agents/skills/sharex-changelog/SKILL.md` to draft and insert `## [ShareX X.Y.Z](https://github.com/<owner>/<repo>/releases/tag/vX.Y.Z) - YYYY-MM-DD {#vX.Y.Z}` into `../sharex.github.io/changelog.md` (override with `--changelog-path`).
   - Do **not** commit or push `../sharex.github.io` yet. Step 2 leaves it edited locally; Step 7b commits and pushes `changelog.md` only after the GitHub release succeeds and all assets are verified.
   - `run-release-sequence.sh` checks `changelog.md` for `ShareX X.Y.Z` / `{#vX.Y.Z}` and aborts if missing (pass `--skip-changelog` only for an explicit bypass).
3. **Step 3 — Build pre-check, version bump, commit, and tag (`bump-version-commit-tag.sh`):**
   - Run pre-checks (`cargo test --workspace --lib --tests --bins --locked --profile ci` and `cargo check --release -p sharex -p sharex-launcher -p sharex-trigger -p sharex-native-messaging-host --locked` and `python3 scripts/third-party-notices.py --check`, which checks the notices can be written, skip with `--skip-precheck`).
   - Update `[workspace.package] version = "X.Y.Z"` in root `Cargo.toml` and sync `Cargo.lock`.
   - Verify `vX.Y.Z` does not already exist locally or on the push remote.
   - Commit `Cargo.toml` and `Cargo.lock` with `chore(release): vX.Y.Z` (validated against Conventional Commits 1.0.0), push the branch, and create + push annotated tag `vX.Y.Z`.
4. **Step 4 — Monitor tag workflow (`--monitor`):**
   - Locate the tag-triggered run for `vX.Y.Z` and poll every 120 seconds (`--monitor-interval`) until completion.
5. **Step 5 — Failure recovery:**
   - On workflow failure, `run-release-sequence.sh` downloads the first failing job's log to `release-run-<run-id>-job-<job-id>.log`.
   - Fix the root cause in code or workflow, commit and push the fix, and retry with the **next patch version** (`--bump z`). Never reuse a failed tag.
6. **Step 6 — Verify release assets, the manifest & release body:**
   - Wait for GitHub release `vX.Y.Z` (`--release-wait 30` minutes).
   - Verify all expected `ShareX-X.Y.Z-*` assets for the requested target set (`--assets all|windows|windows-x64|linux|macos`, default `all`).
   - Verify the release manifest `sharex-release.json` is on the release: it is the one file the updater reads before it installs anything, so a release of `ShareX/ShareX-GPUI` without it cannot be installed.
   - Ensure the release body contains `**Changelog:** https://getsharex.com/changelog#vX.Y.Z` and the sorted `| File | SHA256 |` checksum table (matching `ShareX/ShareX` `build.yml`).
   - **Step 6b — sign the release manifest (`--sign-release`):** dispatch `.github/workflows/sign-release.yml` from the tag of the release (`gh workflow run sign-release.yml --ref vX.Y.Z -f tag=vX.Y.Z`; the `release-signing` environment only lets `v*` tags deploy), wait for the run, and verify `sharex-release.json.sig` is on the release. The workflow waits for a reviewer in the `release-signing` environment before the key is given out, so this step can take a while. The signature is put on the release **before** Step 7 publishes it: the updater refuses a manifest that is not signed, and a published release is what it reads. Without `--sign-release` the script only reports a missing signature and goes on.
7. **Step 7 — Apply release channel policy & publish changelog:**
   - **Channel policy (default):**
     - `ShareX/ShareX-GPUI` → **Release / latest** for a stable tag `vX.Y.Z` (`--prerelease=false --latest`), so the people on the Release channel get the update
     - A tag that names a pre-release (`vX.Y.Z-rc1`, `vX.Y.Z-alpha2`, `vX.Y.Z-beta1`) → **Pre-release** on every repository (`--prerelease --latest=false`)
     - `ShareX/ShareX` → **Release / latest** (`--prerelease=false --latest`)
     - Override with `--set-prerelease` or `--no-prerelease`. Publishes draft releases (`--draft=false`) unless `--keep-draft` is passed, and verifies latest via `gh api repos/<owner>/<repo>/releases/latest`.
   - **Publish changelog:** In `../sharex.github.io`, commits `changelog.md` as `docs(changelog): add ShareX X.Y.Z` and pushes to `origin HEAD` (skip with `--no-changelog-push`).

## Primary Command

From the `ShareX-GPUI` repository root, after writing the `sharex-changelog` entry in `../sharex.github.io/changelog.md`:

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
- `--assume-changelog-done` / `--skip-changelog` / `--changelog-path <path>` / `--no-changelog-push`: control `sharex-changelog` integration and `../sharex.github.io` publishing.
- `--skip-maintenance` / `--auto-commit`: skip git pull/fetch prep, or auto-commit pending tree changes before pulling.
- `--skip-precheck`: skip `cargo test` and `cargo check --release` before bumping.
- `--monitor` / `--monitor-interval <sec>` / `--release-wait <min>` / `--workflow <name>`: control tag-workflow polling and release wait timeout.
- `--assets <all|windows|windows-x64|linux|macos>`: select which `ShareX/ShareX` asset matrix to require.
- `--sign-release`: sign the release manifest with `.github/workflows/sign-release.yml` before the release is published, and require `sharex-release.json.sig` on it.
- `--set-prerelease` / `--no-prerelease` / `--keep-draft`: override channel policy or leave the release as a draft.
- `--no-tag` / `--no-push` / `--allow-empty` / `--dry-run` / `--yes`: partial or preview execution.

## Guardrails

- Never run `publish-release` unless the user explicitly asked to publish a release.
- Never commit or push `../sharex.github.io/changelog.md` before the GitHub release succeeds and all required assets are verified.
- Never rewrite existing maintainer lines in `changelog.md` (`sharex-changelog` rule).
- Never modify dependency versions in `Cargo.toml` — `bump-version-commit-tag.sh` updates only `[workspace.package] version`.
- Never use bare `gh repo view` without `--repo` to infer the target repository; `resolve-github-repo.sh` resolves from the `origin` remote URL first.
- Never publish a release of `ShareX/ShareX-GPUI` without `sharex-release.json` on it, and never publish one whose manifest is not signed: the updater refuses both.
- Abort on detached HEAD, non-`X.Y.Z` versions, or existing local/remote `vX.Y.Z` tags.
- Report the final version, commit hash, branch/tag push status, workflow run URL, release URL, verified asset count, release channel, and changelog push status.

## Known Foot-Guns

- **Workspace version in `Cargo.toml`:** `crates/sharex/Cargo.toml` and `crates/sharex-app/Cargo.toml` use `version.workspace = true`, so `env!("CARGO_PKG_VERSION")` across `sharex` and `sharex-app` (`update_check::CURRENT_VERSION`) comes from `[workspace.package] version` in root `Cargo.toml`. Always sync `Cargo.lock` after bumping so `--locked` CI builds pass.
- **`update_check.rs` checks `ShareX/ShareX-GPUI` releases:** A stable tag `vX.Y.Z` of `ShareX/ShareX-GPUI` is published as a stable release and as the latest one (`--prerelease=false --latest`), so the app of the stable channel finds it. Only a tag that names a pre-release (`vX.Y.Z-rc1`, `vX.Y.Z-alpha2`, `vX.Y.Z-beta1`) is a pre-release, and the app leaves the pre-releases alone unless it is asked for them. Pass `--set-prerelease` or `--no-prerelease` to settle the channel by hand.
- **Dirty `sharex.github.io` working tree:** Step 7b stages and commits only `changelog.md` (and refuses to push if `changelog.md` is missing the `vX.Y.Z` section), so unrelated draft edits in `../sharex.github.io` are left alone.

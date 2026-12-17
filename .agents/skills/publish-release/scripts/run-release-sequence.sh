#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: run-release-sequence.sh [sequence-options] [-- bump-script-options]

Run the ShareX-GPUI release flow in strict order:
  1) Git maintenance & clean-tree verification
  2) sharex-changelog verification (`../sharex.github.io/changelog.md`)
  3) Build/test pre-check + version bump, commit, push, and tag (`vX.Y.Z`)
  4) Optional: monitor tag-triggered release workflow (`--monitor`)
  5) Verify ShareX-named release assets, the release manifest & standard release body
  6) Optional: sign the release manifest (`--sign-release`, before the release is published)
  7) Apply release channel policy (`--prerelease` / `--latest`)
  8) Publish updated `changelog.md` in `../sharex.github.io`

Sequence options:
  --skip-maintenance             Skip Step 1 git pull/fetch prep
  --auto-commit                  Auto-commit dirty working tree before maintenance pull
  --assume-changelog-done        Skip Step 2 interactive prompt (still verifies changelog.md)
  --skip-changelog               Bypass Step 2 changelog verification and Step 7b push
  --changelog-path <path>        Path to changelog.md (default: ../sharex.github.io/changelog.md)
  --no-changelog-push            Do not commit/push changelog.md after release succeeds
  --skip-precheck                Skip cargo test / cargo check --release before bumping
  --monitor                      Poll the tag-triggered GitHub workflow until completion
  --monitor-interval <sec>       Poll interval in seconds (default: 120)
  --release-wait <minutes>       Max minutes to wait for GitHub release creation (default: 30)
  --workflow <name>              GitHub workflow name or file for tag runs (default: Release)
  --assets <set>                 Required asset set: all, windows, windows-x64, linux, macos (default: all)
  --sign-release                 Sign the release manifest with sign-release.yml before the release is published
  --repo <owner/name>            GitHub repository override (default: inferred from origin URL)
  --push-remote <name>           Git remote for branch/tag push (default: origin)
  --branch <name>                Required branch name (default: rust)
  --set-prerelease               Force GitHub release as pre-release
  --no-prerelease                Force GitHub release as stable (latest)
  --keep-draft                   Keep GitHub release in draft state instead of publishing
  -h, --help                     Show this help

Pass-through options for bump-version-commit-tag.sh:
  --bump <auto|x|y|z|major|minor|patch>, --version <X.Y.Z>, --no-bump,
  --summary <text>, --yes, --dry-run, --no-tag, --no-push, --allow-empty
USAGE
}

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)"
# shellcheck source=resolve-github-repo.sh
source "$SCRIPT_DIR/resolve-github-repo.sh"
# shellcheck source=conventional-commits.sh
source "$SCRIPT_DIR/conventional-commits.sh"

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Error: required command not found: $1" >&2
    exit 1
  fi
}

read_workspace_version() {
  local cargo_toml="$1"
  python3 - "$cargo_toml" <<'PY'
import re
import sys
from pathlib import Path

text = Path(sys.argv[1]).read_text(encoding="utf-8")
in_section = False
for line in text.splitlines():
    stripped = line.strip()
    if stripped.startswith("["):
        in_section = (stripped == "[workspace.package]")
        continue
    if in_section:
        m = re.match(r'^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*(?:#.*)?$', stripped)
        if m:
            print(m.group(1))
            sys.exit(0)
print("Error: [workspace.package] version = \"X.Y.Z\" not found", file=sys.stderr)
sys.exit(1)
PY
}

passthrough_has_flag() {
  local flag="$1"
  local arg
  for arg in "${PASSTHROUGH_ARGS[@]+"${PASSTHROUGH_ARGS[@]}"}"; do
    if [[ "$arg" == "$flag" ]]; then
      return 0
    fi
  done
  return 1
}

passthrough_flag_value() {
  local flag="$1"
  local i
  local count=${#PASSTHROUGH_ARGS[@]}
  for ((i = 0; i < count; i++)); do
    if [[ "${PASSTHROUGH_ARGS[$i]}" == "$flag" && $((i + 1)) -lt $count ]]; then
      echo "${PASSTHROUGH_ARGS[$((i + 1))]}"
      return 0
    fi
  done
  return 1
}

resolve_release_target_version() {
  local current explicit bump major minor patch
  current="$(read_workspace_version "Cargo.toml")"

  explicit="$(passthrough_flag_value "--version" || true)"
  if [[ -n "$explicit" ]]; then
    if [[ ! "$explicit" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
      echo "Error: invalid --version '$explicit'. Expected X.Y.Z" >&2
      exit 1
    fi
    RELEASE_TARGET_VERSION="$explicit"
    return 0
  fi

  if passthrough_has_flag "--no-bump"; then
    RELEASE_TARGET_VERSION="$current"
    return 0
  fi

  bump="$(passthrough_flag_value "--bump" || true)"
  if [[ -z "$bump" ]]; then
    read -r -p "Select bump type [auto, x=major, y=minor, z=patch] (default auto): " bump </dev/tty
    bump="${bump:-auto}"
    PASSTHROUGH_ARGS+=("--bump" "$bump")
  fi

  case "$(printf '%s' "$bump" | tr '[:upper:]' '[:lower:]')" in
    auto)
      bump="$(infer_semver_bump_from_commits "$(latest_version_commit_range)")"
      ;;
  esac

  IFS='.' read -r major minor patch <<< "$current"
  case "$(printf '%s' "$bump" | tr '[:upper:]' '[:lower:]')" in
    x|major) RELEASE_TARGET_VERSION="$((major + 1)).0.0" ;;
    y|minor) RELEASE_TARGET_VERSION="${major}.$((minor + 1)).0" ;;
    z|patch) RELEASE_TARGET_VERSION="${major}.${minor}.$((patch + 1))" ;;
    *)
      echo "Error: invalid bump type '$bump'. Use auto/x/y/z (or major/minor/patch)." >&2
      exit 1
      ;;
  esac
}

run_maintenance_step() {
  echo "Step 1: running git maintenance on branch '$TARGET_BRANCH'..."
  if [[ -n "$(git status --short)" ]]; then
    if [[ $AUTO_COMMIT -eq 1 ]]; then
      echo "Auto-committing pending changes before maintenance pull..."
      git add -A
      git commit -m "chore(release): commit pending changes before release maintenance"
    else
      echo "Error: working tree is dirty. Commit/stash changes or pass --auto-commit." >&2
      git status --short >&2
      exit 1
    fi
  fi

  git fetch --tags --quiet "$PUSH_REMOTE"
  git pull --ff-only "$PUSH_REMOTE" "$TARGET_BRANCH"
}

changelog_has_version_section() {
  local changelog="$1"
  local version="$2"
  local escaped="${version//./\\.}"
  grep -Eq "^## (\[ShareX ${escaped}\]|ShareX ${escaped}|\[v${escaped}\]|v${escaped})([^0-9.]|$)|\{#v${escaped}\}" "$changelog"
}

run_changelog_step() {
  local target_version="$1"
  local last_tag=""

  if [[ $SKIP_CHANGELOG -eq 1 ]]; then
    echo "Step 2 skipped by request (--skip-changelog)."
    return 0
  fi

  echo "Step 2: verifying sharex-changelog section for ShareX $target_version in $CHANGELOG_PATH..."
  if [[ $ASSUME_CHANGELOG_DONE -eq 0 ]]; then
    last_tag="$(git tag --merged HEAD --list 'v[0-9]*' --sort=-v:refname | head -n 1 || true)"
    echo "Changelog skill : $CHANGELOG_SKILL"
    echo "Changelog file  : $CHANGELOG_PATH"
    if [[ -n "$last_tag" ]]; then
      echo "Commit range    : $last_tag..HEAD"
      git --no-pager log "${last_tag}..HEAD" --no-merges --reverse --date=short --format='  %h | %an | %ad | %s'
    else
      echo "Commit range    : <no prior v* tag found>"
      git --no-pager log -n 30 --no-merges --reverse --date=short --format='  %h | %an | %ad | %s'
    fi
    echo "Write '## [ShareX ${target_version}](https://github.com/${GH_TARGET_REPO}/releases/tag/v${target_version}) - $(date +%Y-%m-%d) {#v${target_version}}' in $CHANGELOG_PATH."
    read -r -p "Type 'done' after updating $CHANGELOG_PATH: " response </dev/tty
    if [[ "$response" != "done" ]]; then
      echo "Aborted: changelog step not confirmed."
      exit 1
    fi
  fi

  if [[ ! -f "$CHANGELOG_PATH" ]]; then
    echo "Error: changelog file not found: $CHANGELOG_PATH (pass --changelog-path or --skip-changelog)." >&2
    exit 1
  fi

  if ! changelog_has_version_section "$CHANGELOG_PATH" "$target_version"; then
    echo "Error: $CHANGELOG_PATH has no section for ShareX $target_version / {#v$target_version}." >&2
    echo "Run $CHANGELOG_SKILL first, or pass --skip-changelog to bypass." >&2
    exit 1
  fi

  echo "Step 2 verified: $CHANGELOG_PATH contains ShareX $target_version."
}

run_precheck_step() {
  if [[ $SKIP_PRECHECK -eq 1 ]]; then
    echo "Step 3 pre-check skipped (--skip-precheck)."
    return 0
  fi
  if passthrough_has_flag "--dry-run"; then
    echo "[dry-run] Would run: cargo test --workspace --lib --tests --bins --locked --profile ci"
    echo "[dry-run] Would run: cargo check --release -p sharex -p sharex-launcher -p sharex-trigger -p sharex-native-messaging-host --locked"
    echo "[dry-run] Would run: python3 scripts/third-party-notices.py --check"
    return 0
  fi

  echo "Step 3 pre-check: running workspace tests (--profile ci) and release compile check..."
  cargo test --workspace --lib --tests --bins --locked --profile ci
  cargo check --release -p sharex -p sharex-launcher -p sharex-trigger -p sharex-native-messaging-host --locked
  python3 scripts/third-party-notices.py --check
}

find_tag_run_id() {
  local workflow_name="$1"
  local tag_name="$2"
  local gh_repo="$3"
  local attempt=1
  local max_attempts=30
  local run_id=""

  while [[ $attempt -le $max_attempts ]]; do
    run_id="$(gh run list \
      --repo "$gh_repo" \
      --workflow "$workflow_name" \
      --limit 50 \
      --json databaseId,headBranch \
      --jq "map(select(.headBranch==\"$tag_name\"))[0].databaseId // empty" 2>/dev/null || true)"

    if [[ -n "$run_id" ]]; then
      echo "$run_id"
      return 0
    fi

    echo "Waiting for workflow '$workflow_name' run on $tag_name (attempt $attempt/$max_attempts)..." >&2
    sleep 10
    attempt=$((attempt + 1))
  done

  return 1
}

monitor_release_run() {
  local run_id="$1"
  local interval="$2"
  local gh_repo="$3"
  local line="" status="" conclusion="" run_url=""
  local failed_job_id="" failed_job_name="" log_file=""

  while true; do
    line="$(gh run view "$run_id" --repo "$gh_repo" --json status,conclusion,url --jq '[.status, (.conclusion // "n/a"), .url] | @tsv')"
    IFS=$'\t' read -r status conclusion run_url <<< "$line"
    echo "Run $run_id: status=$status conclusion=$conclusion url=$run_url"

    if [[ "$status" == "completed" ]]; then
      if [[ "$conclusion" == "success" ]]; then
        echo "Release workflow succeeded."
        return 0
      fi

      failed_job_id="$(gh run view "$run_id" --repo "$gh_repo" --json jobs --jq '.jobs[] | select(.conclusion=="failure") | .databaseId' | head -n 1 || true)"
      failed_job_name="$(gh run view "$run_id" --repo "$gh_repo" --json jobs --jq '.jobs[] | select(.conclusion=="failure") | .name' | head -n 1 || true)"
      if [[ -n "$failed_job_id" ]]; then
        log_file="release-run-${run_id}-job-${failed_job_id}.log"
        echo "First failing job: ${failed_job_name:-unknown} ($failed_job_id)" >&2
        gh run view "$run_id" --repo "$gh_repo" --job "$failed_job_id" --log > "$log_file" 2>&1 || true
        echo "Saved failing job log to: $log_file" >&2
      fi
      return 1
    fi

    sleep "$interval"
  done
}

wait_for_release() {
  local tag_name="$1"
  local gh_repo="$2"
  local attempt=1
  local max_attempts=$(( RELEASE_WAIT_MINUTES * 6 ))

  while [[ $attempt -le $max_attempts ]]; do
    if gh release view "$tag_name" --repo "$gh_repo" --json url >/dev/null 2>&1; then
      return 0
    fi
    echo "Waiting for release $tag_name on $gh_repo (attempt $attempt/$max_attempts)..."
    sleep 10
    attempt=$((attempt + 1))
  done

  return 1
}

expected_release_asset_names() {
  local version="$1"
  local asset_set="$2"

  case "$asset_set" in
    windows-x64)
      cat <<EOF
ShareX-${version}-setup-x64.exe
ShareX-${version}-portable-x64.zip
EOF
      ;;
    windows)
      cat <<EOF
ShareX-${version}-setup-x64.exe
ShareX-${version}-portable-x64.zip
ShareX-${version}-setup-arm64.exe
ShareX-${version}-portable-arm64.zip
EOF
      ;;
    macos)
      cat <<EOF
ShareX-${version}-macos-arm64.dmg
ShareX-${version}-macos-arm64.zip
EOF
      ;;
    linux)
      cat <<EOF
ShareX-${version}-linux-x64.tar.gz
ShareX-${version}-linux-x64.deb
ShareX-${version}-linux-x64.rpm
ShareX-${version}-linux-x64.AppImage
ShareX-${version}-linux-arm64.tar.gz
ShareX-${version}-linux-arm64.deb
ShareX-${version}-linux-arm64.rpm
ShareX-${version}-linux-arm64.AppImage
EOF
      ;;
    all)
      cat <<EOF
ShareX-${version}-setup-x64.exe
ShareX-${version}-portable-x64.zip
ShareX-${version}-setup-arm64.exe
ShareX-${version}-portable-arm64.zip
ShareX-${version}-macos-arm64.dmg
ShareX-${version}-macos-arm64.zip
ShareX-${version}-linux-x64.tar.gz
ShareX-${version}-linux-x64.deb
ShareX-${version}-linux-x64.rpm
ShareX-${version}-linux-x64.AppImage
ShareX-${version}-linux-arm64.tar.gz
ShareX-${version}-linux-arm64.deb
ShareX-${version}-linux-arm64.rpm
ShareX-${version}-linux-arm64.AppImage
EOF
      ;;
    *)
      echo "Error: invalid --assets set '$asset_set' (expected all, windows, windows-x64, linux, macos)." >&2
      exit 1
      ;;
  esac
}

# The manifest of the release: the one file the updater reads before it installs anything. It is written by the
# build workflow, so a release of ShareX-GPUI without it cannot be installed by the updater.
manifest_asset_names() {
  local gh_repo="$1"

  if [[ "$gh_repo" == "ShareX/ShareX-GPUI" ]]; then
    echo "sharex-release.json"
  fi
}

# The names the release has to hold: the ShareX assets of the requested set, and the manifest of the release when
# the repository is one the updater reads.
required_release_asset_names() {
  local version="$1"
  local gh_repo="$2"

  expected_release_asset_names "$version" "$ASSET_SET"
  manifest_asset_names "$gh_repo"
}

# The signature of the manifest of the release. The updater refuses a manifest that is not signed, so the signature
# is required when it was asked for, and it is reported when it was not.
verify_release_signature() {
  local tag_name="$1"
  local gh_repo="$2"
  local attempt=1 max_attempts=18
  local assets_json="" signed="false"

  if [[ "$gh_repo" != "ShareX/ShareX-GPUI" ]]; then
    return 0
  fi

  while [[ $attempt -le $max_attempts ]]; do
    assets_json="$(gh release view "$tag_name" --repo "$gh_repo" --json assets)"
    if printf '%s' "$assets_json" | jq -e '.assets | any(.name == "sharex-release.json.sig")' >/dev/null; then
      signed="true"
      break
    fi

    # Without a signing run there is nothing to wait for: the signature is only reported.
    if [[ $SIGN_RELEASE -eq 0 ]]; then
      break
    fi

    sleep 10
    attempt=$((attempt + 1))
  done

  if [[ "$signed" == "true" ]]; then
    echo "Verified the signature of the release manifest on $tag_name."
    return 0
  fi

  if [[ $SIGN_RELEASE -eq 1 ]]; then
    echo "Error: the release $tag_name on $gh_repo has no sharex-release.json.sig." >&2
    exit 1
  fi

  echo "Warning: the release $tag_name on $gh_repo has no sharex-release.json.sig." >&2
  echo "         The updater refuses a manifest that is not signed: run the release with --sign-release, or" >&2
  echo "         dispatch .github/workflows/sign-release.yml with the tag of the release." >&2
}

# The signing of the manifest of the release: the workflow that signs it is dispatched with the tag of the release,
# and it waits for a reviewer in the release-signing environment before the key is given out.
sign_release_manifest() {
  local tag_name="$1"
  local gh_repo="$2"
  local before_id="" run_id="" attempt=1 max_attempts=30

  require_cmd gh

  if [[ "$gh_repo" != "ShareX/ShareX-GPUI" ]]; then
    echo "Error: the signing workflow is for ShareX/ShareX-GPUI, not for $gh_repo." >&2
    exit 1
  fi

  echo "Step 6b: signing the release manifest of $tag_name..."

  # The run that was there before the dispatch is remembered, so the run of this release is not mistaken for it.
  before_id="$(gh run list \
    --repo "$gh_repo" \
    --workflow sign-release.yml \
    --event workflow_dispatch \
    --limit 1 \
    --json databaseId \
    --jq '.[0].databaseId // empty' 2>/dev/null || true)"

  # It runs from the tag: the release-signing environment lets only `v*` tags deploy to it. The workflow checks the
  # tag is on rust and takes the public key from rust, whatever ref it runs from.
  if ! gh workflow run sign-release.yml --repo "$gh_repo" --ref "$tag_name" -f "tag=$tag_name"; then
    echo "Error: could not dispatch sign-release.yml for $tag_name." >&2
    exit 1
  fi

  while [[ $attempt -le $max_attempts ]]; do
    run_id="$(gh run list \
      --repo "$gh_repo" \
      --workflow sign-release.yml \
      --event workflow_dispatch \
      --limit 5 \
      --json databaseId \
      --jq '.[0].databaseId // empty' 2>/dev/null || true)"

    if [[ -n "$run_id" && "$run_id" != "$before_id" ]]; then
      break
    fi

    echo "Waiting for the signing run of $tag_name (attempt $attempt/$max_attempts)..."
    sleep 5
    attempt=$((attempt + 1))
  done

  if [[ -z "$run_id" || "$run_id" == "$before_id" ]]; then
    echo "Error: the signing run of $tag_name was not found after it was dispatched." >&2
    exit 1
  fi

  echo "Signing run: $run_id"
  if ! monitor_release_run "$run_id" "$MONITOR_INTERVAL" "$gh_repo"; then
    echo "Error: the signing workflow of $tag_name failed: the release is not signed." >&2
    exit 1
  fi

  verify_release_signature "$tag_name" "$gh_repo"
}

verify_release_assets() {
  local tag_name="$1"
  local gh_repo="$2"
  local version="${tag_name#v}"
  local assets_json="" missing_list="" expected="" asset_count=0
  local attempt=1 max_attempts=36

  require_cmd jq
  if ! wait_for_release "$tag_name" "$gh_repo"; then
    echo "Error: release $tag_name was not found on $gh_repo." >&2
    exit 1
  fi

  while [[ $attempt -le $max_attempts ]]; do
    assets_json="$(gh release view "$tag_name" --repo "$gh_repo" --json assets)"
    asset_count="$(printf '%s' "$assets_json" | jq '.assets | length')"
    missing_list=""

    while IFS= read -r expected; do
      [[ -z "$expected" ]] && continue
      if ! printf '%s' "$assets_json" | jq -e --arg name "$expected" '.assets | any(.name == $name)' >/dev/null; then
        missing_list+="${expected}"$'\n'
      fi
    done < <(required_release_asset_names "$version" "$gh_repo")

    if [[ -z "$missing_list" ]]; then
      echo "Verified all expected release assets on $gh_repo for $tag_name (set=$ASSET_SET, count=$asset_count)."
      return 0
    fi

    echo "Waiting for release assets on $gh_repo/$tag_name (attempt $attempt/$max_attempts, found $asset_count)..."
    printf '%s' "$missing_list" | sed '/^$/d' | sed 's/^/  missing: /'
    sleep 10
    attempt=$((attempt + 1))
  done

  echo "Error: release $tag_name on $gh_repo is missing required ShareX assets:" >&2
  printf '%s' "$missing_list" | sed '/^$/d' | sed 's/^/  missing: /' >&2
  exit 1
}

ensure_release_body_and_title() {
  local tag_name="$1"
  local gh_repo="$2"
  local version="${tag_name#v}"
  local changelog_line="**Changelog:** https://getsharex.com/changelog#${tag_name}"
  local release_json="" existing_body="" checksum_rows="" body_file=""

  # `gh release view` finds a draft too; the API's releases/tags/<tag> answers 404 for one, and the release is a draft
  # until Step 7 publishes it.
  release_json="$(gh release view "$tag_name" --repo "$gh_repo" --json body,assets)"
  existing_body="$(printf '%s' "$release_json" | jq -r '.body // ""')"

  if [[ "$existing_body" == *"$changelog_line"* ]]; then
    gh release edit "$tag_name" --repo "$gh_repo" --title "ShareX ${version}" >/dev/null
    echo "Release title & changelog link already present on $tag_name."
    return 0
  fi

  body_file="$(mktemp)"
  {
    printf '%s\n' "$changelog_line"
    if [[ -n "$existing_body" ]]; then
      printf '\n%s\n' "$existing_body"
    else
      checksum_rows="$(printf '%s' "$release_json" | jq -r '.assets | sort_by(.name)[] | "| \(.name) | `\((.digest // "pending") | sub("^sha256:"; ""))` |"')"
      if [[ -n "$checksum_rows" ]]; then
        printf '\n| File | SHA256 |\n| --- | --- |\n%s\n' "$checksum_rows"
      fi
    fi
  } > "$body_file"

  gh release edit "$tag_name" --repo "$gh_repo" --title "ShareX ${version}" --notes-file "$body_file" >/dev/null
  rm -f "$body_file"
  echo "Updated release title ('ShareX ${version}') and changelog link on $tag_name."
}

# The channel policy of a repository: a repository that publishes its stable tags as stable releases says so
# here, and every other repository publishes them as pre-releases.
default_prerelease_for_repo() {
  case "$1" in
    ShareX/ShareX) echo 0 ;;
    ShareX/ShareX-GPUI) echo 0 ;;
    *) echo 1 ;;
  esac
}

# Whether a tag names a pre-release: v1.2.3-rc1, v1.2.3-alpha2 and v1.2.3-beta1 are pre-releases, and v1.2.3 is a
# stable release. A tag that names a pre-release is a pre-release on every repository, whatever the policy of the
# repository is.
tag_is_prerelease() {
  [[ "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+-[0-9A-Za-z.-]+$ ]]
}

# The channel of a release: what the caller asked for, else the channel the tag names, else the policy of the
# repository.
resolve_channel() {
  local tag_name="$1"
  if [[ -n "$SET_PRERELEASE" ]]; then
    echo "$SET_PRERELEASE"
    return 0
  fi
  if tag_is_prerelease "$tag_name"; then
    echo 1
    return 0
  fi
  echo "$REPO_PRERELEASE"
}

apply_release_channel() {
  local tag_name="$1"
  local gh_repo="$2"
  local as_prerelease="$3"
  local draft_flag="--draft=false"
  local is_prerelease="" release_url=""

  if [[ $KEEP_DRAFT -eq 1 ]]; then
    draft_flag="--draft=true"
  fi

  if [[ "$as_prerelease" -eq 1 ]]; then
    echo "Applying channel policy: pre-release (draft=$KEEP_DRAFT) on $gh_repo..."
    gh release edit "$tag_name" --repo "$gh_repo" "$draft_flag" --prerelease --latest=false >/dev/null
    is_prerelease="$(gh release view "$tag_name" --repo "$gh_repo" --json isPrerelease --jq '.isPrerelease')"
    [[ "$is_prerelease" == "true" ]] || { echo "Error: release $tag_name was not marked pre-release." >&2; exit 1; }
  else
    echo "Applying channel policy: stable/latest (draft=$KEEP_DRAFT) on $gh_repo..."
    gh release edit "$tag_name" --repo "$gh_repo" "$draft_flag" --prerelease=false --latest >/dev/null
    is_prerelease="$(gh release view "$tag_name" --repo "$gh_repo" --json isPrerelease --jq '.isPrerelease')"
    [[ "$is_prerelease" == "false" ]] || { echo "Error: release $tag_name is still marked pre-release." >&2; exit 1; }
    if [[ $KEEP_DRAFT -eq 0 ]]; then
      if [[ "$(gh api "repos/${gh_repo}/releases/latest" --jq '.tag_name')" != "$tag_name" ]]; then
        echo "Error: release $tag_name was not marked latest." >&2
        exit 1
      fi
    fi
  fi

  release_url="$(gh release view "$tag_name" --repo "$gh_repo" --json url --jq '.url')"
  echo "Release ready: $release_url"
}

publish_changelog_repo() {
  local version="$1"
  local changelog_dir="" changelog_file=""

  if [[ $SKIP_CHANGELOG -eq 1 || $NO_CHANGELOG_PUSH -eq 1 ]]; then
    echo "Step 7b skipped: changelog repo commit/push disabled."
    return 0
  fi

  changelog_dir="$(cd "$(dirname "$CHANGELOG_PATH")" && pwd -P)"
  changelog_file="$(basename "$CHANGELOG_PATH")"

  if ! git -C "$changelog_dir" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    echo "Warning: $changelog_dir is not a git repo; skipping changelog push." >&2
    return 0
  fi

  if [[ -z "$(git -C "$changelog_dir" status --porcelain -- "$changelog_file")" ]]; then
    echo "Step 7b: $CHANGELOG_PATH has no uncommitted changes to commit."
    return 0
  fi

  git -C "$changelog_dir" add -- "$changelog_file"
  git -C "$changelog_dir" commit -m "docs(changelog): add ShareX ${version}"
  git -C "$changelog_dir" push origin HEAD
  echo "Published changelog commit to $changelog_dir."
}

SKIP_MAINTENANCE=0
AUTO_COMMIT=0
ASSUME_CHANGELOG_DONE=0
SKIP_CHANGELOG=0
CHANGELOG_PATH="../sharex.github.io/changelog.md"
NO_CHANGELOG_PUSH=0
SKIP_PRECHECK=0
MONITOR=0
MONITOR_INTERVAL=120
RELEASE_WAIT_MINUTES=30
WORKFLOW_NAME="Release"
ASSET_SET="all"
GH_TARGET_REPO=""
PUSH_REMOTE="origin"
TARGET_BRANCH="rust"
SET_PRERELEASE=""
KEEP_DRAFT=0
SIGN_RELEASE=0

PASSTHROUGH_ARGS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-maintenance)
      SKIP_MAINTENANCE=1
      shift
      ;;
    --auto-commit)
      AUTO_COMMIT=1
      shift
      ;;
    --assume-changelog-done)
      ASSUME_CHANGELOG_DONE=1
      shift
      ;;
    --skip-changelog)
      SKIP_CHANGELOG=1
      shift
      ;;
    --changelog-path)
      [[ $# -ge 2 ]] || { echo "Error: --changelog-path requires a path." >&2; exit 1; }
      CHANGELOG_PATH="$2"
      shift 2
      ;;
    --no-changelog-push)
      NO_CHANGELOG_PUSH=1
      shift
      ;;
    --skip-precheck)
      SKIP_PRECHECK=1
      shift
      ;;
    --monitor)
      MONITOR=1
      shift
      ;;
    --monitor-interval)
      [[ $# -ge 2 ]] || { echo "Error: --monitor-interval requires seconds." >&2; exit 1; }
      MONITOR_INTERVAL="$2"
      shift 2
      ;;
    --release-wait)
      [[ $# -ge 2 && "$2" =~ ^[1-9][0-9]*$ ]] || { echo "Error: --release-wait requires positive minutes." >&2; exit 1; }
      RELEASE_WAIT_MINUTES="$2"
      shift 2
      ;;
    --workflow)
      [[ $# -ge 2 ]] || { echo "Error: --workflow requires a workflow name or file." >&2; exit 1; }
      WORKFLOW_NAME="$2"
      shift 2
      ;;
    --assets)
      [[ $# -ge 2 ]] || { echo "Error: --assets requires a set name." >&2; exit 1; }
      ASSET_SET="$2"
      shift 2
      ;;
    --repo)
      [[ $# -ge 2 ]] || { echo "Error: --repo requires owner/name." >&2; exit 1; }
      GH_TARGET_REPO="$2"
      shift 2
      ;;
    --push-remote)
      [[ $# -ge 2 ]] || { echo "Error: --push-remote requires a remote name." >&2; exit 1; }
      PUSH_REMOTE="$2"
      PASSTHROUGH_ARGS+=("--push-remote" "$2")
      shift 2
      ;;
    --branch)
      [[ $# -ge 2 ]] || { echo "Error: --branch requires a branch name." >&2; exit 1; }
      TARGET_BRANCH="$2"
      PASSTHROUGH_ARGS+=("--branch" "$2")
      shift 2
      ;;
    --set-prerelease)
      SET_PRERELEASE=1
      shift
      ;;
    --no-prerelease)
      SET_PRERELEASE=0
      shift
      ;;
    --keep-draft)
      KEEP_DRAFT=1
      shift
      ;;
    --sign-release)
      SIGN_RELEASE=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    --)
      shift
      PASSTHROUGH_ARGS+=("$@")
      break
      ;;
    *)
      PASSTHROUGH_ARGS+=("$1")
      shift
      ;;
  esac
done

[[ "$MONITOR_INTERVAL" =~ ^[1-9][0-9]*$ ]] || { echo "Error: --monitor-interval must be positive." >&2; exit 1; }
expected_release_asset_names "0.0.0" "$ASSET_SET" >/dev/null

require_cmd git
require_cmd cargo
require_cmd python3

repo_root="$(git rev-parse --show-toplevel 2>/dev/null || true)"
[[ -n "$repo_root" ]] || { echo "Error: not inside a git repository." >&2; exit 1; }
cd "$repo_root"
repo_root="$(pwd -P)"

if ! GH_TARGET_REPO="$(resolve_github_repo_prefer_origin "$GH_TARGET_REPO")"; then
  echo "Error: could not resolve GitHub repo from origin. Pass --repo owner/name." >&2
  exit 1
fi
# The channel of the release is settled once the tag is known: a tag that names a pre-release is a pre-release,
# and a stable tag follows the policy of the repository.
REPO_PRERELEASE="$(default_prerelease_for_repo "$GH_TARGET_REPO")"

CHANGELOG_SKILL="$repo_root/.agents/skills/sharex-changelog/SKILL.md"
BUMP_SCRIPT="$repo_root/.agents/skills/publish-release/scripts/bump-version-commit-tag.sh"
[[ -f "$CHANGELOG_SKILL" ]] || { echo "Error: missing changelog skill: $CHANGELOG_SKILL" >&2; exit 1; }
[[ -x "$BUMP_SCRIPT" ]] || { echo "Error: missing or non-executable bump script: $BUMP_SCRIPT" >&2; exit 1; }

echo "GitHub repo target: $GH_TARGET_REPO"
echo "Release branch    : $TARGET_BRANCH (remote: $PUSH_REMOTE)"
echo "Release channel   : $([[ "$REPO_PRERELEASE" -eq 1 ]] && echo "pre-release" || echo "stable (latest)") for a stable tag (a -rc, -alpha or -beta tag is a pre-release)"
echo "Asset verification: $ASSET_SET"
echo "Manifest signing  : $([[ $SIGN_RELEASE -eq 1 ]] && echo "signed before the release is published" || echo "not signed (a missing signature is only reported)")"

if ! passthrough_has_flag "--branch"; then
  PASSTHROUGH_ARGS+=("--branch" "$TARGET_BRANCH")
fi

if [[ $SKIP_MAINTENANCE -eq 0 ]]; then
  run_maintenance_step
else
  echo "Step 1 skipped by request (--skip-maintenance)."
fi

RELEASE_TARGET_VERSION=""
resolve_release_target_version
run_changelog_step "$RELEASE_TARGET_VERSION"
run_precheck_step

echo "Step 3: bumping version, committing, and tagging..."
bash "$BUMP_SCRIPT" "${PASSTHROUGH_ARGS[@]}"

if passthrough_has_flag "--dry-run"; then
  echo "[dry-run] Would monitor workflow '$WORKFLOW_NAME', verify '$ASSET_SET' ShareX assets and the release manifest, sign the release manifest, set channel policy, and publish $CHANGELOG_PATH."
  exit 0
fi

if passthrough_has_flag "--no-tag" || passthrough_has_flag "--no-push"; then
  echo "Done: bump step completed without remote tag push."
  exit 0
fi

require_cmd gh
new_version="$(read_workspace_version "Cargo.toml")"
tag_name="v${new_version}"

SET_PRERELEASE="$(resolve_channel "$tag_name")"
echo "Release channel   : $([[ "$SET_PRERELEASE" -eq 1 ]] && echo "pre-release" || echo "stable (latest)") for $tag_name"

if [[ $MONITOR -eq 1 ]]; then
  echo "Step 4: monitoring workflow '$WORKFLOW_NAME' for tag $tag_name every ${MONITOR_INTERVAL}s..."
  run_id="$(find_tag_run_id "$WORKFLOW_NAME" "$tag_name" "$GH_TARGET_REPO" || true)"
  [[ -n "$run_id" ]] || { echo "Error: could not find workflow run for tag $tag_name." >&2; exit 1; }
  echo "Found workflow run: $run_id"
  if ! monitor_release_run "$run_id" "$MONITOR_INTERVAL" "$GH_TARGET_REPO"; then
    echo "Release workflow failed. Fix the root cause, commit/push, and retry with the next patch version." >&2
    exit 1
  fi
fi

echo "Step 5/6: verifying ShareX release assets, the release manifest, and the release body for $tag_name..."
verify_release_assets "$tag_name" "$GH_TARGET_REPO"
ensure_release_body_and_title "$tag_name" "$GH_TARGET_REPO"

# The signature is on the release before the release is published: a published release is what the updater reads.
if [[ $SIGN_RELEASE -eq 1 ]]; then
  sign_release_manifest "$tag_name" "$GH_TARGET_REPO"
else
  verify_release_signature "$tag_name" "$GH_TARGET_REPO"
fi

echo "Step 7: applying release channel policy and publishing changelog..."
apply_release_channel "$tag_name" "$GH_TARGET_REPO" "$SET_PRERELEASE"
publish_changelog_repo "$new_version"

echo "Release sequence completed for ShareX $new_version ($tag_name) on $GH_TARGET_REPO."

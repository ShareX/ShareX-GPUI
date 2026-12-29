#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: run-release-sequence.sh [sequence-options] [-- bump-script-options]

Run the ShareX-GPUI release flow in strict order:
  1) Git maintenance & clean-tree verification
  2) sharex-changelog verification (`CHANGELOG.md` in this repository)
  3) Build/test pre-check + version bump, commit (`Cargo.toml`, `Cargo.lock`, `CHANGELOG.md`), push, and tag (`vX.Y.Z`)
  4) Optional: monitor tag-triggered release workflow (`--monitor`)
  5) Failure recovery (manual; see SKILL.md)
  6) Verify ShareX-named release assets, the release manifest & inline changelog release body
  7) Apply release channel policy (`--prerelease` / `--latest`)
  7b) If an external `--changelog-path` repo was given, publish its commit

Sequence options:
  --skip-maintenance             Skip Step 1 git pull/fetch prep
  --auto-commit                  Auto-commit dirty working tree before maintenance pull
  --assume-changelog-done        Skip Step 2 interactive prompt (still verifies changelog file)
  --skip-changelog               Bypass Step 2 changelog verification and Step 7b push
  --changelog-path <path>        Path to changelog file (default: CHANGELOG.md)
  --no-changelog-push            Do not commit/push an external changelog repo after release succeeds
  --skip-precheck                Skip cargo test / cargo check --release before bumping
  --skip-storage-check           Skip the pre-tag Actions storage check
  --storage-warn-gb <n>          Warn above this active artifact size in GiB (default: 20)
  --max-repo-artifacts-gb <n>    Abort above this active artifact size in GiB (default: 0, disabled)
  --monitor                      Poll the tag-triggered GitHub workflow until completion
  --monitor-interval <sec>       Poll interval in seconds (default: 120)
  --release-wait <minutes>       Max minutes to wait for GitHub release creation (default: 30)
  --workflow <name>              GitHub workflow name or file for tag runs (default: Release)
  --assets <set>                 Required asset set: all, windows, windows-x64, linux, macos (default: all)
  --macos-retry-backoff <sec>    Backoff in seconds before retrying a hosted macOS runner outage (default: 60)
  --max-macos-retries <n>        Max hosted macOS runner outage retries; 0 means unlimited (default: 0)
  --auto-recover-wedged-job      Allow run cancellation and a single-job rerun only after safety checks
  --wedged-job-timeout <sec>     Report a job stuck at startup after this long (default: 600, 0 disables)
  --wedged-sibling-max-sec <sec>  Maximum successful sibling job runtime (default: 120)
  --max-wedged-reruns <n>        Maximum startup recovery reruns per job name (default: 2, 0 disables)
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

changelog_repo_relpath() {
  python3 - "$repo_root" "$CHANGELOG_PATH" <<'PY'
import sys
from pathlib import Path

root = Path(sys.argv[1]).resolve()
target = Path(sys.argv[2]).resolve()
try:
    rel = target.relative_to(root)
    print(rel.as_posix())
except ValueError:
    sys.exit(1)
PY
}

run_maintenance_step() {
  local dirty_other="" changelog_rel=""
  echo "Step 1: running git maintenance on branch '$TARGET_BRANCH'..."
  changelog_rel="$(changelog_repo_relpath 2>/dev/null || true)"
  if [[ -n "$(git status --short)" ]]; then
    if [[ -n "$changelog_rel" ]]; then
      dirty_other="$(git status --porcelain | awk -v allow="$changelog_rel" '{
        path = substr($0, 4)
        if (path != allow) print $0
      }')"
    else
      dirty_other="$(git status --porcelain)"
    fi

    if [[ -n "$dirty_other" ]]; then
      if [[ $AUTO_COMMIT -eq 1 ]]; then
        echo "Auto-committing pending changes before maintenance pull..."
        git add -A
        git commit -m "chore(release): commit pending changes before release maintenance"
      else
        echo "Error: working tree is dirty. Commit/stash changes or pass --auto-commit." >&2
        git status --short >&2
        exit 1
      fi
    else
      echo "Pending edit is limited to $changelog_rel; keeping it for the release commit."
    fi
  fi

  git fetch --tags --quiet "$PUSH_REMOTE"
  git pull --ff-only "$PUSH_REMOTE" "$TARGET_BRANCH"
}

changelog_has_version_section() {
  local changelog="$1"
  local version="$2"
  python3 "$repo_root/scripts/build-release-body.py" --check-changelog --version "$version" --changelog "$changelog"
}

run_changelog_step() {
  local target_version="$1"
  local last_tag="" changelog_rel=""

  if [[ $SKIP_CHANGELOG -eq 1 ]]; then
    echo "Step 2 skipped by request (--skip-changelog)."
    return 0
  fi

  echo "Step 2: verifying sharex-changelog section for ShareX $target_version in $CHANGELOG_PATH..."
  if [[ $ASSUME_CHANGELOG_DONE -eq 0 ]]; then
    last_tag="$(git describe --tags --abbrev=0 --match 'v[0-9]*' HEAD 2>/dev/null || true)"
    if [[ -z "$last_tag" ]]; then
      last_tag="$(git tag --merged HEAD --list 'v[0-9]*' --sort=-v:refname | head -n 1 || true)"
    fi
    echo "Changelog skill : $CHANGELOG_SKILL"
    echo "Changelog file  : $CHANGELOG_PATH"
    if [[ -n "$last_tag" ]]; then
      echo "Commit range    : $last_tag..HEAD"
      git --no-pager log "${last_tag}..HEAD" --no-merges --reverse --date=short --format='  %h | %an | %ad | %s'
    else
      echo "Commit range    : <no prior v* tag found>"
      git --no-pager log -n 30 --no-merges --reverse --date=short --format='  %h | %an | %ad | %s'
    fi
    echo "Write '## [ShareX ${target_version}](https://github.com/${GH_TARGET_REPO}/releases/tag/v${target_version}) - $(date +%Y-%m-%d)' in $CHANGELOG_PATH."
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
    echo "Error: $CHANGELOG_PATH has no section for ShareX $target_version." >&2
    echo "Run $CHANGELOG_SKILL first, or pass --skip-changelog to bypass." >&2
    exit 1
  fi

  changelog_rel="$(changelog_repo_relpath 2>/dev/null || true)"
  if [[ -n "$changelog_rel" ]]; then
    PASSTHROUGH_ARGS+=("--include-file" "$changelog_rel")
  fi

  echo "Step 2 verified: $CHANGELOG_PATH contains ShareX $target_version."
}

verify_target_sha() {
  local head remote_sha
  local remote_ref="refs/remotes/$PUSH_REMOTE/$TARGET_BRANCH"
  head="$(git rev-parse HEAD)"
  if [[ "$head" != "$LOCKED_TARGET_SHA" ]]; then
    echo "Error: local HEAD moved from $LOCKED_TARGET_SHA to $head; release stopped." >&2
    return 1
  fi
  if passthrough_has_flag "--no-push" || passthrough_has_flag "--dry-run"; then
    return 0
  fi

  git fetch --quiet "$PUSH_REMOTE" "+refs/heads/$TARGET_BRANCH:$remote_ref"
  remote_sha="$(git rev-parse --verify "$remote_ref")"
  if [[ "$remote_sha" != "$LOCKED_TARGET_SHA" ]]; then
    echo "Error: $PUSH_REMOTE/$TARGET_BRANCH is at $remote_sha but the locked HEAD is $LOCKED_TARGET_SHA; release stopped." >&2
    return 1
  fi
}

notice_signing_gate() {
  if passthrough_has_flag "--no-tag" || passthrough_has_flag "--no-push"; then
    return 0
  fi
  local endpoint=""
  local notice="the protected windows-signing environment needs manual approval around 20 minutes after the tag push."
  if passthrough_has_flag "--dry-run"; then
    echo "[dry-run] With Windows signing enabled, $notice"
  elif [[ -n "${SIGNING_ENDPOINT:-}" ]] ||
       { endpoint="$(gh variable get SIGNING_ENDPOINT --repo "$GH_TARGET_REPO" 2>/dev/null)" && [[ -n "$endpoint" ]]; }; then
    echo "Warning: Windows signing is enabled; $notice" >&2
  else
    echo "If Windows signing is enabled, $notice"
  fi
}

check_actions_storage_step() {
  if [[ $SKIP_STORAGE_CHECK -eq 1 ]] || passthrough_has_flag "--no-tag" || passthrough_has_flag "--no-push"; then
    return 0
  fi
  if passthrough_has_flag "--dry-run"; then
    echo "[dry-run] Would check Actions billing and active artifacts for $GH_TARGET_REPO."
    return 0
  fi

  require_cmd gh
  require_cmd jq
  local org="${GH_TARGET_REPO%%/*}" year month billing summary latest org_gb repo_gb net storage_net
  local artifacts count bytes gib prune=0
  read -r year month < <(date -u '+%Y %m')
  month="${month#0}"
  if billing="$(gh api "orgs/${org}/settings/billing/usage?product=actions&year=${year}&month=${month}" 2>&1)"; then
    summary="$(jq -er --arg repo "$GH_TARGET_REPO" '
      def total: add // 0;
      (.usageItems | map(select((.product // "Actions" | ascii_downcase) == "actions"))) as $actions |
      ($actions | map(select(.sku | ascii_downcase | gsub("_"; " ") == "actions storage"))) as $storage |
      ($storage | map(.date) | max) as $latest |
      ($storage | map(select(.date == $latest))) as $daily |
      [($latest // "no storage records"), ($daily | map(.quantity) | total / 24),
       ($daily | map(select((.repositoryName // "" | ascii_downcase) as $name |
           $name == ($repo | ascii_downcase) or $name == ($repo | split("/")[1] | ascii_downcase)) | .quantity) | total / 24),
       ($actions | map(.netAmount) | total), ($storage | map(.netAmount) | total)] | @tsv
    ' <<< "$billing")"
    IFS=$'\t' read -r latest org_gb repo_gb net storage_net <<< "$summary"
    printf 'Actions storage (%s): %.2f GB daily average for %s, %.2f GB for %s; monthly Actions netAmount: $%.2f (storage: $%.2f).\n' \
      "$latest" "$org_gb" "$org" "$repo_gb" "$GH_TARGET_REPO" "$net" "$storage_net"
    if jq -en --argjson net "$net" '$net > 0' >/dev/null; then
      echo "Warning: $org has positive Actions net charges this month." >&2
      prune=1
    fi
  elif [[ "$billing" =~ HTTP[[:space:]](403|404) ]]; then
    echo "Warning: Actions billing for $org is unavailable (personal repository or missing org billing access); checking repo artifacts." >&2
  else
    echo "Warning: could not read Actions billing for $org; checking repo artifacts." >&2
  fi

  artifacts="$(gh api --paginate "repos/${GH_TARGET_REPO}/actions/artifacts?per_page=100" |
    jq -ser '[.[].artifacts[] | select(.expired == false)] | [length, (map(.size_in_bytes) | add // 0)] | @tsv')"
  IFS=$'\t' read -r count bytes <<< "$artifacts"
  gib="$(jq -n --argjson bytes "$bytes" '$bytes / 1073741824')"
  printf 'Active Actions artifacts in %s: %s (%.2f GiB).\n' "$GH_TARGET_REPO" "$count" "$gib"
  if jq -en --argjson gib "$gib" --argjson warn "$STORAGE_WARN_GB" '$gib > $warn' >/dev/null; then
    echo "Warning: active Actions artifacts exceed $STORAGE_WARN_GB GiB in $GH_TARGET_REPO." >&2
    prune=1
  fi
  if jq -en --argjson gib "$gib" --argjson max "$MAX_REPO_ARTIFACTS_GB" '$max > 0 and $gib > $max' >/dev/null; then
    echo "Error: active Actions artifacts exceed the $MAX_REPO_ARTIFACTS_GB GiB limit; release stopped before tagging." >&2
    echo "Prune old, unneeded artifacts under Actions in $GH_TARGET_REPO, then retry." >&2
    return 1
  fi
  if [[ $prune -eq 1 ]]; then
    echo "Prune old, unneeded artifacts under Actions in $GH_TARGET_REPO." >&2
  fi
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

find_wedged_jobs() {
  local gh_repo="$1" run_id="$2"
  # A rerun can leave the successful sibling in an earlier attempt. Keep the latest execution of each name.
  gh api --paginate "repos/${gh_repo}/actions/runs/${run_id}/jobs?per_page=100&filter=all" |
    jq -sce --argjson timeout "$WEDGED_JOB_TIMEOUT" --argjson sibling_limit "$WEDGED_SIBLING_MAX_SEC" \
      '
      def timestamp: if type == "string" then try (sub("\\.[0-9]+Z$"; "Z") | fromdateiso8601) catch null else null end;
      def startup:
        all((.steps // [])[];
          ((.name // "") | test("^(Set up job|(?:Run )?actions/checkout(?:@.*)?|Checkout(?: repository)?)$"; "i"))
          or ((.status == "queued" or .status == "pending" or .status == "skipped" or .status == null)
              and (.started_at == null)));
      def quick_success:
        (.started_at | timestamp) as $start | (.completed_at | timestamp) as $end |
        .status == "completed" and .conclusion == "success" and
        $start != null and $end != null and $end >= $start and $end - $start <= $sibling_limit;
      def old_active($now):
        (if .status == "queued" then .created_at
         elif .status == "in_progress" then .started_at
         else null end | timestamp) as $start |
        $start != null and $now - $start > $timeout;

      now as $now |
      map(.jobs | if type == "array" then . else error("missing jobs array") end) | add |
      . as $all_jobs |
      group_by(.name) | map(max_by([(.run_attempt // 0), .id])) as $jobs |
      ($jobs | map(. + {pair: ([.name | capture("^(?<family>.+) \\((?<arch>x64|arm64)\\)$")][0])})) as $named |
      ($named | map(select(.pair != null and quick_success) | .pair)) as $fast |
      ($named | map(select(
        .pair != null and old_active($now) and startup and
        (.pair as $pair | any($fast[]; .family == $pair.family and .arch != $pair.arch))
      ) | {id, name, url: .html_url})) as $wedged |
      {
        wedged: $wedged,
        other_active: ([$all_jobs[] | select(.status != "completed" and .id != $wedged[0].id)] | length),
        failed: ([$all_jobs[] | select(.status == "completed" and
          (.conclusion | IN("failure", "cancelled", "timed_out", "startup_failure")))] | length)
      }
    '
}

wedged_recovery_safe() {
  jq -e '(.wedged | length) == 1 and .other_active == 0 and .failed == 0' <<< "$1" >/dev/null
}

wedged_deployments_clear() {
  local endpoint="repos/$1/actions/runs/$2" payload
  if ! payload="$(gh api "$endpoint/approvals")" ||
     ! jq -se 'length == 1 and (.[0] | type == "array" and all(.[]; (.state | ascii_downcase) != "rejected"))' \
       <<< "$payload" >/dev/null; then
    echo "Warning: auto-recovery blocked by a rejected or unreadable deployment review history for run $2." >&2
    return 1
  fi
  if ! payload="$(gh api "$endpoint/pending_deployments")" ||
     ! jq -se '. == [[]]' <<< "$payload" >/dev/null; then
    echo "Warning: auto-recovery blocked by pending deployments or an unreadable deployment list for run $2." >&2
    return 1
  fi
}

wait_for_wedged_recovery_state() {
  local gh_repo="$1" run_id="$2" previous_attempt="$3" interval="$4" phase="$5"
  local poll line status conclusion attempt
  for ((poll = 1; poll <= 30; poll++)); do
    sleep "$interval"
    line="$(gh api "repos/${gh_repo}/actions/runs/${run_id}" \
      --jq '[.status, (.conclusion // "n/a"), (.run_attempt // 1)] | @tsv' 2>/dev/null || true)"
    IFS=$'\t' read -r status conclusion attempt <<< "$line"
    if [[ "$phase" == cancel && "$status" == completed ]]; then
      if [[ "$conclusion" == cancelled && "$attempt" == "$previous_attempt" ]]; then
        return 0
      fi
      echo "Error: run $run_id completed with $conclusion on attempt $attempt during cancellation; no job was rerun." >&2
      return 1
    fi
    if [[ "$phase" == rerun && "$attempt" =~ ^[0-9]+$ && "$attempt" -gt "$previous_attempt" ]]; then
      echo "Job rerun started for run $run_id (attempt $attempt)."
      return 0
    fi
  done
  echo "Error: timed out waiting for $phase of run $run_id (attempt $previous_attempt)." >&2
  return 1
}

monitor_release_run() {
  local run_id="$1"
  local interval="$2"
  local gh_repo="$3"
  local retry_backoff="${4:-60}"
  local max_retries="${5:-0}"
  local line="" status="" conclusion="" run_url="" run_attempt=1
  local jobs_json="" verdict_json="" retryable="false" bad_macos_summary=""
  local approvals_json="" approval_verdict="" rejected_summary=""
  local failed_job_id="" failed_job_name="" log_file=""
  local macos_retries=0 retry_label=""
  local rerun_poll_interval=5 new_line="" new_status="" new_attempt=""
  local wait_attempt=1 max_wait_attempts=30
  local wedged_json="" wedged_id="" wedged_name="" wedged_url="" wedged_reruns='{}'

  if [[ "$interval" -lt "$rerun_poll_interval" ]]; then
    rerun_poll_interval="$interval"
  fi

  require_cmd jq

  while true; do
    if ! line="$(gh api "repos/${gh_repo}/actions/runs/${run_id}" --jq '[.status, (.conclusion // "n/a"), (.html_url // ""), (.run_attempt // 1)] | @tsv')"; then
      echo "Error: failed to fetch workflow run $run_id." >&2
      return 1
    fi
    IFS=$'\t' read -r status conclusion run_url run_attempt <<< "$line"
    echo "Run $run_id (attempt $run_attempt): status=$status conclusion=$conclusion url=$run_url"

    if [[ "$status" == "completed" ]]; then
      if [[ "$conclusion" == "success" ]]; then
        echo "Release workflow succeeded."
        return 0
      fi

      if ! jobs_json="$(gh api "repos/${gh_repo}/actions/runs/${run_id}/jobs?per_page=100")"; then
        echo "Error: failed to fetch jobs for workflow run $run_id." >&2
        return 1
      fi

      verdict_json="$(printf '%s' "$jobs_json" | jq -c --arg run_conclusion "$conclusion" '
        def is_macos: ((.name // "") | ascii_downcase | test("macos"));
        def is_bad: ((.conclusion // "") as $c | $c == "failure" or $c == "cancelled" or $c == "timed_out" or $c == "startup_failure");
        def is_outage:
          (((.steps // []) | map(select(.conclusion == "failure")) | length) == 0) and
          (
            ((.runner_name // "") == "") or
            (((.steps // []) | length) == 0)
          );
        (.jobs // []) as $jobs |
        ($jobs | map(select((is_macos | not) and is_bad))) as $bad_non_macos |
        ($jobs | map(select(is_macos and is_bad))) as $bad_macos |
        {
          retryable: ($run_conclusion != "cancelled" and ($bad_non_macos | length) == 0 and ($bad_macos | length) > 0 and ($bad_macos | all(is_outage))),
          bad_macos_summary: ($bad_macos | map("\(.name) (\(.id): \(.conclusion))") | join(", ")),
          first_failed_id: (($bad_non_macos + $bad_macos)[0].id // ""),
          first_failed_name: (($bad_non_macos + $bad_macos)[0].name // "")
        }
      ')"

      retryable="$(printf '%s' "$verdict_json" | jq -r '.retryable')"
      bad_macos_summary="$(printf '%s' "$verdict_json" | jq -r '.bad_macos_summary')"
      failed_job_id="$(printf '%s' "$verdict_json" | jq -r '.first_failed_id')"
      failed_job_name="$(printf '%s' "$verdict_json" | jq -r '.first_failed_name')"

      if [[ "$retryable" == "true" ]]; then
        if ! approvals_json="$(gh api "repos/${gh_repo}/actions/runs/${run_id}/approvals")"; then
          echo "Error: failed to fetch deployment review history for run $run_id; refusing to retry ambiguous macOS failure." >&2
          retryable="false"
        elif ! approval_verdict="$(printf '%s' "$approvals_json" | jq -c '
          if type != "array" then error("expected array") else
            (map(select(((.state // "") | ascii_downcase) == "rejected"))) as $rejected |
            {
              rejected: (($rejected | length) > 0),
              summary: ($rejected | map((((.environments // []) | map(.name) | join("+")) | if length > 0 then . else "environment" end) + ":" + (.state // "rejected")) | join(", "))
            }
          end
        ' 2>/dev/null)"; then
          echo "Error: invalid deployment review history payload for run $run_id; refusing to retry ambiguous macOS failure." >&2
          retryable="false"
        elif [[ "$(printf '%s' "$approval_verdict" | jq -r '.rejected')" == "true" ]]; then
          rejected_summary="$(printf '%s' "$approval_verdict" | jq -r '.summary')"
          echo "Detected rejected deployment review for run $run_id (${rejected_summary:-rejected}); refusing to retry." >&2
          retryable="false"
        fi
      fi

      if [[ "$retryable" == "true" ]]; then
        if [[ "$max_retries" -gt 0 && "$macos_retries" -ge "$max_retries" ]]; then
          echo "Reached --max-macos-retries ($max_retries) after hosted macOS runner outage on run $run_id: $bad_macos_summary" >&2
        else
          macos_retries=$((macos_retries + 1))
          if [[ "$max_retries" -gt 0 ]]; then
            retry_label="${macos_retries}/${max_retries}"
          else
            retry_label="${macos_retries}"
          fi
          echo "Detected transient hosted macOS runner outage (retry $retry_label, prev_attempt=$run_attempt, backoff=${retry_backoff}s): $bad_macos_summary"
          sleep "$retry_backoff"
          echo "Triggering rerun of failed jobs for run $run_id..."
          if ! gh run rerun "$run_id" --failed --repo "$gh_repo"; then
            echo "Error: failed to rerun workflow run $run_id." >&2
            return 1
          fi

          wait_attempt=1
          while [[ $wait_attempt -le $max_wait_attempts ]]; do
            sleep "$rerun_poll_interval"
            new_line="$(gh api "repos/${gh_repo}/actions/runs/${run_id}" --jq '[.status, (.run_attempt // 1)] | @tsv' 2>/dev/null || true)"
            if [[ -n "$new_line" ]]; then
              IFS=$'\t' read -r new_status new_attempt <<< "$new_line"
              if [[ "$new_status" != "completed" ]] || { [[ "$new_attempt" =~ ^[0-9]+$ ]] && [[ "$new_attempt" -gt "$run_attempt" ]]; }; then
                echo "Rerun started for run $run_id (status=$new_status attempt=$new_attempt)."
                break
              fi
            fi
            wait_attempt=$((wait_attempt + 1))
          done
          if [[ $wait_attempt -gt $max_wait_attempts ]]; then
            echo "Error: timed out waiting for rerun of run $run_id to advance past attempt $run_attempt." >&2
            return 1
          fi
          continue
        fi
      fi

      if [[ -n "$failed_job_id" ]]; then
        log_file="release-run-${run_id}-job-${failed_job_id}.log"
        echo "First failing job: ${failed_job_name:-unknown} ($failed_job_id)" >&2
        gh run view "$run_id" --repo "$gh_repo" --job "$failed_job_id" --log > "$log_file" 2>&1 || true
        echo "Saved failing job log to: $log_file" >&2
      fi
      return 1
    fi

    if [[ "$WEDGED_JOB_TIMEOUT" -gt 0 ]]; then
      if ! wedged_json="$(find_wedged_jobs "$gh_repo" "$run_id")"; then
        echo "Warning: could not inspect startup jobs for run $run_id; continuing to monitor." >&2
      elif [[ "$(jq -r '.wedged | length' <<< "$wedged_json")" -gt 0 ]]; then
        while IFS=$'\t' read -r wedged_id wedged_name wedged_url; do
          echo "Warning: job $wedged_name (ID $wedged_id) is stuck at startup: $wedged_url" >&2
          printf 'Manual recovery after checking the run and approvals: gh run cancel %q --repo %q; once completed, gh run rerun --job %q --repo %q\n' \
            "$run_id" "$gh_repo" "$wedged_id" "$gh_repo" >&2
        done < <(jq -r --arg url "$run_url" '.wedged[] | [.id, .name, (.url // ($url + "/job/" + (.id | tostring)))] | @tsv' <<< "$wedged_json")

        if [[ "$AUTO_RECOVER_WEDGED_JOB" -eq 1 && "$MAX_WEDGED_RERUNS" -gt 0 ]]; then
          if ! wedged_recovery_safe "$wedged_json" || [[ "$status" != queued && "$status" != in_progress ]]; then
            echo "Warning: auto-recovery requires one wedged job, no other active jobs, and no failed jobs." >&2
          else
            IFS=$'\t' read -r wedged_id wedged_name < <(jq -r '.wedged[0] | [.id, .name] | @tsv' <<< "$wedged_json")
            if ! jq -e --arg name "$wedged_name" --argjson max "$MAX_WEDGED_RERUNS" '( .[$name] // 0 ) < $max' \
                 <<< "$wedged_reruns" >/dev/null; then
              echo "Warning: auto-recovery rerun limit reached for $wedged_name." >&2
            elif wedged_deployments_clear "$gh_repo" "$run_id"; then
              # Recheck jobs after the deployment reads. GitHub cancellation is run-wide.
              if ! wedged_json="$(find_wedged_jobs "$gh_repo" "$run_id")" ||
                 ! wedged_recovery_safe "$wedged_json" ||
                 [[ "$(jq -r '.wedged[0].id' <<< "$wedged_json")" != "$wedged_id" ]]; then
                echo "Warning: auto-recovery blocked because the jobs changed or could not be rechecked." >&2
              else
                echo "Warning: cancelling run $run_id to rerun its only active job, $wedged_name ($wedged_id)." >&2
                gh run cancel "$run_id" --repo "$gh_repo" || return 1
                wait_for_wedged_recovery_state "$gh_repo" "$run_id" "$run_attempt" "$rerun_poll_interval" cancel || return 1
                gh run rerun --job "$wedged_id" --repo "$gh_repo" || return 1
                wedged_reruns="$(jq -c --arg name "$wedged_name" '.[$name] += 1' <<< "$wedged_reruns")"
                wait_for_wedged_recovery_state "$gh_repo" "$run_id" "$run_attempt" "$rerun_poll_interval" rerun || return 1
                continue
              fi
            fi
          fi
        fi
      fi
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

# The manifest of the release, written by the build workflow: the updater of 0.4.1 and earlier cannot install a
# release of ShareX-GPUI without it.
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
  local release_json="" existing_body="" checksum_rows="" existing_file="" body_file=""
  local needs_rewrite=0

  # `gh release view` finds a draft too; the API's releases/tags/<tag> answers 404 for one, and the release is a draft
  # until Step 7 publishes it.
  release_json="$(gh release view "$tag_name" --repo "$gh_repo" --json body,assets)"
  existing_body="$(printf '%s' "$release_json" | jq -r '.body // ""')"

  # Never leave a C# getsharex.com/changelog link or a checksum-only body without inline changelog notes.
  if [[ "$existing_body" == *"getsharex.com/changelog"* ]]; then
    needs_rewrite=1
  elif [[ -z "$existing_body" ]] || [[ "$existing_body" == "| File | SHA256 |"* ]] || [[ "$existing_body" == "### Checksums"* ]]; then
    needs_rewrite=1
  fi

  if [[ $needs_rewrite -eq 0 ]]; then
    gh release edit "$tag_name" --repo "$gh_repo" --title "ShareX ${version}" >/dev/null
    echo "Release title & inline changelog already present on $tag_name."
    return 0
  fi

  existing_file="$(mktemp)"
  body_file="$(mktemp)"
  if [[ "$existing_body" == *"| File | SHA256 |"* ]]; then
    printf '%s\n' "$existing_body" > "$existing_file"
  else
    checksum_rows="$(printf '%s' "$release_json" | jq -r '.assets | sort_by(.name)[] | "| \(.name) | `\((.digest // "pending") | sub("^sha256:"; "") | ascii_upcase)` |"')"
    if [[ -n "$checksum_rows" ]]; then
      printf '| File | SHA256 |\n| --- | --- |\n%s\n' "$checksum_rows" > "$existing_file"
    fi
  fi

  if [[ -f "$CHANGELOG_PATH" ]] && changelog_has_version_section "$CHANGELOG_PATH" "$version"; then
    python3 "$repo_root/scripts/build-release-body.py" \
      --version "$version" \
      --tag "$tag_name" \
      --changelog "$CHANGELOG_PATH" \
      --checksums-from "$existing_file" \
      --out "$body_file"
    gh release edit "$tag_name" --repo "$gh_repo" --title "ShareX ${version}" --notes-file "$body_file" >/dev/null
    rm -f "$existing_file" "$body_file"
    echo "Updated release title ('ShareX ${version}') and inline changelog from $CHANGELOG_PATH on $tag_name."
    return 0
  fi

  rm -f "$existing_file" "$body_file"
  gh release edit "$tag_name" --repo "$gh_repo" --title "ShareX ${version}" >/dev/null
  echo "Warning: $tag_name release body has no inline changelog and $CHANGELOG_PATH has no section for $version." >&2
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
  local changelog_dir="" changelog_file="" changelog_rel=""

  if [[ $SKIP_CHANGELOG -eq 1 || $NO_CHANGELOG_PUSH -eq 1 ]]; then
    echo "Step 7b skipped: changelog repo commit/push disabled."
    return 0
  fi

  changelog_rel="$(changelog_repo_relpath 2>/dev/null || true)"
  if [[ -n "$changelog_rel" ]]; then
    echo "Step 7b: $changelog_rel is in this repository and was already pushed with the release commit."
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
CHANGELOG_PATH="CHANGELOG.md"
NO_CHANGELOG_PUSH=0
SKIP_PRECHECK=0
SKIP_STORAGE_CHECK=0
STORAGE_WARN_GB=20
MAX_REPO_ARTIFACTS_GB=0
MONITOR=0
MONITOR_INTERVAL=120
RELEASE_WAIT_MINUTES=30
WORKFLOW_NAME="Release"
ASSET_SET="all"
MACOS_RETRY_BACKOFF=60
MAX_MACOS_RETRIES=0
AUTO_RECOVER_WEDGED_JOB=0
WEDGED_JOB_TIMEOUT=600
WEDGED_SIBLING_MAX_SEC=120
MAX_WEDGED_RERUNS=2
GH_TARGET_REPO=""
PUSH_REMOTE="origin"
TARGET_BRANCH="rust"
SET_PRERELEASE=""
KEEP_DRAFT=0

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
    --skip-storage-check)
      SKIP_STORAGE_CHECK=1
      shift
      ;;
    --storage-warn-gb|--max-repo-artifacts-gb)
      [[ $# -ge 2 && "$2" =~ ^(0|[1-9][0-9]*)(\.[0-9]+)?$ ]] || {
        echo "Error: $1 requires a non-negative number in GiB." >&2
        exit 1
      }
      if [[ "$1" == --storage-warn-gb ]]; then
        STORAGE_WARN_GB="$2"
      else
        MAX_REPO_ARTIFACTS_GB="$2"
      fi
      shift 2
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
    --macos-retry-backoff)
      [[ $# -ge 2 && "$2" =~ ^[1-9][0-9]*$ ]] || { echo "Error: --macos-retry-backoff requires positive seconds." >&2; exit 1; }
      MACOS_RETRY_BACKOFF="$2"
      shift 2
      ;;
    --max-macos-retries)
      [[ $# -ge 2 && "$2" =~ ^[0-9]+$ ]] || { echo "Error: --max-macos-retries requires a non-negative integer." >&2; exit 1; }
      MAX_MACOS_RETRIES="$2"
      shift 2
      ;;
    --auto-recover-wedged-job)
      AUTO_RECOVER_WEDGED_JOB=1
      shift
      ;;
    --wedged-job-timeout|--wedged-sibling-max-sec|--max-wedged-reruns)
      [[ $# -ge 2 && "$2" =~ ^(0|[1-9][0-9]*)$ ]] || {
        echo "Error: $1 requires a non-negative integer." >&2
        exit 1
      }
      case "$1" in
        --wedged-job-timeout) WEDGED_JOB_TIMEOUT="$2" ;;
        --wedged-sibling-max-sec) WEDGED_SIBLING_MAX_SEC="$2" ;;
        --max-wedged-reruns) MAX_WEDGED_RERUNS="$2" ;;
      esac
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
      shift 2
      ;;
    --branch)
      [[ $# -ge 2 ]] || { echo "Error: --branch requires a branch name." >&2; exit 1; }
      TARGET_BRANCH="$2"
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

# Honor branch/remote overrides passed after -- as well.
TARGET_BRANCH="$(passthrough_flag_value "--branch" || printf '%s' "$TARGET_BRANCH")"
PUSH_REMOTE="$(passthrough_flag_value "--push-remote" || printf '%s' "$PUSH_REMOTE")"

echo "GitHub repo target: $GH_TARGET_REPO"
echo "Release branch    : $TARGET_BRANCH (remote: $PUSH_REMOTE)"
echo "Release channel   : $([[ "$REPO_PRERELEASE" -eq 1 ]] && echo "pre-release" || echo "stable (latest)") for a stable tag (a -rc, -alpha or -beta tag is a pre-release)"
echo "Asset verification: $ASSET_SET"

current_branch="$(git symbolic-ref --quiet --short HEAD || true)"
if [[ -z "$current_branch" || "$current_branch" != "$TARGET_BRANCH" ]]; then
  echo "Error: expected branch '$TARGET_BRANCH', found '${current_branch:-detached HEAD}'." >&2
  exit 1
fi

if [[ $SKIP_MAINTENANCE -eq 1 ]]; then
  echo "Step 1 skipped by request (--skip-maintenance)."
elif passthrough_has_flag "--dry-run"; then
  echo "[dry-run] Would verify the working tree, fetch tags, and fast-forward $TARGET_BRANCH."
else
  run_maintenance_step
fi

LOCKED_TARGET_SHA="$(git rev-parse HEAD)"
[[ "$LOCKED_TARGET_SHA" =~ ^[0-9a-f]{40}$ ]] || { echo "Error: invalid target commit SHA." >&2; exit 1; }
verify_target_sha
echo "Target commit SHA : $LOCKED_TARGET_SHA"

RELEASE_TARGET_VERSION=""
resolve_release_target_version
run_changelog_step "$RELEASE_TARGET_VERSION"
notice_signing_gate
check_actions_storage_step
run_precheck_step

echo "Step 3: bumping version, committing, and tagging..."
verify_target_sha
bash "$BUMP_SCRIPT" "${PASSTHROUGH_ARGS[@]}" --branch "$TARGET_BRANCH" --push-remote "$PUSH_REMOTE" \
  --expected-head "$LOCKED_TARGET_SHA"

if passthrough_has_flag "--dry-run"; then
  echo "[dry-run] Would monitor workflow '$WORKFLOW_NAME', verify '$ASSET_SET' ShareX assets and the release manifest, set channel policy, and publish $CHANGELOG_PATH."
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
  if ! monitor_release_run "$run_id" "$MONITOR_INTERVAL" "$GH_TARGET_REPO" "$MACOS_RETRY_BACKOFF" "$MAX_MACOS_RETRIES"; then
    echo "Release workflow failed. Fix the root cause, commit/push, and retry with the next patch version." >&2
    exit 1
  fi
fi

echo "Step 6: verifying ShareX release assets, the release manifest, and the release body for $tag_name..."
verify_release_assets "$tag_name" "$GH_TARGET_REPO"
ensure_release_body_and_title "$tag_name" "$GH_TARGET_REPO"

echo "Step 7: applying release channel policy and publishing changelog..."
apply_release_channel "$tag_name" "$GH_TARGET_REPO" "$SET_PRERELEASE"
publish_changelog_repo "$new_version"

echo "Release sequence completed for ShareX $new_version ($tag_name) on $GH_TARGET_REPO."

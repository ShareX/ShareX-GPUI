#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: bump-version-commit-tag.sh [options]

Bump `[workspace.package] version` in root Cargo.toml, sync Cargo.lock, commit
release metadata, push the branch, and create/push annotated tag `vX.Y.Z`.

Options:
  --bump <auto|x|y|z|major|minor|patch>
                                     Bump type; `auto` infers from Conventional Commits since last `v*` tag
  --version <X.Y.Z>                  Set explicit release version instead of bumping
  --no-bump                          Keep current version (no bump); commit/push/tag as-is
  --summary <text>                   Conventional Commit header (default: "chore(release): v<version>")
  --branch <name>                    Require current branch name (default: rust)
  --expected-head <sha>              Require this commit before starting the bump
  --yes                              Skip confirmation prompt
  --dry-run                          Print actions without changing git state or files
  --no-tag                           Skip tag creation/push
  --no-push                          Skip branch/tag push
  --push-remote <name>               Git remote for branch/tag push (default: origin)
  --include-file <path>              Also stage and commit this repo file (e.g. CHANGELOG.md); repeatable
  --allow-empty                      Allow empty commit if nothing changed in Cargo.toml/Cargo.lock
  -h, --help                         Show this help
USAGE
}

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)"
# shellcheck source=conventional-commits.sh
source "$SCRIPT_DIR/conventional-commits.sh"

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Error: required command not found: $1" >&2
    exit 1
  fi
}

normalize_bump() {
  local bump
  bump="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')"
  case "$bump" in
    auto) echo "auto" ;;
    x|major) echo "x" ;;
    y|minor) echo "y" ;;
    z|patch) echo "z" ;;
    *)
      echo "Error: invalid bump type '$1'. Use auto/x/y/z (or major/minor/patch)." >&2
      exit 1
      ;;
  esac
}

next_version() {
  local current="$1"
  local bump="$2"
  local major minor patch

  if [[ ! "$current" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "Error: unsupported version format '$current'. Expected X.Y.Z" >&2
    exit 1
  fi

  IFS='.' read -r major minor patch <<< "$current"
  case "$bump" in
    x)
      major=$((major + 1))
      minor=0
      patch=0
      ;;
    y)
      minor=$((minor + 1))
      patch=0
      ;;
    z)
      patch=$((patch + 1))
      ;;
  esac

  echo "${major}.${minor}.${patch}"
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

write_workspace_version() {
  local cargo_toml="$1"
  local new_version="$2"
  python3 - "$cargo_toml" "$new_version" <<'PY'
import re
import sys
from pathlib import Path

path = Path(sys.argv[1])
new_version = sys.argv[2]
lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
in_section = False
replaced = False
out = []

for line in lines:
    stripped = line.strip()
    if stripped.startswith("["):
        in_section = (stripped == "[workspace.package]")
    elif in_section and not replaced:
        m = re.match(r'^(\s*version\s*=\s*")([0-9]+\.[0-9]+\.[0-9]+)(".*)$', line)
        if m:
            line = f"{m.group(1)}{new_version}{m.group(3)}"
            if not line.endswith("\n"):
                line += "\n"
            replaced = True
    out.append(line)

if not replaced:
    print(f"Error: failed to update [workspace.package] version in {path}", file=sys.stderr)
    sys.exit(1)

path.write_text("".join(out), encoding="utf-8")
PY
}

verify_expected_head() {
  if [[ -z "$EXPECTED_HEAD" ]]; then
    return 0
  fi
  local head
  head="$(git rev-parse HEAD)"
  if [[ "$head" != "$EXPECTED_HEAD" ]]; then
    echo "Error: expected HEAD $EXPECTED_HEAD, found $head; release stopped." >&2
    return 1
  fi
}

BUMP_ARG=""
EXPLICIT_VERSION=""
NO_BUMP=0
SUMMARY=""
REQUIRED_BRANCH="rust"
EXPECTED_HEAD=""
AUTO_YES=0
DRY_RUN=0
NO_TAG=0
NO_PUSH=0
PUSH_REMOTE="origin"
ALLOW_EMPTY=0
INCLUDE_FILES=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --bump)
      [[ $# -ge 2 ]] || { echo "Error: --bump requires a value." >&2; exit 1; }
      BUMP_ARG="$2"
      shift 2
      ;;
    --version)
      [[ $# -ge 2 ]] || { echo "Error: --version requires X.Y.Z." >&2; exit 1; }
      EXPLICIT_VERSION="$2"
      shift 2
      ;;
    --no-bump)
      NO_BUMP=1
      shift
      ;;
    --summary)
      [[ $# -ge 2 ]] || { echo "Error: --summary requires a value." >&2; exit 1; }
      SUMMARY="$2"
      shift 2
      ;;
    --branch)
      [[ $# -ge 2 ]] || { echo "Error: --branch requires a branch name." >&2; exit 1; }
      REQUIRED_BRANCH="$2"
      shift 2
      ;;
    --expected-head)
      [[ $# -ge 2 && "$2" =~ ^[0-9a-f]{40}$ ]] || {
        echo "Error: --expected-head requires a 40-character lowercase commit SHA." >&2
        exit 1
      }
      EXPECTED_HEAD="$2"
      shift 2
      ;;
    --yes)
      AUTO_YES=1
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --no-tag)
      NO_TAG=1
      shift
      ;;
    --no-push)
      NO_PUSH=1
      shift
      ;;
    --push-remote)
      [[ $# -ge 2 ]] || { echo "Error: --push-remote requires a remote name." >&2; exit 1; }
      PUSH_REMOTE="$2"
      shift 2
      ;;
    --include-file)
      [[ $# -ge 2 ]] || { echo "Error: --include-file requires a path." >&2; exit 1; }
      INCLUDE_FILES+=("$2")
      shift 2
      ;;
    --allow-empty)
      ALLOW_EMPTY=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: unknown argument '$1'." >&2
      usage >&2
      exit 1
      ;;
  esac
done

require_cmd git
require_cmd cargo
require_cmd python3

repo_root="$(git rev-parse --show-toplevel 2>/dev/null || true)"
[[ -n "$repo_root" ]] || { echo "Error: not inside a git repository." >&2; exit 1; }
cd "$repo_root"

current_branch="$(git symbolic-ref --quiet --short HEAD || true)"
if [[ -z "$current_branch" ]]; then
  echo "Error: detached HEAD is not supported." >&2
  exit 1
fi
if [[ -n "$REQUIRED_BRANCH" && "$current_branch" != "$REQUIRED_BRANCH" ]]; then
  echo "Error: current branch is '$current_branch', expected '$REQUIRED_BRANCH'." >&2
  exit 1
fi

verify_expected_head

if [[ $NO_PUSH -eq 0 ]]; then
  if ! git remote get-url "$PUSH_REMOTE" >/dev/null 2>&1; then
    echo "Error: git remote '$PUSH_REMOTE' does not exist." >&2
    exit 1
  fi
fi

[[ -f "Cargo.toml" ]] || { echo "Error: root Cargo.toml not found." >&2; exit 1; }
current_version="$(read_workspace_version "Cargo.toml")"

if [[ -n "$EXPLICIT_VERSION" ]]; then
  if [[ ! "$EXPLICIT_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "Error: invalid --version '$EXPLICIT_VERSION'. Expected X.Y.Z" >&2
    exit 1
  fi
  new_version="$EXPLICIT_VERSION"
elif [[ $NO_BUMP -eq 1 ]]; then
  new_version="$current_version"
else
  if [[ -z "$BUMP_ARG" ]]; then
    read -r -p "Select bump type [auto, x=major, y=minor, z=patch] (default auto): " BUMP_ARG </dev/tty
    BUMP_ARG="${BUMP_ARG:-auto}"
  fi
  bump="$(normalize_bump "$BUMP_ARG")"
  if [[ "$bump" == "auto" ]]; then
    bump="$(infer_semver_bump_from_commits "$(latest_version_commit_range)")"
  fi
  new_version="$(next_version "$current_version" "$bump")"
fi

tag_name="v${new_version}"
commit_msg="${SUMMARY:-chore(release): ${tag_name}}"
validate_conventional_commit_header "$commit_msg"

if [[ $NO_TAG -eq 0 ]]; then
  if git show-ref --verify --quiet "refs/tags/$tag_name"; then
    echo "Error: tag '$tag_name' already exists locally." >&2
    exit 1
  fi
  if [[ $NO_PUSH -eq 0 && $DRY_RUN -eq 0 ]]; then
    if git ls-remote --exit-code --tags "$PUSH_REMOTE" "refs/tags/$tag_name" >/dev/null 2>&1; then
      echo "Error: tag '$tag_name' already exists on remote '$PUSH_REMOTE'." >&2
      exit 1
    fi
  fi
fi

echo "Branch         : $current_branch"
echo "Current version: $current_version"
echo "Release version: $new_version"
echo "Commit message : $commit_msg"
if [[ $NO_TAG -eq 0 ]]; then
  echo "Tag            : $tag_name"
fi
if [[ $NO_PUSH -eq 0 ]]; then
  echo "Push remote    : $PUSH_REMOTE"
fi

if [[ $DRY_RUN -eq 1 ]]; then
  echo "[dry-run] Would update [workspace.package] version in Cargo.toml to $new_version"
  echo "[dry-run] Would sync Cargo.lock via cargo update --workspace --offline"
  if [[ ${#INCLUDE_FILES[@]} -gt 0 ]]; then
    echo "[dry-run] Would commit Cargo.toml, Cargo.lock, and ${INCLUDE_FILES[*]} as: $commit_msg"
  else
    echo "[dry-run] Would commit Cargo.toml and Cargo.lock as: $commit_msg"
  fi
  if [[ $NO_PUSH -eq 0 ]]; then
    echo "[dry-run] Would run: git push $PUSH_REMOTE $current_branch"
  fi
  if [[ $NO_TAG -eq 0 ]]; then
    echo "[dry-run] Would run: git tag -a $tag_name -m \"$commit_msg\""
    if [[ $NO_PUSH -eq 0 ]]; then
      echo "[dry-run] Would run: git push $PUSH_REMOTE $tag_name"
    fi
  fi
  exit 0
fi

if [[ $AUTO_YES -eq 0 ]]; then
  read -r -p "Proceed with version bump, commit, and tag? [y/N]: " confirm </dev/tty
  case "$(printf '%s' "$confirm" | tr '[:upper:]' '[:lower:]')" in
    y|yes) ;;
    *) echo "Aborted."; exit 1 ;;
  esac
fi

verify_expected_head

if [[ "$new_version" != "$current_version" ]]; then
  write_workspace_version "Cargo.toml" "$new_version"
  if ! cargo update --workspace --offline >/dev/null 2>&1; then
    cargo metadata --format-version 1 >/dev/null
  fi
fi

git add Cargo.toml
if [[ -f "Cargo.lock" ]]; then
  git add Cargo.lock
fi
for extra_file in "${INCLUDE_FILES[@]+"${INCLUDE_FILES[@]}"}"; do
  if [[ -e "$extra_file" ]]; then
    git add -- "$extra_file"
  fi
done

verify_expected_head

if git diff --cached --quiet; then
  if [[ $ALLOW_EMPTY -eq 1 ]]; then
    git commit --allow-empty -m "$commit_msg"
  else
    echo "Error: no staged changes to commit (pass --allow-empty if intentional)." >&2
    exit 1
  fi
else
  git commit -m "$commit_msg"
fi

release_commit="$(git rev-parse HEAD)"
if [[ -n "$EXPECTED_HEAD" && "$(git rev-parse "$release_commit^")" != "$EXPECTED_HEAD" ]]; then
  echo "Error: release commit $release_commit does not descend directly from $EXPECTED_HEAD; release stopped." >&2
  exit 1
fi
if [[ $NO_PUSH -eq 0 ]]; then
  git push "$PUSH_REMOTE" "$release_commit:refs/heads/$current_branch"
fi

if [[ $NO_TAG -eq 0 ]]; then
  if [[ "$(git rev-parse HEAD)" != "$release_commit" ]]; then
    echo "Error: HEAD changed after release commit $release_commit; release stopped before tagging." >&2
    exit 1
  fi
  git tag -a "$tag_name" -m "$commit_msg" "$release_commit"
  if [[ $NO_PUSH -eq 0 ]]; then
    git push "$PUSH_REMOTE" "$tag_name"
  fi
fi

echo "Done: $commit_msg (${release_commit:0:10})."

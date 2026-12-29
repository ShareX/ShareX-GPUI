#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: upload-macos-release-assets.sh --tag vX.Y.Z (--run-id ID | --artifact-dir DIR) [options]

Trusted operator transfer script: downloads macOS ARM64 packages from a completed
manual dispatch run's private staging draft release in `ShareX/macos-builder`
(no tokens exposed to public workflows), verifies exact commit SHA + SHA256 checksums,
merges `macos-arm64-app` into `sharex-release.json`, uploads `.dmg`, `.zip`, and the
updated manifest to the draft GitHub Release on `ShareX/ShareX-GPUI`, and rebuilds
the release body via `scripts/build-release-body.py`.

Options:
  --tag <vX.Y.Z>              Release tag on the public repo (required)
  --repo <owner/name>         Public repo (default: ShareX/ShareX-GPUI)
  --private-repo <owner/name> Private companion CI repo (default: ShareX/macos-builder)
  --run-id <id>               Completed workflow_dispatch run ID in the private repo
  --artifact-dir <dir>        Use an already-downloaded artifact directory (offline verification)
  --expected-sha <40-hex>     Expected tag commit SHA (required for offline --artifact-dir --dry-run)
  --base-manifest <path>      Existing sharex-release.json (required for offline --dry-run)
  --changelog <path>          Explicit CHANGELOG.md path override
  --dry-run                   Validate everything and test manifest merge without mutating GitHub
  --allow-published           Permit updating a non-draft release (refused by default)
  -h, --help                  Show this help
USAGE
}

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" >/dev/null 2>&1 && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)"

TAG=""
REPO="ShareX/ShareX-GPUI"
PRIVATE_REPO="ShareX/macos-builder"
RUN_ID=""
ARTIFACT_DIR=""
EXPECTED_SHA=""
BASE_MANIFEST=""
CHANGELOG_OVERRIDE=""
DRY_RUN=0
ALLOW_PUBLISHED=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --tag)
      [[ $# -ge 2 ]] || { echo "Error: --tag requires a value." >&2; exit 2; }
      TAG="$2"
      shift 2
      ;;
    --repo)
      [[ $# -ge 2 ]] || { echo "Error: --repo requires owner/name." >&2; exit 2; }
      REPO="$2"
      shift 2
      ;;
    --private-repo)
      [[ $# -ge 2 ]] || { echo "Error: --private-repo requires owner/name." >&2; exit 2; }
      PRIVATE_REPO="$2"
      shift 2
      ;;
    --run-id)
      [[ $# -ge 2 ]] || { echo "Error: --run-id requires a numeric ID." >&2; exit 2; }
      RUN_ID="$2"
      shift 2
      ;;
    --artifact-dir)
      [[ $# -ge 2 ]] || { echo "Error: --artifact-dir requires a directory path." >&2; exit 2; }
      ARTIFACT_DIR="$2"
      shift 2
      ;;
    --expected-sha)
      [[ $# -ge 2 ]] || { echo "Error: --expected-sha requires a 40-hex SHA." >&2; exit 2; }
      EXPECTED_SHA="$2"
      shift 2
      ;;
    --base-manifest)
      [[ $# -ge 2 ]] || { echo "Error: --base-manifest requires a file path." >&2; exit 2; }
      BASE_MANIFEST="$2"
      shift 2
      ;;
    --changelog)
      [[ $# -ge 2 ]] || { echo "Error: --changelog requires a file path." >&2; exit 2; }
      CHANGELOG_OVERRIDE="$2"
      shift 2
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --allow-published)
      ALLOW_PUBLISHED=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: unknown argument '$1'." >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ ! "$TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "Error: --tag must match vX.Y.Z or vX.Y.Z-prerelease (got: '$TAG')." >&2
  exit 2
fi
if [[ ! "$REPO" =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$ ]]; then
  echo "Error: invalid --repo '$REPO'." >&2
  exit 2
fi
if [[ ! "$PRIVATE_REPO" =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$ ]]; then
  echo "Error: invalid --private-repo '$PRIVATE_REPO'." >&2
  exit 2
fi
if [[ -n "$RUN_ID" && -n "$ARTIFACT_DIR" ]] || [[ -z "$RUN_ID" && -z "$ARTIFACT_DIR" ]]; then
  echo "Error: pass exactly one of --run-id or --artifact-dir." >&2
  exit 2
fi
if [[ -n "$RUN_ID" && ! "$RUN_ID" =~ ^[0-9]+$ ]]; then
  echo "Error: --run-id must be numeric (got: '$RUN_ID')." >&2
  exit 2
fi
if [[ -n "$EXPECTED_SHA" && ! "$EXPECTED_SHA" =~ ^[0-9a-f]{40}$ ]]; then
  echo "Error: --expected-sha must be a lowercase 40-hex commit SHA." >&2
  exit 2
fi
if [[ -n "$CHANGELOG_OVERRIDE" && ! -f "$CHANGELOG_OVERRIDE" ]]; then
  echo "Error: --changelog file does not exist: $CHANGELOG_OVERRIDE" >&2
  exit 1
fi
if [[ -n "$BASE_MANIFEST" && ! -f "$BASE_MANIFEST" ]]; then
  echo "Error: --base-manifest file does not exist: $BASE_MANIFEST" >&2
  exit 1
fi

command -v python3 >/dev/null 2>&1 || { echo "Error: required command not found: python3" >&2; exit 1; }
if [[ $DRY_RUN -eq 0 || -n "$RUN_ID" ]]; then
  for cmd in gh jq; do
    command -v "$cmd" >/dev/null 2>&1 || { echo "Error: required command not found: $cmd" >&2; exit 1; }
  done
fi

VERSION="${TAG#v}"
ARTIFACT_NAME="ShareX-${VERSION}-macos-arm64"
DMG_NAME="${ARTIFACT_NAME}.dmg"
ZIP_NAME="${ARTIFACT_NAME}.zip"
STAGING_TAG="staging-sharex-gpui-${VERSION}-run-${RUN_ID}"

tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT

TAG_COMMIT_SHA="$EXPECTED_SHA"
if [[ $DRY_RUN -eq 0 || -n "$RUN_ID" ]]; then
  release_json="$(gh release view "$TAG" --repo "$REPO" --json isDraft,url,name,assets,body)"
  is_draft="$(printf '%s' "$release_json" | jq -r '.isDraft')"
  if [[ "$is_draft" != "true" && $ALLOW_PUBLISHED -eq 0 ]]; then
    echo "Error: release '$TAG' on '$REPO' is already published (isDraft=$is_draft). Refusing to modify without --allow-published." >&2
    exit 1
  fi

  ref_json="$(gh api "repos/${REPO}/git/ref/tags/${TAG}")"
  obj_type="$(printf '%s' "$ref_json" | jq -r '.object.type')"
  obj_sha="$(printf '%s' "$ref_json" | jq -r '.object.sha')"
  if [[ "$obj_type" == "tag" ]]; then
    TAG_COMMIT_SHA="$(gh api "repos/${REPO}/git/tags/${obj_sha}" --jq '.object.sha')"
  elif [[ "$obj_type" == "commit" ]]; then
    TAG_COMMIT_SHA="$obj_sha"
  else
    echo "Error: unexpected tag object type '$obj_type' for '$TAG'." >&2
    exit 1
  fi
  if [[ -n "$EXPECTED_SHA" && "$EXPECTED_SHA" != "$TAG_COMMIT_SHA" ]]; then
    echo "Error: --expected-sha ($EXPECTED_SHA) does not match tag '$TAG' commit ($TAG_COMMIT_SHA)." >&2
    exit 1
  fi

  compare_status="$(gh api "repos/${REPO}/compare/rust...${TAG_COMMIT_SHA}" --jq '.status')"
  if [[ "$compare_status" != "identical" && "$compare_status" != "behind" ]]; then
    echo "Error: tag '$TAG' commit $TAG_COMMIT_SHA is not reachable from '$REPO' rust (status=$compare_status)." >&2
    exit 1
  fi
fi

if [[ -n "$RUN_ID" ]]; then
  run_json="$(gh run view "$RUN_ID" --repo "$PRIVATE_REPO" --json status,conclusion,event,workflowName,url)"
  run_status="$(printf '%s' "$run_json" | jq -r '.status')"
  run_conclusion="$(printf '%s' "$run_json" | jq -r '.conclusion')"
  run_event="$(printf '%s' "$run_json" | jq -r '.event')"
  run_workflow="$(printf '%s' "$run_json" | jq -r '.workflowName')"
  if [[ "$run_status" != "completed" || "$run_conclusion" != "success" ]]; then
    echo "Error: private run $RUN_ID is not green (status=$run_status, conclusion=$run_conclusion)." >&2
    exit 1
  fi
  if [[ "$run_event" != "workflow_dispatch" ]]; then
    echo "Error: private run $RUN_ID event must be workflow_dispatch (got: $run_event)." >&2
    exit 1
  fi
  if [[ "$run_workflow" != "ShareX-GPUI macOS Release" ]]; then
    echo "Error: private run $RUN_ID workflow mismatch (expected 'ShareX-GPUI macOS Release', got: '$run_workflow')." >&2
    exit 1
  fi

  releases_raw="$tmp_dir/private-releases.json"
  gh api --paginate "repos/${PRIVATE_REPO}/releases?per_page=100" > "$releases_raw"

  pkg_dir="$tmp_dir/artifact"
  mkdir -p "$pkg_dir"

  assets_tsv="$(
    python3 - "$releases_raw" "$STAGING_TAG" "$DMG_NAME" "$ZIP_NAME" <<'PY'
import json, sys
from pathlib import Path

raw_text = Path(sys.argv[1]).read_text(encoding="utf-8")
staging_tag = sys.argv[2]
expected_names = {sys.argv[3], sys.argv[4], "SHA256SUMS.txt", "metadata.json"}

decoder = json.JSONDecoder()
pos = 0
releases = []
while pos < len(raw_text):
    while pos < len(raw_text) and raw_text[pos].isspace():
        pos += 1
    if pos >= len(raw_text):
        break
    chunk, pos = decoder.raw_decode(raw_text, pos)
    if isinstance(chunk, list):
        releases.extend(chunk)
    else:
        raise SystemExit("Error: unexpected non-array JSON from private releases API")

matches = [r for r in releases if r.get("draft") is True and r.get("tag_name") == staging_tag]
if len(matches) != 1:
    raise SystemExit(
        f"Error: expected exactly 1 private staging draft release with tag '{staging_tag}', found {len(matches)}"
    )

assets = matches[0].get("assets") or []
actual_names = {a.get("name") for a in assets}
if actual_names != expected_names:
    raise SystemExit(
        f"Error: private staging release '{staging_tag}' assets mismatch.\n"
        f"  expected: {sorted(expected_names)}\n"
        f"  actual:   {sorted(str(n) for n in actual_names)}"
    )

for asset in sorted(assets, key=lambda a: a["name"]):
    asset_id = asset.get("id")
    if not isinstance(asset_id, int):
        raise SystemExit(f"Error: invalid numeric asset id for {asset.get('name')!r}: {asset_id!r}")
    print(f"{asset_id}\t{asset['name']}")
PY
  )"

  while IFS=$'\t' read -r asset_id asset_name; do
    [[ -n "$asset_id" && -n "$asset_name" ]] || continue
    gh api -H "Accept: application/octet-stream" "repos/${PRIVATE_REPO}/releases/assets/${asset_id}" > "$pkg_dir/$asset_name"
  done <<< "$assets_tsv"
else
  pkg_dir="$ARTIFACT_DIR"
  [[ -d "$pkg_dir" ]] || { echo "Error: --artifact-dir does not exist: $pkg_dir" >&2; exit 1; }
fi

if [[ -z "$TAG_COMMIT_SHA" ]]; then
  echo "Error: --expected-sha is required for offline --artifact-dir --dry-run verification." >&2
  exit 2
fi

verified_json="$(
  python3 - "$pkg_dir" "$REPO" "$VERSION" "$TAG_COMMIT_SHA" "$DMG_NAME" "$ZIP_NAME" "$RUN_ID" <<'PY'
import hashlib, json, re, sys
from pathlib import Path

pkg = Path(sys.argv[1])
repo = sys.argv[2]
version = sys.argv[3]
expected_sha = sys.argv[4]
dmg_name = sys.argv[5]
zip_name = sys.argv[6]
expected_run_id = sys.argv[7]

expected_entries = {dmg_name, zip_name, "SHA256SUMS.txt", "metadata.json"}
actual_entries = {p.name for p in pkg.iterdir()}
if actual_entries != expected_entries:
    raise SystemExit(
        f"Error: artifact directory entries mismatch.\n"
        f"  expected: {sorted(expected_entries)}\n"
        f"  actual:   {sorted(actual_entries)}"
    )

for name in sorted(expected_entries):
    p = pkg / name
    if p.is_symlink() or not p.is_file():
        raise SystemExit(f"Error: artifact entry is not a regular file: {name}")
    if p.stat().st_size == 0:
        raise SystemExit(f"Error: artifact entry is empty: {name}")

meta = json.loads((pkg / "metadata.json").read_text(encoding="utf-8"))
checks = {
    "repo": repo,
    "version": version,
    "arch": "arm64",
    "target": "aarch64-apple-darwin",
    "commit_sha": expected_sha,
    "runner": "meepbook-macos",
}
for k, want in checks.items():
    got = meta.get(k)
    if got != want:
        raise SystemExit(f"Error: metadata.json field '{k}' mismatch (expected {want!r}, got {got!r})")
if meta.get("is_release") is not True:
    raise SystemExit(f"Error: metadata.json field 'is_release' must be true (got {meta.get('is_release')!r})")
if expected_run_id and str(meta.get("run_id", "")) != expected_run_id:
    raise SystemExit(f"Error: metadata.json field 'run_id' mismatch (expected {expected_run_id!r}, got {meta.get('run_id')!r})")

meta_files = meta.get("files")
if not isinstance(meta_files, dict) or set(meta_files.keys()) != {dmg_name, zip_name}:
    raise SystemExit(f"Error: metadata.json 'files' keys mismatch: {meta_files!r}")

sum_lines = [l.strip() for l in (pkg / "SHA256SUMS.txt").read_text(encoding="utf-8").splitlines() if l.strip()]
if len(sum_lines) != 2:
    raise SystemExit(f"Error: SHA256SUMS.txt must contain exactly 2 lines (got {len(sum_lines)})")

sums = {}
for line in sum_lines:
    m = re.match(r'^([0-9A-Fa-f]{64})  ([A-Za-z0-9._-]+)$', line)
    if not m:
        raise SystemExit(f"Error: malformed SHA256SUMS.txt line: {line!r}")
    sums[m.group(2)] = m.group(1).upper()

if set(sums.keys()) != {dmg_name, zip_name}:
    raise SystemExit(f"Error: SHA256SUMS.txt filenames mismatch: {sorted(sums.keys())}")

computed = {}
for name in (dmg_name, zip_name):
    digest = hashlib.sha256((pkg / name).read_bytes()).hexdigest().upper()
    meta_hash = str(meta_files[name]).upper()
    if digest != meta_hash:
        raise SystemExit(f"Error: SHA256 mismatch vs metadata.json for {name} (computed={digest}, metadata={meta_hash})")
    if digest != sums[name]:
        raise SystemExit(f"Error: SHA256 mismatch vs SHA256SUMS.txt for {name} (computed={digest}, sums={sums[name]})")
    computed[name] = digest

print(json.dumps({
    "repo": repo,
    "version": version,
    "commit_sha": expected_sha,
    "signed": meta.get("signed", "unknown"),
    "notarized": bool(meta.get("notarized", False)),
    "profile": meta.get("profile", "unknown"),
    "run_url": meta.get("run_url", ""),
    "files": computed,
}))
PY
)"

if [[ -n "$BASE_MANIFEST" ]]; then
  base_manifest="$BASE_MANIFEST"
elif [[ $DRY_RUN -eq 1 && -z "$RUN_ID" ]]; then
  echo "Error: --base-manifest is required for offline --artifact-dir --dry-run verification." >&2
  exit 2
else
  base_manifest_dir="$tmp_dir/base-manifest"
  mkdir -p "$base_manifest_dir"
  gh release download "$TAG" --repo "$REPO" --pattern sharex-release.json --dir "$base_manifest_dir" --clobber
  base_manifest="$base_manifest_dir/sharex-release.json"
  [[ -f "$base_manifest" ]] || { echo "Error: draft release '$TAG' on '$REPO' is missing sharex-release.json." >&2; exit 1; }
fi

merged_manifest="$tmp_dir/sharex-release.json"
python3 "$REPO_ROOT/scripts/build-release-manifest.py" \
  --base-manifest "$base_manifest" \
  --dir "$pkg_dir" \
  --version "$VERSION" \
  --repo "$REPO" \
  --out "$merged_manifest"

manifest_summary="$(
  python3 - "$base_manifest" "$merged_manifest" "$pkg_dir/$ZIP_NAME" "$ZIP_NAME" "$verified_json" <<'PY'
import hashlib, json, sys
from pathlib import Path

base = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
merged = json.loads(Path(sys.argv[2]).read_text(encoding="utf-8"))
zip_path = Path(sys.argv[3])
zip_name = sys.argv[4]
verified = json.loads(sys.argv[5])["files"]

prior_ids = {a["id"] for a in base["artifacts"] if a["id"] != "macos-arm64-app"}
merged_by_id = {a["id"]: a for a in merged["artifacts"]}

missing_prior = sorted(prior_ids - set(merged_by_id.keys()))
if missing_prior:
    raise SystemExit(f"Error: merged manifest dropped prior artifacts: {missing_prior}")

macos = merged_by_id.get("macos-arm64-app")
if not macos:
    raise SystemExit("Error: merged manifest is missing macos-arm64-app")
if macos.get("file") != zip_name:
    raise SystemExit(f"Error: merged manifest macos-arm64-app file mismatch: {macos.get('file')!r} != {zip_name!r}")
expected_zip_sha = verified[zip_name].lower()
if macos.get("sha256") != expected_zip_sha:
    raise SystemExit(f"Error: merged manifest macos-arm64-app sha256 mismatch: {macos.get('sha256')!r} != {expected_zip_sha!r}")
expected_zip_size = zip_path.stat().st_size
if macos.get("size") != expected_zip_size:
    raise SystemExit(f"Error: merged manifest macos-arm64-app size mismatch: {macos.get('size')!r} != {expected_zip_size!r}")

manifest_sha = hashlib.sha256(Path(sys.argv[2]).read_bytes()).hexdigest().upper()
print(json.dumps({
    "manifest_sha256": manifest_sha,
    "artifact_ids": [a["id"] for a in merged["artifacts"]],
}))
PY
)"

echo "Verified macOS artifact:"
python3 -c 'import json,sys; print(json.dumps(json.loads(sys.argv[1]), indent=2))' "$verified_json"
echo "Verified merged manifest:"
python3 -c 'import json,sys; print(json.dumps(json.loads(sys.argv[1]), indent=2))' "$manifest_summary"

if [[ $DRY_RUN -eq 1 ]]; then
  echo "[dry-run] Would upload $DMG_NAME, $ZIP_NAME, and merged sharex-release.json to $REPO release $TAG and rebuild RELEASE_BODY.md."
  exit 0
fi

gh release upload "$TAG" --repo "$REPO" --clobber "$pkg_dir/$DMG_NAME" "$pkg_dir/$ZIP_NAME" "$merged_manifest"

updated_json="$(gh release view "$TAG" --repo "$REPO" --json assets,body)"
existing_body_file="$tmp_dir/existing-body.md"
checksums_json="$tmp_dir/checksums.json"

python3 - "$verified_json" "$manifest_summary" "$updated_json" "$existing_body_file" "$checksums_json" <<'PY'
import json, sys
from pathlib import Path

verified_files = dict(json.loads(sys.argv[1])["files"])
manifest_sha = json.loads(sys.argv[2])["manifest_sha256"]
verified_files["sharex-release.json"] = manifest_sha

updated = json.loads(sys.argv[3])
Path(sys.argv[4]).write_text(updated.get("body") or "", encoding="utf-8")

checksums = {}
for asset in updated.get("assets") or []:
    name = asset["name"]
    if name.endswith(".sha256"):
        continue
    digest = asset.get("digest") or ""
    if digest.startswith("sha256:"):
        digest_hex = digest.split(":", 1)[1].upper()
    else:
        digest_hex = ""
    if not digest_hex:
        raise SystemExit(f"Error: missing sha256 digest on release asset '{name}'")
    if name in verified_files and digest_hex != verified_files[name]:
        raise SystemExit(
            f"Error: GitHub asset digest mismatch for {name}: github={digest_hex}, local={verified_files[name]}"
        )
    checksums[name] = digest_hex

for name in verified_files:
    if name not in checksums:
        raise SystemExit(f"Error: uploaded asset '{name}' missing from release asset list")

Path(sys.argv[5]).write_text(json.dumps(checksums, indent=2, sort_keys=True) + "\n", encoding="utf-8")
PY

changelog_file="$tmp_dir/CHANGELOG.md"
if [[ -n "$CHANGELOG_OVERRIDE" ]]; then
  changelog_file="$CHANGELOG_OVERRIDE"
elif git -C "$REPO_ROOT" show "${TAG_COMMIT_SHA}:CHANGELOG.md" > "$changelog_file" 2>/dev/null && [[ -s "$changelog_file" ]]; then
  :
elif gh api "repos/${REPO}/contents/CHANGELOG.md?ref=${TAG_COMMIT_SHA}" -H "Accept: application/vnd.github.raw" > "$changelog_file" 2>/dev/null && [[ -s "$changelog_file" ]]; then
  :
elif [[ -f "$REPO_ROOT/CHANGELOG.md" ]]; then
  changelog_file="$REPO_ROOT/CHANGELOG.md"
else
  : > "$changelog_file"
fi

body_file="$tmp_dir/RELEASE_BODY.md"
python3 "$REPO_ROOT/scripts/build-release-body.py" \
  --version "$VERSION" \
  --tag "$TAG" \
  --changelog "$changelog_file" \
  --fallback-notes-from "$existing_body_file" \
  --checksums-json "$checksums_json" \
  --out "$body_file"

gh release edit "$TAG" --repo "$REPO" --title "ShareX ${VERSION}" --notes-file "$body_file"

final_json="$(gh release view "$TAG" --repo "$REPO" --json assets,body,url,isDraft)"
python3 - "$verified_json" "$manifest_summary" "$final_json" "$ALLOW_PUBLISHED" <<'PY'
import json, sys

verified = dict(json.loads(sys.argv[1])["files"])
verified["sharex-release.json"] = json.loads(sys.argv[2])["manifest_sha256"]
final = json.loads(sys.argv[3])
allow_published = sys.argv[4] == "1"

if not final.get("isDraft") and not allow_published:
    raise SystemExit(f"Error: final release unexpectedly left draft state (isDraft={final.get('isDraft')})")

asset_names = {a["name"] for a in final.get("assets") or []}
body = final.get("body") or ""

for name, digest in verified.items():
    if name not in asset_names:
        raise SystemExit(f"Error: final release missing asset {name}")
    if f"| {name} | `{digest}` |" not in body:
        raise SystemExit(f"Error: final release body missing verified SHA256 row for {name}")

print(f"OK: updated {final['url']} (isDraft={final['isDraft']}, total_assets={len(asset_names)})")
PY

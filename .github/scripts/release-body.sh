#!/usr/bin/env bash
# Writes the body of a GitHub Release (changelog link and SHA-256 table of every file in a directory) to a file and to
# the job summary.
#
# Usage: release-body.sh <asset-dir> <output-file>
# Set RELEASE_TAG and IS_TAG=true to add the changelog link of a tagged release.
set -euo pipefail

assets="$1"
out="$2"

{
  if [[ "${IS_TAG:-false}" == "true" ]]; then
    printf '**Changelog:** https://getsharex.com/changelog#%s\n\n' "$RELEASE_TAG"
  fi
  printf '| File | SHA256 |\n| --- | --- |\n'
  find "$assets" -maxdepth 1 -type f ! -name '*.sha256' -printf '%f\n' | LC_ALL=C sort | while IFS= read -r name; do
    hash="$(sha256sum < "$assets/$name" | awk '{print toupper($1)}')"
    printf '| %s | `%s` |\n' "$name" "$hash"
  done
} > "$out"

cat "$out" >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
cat "$out"

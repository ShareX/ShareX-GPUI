#!/usr/bin/env bash
# Works out what a Release run builds and writes it to $GITHUB_OUTPUT:
#   version, profile, prerelease, is_tag, and windows/macos/linux (true or false).
#
# A pushed vX.Y.Z tag is a release. The tag must match the Cargo.toml version and point at a commit on rust, because
# that build is the one that gets signed. Any other run (started by hand) builds the Cargo.toml version as a dev build,
# which is never signed or published.
#
# Reads INPUT_PROFILE and INPUT_PLATFORMS (the workflow_dispatch inputs), GH_TOKEN and the default GITHUB_* variables.
set -euo pipefail

fail() {
  echo "::error::$*"
  exit 1
}

# The version goes into file names, package metadata and scripts, so it may only hold semver characters.
semver='^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'

cargo_version="$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')"
[[ "$cargo_version" =~ $semver ]] || fail "Cargo.toml version '$cargo_version' is not a semver version."

if [[ "$GITHUB_EVENT_NAME" == "push" && "$GITHUB_REF" == refs/tags/v* ]]; then
  version="${GITHUB_REF_NAME#v}"
  [[ "$version" =~ $semver ]] || fail "Tag '$GITHUB_REF_NAME' is not vX.Y.Z or vX.Y.Z-suffix."
  if [[ "$version" != "$cargo_version" && "${version%%-*}" != "$cargo_version" ]]; then
    fail "Tag $GITHUB_REF_NAME does not match the Cargo.toml version $cargo_version."
  fi

  # A tag can be pushed on any commit. "identical" or "behind" means rust already holds this one.
  status="$(gh api "repos/$GITHUB_REPOSITORY/compare/rust...$GITHUB_SHA" --jq .status)"
  if [[ "$status" != "identical" && "$status" != "behind" ]]; then
    fail "Tag $GITHUB_REF_NAME points at $GITHUB_SHA, which is not on rust ($status)."
  fi

  if [[ "$version" == 0.* || "$version" == *-* ]]; then
    profile="release-fast"
  else
    profile="release"
  fi
  prerelease=""
  is_tag="true"
else
  version="$cargo_version"
  profile="${INPUT_PROFILE:-release-fast}"
  prerelease="dev$GITHUB_RUN_NUMBER"
  is_tag="false"
fi

case "$profile" in
  release-fast | release | dist) ;;
  *) fail "Unknown Cargo profile '$profile'." ;;
esac

# A tag builds every platform; a run by hand can pick one.
platforms="${INPUT_PLATFORMS:-all}"
{
  echo "version=$version"
  echo "profile=$profile"
  echo "prerelease=$prerelease"
  echo "is_tag=$is_tag"
  for platform in windows macos linux; do
    if [[ "$platforms" == "all" || "$platforms" == "$platform" ]]; then
      echo "$platform=true"
    else
      echo "$platform=false"
    fi
  done
} >> "$GITHUB_OUTPUT"

echo "version=$version profile=$profile is_tag=$is_tag prerelease=${prerelease:-<none>} platforms=$platforms"

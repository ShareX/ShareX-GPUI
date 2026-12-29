#!/usr/bin/env bash
# Verify the exact DMG and the app extracted from the exact ZIP that will be uploaded.
set -euo pipefail

dmg="$1"
zip_app="$2"
if [[ ! "${MACOS_TEAM_ID:-}" =~ ^[A-Z0-9]{10}$ ]]; then
  echo "::error::An approved Apple Developer Team ID is required for package verification"
  exit 1
fi
requirement="anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"$MACOS_TEAM_ID\""

codesign --verify --strict -R "=$requirement" "$dmg"
xcrun stapler validate "$dmg"
codesign --verify --strict --deep -R "=$requirement" "$zip_app"
xcrun stapler validate "$zip_app"
spctl --assess --type execute --verbose "$zip_app"

mount="$(mktemp -d)"
mounted=false
cleanup() {
  if [[ "$mounted" == true ]]; then
    hdiutil detach "$mount" >/dev/null
  fi
  rmdir "$mount"
}
trap cleanup EXIT
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$dmg" >/dev/null
mounted=true
codesign --verify --strict --deep -R "=$requirement" "$mount/ShareX.app"
spctl --assess --type execute --verbose "$mount/ShareX.app"

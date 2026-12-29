#!/usr/bin/env bash
# Runs only in the macos-signing job on a release tag, after downloading the prebuilt files.
set -euo pipefail
umask 077

for name in MACOS_CERTIFICATE MACOS_CERTIFICATE_PASSWORD MACOS_NOTARY_KEY_B64 MACOS_NOTARY_KEY_ID MACOS_NOTARY_ISSUER MACOS_TEAM_ID; do
  if [[ -z "${!name:-}" ]]; then
    echo "::error::Missing $name in the macos-signing environment"
    exit 1
  fi
done
if [[ ! "$MACOS_TEAM_ID" =~ ^[A-Z0-9]{10}$ ]]; then
  echo "::error::MACOS_TEAM_ID must be the approved 10-character Apple Developer Team ID"
  exit 1
fi

keychain="$RUNNER_TEMP/sharex-signing.keychain-db"
certificate="$RUNNER_TEMP/sharex-certificate.p12"
export MACOS_NOTARY_KEY="$RUNNER_TEMP/sharex-notary.p8"
existing_keychains=()
keychain_in_search_list=false

cleanup() {
  rm -f "$certificate" "${MACOS_NOTARY_KEY:-}"
  if [[ "$keychain_in_search_list" == true ]]; then
    if [[ ${#existing_keychains[@]} -gt 0 ]]; then
      security list-keychains -d user -s "${existing_keychains[@]}" >/dev/null 2>&1 || true
    else
      security list-keychains -d user -s >/dev/null 2>&1 || true
    fi
  fi
  if [[ -f "$keychain" ]]; then
    security delete-keychain "$keychain" >/dev/null 2>&1 || true
    rm -f "$keychain"
  fi
}
trap cleanup EXIT

while IFS= read -r line; do
  line="${line#"${line%%[![:space:]]*}"}"
  line="${line%"${line##*[![:space:]]}"}"
  line="${line#\"}"
  line="${line%\"}"
  if [[ -n "$line" && "$line" != "$keychain" ]]; then
    existing_keychains+=("$line")
  fi
done < <(security list-keychains -d user)

password="$(uuidgen)"
printf '%s' "$MACOS_CERTIFICATE" | tr -d '[:space:]' | base64 --decode > "$certificate"
printf '%s' "$MACOS_NOTARY_KEY_B64" | tr -d '[:space:]' | base64 --decode > "$MACOS_NOTARY_KEY"
rm -f "$keychain"
security create-keychain -p "$password" "$keychain"
security set-keychain-settings -lut 21600 "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$certificate" -k "$keychain" -f pkcs12 -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
rm -f "$certificate"
unset MACOS_CERTIFICATE MACOS_CERTIFICATE_PASSWORD MACOS_NOTARY_KEY_B64

# Include the temporary keychain in the user search list so codesign and find-identity can resolve
# intermediate certificates imported from the PKCS#12 archive, while preserving existing keychains.
security list-keychains -d user -s "$keychain" ${existing_keychains[@]+"${existing_keychains[@]}"}
keychain_in_search_list=true

# Pin the signer to the sole valid Developer ID Application identity for the approved team in this keychain.
MACOS_SIGN_IDENTITY="$(security find-identity -v -p codesigning "$keychain" | awk -v team="$MACOS_TEAM_ID" '
  /"Developer ID Application: / && substr($0, length($0) - length(team) - 2) == "(" team ")\"" {print $2}
')"
if [[ ! "$MACOS_SIGN_IDENTITY" =~ ^[[:xdigit:]]{40}$ ]]; then
  echo "::error::Expected exactly one valid Developer ID Application identity for the approved team"
  exit 1
fi
export MACOS_SIGN_IDENTITY
export MACOS_SIGN_KEYCHAIN="$keychain"
export MACOS_REQUIRE_NOTARIZATION=true
security set-key-partition-list -S apple-tool:,apple: -k "$password" "$keychain" >/dev/null

./packaging/macos/package-macos.sh --prebuilt-dir "$RUNNER_TEMP/prebuilt" \
  --third-party-notices "$RUNNER_TEMP/prebuilt/Licenses/ThirdPartyNotices.txt" \
  --version "$VERSION" "$ARCH" "$RUNNER_TEMP/package"

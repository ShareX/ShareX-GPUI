#!/usr/bin/env bash
# Builds/stages ShareX.app for macOS and packages it as a .zip and (on macOS) a .dmg.
#
#   packaging/macos/package-macos.sh [--prebuilt-dir DIR] [--version X.Y.Z] [arm64|x64] [OUTPUT_DIR]
#
# On macOS the bundle is signed ad hoc by default, or with Developer ID + hardened runtime when
# MACOS_SIGN_IDENTITY is set, and optionally notarized + stapled when:
#   MACOS_NOTARY_PROFILE                                     keychain profile name
#   MACOS_NOTARY_KEY, MACOS_NOTARY_KEY_ID, MACOS_NOTARY_ISSUER  App Store Connect API key (.p8)
set -euo pipefail

prebuilt_dir=""
version_override=""
while [ $# -gt 0 ]; do
  case "$1" in
    --prebuilt-dir)
      [ $# -ge 2 ] || { echo "--prebuilt-dir needs a directory path" >&2; exit 2; }
      prebuilt_dir="$2"
      shift 2
      ;;
    --version)
      [ $# -ge 2 ] || { echo "--version needs a version value" >&2; exit 2; }
      version_override="$2"
      shift 2
      ;;
    -h|--help)
      echo "Usage: package-macos.sh [--prebuilt-dir DIR] [--version X.Y.Z] [arm64|x64] [OUTPUT_DIR]"
      exit 0
      ;;
    --)
      shift
      break
      ;;
    *)
      break
      ;;
  esac
done

arch="${1:-arm64}"
out="${2:-artifacts}"
case "$arch" in
  arm64) target="aarch64-apple-darwin" ;;
  x64) target="x86_64-apple-darwin" ;;
  *) echo "Unknown architecture '$arch' (arm64 or x64)" >&2; exit 2 ;;
esac

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"

if [ -n "$version_override" ]; then
  version="$version_override"
else
  version="$(python3 - "$repo/Cargo.toml" <<'PY'
import re, sys
from pathlib import Path
text = Path(sys.argv[1]).read_text(encoding="utf-8")
in_section = False
for line in text.splitlines():
    s = line.strip()
    if s.startswith("["):
        in_section = (s == "[workspace.package]")
        continue
    if in_section:
        m = re.match(r'^version\s*=\s*"([^"]+)"', s)
        if m:
            print(m.group(1))
            sys.exit(0)
sys.exit(1)
PY
)"
fi

staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT

if [ -n "$prebuilt_dir" ]; then
  [ -x "$prebuilt_dir/sharex" ] || { echo "Missing prebuilt binary: $prebuilt_dir/sharex" >&2; exit 1; }
  [ -x "$prebuilt_dir/sharex-trigger" ] || { echo "Missing prebuilt binary: $prebuilt_dir/sharex-trigger" >&2; exit 1; }
  [ -x "$prebuilt_dir/sharex-native-messaging-host" ] || { echo "Missing prebuilt binary: $prebuilt_dir/sharex-native-messaging-host" >&2; exit 1; }
  build_out="$prebuilt_dir"
else
  echo "Building ShareX $version for $target (profile=dist)..."
  cargo build --manifest-path "$repo/Cargo.toml" --profile dist --target "$target" -p sharex -p sharex-trigger -p sharex-native-messaging-host --locked
  build_out="$repo/target/$target/dist"
fi

app="$staging/ShareX.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp -a "$build_out/sharex" "$app/Contents/MacOS/sharex"
cp -a "$build_out/sharex-trigger" "$app/Contents/MacOS/sharex-trigger"
cp -a "$build_out/sharex-native-messaging-host" "$app/Contents/MacOS/sharex-native-messaging-host"
chmod +x "$app/Contents/MacOS/sharex" "$app/Contents/MacOS/sharex-trigger" "$app/Contents/MacOS/sharex-native-messaging-host"
# ONNX Runtime for OCR and the Background remover, put next to the executables by sharex-onnx's build script. It is
# signed with the other Mach-O files below. Microsoft ships none for Intel macOS, where OCR reports it missing.
# Its licence and notices go in Contents/Resources/Licenses.
if [ "$arch" = arm64 ]; then
  for file in libonnxruntime.dylib Licenses/Microsoft.ML.OnnxRuntime_license.txt Licenses/Microsoft.ML.OnnxRuntime_ThirdPartyNotices.txt; do
    [ -f "$build_out/$file" ] || { echo "Missing $build_out/$file (sharex-onnx's build script copies it there; see its build warnings)" >&2; exit 1; }
  done
  cp -a "$build_out/libonnxruntime.dylib" "$app/Contents/MacOS/libonnxruntime.dylib"
fi
# FFmpeg's libraries for the Video and Audio editors and the Video thumbnailer, put next to the executables by
# sharex-ffmpeg's build script, which takes them from Homebrew's packages for Apple silicon (its homebrew.rs lists them).
# They are signed below too.
if [ "$arch" = arm64 ]; then
  libraries="$(sed -n 's/^ *libraries: &\[\(.*\)\],$/\1/p' "$repo/crates/sharex-ffmpeg/homebrew.rs" | tr -d '",')"
  [ -n "$libraries" ] || { echo "No libraries found in sharex-ffmpeg's homebrew.rs" >&2; exit 1; }
  for file in $libraries; do
    [ -f "$build_out/$file" ] || { echo "Missing $build_out/$file (sharex-ffmpeg's build script copies it there; see its build warnings)" >&2; exit 1; }
    cp -a "$build_out/$file" "$app/Contents/MacOS/$file"
  done
  [ -f "$build_out/Licenses/FFmpeg_license.txt" ] || { echo "Missing $build_out/Licenses/FFmpeg_license.txt (sharex-ffmpeg's build script writes it)" >&2; exit 1; }
fi
# Licences and notices: ONNX Runtime's on Apple silicon, and on both the Independent JPEG Group's acknowledgement for
# the JPEG writer, written by sharex-tools' build script.
[ -f "$build_out/Licenses/libjpeg-turbo_license.txt" ] || { echo "Missing $build_out/Licenses/libjpeg-turbo_license.txt (sharex-tools' build script writes it)" >&2; exit 1; }
cp -a "$build_out/Licenses" "$app/Contents/Resources/Licenses"
# Every crate's and other third-party notice, written from Cargo.lock (#1354).
python3 "$repo/scripts/third-party-notices.py" --output "$app/Contents/Resources/Licenses/ThirdPartyNotices.txt"
chmod 644 "$app/Contents/Resources/Licenses/ThirdPartyNotices.txt"

# ShareX looks beside its executable for the FFmpeg program, for recording and the other video tools. Pin the imageio-ffmpeg wheels
# and extract only the standalone Mach-O, without installing Python packages.
case "$arch" in
  arm64)
    ffmpeg_url="https://files.pythonhosted.org/packages/dc/4d/6dd3d55215c69761ffcdd5042ac761cc8b70f2777f363e0e7850336523d0/imageio_ffmpeg-0.8.2-py3-none-macosx_12_0_arm64.whl"
    ffmpeg_sha=113f7c0b6ea4bbc67005ddb0d8b63ed27a35b01c13c79ea9c459442f627aa4f3
    ffmpeg_binary=ffmpeg-macos-aarch64-v9.0
    ;;
  x64)
    ffmpeg_url="https://files.pythonhosted.org/packages/9a/ba/3fec33193ac1ac28eb1a096d753955fa1db6cb09affc9eb935f3f6abbb2f/imageio_ffmpeg-0.8.2-py3-none-macosx_10_13_x86_64.whl"
    ffmpeg_sha=f9cbd6416cf0238f0e94167d91b3326b22d4588eeae1fd788c2e7cac9fc0c7c5
    ffmpeg_binary=ffmpeg-macos-x86_64-v9.0.2
    ;;
esac
curl -fsS --retry 3 --max-time 180 "$ffmpeg_url" -o "$staging/ffmpeg.whl"
(cd "$staging" && echo "$ffmpeg_sha  ffmpeg.whl" | shasum -a 256 -c -)
ffmpeg="$app/Contents/MacOS/ffmpeg"
unzip -p "$staging/ffmpeg.whl" "imageio_ffmpeg/binaries/$ffmpeg_binary" > "$ffmpeg"
chmod 755 "$ffmpeg"
if command -v lipo >/dev/null; then
  lipo "$ffmpeg" -verify_arch "${arch/x64/x86_64}"
fi
# After the licences of the libraries, which the build script wrote.
{
  echo "FFmpeg ($ffmpeg_binary), distributed under the GNU GPL."
  echo "Source: https://ffmpeg.org/releases/  Binary: $ffmpeg_url"
  cat "$repo/LICENSE.txt"
} >> "$app/Contents/Resources/Licenses/FFmpeg_license.txt"

# Non-code data files belong in Contents/Resources, not Contents/MacOS, because `codesign --verify --strict` treats
# every file in Contents/MacOS as code (#1503). `sharex-ocr` looks in `../Resources/Models` inside a `.app` bundle.
if [ -d "$build_out/Models" ]; then
  cp -a "$build_out/Models" "$app/Contents/Resources/Models"
else
  mkdir -p "$app/Contents/Resources/Models"
  for model in PP-OCRv6_small_det PP-OCRv6_small_rec cyrillic_PP-OCRv5_mobile_rec korean_PP-OCRv5_mobile_rec; do
    mkdir -p "$app/Contents/Resources/Models/$model"
    cp -a "$repo/crates/sharex-ocr/models/$model/inference.onnx" "$app/Contents/Resources/Models/$model/"
    cp -a "$repo/crates/sharex-ocr/models/$model/inference.yml" "$app/Contents/Resources/Models/$model/"
  done
fi

cp -a "$repo/crates/sharex-native-messaging-host/assets/host-manifest-chrome.json" "$app/Contents/Resources/host-manifest-chrome.json"
cp -a "$repo/crates/sharex-native-messaging-host/assets/host-manifest-firefox.json" "$app/Contents/Resources/host-manifest-firefox.json"
[ -f "$repo/LICENSE.txt" ] && cp -a "$repo/LICENSE.txt" "$app/Contents/Resources/LICENSE.txt"

# Build single-image 256x256 .icns (ic08 chunk) without Apple-only tooling.
python3 - "$repo/assets/icon.png" "$app/Contents/Resources/ShareX.icns" <<'PY'
import struct, sys
png = open(sys.argv[1], "rb").read()
chunk = b"ic08" + struct.pack(">I", len(png) + 8) + png
open(sys.argv[2], "wb").write(b"icns" + struct.pack(">I", len(chunk) + 8) + chunk)
PY

cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.getsharex.ShareX</string>
  <key>CFBundleName</key><string>ShareX</string>
  <key>CFBundleDisplayName</key><string>ShareX</string>
  <key>CFBundleExecutable</key><string>sharex</string>
  <key>CFBundleIconFile</key><string>ShareX</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>13.4</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <key>NSMicrophoneUsageDescription</key><string>ShareX records audio with screen recordings when you choose a microphone.</string>
  <key>NSCameraUsageDescription</key><string>ShareX shows your camera in screen recordings when you choose a camera.</string>
  <key>NSAppleEventsUsageDescription</key><string>ShareX reads the active window's title for file names and window capture.</string>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>ShareX custom uploader</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Owner</string>
      <key>LSItemContentTypes</key><array><string>com.getsharex.sxcu</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>ShareX image effect</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Owner</string>
      <key>LSItemContentTypes</key><array><string>com.getsharex.sxie</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>File to upload</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.item</string></array>
    </dict>
  </array>
  <key>UTExportedTypeDeclarations</key>
  <array>
    <dict>
      <key>UTTypeIdentifier</key><string>com.getsharex.sxcu</string>
      <key>UTTypeDescription</key><string>ShareX custom uploader</string>
      <key>UTTypeConformsTo</key><array><string>public.json</string></array>
      <key>UTTypeTagSpecification</key>
      <dict>
        <key>public.filename-extension</key><array><string>sxcu</string></array>
        <key>public.mime-type</key><array><string>application/x-sharex-custom-uploader</string></array>
      </dict>
    </dict>
    <dict>
      <key>UTTypeIdentifier</key><string>com.getsharex.sxie</string>
      <key>UTTypeDescription</key><string>ShareX image effect</string>
      <key>UTTypeConformsTo</key><array><string>public.data</string></array>
      <key>UTTypeTagSpecification</key>
      <dict>
        <key>public.filename-extension</key><array><string>sxie</string></array>
        <key>public.mime-type</key><array><string>application/x-sharex-image-effect</string></array>
      </dict>
    </dict>
  </array>
</dict>
</plist>
PLIST

notarytool() {
  if [ -n "${MACOS_NOTARY_PROFILE:-}" ]; then
    xcrun notarytool "$@" --keychain-profile "$MACOS_NOTARY_PROFILE"
  else
    xcrun notarytool "$@" --key "$MACOS_NOTARY_KEY" --key-id "$MACOS_NOTARY_KEY_ID" --issuer "$MACOS_NOTARY_ISSUER"
  fi
}

staple() {
  for attempt in 1 2 3 4; do
    xcrun stapler staple "$1" && return 0
    [ "$attempt" = 4 ] || sleep 15
  done
  echo "Could not staple $1" >&2
  return 1
}

notarize() {
  local id status timeout_s="${MACOS_NOTARY_TIMEOUT:-3600}" deadline=$((SECONDS + ${MACOS_NOTARY_TIMEOUT:-3600}))
  id="$(notarytool submit "$1" --timeout "$(( timeout_s / 60 > 0 ? timeout_s / 60 : 1 ))m" --output-format plist 2>"$staging/notary-error.txt" | plutil -extract id raw - 2>/dev/null)" || id=""
  if [ -z "$id" ]; then
    cat "$staging/notary-error.txt" >&2
    echo "::warning::Could not submit $(basename "$1") for notarization; the build is signed but not stapled"
    return 2
  fi
  echo "Notarization submission $id for $(basename "$1")"
  while [ "$SECONDS" -lt "$deadline" ]; do
    sleep 30
    status="$(notarytool info "$id" --output-format plist 2>/dev/null | plutil -extract status raw - 2>/dev/null)" || continue
    case "$status" in
      Accepted) echo "Notarization accepted"; return 0 ;;
      Invalid|Rejected) echo "Notarization $status" >&2; notarytool log "$id" >&2 || true; return 1 ;;
    esac
  done
  echo "::warning::Apple is still reviewing notarization submission $id; the build is signed but not stapled"
  return 2
}

can_notarize() { [ -n "${MACOS_NOTARY_PROFILE:-}" ] || [ -n "${MACOS_NOTARY_KEY:-}" ]; }

# Everyone can read an installed app, whatever the umask or the mode of the files copied from the build cache. Before
# signing, once every file is in place.
chmod -R u+rwX,go+rX "$app"

if ! command -v codesign >/dev/null; then
  signed="NOT signed (non-macOS host)"
elif [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
  entitlements="$repo/packaging/macos/ShareX.entitlements"
  while IFS= read -r -d '' file; do
    if file -b "$file" | grep -q '^Mach-O.*dynamically linked shared library'; then
      # A library gets no entitlements: they belong to executables, and Apple warns they can stop library code loading.
      codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$file"
    elif file -b "$file" | grep -q '^Mach-O'; then
      codesign --force --timestamp --options runtime --entitlements "$entitlements" --sign "$MACOS_SIGN_IDENTITY" "$file"
    else
      echo "Unexpected non-Mach-O file in Contents/MacOS: $file (data files belong in Contents/Resources)" >&2
      exit 1
    fi
  done < <(find "$app/Contents/MacOS" -type f ! -path "$app/Contents/MacOS/sharex" -print0)
  codesign --force --timestamp --options runtime --entitlements "$entitlements" --sign "$MACOS_SIGN_IDENTITY" "$app"
  codesign --verify --strict --deep "$app"
  signed="signed by $MACOS_SIGN_IDENTITY"
else
  while IFS= read -r -d '' file; do
    if file -b "$file" | grep -q '^Mach-O'; then
      codesign --force --sign - "$file"
    else
      echo "Unexpected non-Mach-O file in Contents/MacOS: $file (data files belong in Contents/Resources)" >&2
      exit 1
    fi
  done < <(find "$app/Contents/MacOS" -type f ! -path "$app/Contents/MacOS/sharex" -print0)
  codesign --force --sign - "$app"
  codesign --verify --strict --deep "$app"
  signed="signed ad hoc"
fi

mkdir -p "$out"
out="$(cd "$out" && pwd)"

if command -v hdiutil >/dev/null; then
  dmg_path="$out/ShareX-$version-macos-$arch.dmg"
  mkdir "$staging/dmg"
  cp -R "$app" "$staging/dmg/"
  ln -s /Applications "$staging/dmg/Applications"
  rm -f "$dmg_path"
  for attempt in 1 2 3; do
    hdiutil create -volname "ShareX $version" -srcfolder "$staging/dmg" -fs HFS+ -format UDZO "$dmg_path" >/dev/null && break
    [ "$attempt" = 3 ] && { echo "hdiutil could not create $dmg_path" >&2; exit 1; }
    rm -f "$dmg_path"
    sleep 10
  done
  if [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
    codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$dmg_path"
    if can_notarize; then
      rc=0; notarize "$dmg_path" || rc=$?
      case $rc in
        0) staple "$dmg_path"; staple "$app"; signed="$signed, notarized" ;;
        2) signed="$signed, notarization pending" ;;
        *) exit 1 ;;
      esac
    fi
  fi
  echo "Disk image: $dmg_path ($signed)"
fi

zip_path="$out/ShareX-$version-macos-$arch.zip"
rm -f "$zip_path"
if command -v ditto >/dev/null; then
  ditto -c -k --keepParent "$app" "$zip_path"
else
  (cd "$staging" && zip -qry "$zip_path" ShareX.app)
fi
# stapler cannot staple a zip; the zip carries the ticket through the app inside it, stapled above.
if [ -n "${MACOS_SIGN_IDENTITY:-}" ] && can_notarize && xcrun stapler validate -q "$app" 2>/dev/null; then
  signed="$signed, app stapled"
fi
echo "Package: $zip_path ($signed)"

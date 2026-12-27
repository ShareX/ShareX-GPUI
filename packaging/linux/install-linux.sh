#!/usr/bin/env bash
# Builds/stages ShareX and installs it for the current user (no root needed), or creates a tar.gz tarball.
#
#   packaging/linux/install-linux.sh                        build and install to ~/.local
#   packaging/linux/install-linux.sh --package DIR          build/stage ShareX-<version>-linux-<arch>.tar.gz into DIR
#   packaging/linux/install-linux.sh --prebuilt-dir D --package DIR
#   ./install.sh                                            inside an extracted package: install it
#   packaging/linux/install-linux.sh --uninstall            remove it again (settings and screenshots are kept)
#
# Set PREFIX to install somewhere else than ~/.local.
# Set DESTDIR to stage files under another root (used by packaging/linux/package-linux.sh for .deb/.rpm/AppImage).
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: install-linux.sh [options]

Options:
  --package <dir>        Create ShareX-<version>-linux-<arch>.tar.gz in <dir>
  --prebuilt-dir <dir>   Use prebuilt sharex, sharex-launcher, sharex-trigger, sharex-native-messaging-host, and Models/
                         from <dir>
  --version <X.Y.Z>      Override version (default: [workspace.package] version in Cargo.toml)
  --arch <x64|arm64>     Override target architecture label (default: from uname -m)
  --uninstall            Uninstall ShareX from PREFIX
  -h, --help             Show this help
USAGE
}

prefix="${PREFIX:-$HOME/.local}"
destdir="${DESTDIR:-}"
app_dir="$prefix/lib/sharex/app"
# Where the two slots ShareX runs from are kept. The install writes it in app/slot-root for the launcher; an earlier
# install's is read so that a reinstall or uninstall clears the same folder.
case "$app_dir/" in
  "$HOME/.local/"*) slot_root="${XDG_DATA_HOME:-$HOME/.local/share}/sharex/updater" ;;
  *) slot_root="$app_dir" ;;
esac
old_slot_root="$(cat "$app_dir/slot-root" 2>/dev/null || true)"
bin_link="$prefix/bin/sharex"
trigger_link="$prefix/bin/sharex-trigger"
desktop_file="$prefix/share/applications/sharex.desktop"
icon_file="$prefix/share/icons/hicolor/256x256/apps/sharex.png"
license_file="$prefix/share/licenses/sharex/LICENSE.txt"
browser_host="$app_dir/sharex-native-messaging-host"
config_home="${XDG_CONFIG_HOME:-$HOME/.config}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

packaged=false
if [ -x "$here/app/sharex" ]; then
  packaged=true
  repo="$here"
else
  repo="$(cd "$here/../.." && pwd)"
fi

out=""
prebuilt_dir=""
version_override=""
arch_override=""
do_uninstall=0

while [ $# -gt 0 ]; do
  case "$1" in
    --uninstall)
      do_uninstall=1
      shift
      ;;
    --package)
      [ $# -ge 2 ] || { echo "--package needs an output directory" >&2; exit 2; }
      out="$2"
      shift 2
      ;;
    --prebuilt-dir)
      [ $# -ge 2 ] || { echo "--prebuilt-dir needs a directory path" >&2; exit 2; }
      prebuilt_dir="$2"
      shift 2
      ;;
    --version)
      [ $# -ge 2 ] || { echo "--version needs a value" >&2; exit 2; }
      version_override="$2"
      shift 2
      ;;
    --arch)
      [ $# -ge 2 ] || { echo "--arch needs x64 or arm64" >&2; exit 2; }
      arch_override="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
done

read_workspace_version() {
  python3 - "$1" <<'PY'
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
}

running_pids() {
  local pid exe
  for pid in $( (pgrep -i -x sharex; pgrep -x sharex-launcher) 2>/dev/null || true); do
    exe="$(readlink "/proc/$pid/exe" 2>/dev/null || true)"
    case "$exe" in
      "$app_dir/"*|"$slot_root/slot_"[ab]/*|"${old_slot_root:-$slot_root}/slot_"[ab]/*) echo "$pid" ;;
    esac
  done
  return 0
}

# The slots and their state, and nothing else in that folder. An install starts from empty slots: the state of an
# earlier one names a program by its hash and would refuse the new one.
remove_slots() {
  local root
  for root in "$slot_root" "$old_slot_root"; do
    case "$root" in
      '') continue ;;
      /*/sharex/updater|/*/lib/sharex/app) ;;
      *) echo "Refusing to clear the unexpected slot folder '$root'" >&2; exit 1 ;;
    esac
    rm -rf "$root/slot_a" "$root/slot_b" "$root"/.old-* "$root"/.staging-*
    rm -f "$root/slots.json" "$root/running.lock" "$root/running.slot" "$root/restart.lock"
    [ "$root" = "$app_dir" ] || rmdir "$root" 2>/dev/null || true
  done
}

user_manifest_folders() {
  local found=false folder
  for folder in google-chrome google-chrome-beta google-chrome-unstable chromium BraveSoftware/Brave-Browser microsoft-edge vivaldi; do
    [ -d "$config_home/$folder" ] && { echo "chrome $config_home/$folder/NativeMessagingHosts"; found=true; }
  done
  $found || echo "chrome $config_home/google-chrome/NativeMessagingHosts"
  found=false
  for folder in .mozilla .librewolf .waterfox; do
    [ -d "$HOME/$folder" ] && { echo "firefox $HOME/$folder/native-messaging-hosts"; found=true; }
  done
  $found || echo "firefox $HOME/.mozilla/native-messaging-hosts"
}

manifest_name() { [ "$1" = chrome ] && echo com.getsharex.sharex.json || echo ShareX.json; }

write_manifest() {
  mkdir -p "$2"
  sed -e '1s/^\xEF\xBB\xBF//' -e "s|\"path\": \".*\"|\"path\": \"$browser_host\"|" \
    "$source_app/host-manifest-$1.json" >"$2/$(manifest_name "$1")"
}

stop_running() {
  local pids
  pids="$(running_pids)"
  [ -n "$pids" ] || return 0
  kill -TERM $pids 2>/dev/null || true
  for _ in $(seq 1 50); do
    [ -n "$(running_pids)" ] || return 0
    sleep 0.1
  done
  kill -KILL $(running_pids) 2>/dev/null || true
}

if [ $do_uninstall -eq 1 ]; then
  stop_running
  remove_slots
  rm -rf "$app_dir"
  rm -f "$bin_link" "$trigger_link" "$desktop_file" "$icon_file" "$license_file"
  user_manifest_folders | while read -r family folder; do
    manifest="$folder/$(manifest_name "$family")"
    if [ -f "$manifest" ] && grep -qsF "\"$browser_host\"" "$manifest"; then rm -f "$manifest"; fi
  done
  rmdir "$prefix/lib/sharex" "$prefix/share/licenses/sharex" 2>/dev/null || true
  command -v update-desktop-database >/dev/null && update-desktop-database "$prefix/share/applications" 2>/dev/null || true
  echo "ShareX removed. Settings and screenshots were kept."
  exit 0
fi

if [ -n "$arch_override" ]; then
  case "$arch_override" in
    x64|arm64) rid="linux-$arch_override" ;;
    *) echo "Unsupported --arch '$arch_override' (expected x64 or arm64)" >&2; exit 2 ;;
  esac
else
  case "$(uname -m)" in
    x86_64) rid=linux-x64 ;;
    aarch64|arm64) rid=linux-arm64 ;;
    *) echo "Unsupported CPU: $(uname -m)" >&2; exit 1 ;;
  esac
fi

staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT

if $packaged; then
  source_app="$here/app"
  source_launcher="$here/sharex-launcher"
  icon_source="$here/sharex.png"
  license_source="$here/LICENSE.txt"
else
  if [ -n "$prebuilt_dir" ]; then
    [ -x "$prebuilt_dir/sharex" ] || { echo "Missing prebuilt binary: $prebuilt_dir/sharex" >&2; exit 1; }
    [ -x "$prebuilt_dir/sharex-launcher" ] || { echo "Missing prebuilt binary: $prebuilt_dir/sharex-launcher" >&2; exit 1; }
    [ -x "$prebuilt_dir/sharex-trigger" ] || { echo "Missing prebuilt binary: $prebuilt_dir/sharex-trigger" >&2; exit 1; }
    [ -x "$prebuilt_dir/sharex-native-messaging-host" ] || { echo "Missing prebuilt binary: $prebuilt_dir/sharex-native-messaging-host" >&2; exit 1; }
    build_out="$prebuilt_dir"
  else
    command -v cargo >/dev/null || { echo "cargo is required to build from source." >&2; exit 1; }
    echo "Building ShareX ($rid, profile=dist)..."
    cargo build --manifest-path "$repo/Cargo.toml" --profile dist -p sharex -p sharex-launcher -p sharex-trigger -p sharex-native-messaging-host --locked
    build_out="$repo/target/dist"
  fi

  mkdir -p "$staging/app"
  cp -a "$build_out/sharex" "$staging/app/sharex"
  cp -a "$build_out/sharex-trigger" "$staging/app/sharex-trigger"
  cp -a "$build_out/sharex-native-messaging-host" "$staging/app/sharex-native-messaging-host"
  chmod +x "$staging/app/sharex" "$staging/app/sharex-trigger" "$staging/app/sharex-native-messaging-host"
  cp -a "$repo/crates/sharex-native-messaging-host/assets/host-manifest-chrome.json" "$staging/app/host-manifest-chrome.json"
  cp -a "$repo/crates/sharex-native-messaging-host/assets/host-manifest-firefox.json" "$staging/app/host-manifest-firefox.json"
  # ONNX Runtime for OCR and the Background remover, put next to the executables by sharex-onnx's build script.
  # Their licence and notices are in Licenses/.
  for file in libonnxruntime.so libonnxruntime_providers_shared.so Licenses/Microsoft.ML.OnnxRuntime_license.txt Licenses/Microsoft.ML.OnnxRuntime_ThirdPartyNotices.txt; do
    [ -f "$build_out/$file" ] || { echo "Missing $build_out/$file (sharex-onnx's build script copies it there; see its build warnings)" >&2; exit 1; }
  done
  # The Independent JPEG Group's acknowledgement for the JPEG writer, written by sharex-tools' build script.
  [ -f "$build_out/Licenses/libjpeg-turbo_license.txt" ] || { echo "Missing $build_out/Licenses/libjpeg-turbo_license.txt (sharex-tools' build script writes it)" >&2; exit 1; }
  cp -a "$build_out/libonnxruntime.so" "$build_out/libonnxruntime_providers_shared.so" "$staging/app/"
  # FFmpeg's libraries for the Video editor, put next to the executables by sharex-ffmpeg's build script.
  for file in libavutil.so.61 libswresample.so.7 libswscale.so.10 libavcodec.so.63 libavformat.so.63 libavfilter.so.12; do
    [ -f "$build_out/$file" ] || { echo "Missing $build_out/$file (sharex-ffmpeg's build script copies it there; see its build warnings)" >&2; exit 1; }
    cp -a "$build_out/$file" "$staging/app/$file"
  done
  cp -a "$build_out/Licenses" "$staging/app/Licenses"
  # Every crate's and other third-party notice, written from Cargo.lock (#1354).
  python3 "$repo/scripts/third-party-notices.py" --output "$staging/app/Licenses/ThirdPartyNotices.txt"
  chmod 644 "$staging/app/Licenses/ThirdPartyNotices.txt"

  if [ -d "$build_out/Models" ]; then
    cp -a "$build_out/Models" "$staging/app/Models"
  else
    mkdir -p "$staging/app/Models"
    for model in PP-OCRv6_small_det PP-OCRv6_small_rec cyrillic_PP-OCRv5_mobile_rec korean_PP-OCRv5_mobile_rec; do
      mkdir -p "$staging/app/Models/$model"
      cp -a "$repo/crates/sharex-ocr/models/$model/inference.onnx" "$staging/app/Models/$model/"
      cp -a "$repo/crates/sharex-ocr/models/$model/inference.yml" "$staging/app/Models/$model/"
    done
  fi

  # Everyone can read what is installed: files copied from a build cache made under a strict umask keep its mode, and a
  # .deb or .rpm would then install them readable by root only.
  chmod -R u+rwX,go+rX "$staging/app"

  if [ -n "$out" ]; then
    # Bundle ffmpeg from BtbN's GPL shared build of FFmpeg 9.1 into the portable tarball (and the AppImage built from
    # it), matching the Windows release. It is small and uses the Video editor's libraries, copied above from the same
    # archive; only libavdevice is added for it. ShareX looks beside its executable for `ffmpeg`. The Windows package
    # and the Video editor's libraries pin the same autobuild (.github/workflows/release.yml, windows-package, and
    # crates/sharex-ffmpeg/build.rs); move all three together.
    case "$rid" in
      linux-x64)
        ffmpeg_dir="ffmpeg-n9.1-7-gb19b76de55-linux64-gpl-shared-9.1"
        ffmpeg_sha="85073619134aceab23f39b27e60fc7fed27a59e15b40ad12555b172bf4b595a5"
        ffmpeg_elf_machine=62
        ;;
      linux-arm64)
        ffmpeg_dir="ffmpeg-n9.1-7-gb19b76de55-linuxarm64-gpl-shared-9.1"
        ffmpeg_sha="f7eafbd3f87f37ebf07e4185c1e69132476eb9f9640d36873f999307ad0be32a"
        ffmpeg_elf_machine=183
        ;;
      *)
        echo "Unsupported FFmpeg target: $rid" >&2
        exit 1
        ;;
    esac
    ffmpeg_url="https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/${ffmpeg_dir}.tar.xz"
    curl -fsSL --proto '=https' --tlsv1.2 --retry 3 --max-time 300 "$ffmpeg_url" -o "$staging/ffmpeg.tar.xz"
    (cd "$staging" && echo "$ffmpeg_sha  ffmpeg.tar.xz" | sha256sum -c -)
    mkdir "$staging/ffmpeg"
    tar -C "$staging/ffmpeg" --strip-components=1 -xJf "$staging/ffmpeg.tar.xz" "$ffmpeg_dir/bin/ffmpeg" "$ffmpeg_dir/lib" "$ffmpeg_dir/LICENSE.txt"
    rm -f "$staging/ffmpeg.tar.xz"
    # The names with only a major version are links to the libraries; cp and cmp follow them.
    cp -L "$staging/ffmpeg/lib/libavdevice.so.63" "$staging/app/libavdevice.so.63"
    for library in "$staging"/ffmpeg/lib/lib*.so.[0-9]*; do
      file="$(basename "$library")"
      [[ "$file" =~ \.so\.[0-9]+$ ]] || continue
      [ -f "$staging/app/$file" ] || { echo "$file is missing from the build (sharex-ffmpeg's build script copies it there; see its build warnings)" >&2; exit 1; }
      cmp -s "$library" "$staging/app/$file" || { echo "$file of the build is not the pinned FFmpeg's" >&2; exit 1; }
    done
    cp "$staging/ffmpeg/bin/ffmpeg" "$staging/app/ffmpeg"
    cp "$staging/ffmpeg/LICENSE.txt" "$staging/app/Licenses/FFmpeg_license.txt"
    rm -rf "$staging/ffmpeg"
    [ -s "$staging/app/Licenses/FFmpeg_license.txt" ] || { echo "Extracted FFmpeg license is empty" >&2; exit 1; }
    # ffmpeg looks for its libraries in $ORIGIN/../lib; here they are beside it, so the path is shortened in place.
    python3 - "$staging/app/ffmpeg" "$ffmpeg_elf_machine" <<'PY'
import struct, sys
path, expected = sys.argv[1], int(sys.argv[2])
with open(path, "rb") as fh:
    data = bytearray(fh.read())
if len(data) < 64 or data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
    raise SystemExit("Bundled ffmpeg is not a 64-bit little-endian ELF binary")
machine = struct.unpack_from("<H", data, 18)[0]
if machine != expected:
    raise SystemExit(f"Bundled ffmpeg ELF machine {machine} does not match expected {expected}")
old, new = b"$ORIGIN/../lib\0", b"$ORIGIN\0"
if data.count(old) != 1:
    raise SystemExit("Bundled ffmpeg does not have the expected library path $ORIGIN/../lib")
at = data.index(old)
data[at:at + len(old)] = new.ljust(len(old), b"\0")
with open(path, "wb") as fh:
    fh.write(data)
PY
    chmod 755 "$staging/app/ffmpeg"
    chmod 644 "$staging/app/libavdevice.so.63" "$staging/app/Licenses/FFmpeg_license.txt"
  fi

  source_app="$staging/app"
  source_launcher="$build_out/sharex-launcher"
  icon_source="$repo/assets/icon.png"
  license_source="$repo/LICENSE.txt"
fi

if [ -n "$out" ]; then
  if [ -n "$version_override" ]; then
    version="$version_override"
  else
    version="$(read_workspace_version "$repo/Cargo.toml")"
  fi
  name="ShareX-$version-$rid"
  mkdir -p "$out" "$staging/$name"
  cp -a "$source_app" "$staging/$name/app"
  cp -a "$icon_source" "$staging/$name/sharex.png"
  [ -f "$license_source" ] && cp -a "$license_source" "$staging/$name/LICENSE.txt"
  cp -a "${BASH_SOURCE[0]}" "$staging/$name/install.sh"
  # Outside app/: app/ is what an update puts in a slot, and the launcher is what starts a slot.
  cp -a "$source_launcher" "$staging/$name/sharex-launcher"
  chmod +x "$staging/$name/sharex-launcher"
  chmod +x "$staging/$name/install.sh"
  chmod -R u+rwX,go+rX "$staging/$name"
  tar -C "$staging" -czf "$out/$name.tar.gz" "$name"
  echo "Package: $out/$name.tar.gz"
  exit 0
fi

# A user's own install runs from the launcher's slots, so that ShareX can update itself. A package (DESTDIR: .deb,
# .rpm, AppImage) and an install by root are not ShareX's to change, and run the program directly.
use_slots=false
if [ -z "$destdir" ] && [ "$(id -u)" -ne 0 ]; then
  use_slots=true
  [ -x "$source_launcher" ] || { echo "Missing $source_launcher" >&2; exit 1; }
fi

[ -n "$destdir" ] || stop_running
mkdir -p "$destdir$prefix/lib/sharex" "$destdir$prefix/bin" "$destdir$(dirname "$desktop_file")" "$destdir$(dirname "$icon_file")" "$destdir$(dirname "$license_file")"
if $use_slots; then
  remove_slots
fi
rm -rf "$destdir$app_dir"
if $use_slots; then
  # Next to the launcher: what other programs start by a path that must not change with the slot.
  mkdir -p "$app_dir"
  cp -a "$source_launcher" "$app_dir/sharex-launcher"
  cp -a "$source_app/sharex-trigger" "$source_app/sharex-native-messaging-host" "$app_dir/"
  cp -a "$source_app/host-manifest-chrome.json" "$source_app/host-manifest-firefox.json" "$app_dir/"
  chmod +x "$app_dir/sharex-launcher" "$app_dir/sharex-trigger" "$app_dir/sharex-native-messaging-host"
  # Startup entries and compositor key bindings of an earlier install start app/sharex.
  ln -s sharex-launcher "$app_dir/sharex"
  mkdir -p -m 700 "$slot_root"
  chmod go-w "$slot_root"
  printf '%s\n' "$slot_root" > "$app_dir/slot-root"
  cp -a "$source_app" "$slot_root/slot_a"
  chmod +x "$slot_root/slot_a/sharex"
  ln -sf "$app_dir/sharex-launcher" "$bin_link"
else
  cp -a "$source_app" "$destdir$app_dir"
  chmod +x "$destdir$app_dir/sharex" "$destdir$app_dir/sharex-trigger" "$destdir$app_dir/sharex-native-messaging-host"
  if [ -f "$destdir$app_dir/ffmpeg" ]; then
    chmod +x "$destdir$app_dir/ffmpeg"
  fi
  ln -sf "$app_dir/sharex" "$destdir$bin_link"
fi
ln -sf "$app_dir/sharex-trigger" "$destdir$trigger_link"
cp -a "$icon_source" "$destdir$icon_file"
[ -f "$license_source" ] && cp -a "$license_source" "$destdir$license_file"

cat >"$destdir$desktop_file" <<DESKTOP
[Desktop Entry]
Type=Application
Name=ShareX
GenericName=Screenshot and upload tool
Comment=Capture, annotate and share screenshots
Exec=$bin_link %F
Icon=sharex
Terminal=false
StartupWMClass=ShareX
Categories=Graphics;Utility;
Actions=Region;FullScreen;Window;
X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2

[Desktop Action Region]
Name=Capture region
Exec=$bin_link -RectangleRegion

[Desktop Action FullScreen]
Name=Capture full screen
Exec=$bin_link -PrintScreen

[Desktop Action Window]
Name=Capture active window
Exec=$bin_link -ActiveWindow
DESKTOP

if [ -n "$destdir" ]; then
  for folder in /etc/opt/chrome/native-messaging-hosts /etc/chromium/native-messaging-hosts /etc/opt/edge/native-messaging-hosts; do
    write_manifest chrome "$destdir$folder"
  done
  write_manifest firefox "$destdir$prefix/lib/mozilla/native-messaging-hosts"
  echo "Staged in $destdir$prefix"
  exit 0
fi

user_manifest_folders | while read -r family folder; do write_manifest "$family" "$folder"; done
command -v update-desktop-database >/dev/null && update-desktop-database "$prefix/share/applications" 2>/dev/null || true

echo "Installed to $app_dir"
echo "Start it from your application menu or run: sharex"

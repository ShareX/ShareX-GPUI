#!/usr/bin/env bash
# Turns the self-contained Linux tarball created by install-linux.sh --package into .deb, .rpm, and .AppImage.
#
#   packaging/linux/package-linux.sh [--stage-only STAGE_DIR] OUTDIR/ShareX-<version>-linux-<arch>.tar.gz OUTDIR
#
# Needs nfpm for .deb and .rpm, and appimagetool with a type 2 runtime for .AppImage:
#   NFPM=nfpm  APPIMAGETOOL=appimagetool  APPIMAGE_RUNTIME=path/to/runtime-<cpu>
# SHAREX_PRERELEASE (e.g. dev42) marks preview builds as older than the final release of the same version.
# Optional RPM OpenPGP signing:
#   LINUX_GPG_KEY_FILE=path/to/private.key  LINUX_GPG_PASSPHRASE=...  LINUX_GPG_KEY_ID=hexid
set -euo pipefail

stage_only_dir=""
while [ $# -gt 0 ]; do
  case "$1" in
    --stage-only)
      [ $# -ge 2 ] || { echo "--stage-only requires a directory path" >&2; exit 2; }
      stage_only_dir="$2"
      shift 2
      ;;
    -h|--help)
      echo "Usage: package-linux.sh [--stage-only DIR] ShareX-<version>-linux-<arch>.tar.gz OUTDIR"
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

tarball="${1:?usage: package-linux.sh [--stage-only DIR] ShareX-<version>-linux-<arch>.tar.gz OUTDIR}"
out="${2:?usage: package-linux.sh [--stage-only DIR] ShareX-<version>-linux-<arch>.tar.gz OUTDIR}"
nfpm="${NFPM:-nfpm}"
appimagetool="${APPIMAGETOOL:-appimagetool}"

name="$(basename "$tarball" .tar.gz)"
[[ "$name" =~ ^ShareX-([0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?)-linux-(x64|arm64)$ ]] || {
  echo "Unexpected package name: $name" >&2
  exit 2
}
version="${BASH_REMATCH[1]}"
arch_label="${BASH_REMATCH[3]}"
case "$arch_label" in
  x64) nfpm_arch=amd64; appimage_arch=x86_64 ;;
  arm64) nfpm_arch=arm64; appimage_arch=aarch64 ;;
esac

staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT
mkdir -p "$out"
tar -C "$staging" -xzf "$tarball"

DESTDIR="$staging/root" PREFIX=/usr "$staging/$name/install.sh" >/dev/null
# Under a strict umask the extraction and install.sh leave folders and files only their owner can read.
chmod -R u+rwX,go+rX "$staging/root"

appdir="$staging/ShareX.AppDir"
mkdir -p "$appdir"
cp -a "$staging/root/usr" "$appdir/usr"
[ -f "$appdir/usr/lib/sharex/app/Licenses/FFmpeg_license.txt" ] || { echo "Missing FFmpeg_license.txt in tarball for AppImage" >&2; exit 1; }
rm -f "$appdir/usr/bin/sharex" "$appdir/usr/bin/sharex-trigger"
rm -rf "$appdir/usr/lib/mozilla"
ln -s ../lib/sharex/app/sharex "$appdir/usr/bin/sharex"
ln -s ../lib/sharex/app/sharex-trigger "$appdir/usr/bin/sharex-trigger"
sed 's|/usr/bin/sharex|sharex|' "$staging/root/usr/share/applications/sharex.desktop" >"$appdir/sharex.desktop"
cp -a "$staging/root/usr/share/icons/hicolor/256x256/apps/sharex.png" "$appdir/sharex.png"
ln -s sharex.png "$appdir/.DirIcon"
cat >"$appdir/AppRun" <<'APPRUN'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
if [ "${1:-}" = "--browser-host" ]; then
  shift
  exec "$here/usr/lib/sharex/app/sharex-native-messaging-host" "$@"
fi
if [ "${1:-}" = "--trigger" ]; then
  shift
  exec "$here/usr/lib/sharex/app/sharex-trigger" "$@"
fi
exec "$here/usr/lib/sharex/app/sharex" "$@"
APPRUN
chmod +x "$appdir/AppRun"
chmod -R u+rwX,go+rX "$appdir"

license_entry=""
if [ -f "$staging/root/usr/share/licenses/sharex/LICENSE.txt" ]; then
  license_entry=$(cat <<EOF
  - src: $staging/root/usr/share/licenses/sharex/LICENSE.txt
    dst: /usr/share/licenses/sharex/LICENSE.txt
EOF
)
fi

cat >"$staging/nfpm.yaml" <<NFPM
name: sharex
arch: $nfpm_arch
platform: linux
version: $version
prerelease: ${SHAREX_PRERELEASE:-}
section: graphics
priority: optional
maintainer: ShareX Team
vendor: ShareX Team
homepage: https://getsharex.com
license: GPL-3.0-or-later
description: |-
  Screenshot, screen recording and file sharing tool
  Captures regions, windows and the full screen, annotates them and uploads them to many destinations.
contents:
  - src: $staging/root/usr/lib/sharex
    dst: /usr/lib/sharex
    type: tree
  - src: /usr/lib/sharex/app/sharex
    dst: /usr/bin/sharex
    type: symlink
  - src: /usr/lib/sharex/app/sharex-trigger
    dst: /usr/bin/sharex-trigger
    type: symlink
  - src: $staging/root/usr/share/applications/sharex.desktop
    dst: /usr/share/applications/sharex.desktop
  - src: $staging/root/usr/share/icons/hicolor/256x256/apps/sharex.png
    dst: /usr/share/icons/hicolor/256x256/apps/sharex.png
$license_entry
  - src: $staging/root/etc/opt/chrome/native-messaging-hosts/com.getsharex.sharex.json
    dst: /etc/opt/chrome/native-messaging-hosts/com.getsharex.sharex.json
  - src: $staging/root/etc/chromium/native-messaging-hosts/com.getsharex.sharex.json
    dst: /etc/chromium/native-messaging-hosts/com.getsharex.sharex.json
  - src: $staging/root/etc/opt/edge/native-messaging-hosts/com.getsharex.sharex.json
    dst: /etc/opt/edge/native-messaging-hosts/com.getsharex.sharex.json
  - src: $staging/root/usr/lib/mozilla/native-messaging-hosts/ShareX.json
    dst: /usr/lib/mozilla/native-messaging-hosts/ShareX.json
  # Fedora's and openSUSE's own Firefox reads the 64-bit folder; Mozilla's reads the one above everywhere.
  - src: $staging/root/usr/lib/mozilla/native-messaging-hosts/ShareX.json
    dst: /usr/lib64/mozilla/native-messaging-hosts/ShareX.json
    packager: rpm
overrides:
  deb:
    depends:
      - libfontconfig1
      - libfreetype6
      - libgbm1
      - libegl1
      - libdrm2
      - "libpipewire-0.3-0t64 | libpipewire-0.3-0"
      - libxcb1
      - libxkbcommon0
      - libxkbcommon-x11-0
      - libwayland-client0
      - libvulkan1
    # What ShareX starts or opens at run time and does without when it is missing: gio (the trash) and gsettings (the
    # wallpaper), the desktop portal, secret-tool (passwords and tokens), libpulse (sound in the editors), libva* (video
    # on the graphics card) and GSSAPI (proxies with Kerberos).
    recommends: [xdg-utils, xdg-desktop-portal, libglib2.0-bin, libsecret-tools, libpulse0, libva2, libva-drm2, libva-x11-2]
    suggests: [libgssapi-krb5-2]
  rpm:
    depends:
      - fontconfig
      - freetype
      - mesa-libgbm
      - libglvnd-egl
      - libdrm
      - pipewire-libs
      - libxcb
      - libxkbcommon
      - libxkbcommon-x11
      - libwayland-client
      - vulkan-loader
    recommends: [xdg-utils, xdg-desktop-portal, glib2, libsecret, pulseaudio-libs, libva]
    suggests: [krb5-libs]
rpm:
  summary: Screenshot, screen recording and file sharing tool
NFPM

if [ -n "${LINUX_GPG_KEY_FILE:-}" ]; then
  [ -f "$LINUX_GPG_KEY_FILE" ] || { echo "LINUX_GPG_KEY_FILE not found: $LINUX_GPG_KEY_FILE" >&2; exit 2; }
  {
    echo "  signature:"
    printf '    key_file: "%s"\n' "$LINUX_GPG_KEY_FILE"
    if [ -n "${LINUX_GPG_KEY_ID:-}" ]; then
      printf '    key_id: "%s"\n' "$LINUX_GPG_KEY_ID"
    fi
  } >>"$staging/nfpm.yaml"
fi

if [ -n "$stage_only_dir" ]; then
  mkdir -p "$stage_only_dir"
  cp -a "$staging/nfpm.yaml" "$stage_only_dir/nfpm.yaml"
  cp -a "$staging/root" "$stage_only_dir/root"
  cp -a "$appdir" "$stage_only_dir/ShareX.AppDir"
  echo "Staged Linux packaging tree in: $stage_only_dir"
  exit 0
fi

nfpm_env=()
if [ -n "${LINUX_GPG_KEY_FILE:-}" ]; then
  rpm_pass="${NFPM_RPM_PASSPHRASE:-${LINUX_GPG_PASSPHRASE:-}}"
  [ -n "$rpm_pass" ] && nfpm_env+=(NFPM_RPM_PASSPHRASE="$rpm_pass")
fi

"$nfpm" package --config "$staging/nfpm.yaml" --packager deb --target "$out/$name.deb"
env "${nfpm_env[@]}" "$nfpm" package --config "$staging/nfpm.yaml" --packager rpm --target "$out/$name.rpm"

if [ -n "${LINUX_GPG_KEY_FILE:-}" ] && command -v gpg >/dev/null 2>&1; then
  mkdir -p "$staging/gnupg"
  chmod 700 "$staging/gnupg"
  gpg_log="$(GNUPGHOME="$staging/gnupg" gpg --batch --import "$LINUX_GPG_KEY_FILE" 2>&1 || true)"
  if [ -n "${LINUX_GPG_KEY_ID:-}" ]; then
    GNUPGHOME="$staging/gnupg" gpg --batch --yes --armor --export "$LINUX_GPG_KEY_ID" >"$out/RPM-GPG-KEY-ShareX.asc"
  else
    GNUPGHOME="$staging/gnupg" gpg --batch --yes --armor --export >"$out/RPM-GPG-KEY-ShareX.asc"
  fi
  if [ ! -s "$out/RPM-GPG-KEY-ShareX.asc" ]; then
    echo "Failed to export public RPM GPG key: $gpg_log" >&2
    rm -f "$out/RPM-GPG-KEY-ShareX.asc"
    exit 2
  fi
fi

runtime=()
[ -n "${APPIMAGE_RUNTIME:-}" ] && runtime=(--runtime-file "$APPIMAGE_RUNTIME")
ARCH="$appimage_arch" "$appimagetool" --no-appstream "${runtime[@]}" "$appdir" "$out/$name.AppImage" >/dev/null
chmod +x "$out/$name.AppImage"

ls -l "$out/$name".{deb,rpm,AppImage}

#!/usr/bin/env bash
# Installs and runs each Linux package the Release workflow built, on the runner and in Debian 12 and Fedora containers.
#
# Usage: linux-smoke-test.sh <package-dir> <version> <arch>
# Set HAS_LINUX_GPG_KEY=true when the packages were signed, so the .rpm signature is checked too.
set -euo pipefail

pkg_dir="$1"
version="$2"
arch="$3"
base="ShareX-$version-linux-$arch"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# FFmpeg's libraries and their licence are in the folder, and nothing of the ffmpeg program.
check_ffmpeg_libraries() {
  local dir
  dir="$(readlink -f "$1")"
  test ! -e "$dir/ffmpeg"
  test -z "$(find "$dir" -maxdepth 1 -name "libavdevice.so.*")"
  test -f "$dir/Licenses/FFmpeg_license.txt"
  test -n "$(find "$dir" -maxdepth 1 -name "libavcodec.so.*")"
}

echo "::group::.deb"
# The runner image's package lists can name versions the mirror has already replaced.
sudo apt-get update -qq
sudo apt-get install -yq "$pkg_dir/$base.deb"
/usr/bin/sharex --version
/usr/bin/sharex-trigger --version
check_ffmpeg_libraries /usr/lib/sharex/app
# Only the package goes: what it depends on stays for the tarball and the AppImage, which expect a desktop system.
sudo apt-get remove -yq sharex
echo "::endgroup::"

echo "::group::Tarball (install.sh into a scratch prefix)"
mkdir -p "$work/tar" "$work/home/.config"
tar -C "$work/tar" -xzf "$pkg_dir/$base.tar.gz"
HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" PREFIX="$work/local" "$work/tar/$base/install.sh"
"$work/local/bin/sharex" --version
"$work/local/bin/sharex-trigger" --version
# A PREFIX outside ~/.local runs from the launcher's slots, which carry FFmpeg's libraries.
app="$work/local/lib/sharex/app"
test -x "$app/sharex-launcher"
check_ffmpeg_libraries "$app/slot_a"
# Uninstalling takes the autostart entry that starts this install with it, and leaves another program's.
mkdir -p "$work/home/.config/autostart"
printf '[Desktop Entry]\nExec="%s" -silent\n' "$app/sharex" >"$work/home/.config/autostart/ShareX.desktop"
printf '[Desktop Entry]\nExec=other\n' >"$work/home/.config/autostart/other.desktop"
HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" PREFIX="$work/local" "$work/tar/$base/install.sh" --uninstall
test ! -e "$app"
test ! -e "$work/home/.config/autostart/ShareX.desktop"
test -e "$work/home/.config/autostart/other.desktop"
echo "::endgroup::"

echo "::group::AppImage"
(cd "$work" && "$pkg_dir/$base.AppImage" --appimage-extract > /dev/null)
"$work/squashfs-root/AppRun" --version
"$work/squashfs-root/AppRun" --trigger --version
check_ffmpeg_libraries "$work/squashfs-root/usr/lib/sharex/app"
echo "::endgroup::"

echo "::group::.deb on Debian 12"
docker run --rm \
  -v "$pkg_dir:/package:ro" \
  -e DEB="/package/$base.deb" \
  debian:bookworm@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6 \
  bash -euo pipefail -c '
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -yq "$DEB"
    /usr/bin/sharex --version
    /usr/bin/sharex-trigger --version
    test ! -e /usr/lib/sharex/app/ffmpeg
    test -z "$(find /usr/lib/sharex/app -maxdepth 1 -name "libavdevice.so.*")"
    test -f /usr/lib/sharex/app/Licenses/FFmpeg_license.txt
    test -n "$(find /usr/lib/sharex/app -maxdepth 1 -name "libavcodec.so.*")"
  '
echo "::endgroup::"

echo "::group::.rpm on Fedora"
docker run --rm \
  -v "$pkg_dir:/package:ro" \
  -e RPM="/package/$base.rpm" \
  -e SIGNED="${HAS_LINUX_GPG_KEY:-false}" \
  registry.fedoraproject.org/fedora:latest \
  bash -euo pipefail -c '
    if [ "$SIGNED" = "true" ]; then
      rpmkeys --import /package/RPM-GPG-KEY-ShareX.asc
      rpmkeys -K "$RPM"
    fi
    dnf install -yq "$RPM"
    /usr/bin/sharex --version
    /usr/bin/sharex-trigger --version
    test ! -e /usr/lib/sharex/app/ffmpeg
    test -z "$(find /usr/lib/sharex/app -maxdepth 1 -name "libavdevice.so.*")"
    test -f /usr/lib/sharex/app/Licenses/FFmpeg_license.txt
    test -n "$(find /usr/lib/sharex/app -maxdepth 1 -name "libavcodec.so.*")"
  '
echo "::endgroup::"

#!/usr/bin/env python3
"""Check the contents of the release packages before uploading them."""

import argparse
from contextlib import contextmanager
import fnmatch
import json
import mmap
import os
from pathlib import Path
import plistlib
import re
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory, mkdtemp
import zipfile

REPO = Path(__file__).resolve().parents[2]
# The packagers make the macOS and Linux icons from the first; sharex also carries it as the 256 pixel entry of its
# ShareX.ico. The second is the logo that about_window.rs builds into sharex.
ICON = REPO / "assets/icon.png"
LOGO = REPO / "crates/sharex-app/assets/ShareX_Logo.png"
ICO = b"\x00\x00\x01\x00"
PROGRAMS = ("sharex", "sharex-trigger", "sharex-native-messaging-host")
FFMPEG_ABIS = (
    ("avcodec", 63), ("avfilter", 12), ("avformat", 63),
    ("avutil", 61), ("swresample", 7), ("swscale", 10),
)
COMMON_LICENSES = ("FFmpeg_license.txt", "ThirdPartyNotices.txt", "libjpeg-turbo_license.txt")


class BundleError(ValueError):
    pass


def require_files(root, names, *, executable=False):
    for name in names:
        path = root / name
        if not path.is_file() or not path.stat().st_size:
            raise BundleError(f"{path}: missing or empty file")
        if executable and not path.stat().st_mode & 0o111:
            raise BundleError(f"{path}: missing executable permissions")


def reject_files(root, patterns):
    for path in root.rglob("*"):
        if any(fnmatch.fnmatchcase(path.name.lower(), pattern) for pattern in patterns):
            raise BundleError(f"{path}: forbidden file")


def check_magic(path, magic):
    require_files(path.parent, (path.name,))
    with path.open("rb") as stream:
        if stream.read(len(magic)) != magic:
            raise BundleError(f"{path}: bad file signature, expected {magic!r}")


def check_contains(path, *sources):
    require_files(path.parent, (path.name,))
    with path.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as contents:
        for source in sources:
            if contents.find(source.read_bytes()) < 0:
                raise BundleError(f"{path}: does not contain the bytes of {source.relative_to(REPO)}")


def check_assets(root, onnx="Microsoft.ML.OnnxRuntime", *, directml=False):
    for browser in ("chrome", "firefox"):
        name = f"host-manifest-{browser}.json"
        require_files(root, (name,))
        path = root / name
        try:
            json.loads(path.read_text(encoding="utf-8"))
        except ValueError as exc:
            raise BundleError(f"{path}: invalid JSON: {exc}") from exc
    for model in ("PP-OCRv6_small_det", "PP-OCRv6_small_rec"):
        require_files(root / "Models" / model, ("inference.onnx", "inference.yml"))
    licenses = [*COMMON_LICENSES, f"{onnx}_license.txt", f"{onnx}_ThirdPartyNotices.txt"]
    if directml:
        licenses.extend(("Microsoft.AI.DirectML_license.txt", "Microsoft.AI.DirectML_ThirdPartyNotices.txt"))
    require_files(root / "Licenses", licenses)


def command_output(*args, env=None):
    result = subprocess.run(args, capture_output=True, text=True, timeout=60, env=env)
    if result.returncode:
        raise BundleError(f"{args[0]} exited with {result.returncode}: {result.stderr.strip()}")
    return result.stdout.strip()


def check_program_versions(root, version):
    for name in PROGRAMS[:2]:
        path = root / name
        expected = f"{name} {version}"
        actual = command_output(str(path), "--version")
        if actual != expected:
            raise BundleError(f"{path}: expected version output {expected!r}, got {actual!r}")


def windows_file_version(path):
    # Read the fixed PE version resource without executing the file.
    return command_output(
        "pwsh", "-NoProfile", "-NonInteractive", "-Command",
        "$ErrorActionPreference = 'Stop'; "
        "$v = (Get-Item -LiteralPath $env:SHAREX_VERIFY_PE_PATH).VersionInfo; "
        "'{0}.{1}.{2}' -f $v.FileMajorPart, $v.FileMinorPart, $v.FileBuildPart",
        env={**os.environ, "SHAREX_VERIFY_PE_PATH": str(path)},
    )


def verify_windows(packages, version, arch):
    setup = f"ShareX-{version}-setup-{arch}.exe"
    portable = f"ShareX-{version}-portable-{arch}.zip"
    require_files(packages, (setup, portable))
    # A PE version resource holds numbers only, so a pre-release loses its suffix here and nowhere else.
    pe_version = version.split("-", 1)[0]
    with TemporaryDirectory() as work:
        root = Path(work)
        with zipfile.ZipFile(packages / portable) as archive:
            archive.extractall(root)
        require_files(root, tuple(f"{name}.exe" for name in PROGRAMS))
        check_magic(root / "ShareX_File_Icon.ico", ICO)
        check_contains(root / "sharex.exe", ICON, LOGO)
        require_files(root, (
            *(f"{name}-{abi}.dll" for name, abi in FFMPEG_ABIS),
            "onnxruntime.dll", "onnxruntime_providers_shared.dll", "DirectML.dll", "LICENSE.txt",
        ))
        reject_files(root, ("ffmpeg.exe", "avdevice-*.dll"))
        check_assets(root, "Microsoft.ML.OnnxRuntime.DirectML", directml=True)
        if not (root / "Portable").is_file():
            raise BundleError(f"{root / 'Portable'}: missing portable marker")
        # This runs in the job that holds the code signing login, so nothing from the package is executed. The portable
        # smoke test launches the programs on a machine without credentials.
        for path in (root / "sharex.exe", packages / setup):
            actual = windows_file_version(path)
            if actual != pe_version:
                raise BundleError(f"{path}: expected PE version {pe_version!r}, got {actual!r}")


def homebrew_libraries():
    source = (REPO / "crates/sharex-ffmpeg/homebrew.rs").read_text(encoding="utf-8")
    lists = re.findall(r"libraries:\s*&\[([^\]]*)\]", source)
    libraries = [name for items in lists for name in re.findall(r'"([^"]+\.dylib)"', items)]
    if not libraries:
        raise BundleError("homebrew.rs: no packaged FFmpeg dylibs listed")
    return libraries


@contextmanager
def mounted_dmg(dmg):
    # Not a TemporaryDirectory: its cleanup must never walk into an image that failed to detach.
    mount = mkdtemp()
    try:
        command_output("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, str(dmg))
    except BaseException:
        os.rmdir(mount)
        raise
    try:
        yield Path(mount) / "ShareX.app"
    finally:
        command_output("hdiutil", "detach", mount)
        os.rmdir(mount)


def verify_macos(packages, version, arch, app):
    """Checks the app extracted from the ZIP, then the one inside the DMG."""
    base = f"ShareX-{version}-macos-{arch}"
    require_files(packages, (f"{base}.dmg", f"{base}.zip"))
    verify_macos_app(app, version, arch)
    with mounted_dmg(packages / f"{base}.dmg") as dmg_app:
        verify_macos_app(dmg_app, version, arch)


def verify_macos_app(app, version, arch):
    binaries = app / "Contents/MacOS"
    resources = app / "Contents/Resources"
    require_files(binaries, PROGRAMS, executable=True)
    icon = resources / "ShareX.icns"
    check_magic(icon, b"icns")
    check_contains(icon, ICON)
    check_contains(binaries / "sharex", ICON, LOGO)
    if arch == "arm64":
        require_files(binaries, ("libonnxruntime.dylib", *homebrew_libraries()))
    reject_files(binaries, ("ffmpeg", "libavdevice.*.dylib"))
    check_assets(resources)
    require_files(resources, ("LICENSE.txt",))
    path = app / "Contents/Info.plist"
    with path.open("rb") as stream:
        info = plistlib.load(stream)
    for key in ("CFBundleShortVersionString", "CFBundleVersion"):
        if info.get(key) != version:
            raise BundleError(f"{path}: expected {key} to be {version!r}, got {info.get(key)!r}")
    check_program_versions(binaries, version)


def check_deb(deb):
    listing = command_output("dpkg-deb", "-c", str(deb))
    paths = {line.split(" -> ", 1)[0].rsplit(maxsplit=1)[-1].removeprefix("./")
             for line in listing.splitlines() if line.strip()}
    for name in (
        "usr/share/icons/hicolor/256x256/apps/sharex.png",
        "usr/share/applications/sharex.desktop",
        "usr/lib/sharex/app/sharex",
        "usr/lib/sharex/app/Licenses/FFmpeg_license.txt",
        "usr/lib/sharex/app/Licenses/ThirdPartyNotices.txt",
    ):
        if name not in paths:
            raise BundleError(f"{deb}: missing {name}")


def verify_linux(packages, version, arch):
    base = f"ShareX-{version}-linux-{arch}"
    require_files(packages, tuple(f"{base}.{ext}" for ext in ("tar.gz", "deb", "rpm", "AppImage")))
    with TemporaryDirectory() as work:
        with tarfile.open(packages / f"{base}.tar.gz", "r:gz") as archive:
            archive.extractall(work, filter="data")
        root = Path(work) / base
        app = root / "app"
        require_files(root, ("sharex-launcher", "install.sh"), executable=True)
        require_files(app, PROGRAMS, executable=True)
        require_files(root, ("sharex.png",))
        if (root / "sharex.png").read_bytes() != ICON.read_bytes():
            raise BundleError(f"{root / 'sharex.png'}: differs from assets/icon.png")
        check_contains(app / "sharex", ICON, LOGO)
        require_files(app, (
            "libonnxruntime.so", "libonnxruntime_providers_shared.so",
            *(f"lib{name}.so.{abi}" for name, abi in FFMPEG_ABIS),
        ))
        reject_files(app, ("ffmpeg", "libavdevice.so.*"))
        check_assets(app)
        require_files(root, ("LICENSE.txt",))
        check_program_versions(app, version)
    check_deb(packages / f"{base}.deb")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("windows", "macos", "linux"))
    parser.add_argument("packages", type=Path)
    parser.add_argument("version")
    parser.add_argument("arch", choices=("x64", "arm64"))
    parser.add_argument("--app", type=Path, help="ShareX.app extracted from the ZIP, for macOS")
    args = parser.parse_args()
    packages = args.packages.resolve()
    try:
        if args.platform == "windows":
            verify_windows(packages, args.version, args.arch)
        elif args.platform == "macos":
            if args.app is None:
                parser.error("--app is required for macOS")
            verify_macos(packages, args.version, args.arch, args.app.resolve())
        else:
            verify_linux(packages, args.version, args.arch)
    except (OSError, ValueError, subprocess.SubprocessError, tarfile.TarError,
            zipfile.BadZipFile, plistlib.InvalidFileException) as exc:
        sys.exit(f"Release bundle verification failed: {exc}")
    print(f"Verified {args.platform} {args.arch} release bundle for {args.version}.")


if __name__ == "__main__":
    main()

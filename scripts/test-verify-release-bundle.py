import importlib.util
from pathlib import Path
import plistlib
import shutil
import tarfile
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
import zipfile

SCRIPT = Path(__file__).resolve().parents[1] / ".github/scripts/verify-release-bundle.py"
SPEC = importlib.util.spec_from_file_location("verify_release_bundle", SCRIPT)
verify = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verify)

MANIFESTS = ("host-manifest-chrome.json", "host-manifest-firefox.json")
DEB_FILES = (
    "usr/share/icons/hicolor/256x256/apps/sharex.png",
    "usr/share/applications/sharex.desktop",
    "usr/lib/sharex/app/sharex",
    "usr/lib/sharex/app/Licenses/FFmpeg_license.txt",
    "usr/lib/sharex/app/Licenses/ThirdPartyNotices.txt",
)


def put(root, name, contents=b"fixture"):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(contents)
    return path


def logos():
    return verify.ICON.read_bytes() + verify.LOGO.read_bytes()


def executable(root, name, version):
    script = f"#!/bin/sh\necho '{name.split('/')[-1]} {version}'\nexit 0\n".encode()
    if name.split("/")[-1] == "sharex":
        script += logos()
    put(root, name, script).chmod(0o755)


def assets(root, windows=False):
    for name in MANIFESTS:
        put(root, name, b'{"name": "com.getsharex.sharex"}')
    for model in ("PP-OCRv6_small_det", "PP-OCRv6_small_rec"):
        for extension in ("onnx", "yml"):
            put(root, f"Models/{model}/inference.{extension}")
    for name in ("FFmpeg_license.txt", "ThirdPartyNotices.txt", "libjpeg-turbo_license.txt"):
        put(root, f"Licenses/{name}")
    products = ("Microsoft.ML.OnnxRuntime.DirectML", "Microsoft.AI.DirectML") if windows else (
        "Microsoft.ML.OnnxRuntime",
    )
    for product in products:
        for name in ("license", "ThirdPartyNotices"):
            put(root, f"Licenses/{product}_{name}.txt")


class BundleTests(unittest.TestCase):
    # The tag and Cargo.toml version of a stable release, and the version resource it gives a Windows file.
    version = "0.7.0"
    numeric = "0.7.0"

    def setUp(self):
        work = TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.packages = self.root / "packages"
        self.bundle = self.root / "bundle"
        self.bundle.mkdir()

    def windows(self, arch="x64"):
        self.arch = arch
        put(self.packages, f"ShareX-{self.version}-setup-{arch}.exe")
        for name in (
            "sharex.exe", "sharex-trigger.exe", "sharex-native-messaging-host.exe", "LICENSE.txt",
            "avcodec-63.dll", "avfilter-12.dll", "avformat-63.dll", "avutil-61.dll",
            "swresample-7.dll", "swscale-10.dll", "onnxruntime.dll",
            "onnxruntime_providers_shared.dll", "DirectML.dll",
        ):
            put(self.bundle, name)
        put(self.bundle, "sharex.exe", b"EXE" + logos())
        put(self.bundle, "ShareX_File_Icon.ico", verify.ICO + b"icon")
        put(self.bundle, "Portable", b"")
        assets(self.bundle, windows=True)

    def check_windows(self):
        with zipfile.ZipFile(self.packages / f"ShareX-{self.version}-portable-{self.arch}.zip", "w") as archive:
            for path in self.bundle.rglob("*"):
                if path.is_file():
                    archive.write(path, path.relative_to(self.bundle))
        verify.verify_windows(self.packages, self.version, self.arch)

    def macos(self):
        for ext in ("dmg", "zip"):
            put(self.packages, f"ShareX-{self.version}-macos-arm64.{ext}")
        for name in ("sharex", "sharex-trigger", "sharex-native-messaging-host"):
            executable(self.bundle, f"Contents/MacOS/{name}", self.version)
        for name in ["libonnxruntime.dylib", *verify.homebrew_libraries()]:
            put(self.bundle, f"Contents/MacOS/{name}")
        resources = self.bundle / "Contents/Resources"
        put(resources, "LICENSE.txt")
        put(resources, "ShareX.icns", b"icns" + verify.ICON.read_bytes())
        put(self.bundle, "Contents/Info.plist", plistlib.dumps({
            "CFBundleShortVersionString": self.version, "CFBundleVersion": self.version,
        }))
        assets(resources)

    def check_macos(self, dmg_change=None):
        real_command = verify.command_output
        self.hdiutil = []

        def command(*args, **kwargs):
            if args[0] != "hdiutil":
                return real_command(*args, **kwargs)
            self.hdiutil.append(args[1])
            if args[1] == "attach":
                mounted = Path(args[-2]) / "ShareX.app"
                shutil.copytree(self.bundle, mounted)
                if dmg_change:
                    dmg_change(mounted)
            else:
                shutil.rmtree(Path(args[-1]) / "ShareX.app")
            return ""

        with patch.object(verify, "command_output", side_effect=command):
            verify.verify_macos(self.packages, self.version, "arm64", self.bundle)

    def linux(self):
        self.base = f"ShareX-{self.version}-linux-x64"
        for ext in ("deb", "rpm", "AppImage"):
            put(self.packages, f"{self.base}.{ext}")
        for name in ("app/sharex", "app/sharex-trigger", "app/sharex-native-messaging-host",
                     "sharex-launcher", "install.sh"):
            executable(self.bundle, name, self.version)
        for name in (
            "libonnxruntime.so", "libonnxruntime_providers_shared.so", "libavutil.so.61",
            "libswresample.so.7", "libswscale.so.10", "libavcodec.so.63", "libavformat.so.63",
            "libavfilter.so.12",
        ):
            put(self.bundle, f"app/{name}")
        put(self.bundle, "sharex.png", verify.ICON.read_bytes())
        put(self.bundle, "LICENSE.txt")
        assets(self.bundle / "app")

    def check_linux(self):
        with tarfile.open(self.packages / f"{self.base}.tar.gz", "w:gz") as archive:
            archive.add(self.bundle, arcname=self.base)
        real_command = verify.command_output

        def command(*args):
            if args[0] == "dpkg-deb":
                return "\n".join(f"-rw-r--r-- root/root 12 2026-01-01 00:00 ./{path}" for path in DEB_FILES)
            return real_command(*args)

        with patch.object(verify, "command_output", side_effect=command):
            verify.verify_linux(self.packages, self.version, "x64")

    def test_windows_reads_versions_without_running_the_package(self):
        for arch in ("x64", "arm64"):
            with self.subTest(arch=arch):
                self.windows(arch)
                with patch.object(verify, "command_output", return_value=self.numeric) as run:
                    self.check_windows()
                self.assertEqual({call.args[0] for call in run.call_args_list}, {"pwsh"})
                self.assertEqual(
                    [Path(call.kwargs["env"]["SHAREX_VERIFY_PE_PATH"]).name for call in run.call_args_list],
                    ["sharex.exe", f"ShareX-{self.version}-setup-{arch}.exe"])

    def test_windows_wrong_setup_version(self):
        for arch in ("x64", "arm64"):
            with self.subTest(arch=arch):
                self.windows(arch)
                with patch.object(verify, "command_output", side_effect=[self.numeric, "0.8.0"]):
                    with self.assertRaisesRegex(verify.BundleError, f"setup-{arch}.exe: expected PE version"):
                        self.check_windows()

    def test_windows_bad_contents(self):
        for name, contents, message in (
            ("DirectML.dll", None, "DirectML.dll: missing"),
            ("Portable", None, "missing portable marker"),
            ("ShareX_File_Icon.ico", b"bad", "bad file signature"),
            ("sharex.exe", b"\x89PNG\r\n\x1a\n other", "does not contain the bytes of assets/icon.png"),
            ("sharex.exe", verify.ICON.read_bytes(), "ShareX_Logo.png"),
            ("avdevice-63.dll", b"bad", "forbidden file"),
            ("host-manifest-firefox.json", b"bad", "invalid JSON"),
        ):
            with self.subTest(name=name):
                self.windows()
                self.check_mutation(self.check_windows, name, contents, message)

    def test_macos_valid(self):
        self.macos()
        self.check_macos()
        self.assertEqual(self.hdiutil, ["attach", "detach"])

    def test_macos_checks_the_app_inside_the_dmg(self):
        self.macos()
        with self.assertRaisesRegex(verify.BundleError, "libavfilter.12.dylib: missing"):
            self.check_macos(lambda app: (app / "Contents/MacOS/libavfilter.12.dylib").unlink())
        self.assertEqual(self.hdiutil, ["attach", "detach"])

    def test_macos_bad_contents(self):
        for name, contents, message in (
            ("Contents/MacOS/libavfilter.12.dylib", None, "missing or empty"),
            ("Contents/MacOS/libavdevice.63.dylib", b"bad", "forbidden file"),
            ("Contents/Resources/ShareX.icns", b"icns" + b"\x89PNG\r\n\x1a\n other", "does not contain the bytes of"),
            ("Contents/MacOS/sharex", b"#!/bin/sh\n", "does not contain the bytes of"),
            ("Contents/Resources/ShareX.icns", b"bad", "bad file signature"),
            ("Contents/Info.plist", plistlib.dumps({"CFBundleShortVersionString": "0.8.0"}), "CFBundleShortVersionString"),
            ("Contents/MacOS/sharex-trigger", b"#!/bin/sh\necho 'sharex-trigger 0.8.0'\n", "expected version output"),
        ):
            with self.subTest(name=name):
                self.macos()
                self.check_mutation(self.check_macos, name, contents, message)

    def test_linux_valid(self):
        self.linux()
        self.check_linux()

    def test_linux_bad_contents(self):
        for name, contents, message in (
            ("app/Models/PP-OCRv6_small_rec/inference.onnx", None, "missing or empty"),
            ("app/libavfilter.so.12", b"", "missing or empty"),
            ("app/ffmpeg", b"bad", "forbidden file"),
            ("sharex.png", b"\x89PNG\r\n\x1a\n other", "differs from assets/icon.png"),
            ("app/sharex", b"#!/bin/sh\n", "does not contain the bytes of"),
            ("app/sharex", b"#!/bin/sh\necho 'sharex 0.8.0'\nexit 0\n" + logos(), "expected version output"),
            ("install.sh", None, "missing or empty"),
        ):
            with self.subTest(name=name):
                self.linux()
                self.check_mutation(self.check_linux, name, contents, message)

    def test_linux_missing_deb_contents(self):
        with patch.object(verify, "command_output", return_value="./usr/lib/sharex/app/sharex"):
            with self.assertRaisesRegex(verify.BundleError, "missing .*/sharex.png"):
                verify.check_deb(Path("example.deb"))

    def test_missing_package_and_nonexecutable_file(self):
        self.macos()
        (self.packages / f"ShareX-{self.version}-macos-arm64.dmg").unlink()
        with self.assertRaisesRegex(verify.BundleError, "dmg: missing"):
            self.check_macos()
        self.macos()
        (self.bundle / "Contents/MacOS/sharex").chmod(0o644)
        with self.assertRaisesRegex(verify.BundleError, "missing executable permissions"):
            self.check_macos()

    def check_mutation(self, validate, name, contents, message):
        path = self.bundle / name
        previous = path.read_bytes() if path.exists() else None
        if contents is None:
            path.unlink()
        else:
            put(self.bundle, name, contents)
        try:
            with self.assertRaisesRegex(verify.BundleError, message):
                validate()
        finally:
            if previous is None:
                path.unlink()
            else:
                put(self.bundle, name, previous)


class PrereleaseBundleTests(BundleTests):
    """The same checks for a pre-release tag whose Cargo.toml carries the suffix too."""

    version = "0.9.1-rc1"
    numeric = "0.9.1"

    def test_cli_version_without_the_suffix_fails(self):
        for build, validate in ((self.macos, self.check_macos), (self.linux, self.check_linux)):
            with self.subTest(platform=build.__name__):
                build()
                program = "Contents/MacOS/sharex" if build == self.macos else "app/sharex"
                executable(self.bundle, program, self.numeric)
                with self.assertRaisesRegex(verify.BundleError, "expected version output 'sharex 0.9.1-rc1'"):
                    validate()


if __name__ == "__main__":
    unittest.main()

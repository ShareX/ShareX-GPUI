import importlib.util
from pathlib import Path
import plistlib
import tarfile
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
import zipfile

SCRIPT = Path(__file__).resolve().parents[1] / ".github/scripts/verify-release-bundle.py"
SPEC = importlib.util.spec_from_file_location("verify_release_bundle", SCRIPT)
verify = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verify)

VERSION = "0.9.1-rc1"
BASE = "0.9.1"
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


def executable(root, name):
    put(root, name, f"#!/bin/sh\necho '{name.split('/')[-1]} {BASE}'\n".encode()).chmod(0o755)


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
    def setUp(self):
        work = TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.packages = self.root / "packages"
        self.bundle = self.root / "bundle"
        self.bundle.mkdir()

    def windows(self, arch="x64"):
        self.arch = arch
        put(self.packages, f"ShareX-{VERSION}-setup-{arch}.exe")
        for name in (
            "sharex.exe", "sharex-trigger.exe", "sharex-native-messaging-host.exe", "LICENSE.txt",
            "avcodec-63.dll", "avfilter-12.dll", "avformat-63.dll", "avutil-61.dll",
            "swresample-7.dll", "swscale-10.dll", "onnxruntime.dll",
            "onnxruntime_providers_shared.dll", "DirectML.dll",
        ):
            put(self.bundle, name)
        put(self.bundle, "sharex.exe", b"EXE" + verify.PNG)
        put(self.bundle, "ShareX_File_Icon.ico", verify.ICO + b"icon")
        put(self.bundle, "Portable", b"")
        assets(self.bundle, windows=True)

    def check_windows(self):
        with zipfile.ZipFile(self.packages / f"ShareX-{VERSION}-portable-{self.arch}.zip", "w") as archive:
            for path in self.bundle.rglob("*"):
                if path.is_file():
                    archive.write(path, path.relative_to(self.bundle))
        verify.verify_windows(self.packages, VERSION, self.arch)

    def macos(self):
        for ext in ("dmg", "zip"):
            put(self.packages, f"ShareX-{VERSION}-macos-arm64.{ext}")
        for name in ("sharex", "sharex-trigger", "sharex-native-messaging-host"):
            executable(self.bundle, f"Contents/MacOS/{name}")
        for name in ["libonnxruntime.dylib", *verify.homebrew_libraries()]:
            put(self.bundle, f"Contents/MacOS/{name}")
        resources = self.bundle / "Contents/Resources"
        put(resources, "LICENSE.txt")
        put(resources, "ShareX.icns", b"icns" + verify.PNG)
        put(self.bundle, "Contents/Info.plist", plistlib.dumps({
            "CFBundleShortVersionString": VERSION, "CFBundleVersion": VERSION,
        }))
        assets(resources)

    def check_macos(self):
        verify.verify_macos(self.packages, VERSION, "arm64", self.bundle)

    def linux(self):
        self.base = f"ShareX-{VERSION}-linux-x64"
        for ext in ("deb", "rpm", "AppImage"):
            put(self.packages, f"{self.base}.{ext}")
        for name in ("app/sharex", "app/sharex-trigger", "app/sharex-native-messaging-host",
                     "sharex-launcher", "install.sh"):
            executable(self.bundle, name)
        for name in (
            "libonnxruntime.so", "libonnxruntime_providers_shared.so", "libavutil.so.61",
            "libswresample.so.7", "libswscale.so.10", "libavcodec.so.63", "libavformat.so.63",
            "libavfilter.so.12",
        ):
            put(self.bundle, f"app/{name}")
        put(self.bundle, "sharex.png", verify.PNG + b"icon")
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
            verify.verify_linux(self.packages, VERSION, "x64")

    def test_windows_x64_valid(self):
        self.windows()
        with patch.object(verify, "command_output", side_effect=[f"sharex {BASE}", f"sharex-trigger {BASE}"]) as run:
            self.check_windows()
        self.assertEqual([Path(call.args[0]).name for call in run.call_args_list], ["sharex.exe", "sharex-trigger.exe"])
        self.assertTrue(all(call.args[1] == "--version" for call in run.call_args_list))

    def test_windows_arm64_valid(self):
        self.windows("arm64")
        with patch.object(verify, "command_output", return_value=BASE) as run:
            self.check_windows()
        self.assertEqual([Path(call.kwargs["env"]["SHAREX_VERIFY_PE_PATH"]).name for call in run.call_args_list],
                         ["sharex.exe", f"ShareX-{VERSION}-setup-arm64.exe"])

    def test_windows_arm64_wrong_setup_version(self):
        self.windows("arm64")
        with patch.object(verify, "command_output", side_effect=[BASE, "0.8.0"]):
            with self.assertRaisesRegex(verify.BundleError, "setup-arm64.exe: expected PE version"):
                self.check_windows()

    def test_windows_x64_wrong_version(self):
        self.windows()
        with patch.object(verify, "command_output", return_value="sharex 0.8.0"):
            with self.assertRaisesRegex(verify.BundleError, "expected version output"):
                self.check_windows()

    def test_windows_bad_contents(self):
        for name, contents, message in (
            ("DirectML.dll", None, "DirectML.dll: missing"),
            ("Portable", None, "missing portable marker"),
            ("ShareX_File_Icon.ico", b"bad", "bad file signature"),
            ("sharex.exe", b"bad", "embedded PNG signature missing"),
            ("avdevice-63.dll", b"bad", "forbidden file"),
            ("host-manifest-firefox.json", b"bad", "invalid JSON"),
        ):
            with self.subTest(name=name):
                self.windows()
                self.check_mutation(self.check_windows, name, contents, message)

    def test_macos_valid(self):
        self.macos()
        self.check_macos()

    def test_macos_bad_contents(self):
        for name, contents, message in (
            ("Contents/MacOS/libavfilter.12.dylib", None, "missing or empty"),
            ("Contents/MacOS/libavdevice.63.dylib", b"bad", "forbidden file"),
            ("Contents/Resources/ShareX.icns", b"icnsbad", "embedded PNG signature missing"),
            ("Contents/Resources/ShareX.icns", b"bad", "bad file signature"),
            ("Contents/Info.plist", plistlib.dumps({"CFBundleShortVersionString": BASE}), "CFBundleShortVersionString"),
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
            ("sharex.png", b"bad", "bad file signature"),
            ("app/sharex", b"#!/bin/sh\necho 'sharex 0.8.0'\n", "expected version output"),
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
        (self.packages / f"ShareX-{VERSION}-macos-arm64.dmg").unlink()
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


if __name__ == "__main__":
    unittest.main()

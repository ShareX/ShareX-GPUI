#!/usr/bin/env python3
"""Tests the release manifest generator of scripts/build-release-manifest.py (#1823).

    python3 -m unittest scripts/test-build-release-manifest.py

The manifest is read by the updater of 0.4.1 and earlier, which refuses a field it does not know and picks an artifact by the
system the manifest names. These tests hold the generator to that: the fields and their order, the names of the
systems, the files of an archive, and the archives that are refused.
"""

import hashlib
import importlib.util
import io
import json
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "build-release-manifest.py"

# The generator is loaded by its path: its name is not a name a module may have.
_spec = importlib.util.spec_from_file_location("build_release_manifest", SCRIPT)
generator = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(generator)

# The fields of crates/sharex-updater/src/manifest.rs at v0.4.1, in its order.
FIELDS = [
    "schema",
    "product",
    "repo",
    "seq",
    "version",
    "channel",
    "issued_at",
    "expires_at",
    "min_updater_version",
    "artifacts",
]

# The fields of an artifact, in its order.
ARTIFACT_FIELDS = ["id", "kind", "os", "arch", "file", "size", "sha256", "files"]


def digest_of(data):
    """The SHA-256 of some bytes."""
    return hashlib.sha256(data).hexdigest()


def write_zip(path, files):
    """A zip with the given files in it."""
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, data in files.items():
            archive.writestr(name, data)


def write_tar_gz(path, files):
    """A gzipped tarball with the given files in it."""
    with tarfile.open(path, "w:gz") as archive:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))


class ManifestTest(unittest.TestCase):
    """The manifest the generator writes, and the archives it refuses."""

    def setUp(self):
        self.directory = Path(tempfile.mkdtemp(prefix="sharex-release-manifest-"))
        self.addCleanup(shutil.rmtree, self.directory, True)
        self.out = self.directory / "sharex-release.json"

    def build(self, *arguments):
        """Runs the generator and returns what it wrote."""
        command = [
            sys.executable,
            str(SCRIPT),
            "--dir",
            str(self.directory),
            "--version",
            "0.3.0",
            "--seq",
            "7",
            "--channel",
            "stable",
            "--out",
            str(self.out),
            "--issued-at",
            "2026-12-12T00:00:00Z",
        ]
        command.extend(arguments)
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(self.out.read_text(encoding="utf-8"))

    def fail_to_build(self, *arguments):
        """Runs the generator and returns what it said when it refused."""
        command = [
            sys.executable,
            str(SCRIPT),
            "--dir",
            str(self.directory),
            "--version",
            "0.3.0",
            "--seq",
            "7",
            "--channel",
            "stable",
            "--out",
            str(self.out),
        ]
        command.extend(arguments)
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0, "the generator was supposed to refuse")
        return result.stderr

    def a_release(self):
        """A release directory with one artifact of every kind."""
        (self.directory / "ShareX-0.3.0-windows-x64-setup.exe").write_bytes(b"an installer")
        (self.directory / "ShareX-0.3.0-windows-arm64-setup.exe").write_bytes(b"an installer of another system")
        write_zip(
            self.directory / "ShareX-0.3.0-windows-x64-portable.zip",
            {"sharex.exe": b"the app", "Models/model.onnx": b"a model"},
        )
        write_zip(
            self.directory / "ShareX-0.3.0-windows-arm64-portable.zip",
            {"sharex.exe": b"the app of another system"},
        )
        write_tar_gz(
            self.directory / "ShareX-0.3.0-linux-x64.tar.gz",
            {"ShareX-0.3.0-linux-x64/app/sharex": b"the app", "ShareX-0.3.0-linux-x64/install.sh": b"#!/bin/sh\n"},
        )
        write_tar_gz(
            self.directory / "ShareX-0.3.0-linux-arm64.tar.gz",
            {"ShareX-0.3.0-linux-arm64/app/sharex": b"the app of another system"},
        )
        (self.directory / "ShareX-0.3.0-linux-x64.AppImage").write_bytes(b"an appimage")
        (self.directory / "ShareX-0.3.0-linux-arm64.AppImage").write_bytes(b"an appimage of another system")
        write_zip(
            self.directory / "ShareX-0.3.0-macos-arm64.zip",
            {"ShareX.app/Contents/MacOS/sharex": b"the app"},
        )

    def a_phase1_release(self):
        """A release directory with Phase 1 (C#-compatible) Windows names and unchanged Linux/macOS names."""
        (self.directory / "ShareX-0.3.0-setup-x64.exe").write_bytes(b"an installer")
        (self.directory / "ShareX-0.3.0-setup-arm64.exe").write_bytes(b"an installer of another system")
        write_zip(
            self.directory / "ShareX-0.3.0-portable-x64.zip",
            {"sharex.exe": b"the app", "Models/model.onnx": b"a model"},
        )
        write_zip(
            self.directory / "ShareX-0.3.0-portable-arm64.zip",
            {"sharex.exe": b"the app of another system"},
        )
        write_tar_gz(
            self.directory / "ShareX-0.3.0-linux-x64.tar.gz",
            {"ShareX-0.3.0-linux-x64/app/sharex": b"the app", "ShareX-0.3.0-linux-x64/install.sh": b"#!/bin/sh\n"},
        )
        write_tar_gz(
            self.directory / "ShareX-0.3.0-linux-arm64.tar.gz",
            {"ShareX-0.3.0-linux-arm64/app/sharex": b"the app of another system"},
        )
        (self.directory / "ShareX-0.3.0-linux-x64.AppImage").write_bytes(b"an appimage")
        (self.directory / "ShareX-0.3.0-linux-arm64.AppImage").write_bytes(b"an appimage of another system")
        write_zip(
            self.directory / "ShareX-0.3.0-macos-arm64.zip",
            {"ShareX.app/Contents/MacOS/sharex": b"the app"},
        )

    def test_phase1_windows_filenames_map_to_the_existing_artifact_ids(self):
        self.a_phase1_release()
        manifest = self.build()
        by_id = {artifact["id"]: artifact for artifact in manifest["artifacts"]}
        self.assertEqual(
            set(by_id.keys()),
            {
                "windows-x64-setup",
                "windows-arm64-setup",
                "windows-x64-slot",
                "windows-arm64-slot",
                "linux-x64-slot",
                "linux-arm64-slot",
                "linux-x64-appimage",
                "linux-arm64-appimage",
                "macos-arm64-app",
            },
        )
        self.assertEqual(by_id["windows-x64-setup"]["file"], "ShareX-0.3.0-setup-x64.exe")
        self.assertEqual(by_id["windows-arm64-setup"]["file"], "ShareX-0.3.0-setup-arm64.exe")
        self.assertEqual(by_id["windows-x64-slot"]["file"], "ShareX-0.3.0-portable-x64.zip")
        self.assertEqual(by_id["windows-arm64-slot"]["file"], "ShareX-0.3.0-portable-arm64.zip")
        self.assertEqual(by_id["windows-x64-setup"]["os"], "windows")
        self.assertEqual(by_id["windows-x64-setup"]["arch"], "x86_64")
        self.assertEqual(by_id["windows-arm64-slot"]["os"], "windows")
        self.assertEqual(by_id["windows-arm64-slot"]["arch"], "aarch64")
        self.assertEqual(
            by_id["windows-x64-slot"]["files"],
            [
                {"path": "sharex.exe", "sha256": digest_of(b"the app"), "size": len(b"the app")},
                {"path": "Models/model.onnx", "sha256": digest_of(b"a model"), "size": len(b"a model")},
            ],
        )

    def test_duplicate_files_for_the_same_artifact_id_are_refused(self):
        (self.directory / "ShareX-0.3.0-setup-x64.exe").write_bytes(b"phase 1")
        (self.directory / "ShareX-0.3.0-windows-x64-setup.exe").write_bytes(b"phase 2")
        message = self.fail_to_build()
        self.assertIn("duplicate files match artifact windows-x64-setup", message)

    def test_duplicate_phase1_and_phase2_portable_zips_are_refused(self):
        write_zip(self.directory / "ShareX-0.3.0-portable-x64.zip", {"sharex.exe": b"phase 1"})
        write_zip(self.directory / "ShareX-0.3.0-windows-x64-portable.zip", {"sharex.exe": b"phase 2"})
        message = self.fail_to_build()
        self.assertIn("duplicate files match artifact windows-x64-slot", message)

    def test_duplicate_files_within_the_same_rule_are_refused(self):
        (self.directory / "ShareX-0.3.0-setup-x64.exe").write_bytes(b"older")
        (self.directory / "ShareX-0.3.1-setup-x64.exe").write_bytes(b"newer")
        message = self.fail_to_build()
        self.assertIn("duplicate files match artifact windows-x64-setup", message)

    def test_the_manifest_holds_the_fields_of_the_schema_in_its_order(self):
        self.a_release()
        manifest = self.build()
        self.assertEqual(list(manifest.keys()), FIELDS)
        self.assertEqual(manifest["schema"], 1)
        self.assertEqual(manifest["product"], "sharex-rust")
        self.assertEqual(manifest["repo"], "ShareX/ShareX-GPUI")
        self.assertEqual(manifest["seq"], 7)
        self.assertEqual(manifest["version"], "0.3.0")
        self.assertEqual(manifest["channel"], "stable")
        self.assertEqual(manifest["issued_at"], "2026-12-12T00:00:00Z")

    def test_an_artifact_holds_the_fields_of_the_schema_in_its_order(self):
        self.a_release()
        manifest = self.build()
        for artifact in manifest["artifacts"]:
            fields = list(artifact.keys())
            self.assertEqual(fields, ARTIFACT_FIELDS[: len(fields)])
            # Only an artifact that holds a payload lists the files of it.
            self.assertEqual("files" in artifact, artifact["kind"] in ("slot", "macos-app"))

    def test_the_systems_are_named_the_way_rust_names_them(self):
        self.a_release()
        manifest = self.build()
        found = {(artifact["kind"], artifact["os"], artifact["arch"]) for artifact in manifest["artifacts"]}
        self.assertEqual(
            found,
            {
                ("installer", "windows", "x86_64"),
                ("installer", "windows", "aarch64"),
                ("slot", "windows", "x86_64"),
                ("slot", "windows", "aarch64"),
                ("slot", "linux", "x86_64"),
                ("slot", "linux", "aarch64"),
                ("appimage", "linux", "x86_64"),
                ("appimage", "linux", "aarch64"),
                ("macos-app", "macos", "aarch64"),
            },
        )

    def test_an_artifact_holds_the_name_and_the_digest_of_its_file(self):
        self.a_release()
        manifest = self.build()
        artifact = next(a for a in manifest["artifacts"] if a["id"] == "windows-x64-setup")
        data = (self.directory / "ShareX-0.3.0-windows-x64-setup.exe").read_bytes()
        self.assertEqual(artifact["file"], "ShareX-0.3.0-windows-x64-setup.exe")
        self.assertEqual(artifact["size"], len(data))
        self.assertEqual(artifact["sha256"], digest_of(data))

    def test_a_slot_lists_every_file_of_its_archive(self):
        self.a_release()
        manifest = self.build()
        artifact = next(a for a in manifest["artifacts"] if a["id"] == "windows-x64-slot")
        self.assertEqual(
            artifact["files"],
            [
                {"path": "sharex.exe", "sha256": digest_of(b"the app"), "size": len(b"the app")},
                {"path": "Models/model.onnx", "sha256": digest_of(b"a model"), "size": len(b"a model")},
            ],
        )

    def test_a_zip_with_backslashes_is_listed_with_slashes(self):
        # A zip made on Windows with Compress-Archive holds the names with backslashes: the manifest holds the
        # folders separated by a slash, the way the zip crate reads the names on every system.
        self.a_release()
        write_zip(
            self.directory / "ShareX-0.3.0-windows-x64-portable.zip",
            {"sharex.exe": b"the app", "Models\\model.onnx": b"a model"},
        )
        manifest = self.build()
        artifact = next(a for a in manifest["artifacts"] if a["id"] == "windows-x64-slot")
        self.assertEqual(
            artifact["files"],
            [
                {"path": "sharex.exe", "sha256": digest_of(b"the app"), "size": len(b"the app")},
                {"path": "Models/model.onnx", "sha256": digest_of(b"a model"), "size": len(b"a model")},
            ],
        )

    def test_a_tarball_lists_every_file_of_its_archive(self):
        self.a_release()
        manifest = self.build()
        artifact = next(a for a in manifest["artifacts"] if a["id"] == "linux-x64-slot")
        self.assertEqual(
            artifact["files"],
            [
                {
                    "path": "ShareX-0.3.0-linux-x64/app/sharex",
                    "sha256": digest_of(b"the app"),
                    "size": len(b"the app"),
                },
                {
                    "path": "ShareX-0.3.0-linux-x64/install.sh",
                    "sha256": digest_of(b"#!/bin/sh\n"),
                    "size": len(b"#!/bin/sh\n"),
                },
            ],
        )

    def test_an_installer_lists_no_files(self):
        self.a_release()
        manifest = self.build()
        artifact = next(a for a in manifest["artifacts"] if a["id"] == "windows-x64-setup")
        self.assertEqual(artifact.get("files", []), [])

    def test_the_same_release_gives_the_same_bytes(self):
        self.a_release()
        self.build()
        first = self.out.read_bytes()
        self.build()
        self.assertEqual(first, self.out.read_bytes())

    def test_the_bytes_are_utf8_with_unix_endings(self):
        self.a_release()
        self.build()
        raw = self.out.read_bytes()
        self.assertNotIn(b"\r", raw)
        self.assertTrue(raw.endswith(b"\n"))
        raw.decode("utf-8")

    def test_a_manifest_that_never_expires_has_no_expiry(self):
        self.a_release()
        manifest = self.build("--expires-days", "0")
        self.assertNotIn("expires_at", manifest)
        manifest = self.build()
        self.assertEqual(manifest["expires_at"], "2027-12-12T00:00:00Z")

    def test_the_minimum_updater_version_is_written_when_it_is_given(self):
        self.a_release()
        manifest = self.build("--min-updater-version", "0.2.0")
        self.assertEqual(manifest["min_updater_version"], "0.2.0")
        manifest = self.build("--min-updater-version", "")
        self.assertNotIn("min_updater_version", manifest)

    def test_a_prerelease_is_written_as_one(self):
        self.a_release()
        manifest = self.build("--channel", "prerelease")
        self.assertEqual(manifest["channel"], "prerelease")

    def test_repo_defaults_to_gpui_and_accepts_target_repo(self):
        self.a_release()
        self.assertEqual(self.build()["repo"], "ShareX/ShareX-GPUI")
        manifest = self.build("--repo", "ShareX/ShareX")
        self.assertEqual(manifest["repo"], "ShareX/ShareX")

    def test_an_invalid_repo_refuses_the_manifest(self):
        self.a_release()
        message = self.fail_to_build("--repo", "Other/Repo")
        self.assertIn("invalid choice", message)
        args = generator.parse_args(
            [
                "--dir",
                str(self.directory),
                "--version",
                "0.3.0",
                "--seq",
                "7",
                "--channel",
                "stable",
                "--out",
                str(self.out),
            ]
        )
        args.repo = "Other/Repo"
        with self.assertRaises(generator.ManifestError):
            generator.build_manifest(args)

    def test_a_link_in_an_archive_refuses_the_manifest(self):
        with zipfile.ZipFile(self.directory / "ShareX-0.3.0-windows-x64-portable.zip", "w") as archive:
            info = zipfile.ZipInfo("sharex.exe")
            info.create_system = 3
            info.external_attr = 0o120777 << 16
            archive.writestr(info, "somewhere else")
        message = self.fail_to_build()
        self.assertIn("link", message)

    def test_a_link_in_a_tarball_refuses_the_manifest(self):
        with tarfile.open(self.directory / "ShareX-0.3.0-linux-x64.tar.gz", "w:gz") as archive:
            info = tarfile.TarInfo("ShareX-0.3.0-linux-x64/app/sharex")
            info.type = tarfile.SYMTYPE
            info.linkname = "somewhere else"
            archive.addfile(info)
        message = self.fail_to_build()
        self.assertIn("link", message)

    def test_a_name_that_points_outside_refuses_the_manifest(self):
        write_zip(self.directory / "ShareX-0.3.0-windows-x64-portable.zip", {"../escape": b"out of the slot"})
        message = self.fail_to_build()
        self.assertIn("outside", message)

    def test_a_release_without_an_artifact_refuses_the_manifest(self):
        message = self.fail_to_build()
        self.assertIn("no artifact", message)

    def test_a_release_directory_that_is_not_there_refuses_the_manifest(self):
        message = self.fail_to_build("--dir", str(self.directory / "nowhere"))
        self.assertIn("does not exist", message)

    def write_base_manifest(self, overrides=None, drop=()):
        """Writes a valid Windows+Linux base manifest for --base-manifest merge tests."""
        base = {
            "schema": 1,
            "product": "sharex-rust",
            "repo": "ShareX/ShareX-GPUI",
            "seq": 12,
            "version": "0.5.0",
            "channel": "prerelease",
            "issued_at": "2026-12-20T01:02:03Z",
            "expires_at": "2027-12-20T01:02:03Z",
            "min_updater_version": "0.1.0",
            "artifacts": [
                {
                    "id": "linux-x64-appimage",
                    "kind": "appimage",
                    "os": "linux",
                    "arch": "x86_64",
                    "file": "ShareX-0.5.0-linux-x64.AppImage",
                    "size": 100,
                    "sha256": "a" * 64,
                },
                {
                    "id": "windows-x64-setup",
                    "kind": "installer",
                    "os": "windows",
                    "arch": "x86_64",
                    "file": "ShareX-0.5.0-setup-x64.exe",
                    "size": 200,
                    "sha256": "b" * 64,
                },
            ],
        }
        if overrides:
            base.update(overrides)
        for key in drop:
            base.pop(key, None)
        path = self.directory / "base-sharex-release.json"
        path.write_text(json.dumps(base, indent=2) + "\n", encoding="utf-8")
        return path

    def run_merge(self, base_path, pkg_dir, *extra_args, version="0.5.0"):
        command = [
            sys.executable,
            str(SCRIPT),
            "--base-manifest",
            str(base_path),
            "--dir",
            str(pkg_dir),
            "--version",
            version,
            "--out",
            str(self.out),
        ]
        command.extend(extra_args)
        return subprocess.run(command, capture_output=True, text=True)

    def test_base_manifest_merges_macos_and_preserves_metadata(self):
        base_path = self.write_base_manifest()
        pkg_dir = self.directory / "macos"
        pkg_dir.mkdir()
        write_zip(
            pkg_dir / "ShareX-0.5.0-macos-arm64.zip",
            {"ShareX.app/Contents/MacOS/sharex": b"macos-bin"},
        )

        result = self.run_merge(base_path, pkg_dir)
        self.assertEqual(result.returncode, 0, result.stderr)
        merged = json.loads(self.out.read_text(encoding="utf-8"))
        self.assertEqual(list(merged.keys()), FIELDS)
        self.assertEqual(merged["seq"], 12)
        self.assertEqual(merged["channel"], "prerelease")
        self.assertEqual(merged["issued_at"], "2026-12-20T01:02:03Z")
        self.assertEqual(merged["expires_at"], "2027-12-20T01:02:03Z")
        self.assertEqual(merged["min_updater_version"], "0.1.0")
        self.assertEqual(
            [a["id"] for a in merged["artifacts"]],
            ["linux-x64-appimage", "macos-arm64-app", "windows-x64-setup"],
        )
        macos = next(a for a in merged["artifacts"] if a["id"] == "macos-arm64-app")
        self.assertEqual(list(macos.keys()), ARTIFACT_FIELDS)
        self.assertEqual(
            macos["files"],
            [{"path": "ShareX.app/Contents/MacOS/sharex", "sha256": digest_of(b"macos-bin"), "size": len(b"macos-bin")}],
        )

    def test_base_manifest_replaces_existing_artifact_idempotently(self):
        base_path = self.write_base_manifest()
        pkg_dir = self.directory / "macos"
        pkg_dir.mkdir()
        zip_path = pkg_dir / "ShareX-0.5.0-macos-arm64.zip"
        write_zip(zip_path, {"ShareX.app/Contents/MacOS/sharex": b"first"})
        self.assertEqual(self.run_merge(base_path, pkg_dir).returncode, 0)

        first_out = self.directory / "first.json"
        first_out.write_bytes(self.out.read_bytes())
        write_zip(zip_path, {"ShareX.app/Contents/MacOS/sharex": b"second"})
        result = self.run_merge(first_out, pkg_dir)
        self.assertEqual(result.returncode, 0, result.stderr)
        merged = json.loads(self.out.read_text(encoding="utf-8"))
        macos_entries = [a for a in merged["artifacts"] if a["id"] == "macos-arm64-app"]
        self.assertEqual(len(macos_entries), 1)
        self.assertEqual(macos_entries[0]["sha256"], digest_of(zip_path.read_bytes()))
        self.assertEqual(len(merged["artifacts"]), 3)

    def test_base_manifest_preserves_optional_omissions(self):
        base_path = self.write_base_manifest(drop=("expires_at", "min_updater_version"))
        pkg_dir = self.directory / "macos"
        pkg_dir.mkdir()
        write_zip(pkg_dir / "ShareX-0.5.0-macos-arm64.zip", {"ShareX.app/Contents/MacOS/sharex": b"bin"})
        result = self.run_merge(base_path, pkg_dir)
        self.assertEqual(result.returncode, 0, result.stderr)
        merged = json.loads(self.out.read_text(encoding="utf-8"))
        self.assertNotIn("expires_at", merged)
        self.assertNotIn("min_updater_version", merged)

    def test_base_manifest_validates_explicit_seq_and_channel_and_schema(self):
        pkg_dir = self.directory / "macos"
        pkg_dir.mkdir()
        write_zip(pkg_dir / "ShareX-0.5.0-macos-arm64.zip", {"ShareX.app/Contents/MacOS/sharex": b"bin"})

        base_path = self.write_base_manifest()
        self.assertEqual(self.run_merge(base_path, pkg_dir, "--seq", "12", "--channel", "prerelease").returncode, 0)
        self.assertIn("does not match base manifest seq", self.run_merge(base_path, pkg_dir, "--seq", "99").stderr)
        self.assertIn("does not match base manifest channel", self.run_merge(base_path, pkg_dir, "--channel", "stable").stderr)
        self.assertIn("does not match --version", self.run_merge(base_path, pkg_dir, version="0.5.1").stderr)
        self.assertIn("does not match --repo", self.run_merge(base_path, pkg_dir, "--repo", "ShareX/ShareX").stderr)

        bad_schema = self.write_base_manifest({"schema": 2})
        self.assertIn("schema must be 1", self.run_merge(bad_schema, pkg_dir).stderr)
        bad_product = self.write_base_manifest({"product": "other"})
        self.assertIn("product must be 'sharex-rust'", self.run_merge(bad_product, pkg_dir).stderr)
        bad_artifacts = self.write_base_manifest({"artifacts": [{"id": "only-id"}]})
        self.assertIn("missing valid 'os'", self.run_merge(bad_artifacts, pkg_dir).stderr)
        dup_artifacts = self.write_base_manifest(
            {
                "artifacts": [
                    {"id": "x", "os": "linux", "arch": "x86_64", "kind": "appimage", "file": "a"},
                    {"id": "x", "os": "linux", "arch": "x86_64", "kind": "appimage", "file": "b"},
                ]
            }
        )
        self.assertIn("duplicate artifact id", self.run_merge(dup_artifacts, pkg_dir).stderr)

    def test_base_manifest_omits_expires_at_when_issued_at_and_zero_expires_days(self):
        base_path = self.write_base_manifest()
        pkg_dir = self.directory / "macos"
        pkg_dir.mkdir()
        write_zip(pkg_dir / "ShareX-0.5.0-macos-arm64.zip", {"ShareX.app/Contents/MacOS/sharex": b"bin"})
        result = self.run_merge(
            base_path,
            pkg_dir,
            "--issued-at",
            "2026-12-25T00:00:00Z",
            "--expires-days",
            "0",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        merged = json.loads(self.out.read_text(encoding="utf-8"))
        self.assertEqual(merged["issued_at"], "2026-12-25T00:00:00Z")
        self.assertNotIn("expires_at", merged)

    def test_seq_and_channel_remain_required_without_base_manifest(self):
        pkg_dir = self.directory / "pkg"
        pkg_dir.mkdir()
        write_zip(pkg_dir / "ShareX-0.5.0-macos-arm64.zip", {"ShareX.app/Contents/MacOS/sharex": b"bin"})
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--dir", str(pkg_dir), "--version", "0.5.0", "--out", str(self.out)],
            capture_output=True,
            text=True,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("--seq and --channel are required", result.stderr)


class NameTest(unittest.TestCase):
    """The name of an entry, as the manifest writes it."""

    def test_a_name_is_cleaned_of_its_dots(self):
        self.assertEqual(generator.clean_name("./sharex.exe"), "sharex.exe")
        self.assertEqual(generator.clean_name("Models//model.onnx"), "Models/model.onnx")

    def test_a_name_that_points_outside_is_refused(self):
        with self.assertRaises(generator.ManifestError):
            generator.clean_name("../escape")

    def test_a_name_with_a_backslash_is_cleaned_of_it(self):
        # A zip made on Windows with Compress-Archive holds the names with backslashes, and the zip crate reads a
        # name the way Windows reads it: the folders are separated by a slash in the manifest as well.
        self.assertEqual(generator.clean_name("Models\\model.onnx"), "Models/model.onnx")
        self.assertEqual(generator.clean_name("Models\\\\model.onnx"), "Models/model.onnx")

    def test_a_name_with_a_backslash_that_points_outside_is_refused(self):
        with self.assertRaises(generator.ManifestError):
            generator.clean_name("..\\escape")


if __name__ == "__main__":
    unittest.main()

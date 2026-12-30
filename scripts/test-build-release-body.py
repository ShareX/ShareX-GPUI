#!/usr/bin/env python3
"""Unit tests for scripts/build-release-body.py."""

import hashlib
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

SCRIPT_PATH = Path(__file__).resolve().with_name("build-release-body.py")
SPEC = importlib.util.spec_from_file_location("build_release_body", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
MOD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MOD)


SAMPLE_CHANGELOG = """# Changelog

## Unreleased

### Highlights

- **Upcoming item:** Not released yet.

## [ShareX 0.5.10](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.5.10) - 2026-12-30

### Highlights

- **Tenth patch:** Should never match 0.5.1.

## [ShareX 0.5.0](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.5.0) - 2026-12-26

### Highlights

- **Video Editor:** In-process FFmpeg timeline editing and export.
- **Audio Editor:** Multitrack waveforms and live-preview effects.

## [ShareX 0.5.0-rc1](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.5.0-rc1) - 2026-12-25

* Release candidate bullet without a subheading.

## [ShareX 0.4.1](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.4.1) - 2026-12-20

> **ShareX GPUI has moved here from `ShareX/ShareX-Canary`.**

### Highlights since v0.4.0

- **Updater moved to `ShareX/ShareX-GPUI`:** Automatic update checks point here.
"""


class BuildReleaseBodyTests(unittest.TestCase):
    def test_extracts_exact_version_without_prefix_collision(self) -> None:
        section = MOD.extract_changelog_section(SAMPLE_CHANGELOG, "0.5.0")
        self.assertIn("In-process FFmpeg timeline editing and export.", section)
        self.assertNotIn("Tenth patch", section)
        self.assertNotIn("Release candidate bullet", section)

    def test_extracts_prerelease_version_and_wraps_flat_bullets(self) -> None:
        section = MOD.extract_changelog_section(SAMPLE_CHANGELOG, "0.5.0-rc1")
        formatted = MOD.format_notes_block(section)
        self.assertTrue(formatted.startswith("### Changelog\n\n* Release candidate bullet"))

    def test_stable_version_does_not_match_prerelease_heading(self) -> None:
        prerelease_only = """# Changelog

## [ShareX 0.6.0-rc1](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.6.0-rc1) - 2026-12-31

* RC only.

## ShareX 0.6.0-beta1 - 2026-12-30

* Beta only.
"""
        self.assertFalse(
            MOD.heading_matches_version(
                "## [ShareX 0.6.0-rc1](https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.6.0-rc1) - 2026-12-31",
                "0.6.0",
            )
        )
        self.assertFalse(MOD.heading_matches_version("## ShareX 0.6.0-beta1 - 2026-12-30", "0.6.0"))
        self.assertEqual(MOD.extract_changelog_section(prerelease_only, "0.6.0"), "")

    def test_preserves_blockquote_and_subheadings_like_v0_4_1(self) -> None:
        section = MOD.extract_changelog_section(SAMPLE_CHANGELOG, "0.4.1")
        formatted = MOD.format_notes_block(section)
        self.assertTrue(formatted.startswith("> **ShareX GPUI has moved here"))
        self.assertIn("### Highlights since v0.4.0", formatted)

    def test_full_release_body_from_changelog_and_dir(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            changelog = root / "CHANGELOG.md"
            changelog.write_text(SAMPLE_CHANGELOG, encoding="utf-8")

            out_dir = root / "Output"
            out_dir.mkdir()
            (out_dir / "ShareX-0.5.0-setup-x64.exe").write_bytes(b"setup-bytes")
            (out_dir / "ShareX-0.5.0-linux-x64.AppImage").write_bytes(b"appimage-bytes")
            (out_dir / "ignored.sha256").write_text("deadbeef", encoding="utf-8")

            body = MOD.build_release_body(
                version="0.5.0",
                changelog_path=changelog,
                asset_dir=out_dir,
            )

            expected_linux = hashlib.sha256(b"appimage-bytes").hexdigest().upper()
            expected_win = hashlib.sha256(b"setup-bytes").hexdigest().upper()

            self.assertNotIn("getsharex.com/changelog", body)
            self.assertIn("### Highlights", body)
            self.assertIn("In-process FFmpeg timeline editing and export.", body)
            self.assertIn("### Checksums (SHA-256)", body)
            self.assertIn(f"| ShareX-0.5.0-linux-x64.AppImage | `{expected_linux}` |", body)
            self.assertIn(f"| ShareX-0.5.0-setup-x64.exe | `{expected_win}` |", body)
            self.assertNotIn("ignored.sha256", body)
            self.assertLess(
                body.index("ShareX-0.5.0-linux-x64.AppImage"),
                body.index("ShareX-0.5.0-setup-x64.exe"),
            )

    def test_falls_back_to_generated_notes_when_version_missing_from_changelog(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            changelog = root / "CHANGELOG.md"
            changelog.write_text(SAMPLE_CHANGELOG, encoding="utf-8")

            gen = root / "generated.md"
            gen.write_text("## What's Changed\n* fix(ui): draw handles over border by @McoreD in #141\n", encoding="utf-8")

            out_dir = root / "Output"
            out_dir.mkdir()
            (out_dir / "sharex-release.json").write_bytes(b"{}")

            body = MOD.build_release_body(
                version="0.5.1",
                changelog_path=changelog,
                generated_notes_path=gen,
                asset_dir=out_dir,
            )

            self.assertNotIn("getsharex.com/changelog", body)
            self.assertIn("### Changelog\n* fix(ui): draw handles over border", body)
            self.assertIn("### Checksums (SHA-256)", body)

    def test_dry_run_without_version_outputs_only_checksums(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out_dir = root / "Output"
            out_dir.mkdir()
            (out_dir / "sharex-release.json").write_bytes(b"{}")

            body = MOD.build_release_body(version="", asset_dir=out_dir)
            self.assertTrue(body.startswith("### Checksums (SHA-256)\n"))
            self.assertNotIn("getsharex.com/changelog", body)

    def test_preserves_checksums_from_existing_release_body(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            changelog = root / "CHANGELOG.md"
            changelog.write_text(SAMPLE_CHANGELOG, encoding="utf-8")

            old_body = root / "old.md"
            old_body.write_text(
                "**Changelog:** https://getsharex.com/changelog#v0.5.0\n\n"
                "| File | SHA256 |\n"
                "| --- | --- |\n"
                "| ShareX-0.5.0-setup-x64.exe | `AABBCC` |\n",
                encoding="utf-8",
            )

            rebuilt = MOD.build_release_body(
                version="0.5.0",
                changelog_path=changelog,
                checksums_from=old_body,
            )
            self.assertNotIn("getsharex.com/changelog", rebuilt)
            self.assertIn("### Highlights", rebuilt)
            self.assertIn("### Checksums (SHA-256)", rebuilt)
            self.assertIn("| ShareX-0.5.0-setup-x64.exe | `AABBCC` |", rebuilt)

    def test_check_changelog_cli_exit_codes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            changelog = Path(tmp) / "CHANGELOG.md"
            changelog.write_text(SAMPLE_CHANGELOG, encoding="utf-8")

            self.assertEqual(
                MOD.main(["--check-changelog", "--version", "0.5.0", "--changelog", str(changelog)]),
                0,
            )
            self.assertEqual(
                MOD.main(["--check-changelog", "--version", "0.9.9", "--changelog", str(changelog)]),
                1,
            )

    def test_checksums_json_sorts_uppercases_and_skips_sha256_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            changelog = root / "CHANGELOG.md"
            changelog.write_text(SAMPLE_CHANGELOG, encoding="utf-8")
            checksums_file = root / "checksums.json"
            h_win = "a" * 64
            h_mac = "B" * 64
            checksums_file.write_text(
                json.dumps(
                    {
                        "ShareX-0.5.0-setup-x64.exe": h_win,
                        "ShareX-0.5.0-macos-arm64.zip": h_mac,
                        "extra.sha256": "c" * 64,
                    }
                ),
                encoding="utf-8",
            )

            body = MOD.build_release_body(
                version="0.5.0",
                changelog_path=changelog,
                checksums_json=checksums_file,
            )
            self.assertIn(f"| ShareX-0.5.0-macos-arm64.zip | `{h_mac}` |", body)
            self.assertIn(f"| ShareX-0.5.0-setup-x64.exe | `{h_win.upper()}` |", body)
            self.assertNotIn("extra.sha256", body)
            self.assertLess(body.index("macos-arm64.zip"), body.index("setup-x64.exe"))

    def test_checksums_json_rejects_invalid_shapes_and_digests(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bad_list = root / "list.json"
            bad_list.write_text("[]", encoding="utf-8")
            with self.assertRaises(ValueError):
                MOD.build_checksums_from_json(bad_list)

            bad_hex = root / "hex.json"
            bad_hex.write_text(json.dumps({"file.zip": "not-a-digest"}), encoding="utf-8")
            with self.assertRaises(ValueError):
                MOD.build_checksums_from_json(bad_hex)

    def test_rejects_multiple_checksum_sources(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cj = root / "c.json"
            cj.write_text("{}", encoding="utf-8")
            cf = root / "c.md"
            cf.write_text("", encoding="utf-8")
            with self.assertRaises(ValueError):
                MOD.build_release_body(asset_dir=root, checksums_json=cj)
            with self.assertRaises(SystemExit):
                MOD.parse_args(["--dir", str(root), "--checksums-from", str(cf)])
            with self.assertRaises(SystemExit):
                MOD.parse_args(["--checksums-from", str(cf), "--checksums-json", str(cj)])

    def test_fallback_notes_from_preserves_existing_notes_when_changelog_missing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            changelog = root / "CHANGELOG.md"
            changelog.write_text(SAMPLE_CHANGELOG, encoding="utf-8")
            old_body = root / "old.md"
            old_body.write_text(
                "### Changelog\n\n* Generated note from draft.\n\n"
                "### Checksums (SHA-256)\n\n| File | SHA256 |\n| --- | --- |\n"
                f"| ShareX-0.9.9-setup-x64.exe | `{'0' * 64}` |\n",
                encoding="utf-8",
            )
            checksums_file = root / "checksums.json"
            checksums_file.write_text(json.dumps({"ShareX-0.9.9-macos-arm64.zip": "d" * 64}), encoding="utf-8")

            body = MOD.build_release_body(
                version="0.9.9",
                changelog_path=changelog,
                fallback_notes_from=old_body,
                checksums_json=checksums_file,
            )
            self.assertIn("### Changelog\n\n* Generated note from draft.", body)
            self.assertIn(f"| ShareX-0.9.9-macos-arm64.zip | `{'D' * 64}` |", body)
            self.assertNotIn("0" * 64, body)

            # CHANGELOG.md section wins over --fallback-notes-from when present.
            present_body = MOD.build_release_body(
                version="0.5.0",
                changelog_path=changelog,
                fallback_notes_from=old_body,
                checksums_json=checksums_file,
            )
            self.assertIn("In-process FFmpeg timeline editing and export.", present_body)
            self.assertNotIn("Generated note from draft.", present_body)

    def test_repo_changelog_has_v0_5_0_and_v0_4_1(self) -> None:
        repo_changelog = SCRIPT_PATH.parent.parent / "CHANGELOG.md"
        self.assertTrue(repo_changelog.is_file(), "Root CHANGELOG.md should exist")
        self.assertEqual(
            MOD.main(["--check-changelog", "--version", "0.5.0", "--changelog", str(repo_changelog)]),
            0,
        )
        self.assertEqual(
            MOD.main(["--check-changelog", "--version", "0.4.1", "--changelog", str(repo_changelog)]),
            0,
        )


if __name__ == "__main__":
    unittest.main()

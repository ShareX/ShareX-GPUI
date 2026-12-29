#!/usr/bin/env python3
"""Unit and mocked-gh integration tests for scripts/upload-macos-release-assets.sh."""

import hashlib
import json
import os
import stat
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().with_name("upload-macos-release-assets.sh")
SAMPLE_SHA = "a" * 40
SAMPLE_VERSION = "0.5.0"
SAMPLE_TAG = f"v{SAMPLE_VERSION}"
SAMPLE_RUN_ID = "123456789"
DMG_NAME = f"ShareX-{SAMPLE_VERSION}-macos-arm64.dmg"
ZIP_NAME = f"ShareX-{SAMPLE_VERSION}-macos-arm64.zip"
STAGING_TAG = f"staging-sharex-gpui-{SAMPLE_VERSION}-run-{SAMPLE_RUN_ID}"


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def make_zip(path: Path, files: dict[str, bytes]) -> None:
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as zf:
        for name, data in files.items():
            zf.writestr(name, data)


def write_base_manifest(path: Path, version: str = SAMPLE_VERSION, repo: str = "ShareX/ShareX-GPUI") -> dict:
    manifest = {
        "schema": 1,
        "product": "sharex-rust",
        "repo": repo,
        "seq": 15,
        "version": version,
        "channel": "stable",
        "issued_at": "2026-12-29T00:00:00Z",
        "expires_at": "2027-12-29T00:00:00Z",
        "min_updater_version": "0.1.0",
        "artifacts": [
            {
                "id": "windows-x64-setup",
                "kind": "installer",
                "os": "windows",
                "arch": "x86_64",
                "file": f"ShareX-{version}-setup-x64.exe",
                "size": 123,
                "sha256": "1" * 64,
            },
            {
                "id": "linux-x64-appimage",
                "kind": "appimage",
                "os": "linux",
                "arch": "x86_64",
                "file": f"ShareX-{version}-linux-x64.AppImage",
                "size": 456,
                "sha256": "2" * 64,
            },
        ],
    }
    path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return manifest


def write_artifact_dir(
    pkg_dir: Path,
    *,
    version: str = SAMPLE_VERSION,
    repo: str = "ShareX/ShareX-GPUI",
    commit_sha: str = SAMPLE_SHA,
    run_id: str = SAMPLE_RUN_ID,
    is_release: bool = True,
    runner: str = "meepbook-macos",
) -> dict[str, bytes]:
    pkg_dir.mkdir(parents=True, exist_ok=True)
    dmg_name = f"ShareX-{version}-macos-arm64.dmg"
    zip_name = f"ShareX-{version}-macos-arm64.zip"
    dmg_path = pkg_dir / dmg_name
    zip_path = pkg_dir / zip_name

    dmg_path.write_bytes(b"fake-dmg-contents")
    make_zip(zip_path, {"ShareX.app/Contents/MacOS/sharex": b"fake-macos-binary"})

    dmg_bytes = dmg_path.read_bytes()
    zip_bytes = zip_path.read_bytes()
    dmg_sha = sha256_bytes(dmg_bytes).upper()
    zip_sha = sha256_bytes(zip_bytes).upper()

    sums_text = f"{dmg_sha.lower()}  {dmg_name}\n{zip_sha.lower()}  {zip_name}\n"
    (pkg_dir / "SHA256SUMS.txt").write_text(sums_text, encoding="utf-8")

    meta = {
        "repo": repo,
        "commit_sha": commit_sha,
        "version": version,
        "arch": "arm64",
        "target": "aarch64-apple-darwin",
        "profile": "release-fast",
        "is_release": is_release,
        "signed": "adhoc",
        "notarized": False,
        "runner": runner,
        "run_id": run_id,
        "run_url": f"https://github.com/ShareX/macos-builder/actions/runs/{run_id}",
        "files": {
            dmg_name: dmg_sha,
            zip_name: zip_sha,
        },
    }
    (pkg_dir / "metadata.json").write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")

    return {p.name: p.read_bytes() for p in pkg_dir.iterdir()}


FAKE_GH = r"""#!/usr/bin/env python3
import hashlib, json, os, shutil, sys
from pathlib import Path

state_path = Path(os.environ["FAKE_GH_STATE"])
state = json.loads(state_path.read_text(encoding="utf-8"))
log_path = Path(os.environ["FAKE_GH_LOG"])
with log_path.open("a", encoding="utf-8") as log:
    log.write(json.dumps(sys.argv[1:]) + "\n")

args = sys.argv[1:]

def save():
    state_path.write_text(json.dumps(state, indent=2), encoding="utf-8")

def opt(flag):
    if flag in args:
        return args[args.index(flag) + 1]
    return None

if args[:2] == ["release", "view"]:
    rel = state["public_release"]
    print(json.dumps(rel))
    sys.exit(0)

if args[:2] == ["release", "download"]:
    out_dir = Path(opt("--dir"))
    pattern = opt("--pattern")
    out_dir.mkdir(parents=True, exist_ok=True)
    src = Path(state["base_manifest_path"])
    shutil.copy2(src, out_dir / pattern)
    sys.exit(0)

if args[:2] == ["release", "upload"]:
    # gh release upload TAG --repo REPO --clobber FILE...
    files = [Path(a) for a in args[3:] if not a.startswith("--") and a != opt("--repo")]
    existing = {a["name"]: a for a in state["public_release"]["assets"]}
    for fp in files:
        digest = "sha256:" + hashlib.sha256(fp.read_bytes()).hexdigest()
        existing[fp.name] = {"name": fp.name, "size": fp.stat().st_size, "digest": digest}
        if fp.name == "sharex-release.json":
            state["uploaded_manifest"] = fp.read_text(encoding="utf-8")
    state["public_release"]["assets"] = list(existing.values())
    save()
    sys.exit(0)

if args[:2] == ["release", "edit"]:
    title = opt("--title")
    notes_file = opt("--notes-file")
    if title:
        state["public_release"]["name"] = title
    if notes_file:
        state["public_release"]["body"] = Path(notes_file).read_text(encoding="utf-8")
    save()
    sys.exit(0)

if args[:2] == ["run", "view"]:
    print(json.dumps(state["private_run"]))
    sys.exit(0)

if args[:1] == ["api"]:
    filtered = []
    skip = False
    for a in args[1:]:
        if skip:
            skip = False
            continue
        if a in ("-H", "--jq"):
            skip = True
            continue
        if a.startswith("--"):
            continue
        filtered.append(a)
    endpoint = filtered[0]
    jq_expr = opt("--jq")

    if endpoint.endswith("/git/ref/tags/" + state["tag"]):
        obj = {"object": {"type": "commit", "sha": state["tag_commit_sha"]}}
        print(state["tag_commit_sha"] if jq_expr else json.dumps(obj))
        sys.exit(0)

    if "/compare/rust..." in endpoint:
        status = state["compare_status"]
        print(status if jq_expr else json.dumps({"status": status}))
        sys.exit(0)

    if endpoint.endswith("/releases?per_page=100"):
        # Emit two concatenated arrays to test --paginate handling.
        print(json.dumps([]))
        print(json.dumps(state["private_releases"]))
        sys.exit(0)

    if "/releases/assets/" in endpoint:
        asset_id = int(endpoint.rsplit("/", 1)[1])
        path = state["private_asset_paths"][str(asset_id)]
        sys.stdout.buffer.write(Path(path).read_bytes())
        sys.exit(0)

    if "contents/CHANGELOG.md?ref=" in endpoint:
        sys.stdout.write(state.get("changelog_text", ""))
        sys.exit(0)

print(f"FAKE_GH unhandled args: {args}", file=sys.stderr)
sys.exit(99)
"""


class UploadMacosReleaseAssetsTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory(prefix="sharex-upload-macos-")
        self.root = Path(self._tmp.name)
        self.addCleanup(self._tmp.cleanup)

        self.bin_dir = self.root / "bin"
        self.bin_dir.mkdir()
        self.fake_gh = self.bin_dir / "gh"
        self.fake_gh.write_text(FAKE_GH, encoding="utf-8")
        self.fake_gh.chmod(self.fake_gh.stat().st_mode | stat.S_IXUSR)

        self.pkg_dir = self.root / "pkg"
        self.base_manifest_path = self.root / "base-sharex-release.json"
        write_base_manifest(self.base_manifest_path)

    def run_script(self, *args: str, env_extra: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        env["PATH"] = f"{self.bin_dir}:{env['PATH']}"
        if env_extra:
            env.update(env_extra)
        return subprocess.run(
            [str(SCRIPT), *args],
            capture_output=True,
            text=True,
            env=env,
        )

    def setup_mock_state(
        self,
        *,
        is_draft: bool = True,
        compare_status: str = "identical",
        workflow_name: str = "ShareX-GPUI macOS Release",
        tag_commit_sha: str = SAMPLE_SHA,
        private_assets: dict[str, bytes] | None = None,
        changelog_text: str = "",
        existing_body: str = "",
    ) -> tuple[Path, Path]:
        if private_assets is None:
            private_assets = write_artifact_dir(self.root / "staged")

        staged_store = self.root / "staged-store"
        staged_store.mkdir(parents=True, exist_ok=True)
        asset_meta = []
        asset_paths = {}
        for idx, (name, data) in enumerate(sorted(private_assets.items()), start=100):
            p = staged_store / name
            p.write_bytes(data)
            asset_meta.append({"id": idx, "name": name, "size": len(data)})
            asset_paths[str(idx)] = str(p)

        base_bytes = self.base_manifest_path.read_bytes()
        state = {
            "tag": SAMPLE_TAG,
            "tag_commit_sha": tag_commit_sha,
            "compare_status": compare_status,
            "base_manifest_path": str(self.base_manifest_path),
            "changelog_text": changelog_text,
            "public_release": {
                "isDraft": is_draft,
                "url": f"https://github.com/ShareX/ShareX-GPUI/releases/tag/{SAMPLE_TAG}",
                "name": f"ShareX {SAMPLE_VERSION}",
                "body": existing_body,
                "assets": [
                    {
                        "name": f"ShareX-{SAMPLE_VERSION}-setup-x64.exe",
                        "size": 123,
                        "digest": "sha256:" + "1" * 64,
                    },
                    {
                        "name": f"ShareX-{SAMPLE_VERSION}-linux-x64.AppImage",
                        "size": 456,
                        "digest": "sha256:" + "2" * 64,
                    },
                    {
                        "name": "sharex-release.json",
                        "size": len(base_bytes),
                        "digest": "sha256:" + sha256_bytes(base_bytes),
                    },
                ],
            },
            "private_run": {
                "status": "completed",
                "conclusion": "success",
                "event": "workflow_dispatch",
                "workflowName": workflow_name,
                "url": f"https://github.com/ShareX/macos-builder/actions/runs/{SAMPLE_RUN_ID}",
            },
            "private_releases": [
                {
                    "draft": True,
                    "tag_name": STAGING_TAG,
                    "assets": asset_meta,
                }
            ],
            "private_asset_paths": asset_paths,
        }
        state_path = self.root / "state.json"
        log_path = self.root / "gh.log"
        state_path.write_text(json.dumps(state, indent=2), encoding="utf-8")
        log_path.write_text("", encoding="utf-8")
        return state_path, log_path

    def test_offline_dry_run_validates_and_merges_manifest(self) -> None:
        write_artifact_dir(self.pkg_dir)
        result = self.run_script(
            "--tag", SAMPLE_TAG,
            "--artifact-dir", str(self.pkg_dir),
            "--expected-sha", SAMPLE_SHA,
            "--base-manifest", str(self.base_manifest_path),
            "--dry-run",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("macos-arm64-app", result.stdout)
        self.assertIn("windows-x64-setup", result.stdout)
        self.assertIn("linux-x64-appimage", result.stdout)
        self.assertIn("[dry-run] Would upload", result.stdout)

    def test_rejects_tampered_dmg_hash(self) -> None:
        write_artifact_dir(self.pkg_dir)
        (self.pkg_dir / DMG_NAME).write_bytes(b"tampered-dmg-contents")
        result = self.run_script(
            "--tag", SAMPLE_TAG,
            "--artifact-dir", str(self.pkg_dir),
            "--expected-sha", SAMPLE_SHA,
            "--base-manifest", str(self.base_manifest_path),
            "--dry-run",
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("SHA256 mismatch", result.stderr)

    def test_rejects_metadata_mismatches(self) -> None:
        cases = [
            ("commit_sha", {"commit_sha": "b" * 40}, "field 'commit_sha' mismatch"),
            ("version", {"version": "0.9.9"}, "field 'version' mismatch"),
            ("repo", {"repo": "Other/Repo"}, "field 'repo' mismatch"),
            ("is_release", {"is_release": False}, "field 'is_release' must be true"),
            ("run_id", {"run_id": "999"}, "field 'run_id' mismatch"),
        ]
        for label, overrides, expected_msg in cases:
            with self.subTest(label=label):
                case_dir = self.root / f"case-{label}"
                if label == "version":
                    # Keep the expected 0.5.0 filenames so the metadata version check itself fires.
                    write_artifact_dir(case_dir)
                    meta_path = case_dir / "metadata.json"
                    meta = json.loads(meta_path.read_text(encoding="utf-8"))
                    meta["version"] = overrides["version"]
                    meta_path.write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")
                else:
                    write_artifact_dir(case_dir, **overrides)
                args = [
                    "--tag", SAMPLE_TAG,
                    "--expected-sha", SAMPLE_SHA,
                    "--base-manifest", str(self.base_manifest_path),
                    "--dry-run",
                ]
                if label == "run_id":
                    state_path, log_path = self.setup_mock_state(
                        private_assets={p.name: p.read_bytes() for p in case_dir.iterdir()}
                    )
                    res = self.run_script(
                        "--run-id", SAMPLE_RUN_ID,
                        *args,
                        env_extra={"FAKE_GH_STATE": str(state_path), "FAKE_GH_LOG": str(log_path)},
                    )
                else:
                    res = self.run_script("--artifact-dir", str(case_dir), *args)
                self.assertNotEqual(res.returncode, 0)
                self.assertIn(expected_msg, res.stderr)

    def test_rejects_extra_file_in_artifact_dir(self) -> None:
        write_artifact_dir(self.pkg_dir)
        (self.pkg_dir / "unexpected.txt").write_text("oops", encoding="utf-8")
        result = self.run_script(
            "--tag", SAMPLE_TAG,
            "--artifact-dir", str(self.pkg_dir),
            "--expected-sha", SAMPLE_SHA,
            "--base-manifest", str(self.base_manifest_path),
            "--dry-run",
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("artifact directory entries mismatch", result.stderr)

    def test_rejects_non_draft_non_rust_and_wrong_workflow(self) -> None:
        write_artifact_dir(self.pkg_dir)
        # Non-draft target release
        state_path, log_path = self.setup_mock_state(is_draft=False)
        res = self.run_script(
            "--tag", SAMPLE_TAG,
            "--run-id", SAMPLE_RUN_ID,
            env_extra={"FAKE_GH_STATE": str(state_path), "FAKE_GH_LOG": str(log_path)},
        )
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("already published", res.stderr)

        # Commit not reachable from rust
        state_path, log_path = self.setup_mock_state(compare_status="diverged")
        res = self.run_script(
            "--tag", SAMPLE_TAG,
            "--run-id", SAMPLE_RUN_ID,
            env_extra={"FAKE_GH_STATE": str(state_path), "FAKE_GH_LOG": str(log_path)},
        )
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("not reachable", res.stderr)

        # Wrong workflow name
        state_path, log_path = self.setup_mock_state(workflow_name="macOS CI")
        res = self.run_script(
            "--tag", SAMPLE_TAG,
            "--run-id", SAMPLE_RUN_ID,
            env_extra={"FAKE_GH_STATE": str(state_path), "FAKE_GH_LOG": str(log_path)},
        )
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("workflow mismatch", res.stderr)

    def test_full_mocked_draft_transfer_updates_manifest_and_body(self) -> None:
        changelog = self.root / "CHANGELOG.md"
        changelog.write_text(
            f"# Changelog\n\n## [ShareX {SAMPLE_VERSION}](https://github.com/ShareX/ShareX-GPUI/releases/tag/{SAMPLE_TAG}) - 2026-12-29\n\n"
            "### Highlights\n\n- **Draft transfer:** Verified macOS ARM64 staging handoff.\n",
            encoding="utf-8",
        )
        staged = write_artifact_dir(self.root / "staged-live")
        state_path, log_path = self.setup_mock_state(private_assets=staged)

        res = self.run_script(
            "--tag", SAMPLE_TAG,
            "--run-id", SAMPLE_RUN_ID,
            "--changelog", str(changelog),
            env_extra={"FAKE_GH_STATE": str(state_path), "FAKE_GH_LOG": str(log_path)},
        )
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("OK: updated", res.stdout)
        self.assertIn("isDraft=True", res.stdout)

        final_state = json.loads(state_path.read_text(encoding="utf-8"))
        rel = final_state["public_release"]
        self.assertTrue(rel["isDraft"])
        asset_names = {a["name"] for a in rel["assets"]}
        self.assertEqual(
            asset_names,
            {
                f"ShareX-{SAMPLE_VERSION}-setup-x64.exe",
                f"ShareX-{SAMPLE_VERSION}-linux-x64.AppImage",
                DMG_NAME,
                ZIP_NAME,
                "sharex-release.json",
            },
        )

        merged_manifest = json.loads(final_state["uploaded_manifest"])
        self.assertEqual(
            [a["id"] for a in merged_manifest["artifacts"]],
            ["linux-x64-appimage", "macos-arm64-app", "windows-x64-setup"],
        )
        manifest_sha = sha256_bytes(final_state["uploaded_manifest"].encode("utf-8")).upper()
        dmg_sha = sha256_bytes(staged[DMG_NAME]).upper()
        zip_sha = sha256_bytes(staged[ZIP_NAME]).upper()

        body = rel["body"]
        self.assertIn("Verified macOS ARM64 staging handoff.", body)
        self.assertIn(f"| {DMG_NAME} | `{dmg_sha}` |", body)
        self.assertIn(f"| {ZIP_NAME} | `{zip_sha}` |", body)
        self.assertIn(f"| sharex-release.json | `{manifest_sha}` |", body)
        self.assertIn(f"| ShareX-{SAMPLE_VERSION}-setup-x64.exe | `{'1' * 64}` |", body)
        self.assertIn(f"| ShareX-{SAMPLE_VERSION}-linux-x64.AppImage | `{'2' * 64}` |", body)


if __name__ == "__main__":
    unittest.main()

#!/usr/bin/env python3
"""Writes sharex-release.json, the release manifest that the updater of 0.4.1 and earlier reads (#1823).

    python3 scripts/build-release-manifest.py --dir Output --version 0.3.0 --seq 7 \
        --channel stable --min-updater-version 0.1.0 \
        --out Output/sharex-release.json

Later versions take the digests from the GitHub API and do not read it. It is written so that the older ones can still
update themselves, and goes away once few of them are left.

The manifest is the one file those versions read before they install anything: it names the artifacts of a release, the
system each one is for, and the digest of every file inside a payload. Platform trust comes from OS code signing
(Authenticode on Windows, Developer ID + notarization on macOS) and package managers on Linux.

The JSON holds the fields of crates/sharex-updater/src/manifest.rs at v0.4.1 and nothing else: the reader refuses a field it
does not know. The systems and the architectures are named the way Rust names them (std::env::consts::OS and ARCH),
so an artifact is picked by the system it names and never by the name of its file.

An archive is listed file by file, because the updater writes only the files the manifest names and hashes every one
of them again after it is written. A link, or a name that points outside the archive, refuses the whole manifest: the
updater refuses such an archive too, and a manifest that describes an archive the updater will not open is worth
nothing.
"""

import argparse
import hashlib
import json
import stat
import sys
import tarfile
import zipfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

# The manifest of crates/sharex-updater/src/manifest.rs at v0.4.1.
PRODUCT = "sharex-rust"
REPO = "ShareX/ShareX-GPUI"
TARGET_REPO = "ShareX/ShareX"
ALLOWED_REPOS = (REPO, TARGET_REPO)
SCHEMA = 1

# The kinds of an artifact, as the manifest names them.
KIND_SLOT = "slot"
KIND_INSTALLER = "installer"
KIND_APPIMAGE = "appimage"
KIND_MACOS_APP = "macos-app"

# The systems and the architectures as Rust names them: the updater picks an artifact with these, never with the name
# of its file.
OS_WINDOWS = "windows"
OS_LINUX = "linux"
OS_MACOS = "macos"
ARCH_X86_64 = "x86_64"
ARCH_AARCH64 = "aarch64"

# The oldest updater that reads this manifest. Every updater from this version on speaks schema 1.
DEFAULT_MIN_UPDATER_VERSION = "0.1.0"


class ManifestError(Exception):
    """Something about the artifacts makes a manifest that the updater could not use."""


class Rule:
    """What one file of a release directory is: the kind, the system, and whether it holds a payload."""

    def __init__(self, pattern, kind, os_name, arch, artifact_id, holds_payload):
        self.pattern = pattern
        self.kind = kind
        self.os = os_name
        self.arch = arch
        self.artifact_id = artifact_id
        self.holds_payload = holds_payload


# The files of a release directory, in the order the manifest writes them.
# Both Phase 1 (C#-compatible, no `windows-`) and Phase 2 (multi-platform `windows-`) Windows filenames are mapped to
# the same artifact IDs so v0.4.1 testers keep getting Windows entries across the transition.
RULES = (
    Rule("ShareX-*-setup-x64.exe", KIND_INSTALLER, OS_WINDOWS, ARCH_X86_64, "windows-x64-setup", False),
    Rule("ShareX-*-windows-x64-setup.exe", KIND_INSTALLER, OS_WINDOWS, ARCH_X86_64, "windows-x64-setup", False),
    Rule("ShareX-*-setup-arm64.exe", KIND_INSTALLER, OS_WINDOWS, ARCH_AARCH64, "windows-arm64-setup", False),
    Rule("ShareX-*-windows-arm64-setup.exe", KIND_INSTALLER, OS_WINDOWS, ARCH_AARCH64, "windows-arm64-setup", False),
    Rule("ShareX-*-portable-x64.zip", KIND_SLOT, OS_WINDOWS, ARCH_X86_64, "windows-x64-slot", True),
    Rule("ShareX-*-windows-x64-portable.zip", KIND_SLOT, OS_WINDOWS, ARCH_X86_64, "windows-x64-slot", True),
    Rule("ShareX-*-portable-arm64.zip", KIND_SLOT, OS_WINDOWS, ARCH_AARCH64, "windows-arm64-slot", True),
    Rule("ShareX-*-windows-arm64-portable.zip", KIND_SLOT, OS_WINDOWS, ARCH_AARCH64, "windows-arm64-slot", True),
    Rule("ShareX-*-linux-x64.tar.gz", KIND_SLOT, OS_LINUX, ARCH_X86_64, "linux-x64-slot", True),
    Rule("ShareX-*-linux-arm64.tar.gz", KIND_SLOT, OS_LINUX, ARCH_AARCH64, "linux-arm64-slot", True),
    Rule("ShareX-*-linux-x64.AppImage", KIND_APPIMAGE, OS_LINUX, ARCH_X86_64, "linux-x64-appimage", False),
    Rule("ShareX-*-linux-arm64.AppImage", KIND_APPIMAGE, OS_LINUX, ARCH_AARCH64, "linux-arm64-appimage", False),
    Rule("ShareX-*-macos-arm64.zip", KIND_MACOS_APP, OS_MACOS, ARCH_AARCH64, "macos-arm64-app", True),
)


def digest_of(path):
    """The SHA-256 of a file, as the 64 hexadecimal characters the manifest holds."""
    hasher = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def clean_name(name):
    """The name of an entry as the manifest writes it.

    The folders are separated by a slash and the name holds nothing that points outside the archive: the updater
    writes every file under the slot root, and a name with a .. in it is a way out of it.

    A backslash is a separator as well: a zip made on Windows with Compress-Archive holds the names with
    backslashes, and the zip crate reads a name the way Windows reads it, so the folders of the manifest are
    separated by a slash on every system too.
    """
    original = name
    name = name.replace("\\", "/")
    parts = []
    for part in name.split("/"):
        if part in ("", "."):
            continue
        if part == "..":
            raise ManifestError(f"the archive holds a name that points outside it ({original})")
        parts.append(part)
    if not parts:
        raise ManifestError("the archive holds an entry with no name")
    return "/".join(parts)


def zip_is_link(info):
    """Whether a zip entry is a link. Only a zip made on Unix holds the bits that say so."""
    if info.create_system != 3:
        return False
    return stat.S_ISLNK(info.external_attr >> 16)


def zip_files(path):
    """The files of a zip, with the name, the size and the digest of each one."""
    files = []
    with zipfile.ZipFile(path) as archive:
        for info in archive.infolist():
            if info.is_dir():
                continue
            name = clean_name(info.filename)
            if zip_is_link(info):
                raise ManifestError(f"the archive holds a link ({name}), and the updater refuses such an archive")
            with archive.open(info) as handle:
                data = handle.read()
            files.append({"path": name, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)})
    return files


def tar_files(path):
    """The files of a gzipped tarball, with the name, the size and the digest of each one."""
    files = []
    with tarfile.open(path, "r:gz") as archive:
        for member in archive.getmembers():
            if member.isdir():
                continue
            name = clean_name(member.name)
            if not member.isfile():
                raise ManifestError(f"the archive holds a link ({name}), and the updater refuses such an archive")
            handle = archive.extractfile(member)
            if handle is None:
                raise ManifestError(f"the archive holds a file that cannot be read ({name})")
            with handle:
                data = handle.read()
            files.append({"path": name, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)})
    return files


def payload_files(path):
    """The files of a payload: a zip on Windows and on macOS, a gzipped tarball on Linux."""
    if path.name.lower().endswith(".zip"):
        return zip_files(path)
    return tar_files(path)


def describe(path, rule):
    """The artifact of one file of the release directory."""
    artifact = {
        "id": rule.artifact_id,
        "kind": rule.kind,
        "os": rule.os,
        "arch": rule.arch,
        "file": path.name,
        "size": path.stat().st_size,
        "sha256": digest_of(path),
    }
    if rule.holds_payload:
        artifact["files"] = payload_files(path)
    return artifact


def find_artifacts(directory):
    """Every artifact of a release directory, in a fixed order."""
    artifacts = []
    seen = {}
    for rule in RULES:
        for path in sorted(directory.glob(rule.pattern)):
            if not path.is_file():
                continue
            if rule.artifact_id in seen:
                raise ManifestError(
                    f"duplicate files match artifact {rule.artifact_id}: {seen[rule.artifact_id]} and {path.name}"
                )
            seen[rule.artifact_id] = path.name
            artifacts.append(describe(path, rule))
    artifacts.sort(key=lambda artifact: (artifact["os"], artifact["arch"], artifact["kind"], artifact["file"]))
    return artifacts


def parse_time(text):
    """Reads an RFC 3339 time, the way the manifest writes one."""
    try:
        return datetime.fromisoformat(text.replace("Z", "+00:00"))
    except ValueError as error:
        raise ManifestError(f"the time {text!r} is not an RFC 3339 time: {error}") from error


def write_time(moment):
    """A time as the manifest writes it: RFC 3339 in UTC, to the second."""
    return moment.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def load_base_manifest(path, args):
    """Loads and validates an existing sharex-release.json to merge new artifacts into."""
    if not path.is_file():
        raise ManifestError(f"the base manifest {path} does not exist")
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise ManifestError(f"the base manifest {path} is not valid JSON: {error}") from error

    if not isinstance(data, dict):
        raise ManifestError(f"the base manifest {path} must be a JSON object")
    if type(data.get("schema")) is not int or data.get("schema") != SCHEMA:
        raise ManifestError(f"the base manifest schema must be {SCHEMA} (got {data.get('schema')!r})")
    if data.get("product") != PRODUCT:
        raise ManifestError(f"the base manifest product must be {PRODUCT!r} (got {data.get('product')!r})")
    if data.get("repo") != args.repo:
        raise ManifestError(f"the base manifest repo {data.get('repo')!r} does not match --repo {args.repo!r}")
    if data.get("version") != args.version:
        raise ManifestError(f"the base manifest version {data.get('version')!r} does not match --version {args.version!r}")

    seq = data.get("seq")
    if type(seq) is not int or seq < 1:
        raise ManifestError(f"the base manifest seq must be a positive integer (got {seq!r})")
    if args.seq is not None and args.seq != seq:
        raise ManifestError(f"--seq ({args.seq}) does not match base manifest seq ({seq})")

    channel = data.get("channel")
    if channel not in ("stable", "prerelease"):
        raise ManifestError(f"the base manifest channel must be 'stable' or 'prerelease' (got {channel!r})")
    if args.channel is not None and args.channel != channel:
        raise ManifestError(f"--channel ({args.channel!r}) does not match base manifest channel ({channel!r})")

    issued_at = data.get("issued_at")
    if not isinstance(issued_at, str) or not issued_at:
        raise ManifestError("the base manifest issued_at must be a non-empty RFC 3339 string")
    parse_time(issued_at)

    if "expires_at" in data:
        expires_at = data["expires_at"]
        if not isinstance(expires_at, str) or not expires_at:
            raise ManifestError("the base manifest expires_at must be a non-empty RFC 3339 string")
        parse_time(expires_at)

    if "min_updater_version" in data and not isinstance(data["min_updater_version"], str):
        raise ManifestError("the base manifest min_updater_version must be a string")

    artifacts = data.get("artifacts")
    if not isinstance(artifacts, list):
        raise ManifestError("the base manifest artifacts must be a list")

    required_fields = ("id", "os", "arch", "kind", "file")
    seen_ids = set()
    for index, artifact in enumerate(artifacts):
        if not isinstance(artifact, dict):
            raise ManifestError(f"the base manifest artifact at index {index} must be an object")
        for field in required_fields:
            value = artifact.get(field)
            if not isinstance(value, str) or not value:
                raise ManifestError(f"the base manifest artifact at index {index} is missing valid {field!r}")
        if artifact["id"] in seen_ids:
            raise ManifestError(f"the base manifest has duplicate artifact id {artifact['id']!r}")
        seen_ids.add(artifact["id"])

    return data


def build_manifest(args):
    """The manifest of a release: the fields of crates/sharex-updater/src/manifest.rs at v0.4.1, in its order."""
    directory = Path(args.dir)
    if not directory.is_dir():
        raise ManifestError(f"the release directory {directory} does not exist")

    if args.repo not in ALLOWED_REPOS:
        raise ManifestError(f"the repository {args.repo!r} is not allowed; expected one of {', '.join(ALLOWED_REPOS)}")

    base = load_base_manifest(Path(args.base_manifest), args) if args.base_manifest else None

    new_artifacts = find_artifacts(directory)
    if not new_artifacts:
        raise ManifestError(f"the release directory {directory} holds no artifact of this release")

    if base is not None:
        merged = {artifact["id"]: artifact for artifact in base["artifacts"]}
        for artifact in new_artifacts:
            merged[artifact["id"]] = artifact
        artifacts = sorted(
            merged.values(),
            key=lambda artifact: (artifact["os"], artifact["arch"], artifact["kind"], artifact["file"]),
        )
        manifest = {
            "schema": SCHEMA,
            "product": PRODUCT,
            "repo": args.repo,
            "seq": base["seq"],
            "version": args.version,
            "channel": base["channel"],
            "issued_at": write_time(parse_time(args.issued_at)) if args.issued_at else base["issued_at"],
        }
        if args.issued_at:
            if args.expires_days > 0:
                manifest["expires_at"] = write_time(parse_time(args.issued_at) + timedelta(days=args.expires_days))
        elif "expires_at" in base:
            manifest["expires_at"] = base["expires_at"]
        min_updater_version = (
            args.min_updater_version if args.min_updater_version is not None else base.get("min_updater_version")
        )
        if min_updater_version:
            manifest["min_updater_version"] = min_updater_version
        manifest["artifacts"] = artifacts
        return manifest

    if args.seq is None:
        raise ManifestError("--seq is required when --base-manifest is not set")
    if args.channel is None:
        raise ManifestError("--channel is required when --base-manifest is not set")

    issued_at = parse_time(args.issued_at) if args.issued_at else datetime.now(timezone.utc)
    manifest = {
        "schema": SCHEMA,
        "product": PRODUCT,
        "repo": args.repo,
        "seq": args.seq,
        "version": args.version,
        "channel": args.channel,
        "issued_at": write_time(issued_at),
    }
    # A manifest that never expires says nothing about it: the field is left out.
    if args.expires_days > 0:
        manifest["expires_at"] = write_time(issued_at + timedelta(days=args.expires_days))
    min_updater_version = DEFAULT_MIN_UPDATER_VERSION if args.min_updater_version is None else args.min_updater_version
    if min_updater_version:
        manifest["min_updater_version"] = min_updater_version
    manifest["artifacts"] = new_artifacts
    return manifest


def parse_args(argv):
    parser = argparse.ArgumentParser(description="Writes the release manifest of a ShareX-GPUI release.")
    parser.add_argument("--dir", required=True, help="the directory that holds the artifacts of the release")
    parser.add_argument("--version", required=True, help="the version of the release, X.Y.Z")
    parser.add_argument(
        "--base-manifest",
        help="an existing sharex-release.json to merge the artifacts of --dir into",
    )
    parser.add_argument(
        "--seq",
        type=int,
        help="the number of the manifest; it only ever grows (required without --base-manifest)",
    )
    parser.add_argument(
        "--channel",
        choices=("stable", "prerelease"),
        help="the channel of the release (required without --base-manifest)",
    )
    parser.add_argument(
        "--min-updater-version",
        default=None,
        help="the oldest updater that reads this manifest; nothing is written when it is empty",
    )
    parser.add_argument(
        "--repo",
        default=REPO,
        choices=ALLOWED_REPOS,
        help="the repository the release comes from",
    )
    parser.add_argument("--out", required=True, help="the file the manifest is written to")
    parser.add_argument("--issued-at", help="when the manifest was written, as RFC 3339 (the time of the run by default)")
    parser.add_argument(
        "--expires-days",
        type=int,
        default=365,
        help="how many days the manifest stays good; zero means it never expires",
    )
    args = parser.parse_args(argv)
    if args.base_manifest is None and (args.seq is None or args.channel is None):
        parser.error("--seq and --channel are required unless --base-manifest is provided")
    return args


def main(argv):
    args = parse_args(argv)
    if args.seq is not None and args.seq < 1:
        print("Error: the number of a manifest starts at 1.", file=sys.stderr)
        return 1
    try:
        manifest = build_manifest(args)
    except ManifestError as error:
        print(f"Error: {error}", file=sys.stderr)
        return 1

    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
    print(f"Wrote {out} with {len(manifest['artifacts'])} artifacts (seq {manifest['seq']}, {manifest['channel']}).")
    for artifact in manifest["artifacts"]:
        files = len(artifact.get("files", []))
        print(f"  {artifact['id']}: {artifact['file']} ({artifact['size']} bytes, {files} files)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

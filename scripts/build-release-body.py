#!/usr/bin/env python3
"""Builds RELEASE_BODY.md for a ShareX-GPUI GitHub Release with inline changelog notes and SHA-256 checksums.

    python3 scripts/build-release-body.py \
        --dir Output \
        --version 0.5.1 \
        --tag v0.5.1 \
        --changelog CHANGELOG.md \
        --out RELEASE_BODY.md

ShareX-GPUI publishes its own changelog inline in each GitHub Release description (like v0.4.1), never linking to
the C# ShareX changelog on getsharex.com. Curated release notes come from the matching version section in CHANGELOG.md;
when a tag is pushed without a matching CHANGELOG.md section, optional fallback notes (for example from GitHub's
generate-notes API) are embedded instead.
"""

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path


CHECKSUM_HEADER = "### Checksums (SHA-256)\n\n| File | SHA256 |\n| --- | --- |"


def normalize_version(version: str) -> str:
    v = version.strip()
    if v.startswith("v") and len(v) > 1 and v[1].isdigit():
        return v[1:]
    return v


def heading_matches_version(line: str, version: str) -> bool:
    """Return True if a level-2 markdown heading (`## ...`) is for the exact version."""
    m = re.match(r"^##\s+(.*)$", line.strip())
    if not m:
        return False
    title = m.group(1).strip()
    ver = normalize_version(version)
    if not ver:
        return False
    escaped = re.escape(ver)
    # Heading match: `ShareX 0.5.0`, `[ShareX 0.5.0](...)`, `[v0.5.0](...)`, `v0.5.0`, `0.5.0`
    # Never match a pre-release suffix like `0.5.0-rc1` when looking for `0.5.0`.
    pattern = re.compile(
        rf"^(?:\[(?:ShareX\s+)?v?{escaped}\](?=$|[\s(:\u2013\u2014-])|(?:ShareX\s+)?v?{escaped}(?=$|[\s(:\u2013\u2014]))",
        re.IGNORECASE,
    )
    return bool(pattern.match(title))


def extract_changelog_section(changelog_text: str, version: str) -> str:
    """Extract the body of the matching `## ...` release section from CHANGELOG.md."""
    lines = changelog_text.splitlines()
    collecting = False
    collected: list[str] = []

    for line in lines:
        if re.match(r"^##\s+", line):
            if collecting:
                break
            if heading_matches_version(line, version):
                collecting = True
                continue
        elif collecting:
            collected.append(line)

    return "\n".join(collected).strip()


def format_notes_block(notes: str, from_generated: bool = False) -> str:
    """Normalize changelog or generated-notes markdown so it sits cleanly above the checksums table."""
    text = notes.strip()
    if not text:
        return ""

    if from_generated:
        # GitHub's generate-notes API starts with `## What's Changed`; align its heading level with `### Checksums`.
        text = re.sub(r"^##\s+What's Changed\b", "### Changelog", text, count=1)

    first_line = text.splitlines()[0].lstrip()
    if first_line.startswith(("#", ">")):
        return text

    return f"### Changelog\n\n{text}"


def digest_of(path: Path) -> str:
    hasher = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest().upper()


def build_checksums_from_dir(asset_dir: Path) -> str:
    rows: list[str] = []
    if asset_dir.is_dir():
        files = sorted(
            (p for p in asset_dir.iterdir() if p.is_file() and not p.name.endswith(".sha256")),
            key=lambda p: p.name.encode("utf-8"),
        )
        for path in files:
            rows.append(f"| {path.name} | `{digest_of(path)}` |")

    if rows:
        return CHECKSUM_HEADER + "\n" + "\n".join(rows)
    return CHECKSUM_HEADER


def build_checksums_from_json(checksums_path: Path) -> str:
    data = json.loads(checksums_path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError(f"{checksums_path} must contain a JSON object mapping filenames to SHA-256 hex strings")

    entries: list[tuple[str, str]] = []
    for name, value in data.items():
        if not isinstance(name, str) or not name:
            raise ValueError(f"invalid filename key in {checksums_path}: {name!r}")
        if name.endswith(".sha256"):
            continue
        if not isinstance(value, str) or not re.fullmatch(r"[0-9A-Fa-f]{64}", value):
            raise ValueError(f"invalid SHA-256 digest for {name!r} in {checksums_path}: {value!r}")
        entries.append((name, value.upper()))

    entries.sort(key=lambda item: item[0].encode("utf-8"))
    rows = [f"| {name} | `{digest}` |" for name, digest in entries]
    if rows:
        return CHECKSUM_HEADER + "\n" + "\n".join(rows)
    return CHECKSUM_HEADER


def extract_notes_from_body(body_text: str) -> str:
    """Extract existing release notes above the checksums section/table from a release body."""
    lines = body_text.splitlines()
    collected: list[str] = []
    for line in lines:
        stripped = line.strip()
        if re.match(r"^###\s+Checksums\s*\(SHA-256\)\s*$", stripped, re.IGNORECASE):
            break
        if re.match(r"^\|\s*File\s*\|\s*SHA256\s*\|$", stripped, re.IGNORECASE):
            break
        collected.append(line)
    return "\n".join(collected).strip()


def extract_checksum_rows_from_body(body_text: str) -> str:
    """Extract existing `| File | SHA256 |` markdown rows from an existing GitHub release body."""
    lines = body_text.splitlines()
    rows: list[str] = []
    in_table = False

    for line in lines:
        stripped = line.strip()
        if not in_table:
            if re.match(r"^\|\s*File\s*\|\s*SHA256\s*\|$", stripped, re.IGNORECASE):
                in_table = True
            continue
        if re.match(r"^\|\s*-+\s*\|\s*-+\s*\|$", stripped):
            continue
        if stripped.startswith("|") and stripped.endswith("|"):
            rows.append(stripped)
        elif rows:
            break

    if rows:
        return CHECKSUM_HEADER + "\n" + "\n".join(rows)
    return ""


def build_release_body(
    *,
    version: str = "",
    changelog_path: Path | None = None,
    generated_notes_path: Path | None = None,
    fallback_notes_from: Path | None = None,
    asset_dir: Path | None = None,
    checksums_from: Path | None = None,
    checksums_json: Path | None = None,
) -> str:
    checksum_sources = sum(source is not None for source in (asset_dir, checksums_from, checksums_json))
    if checksum_sources > 1:
        raise ValueError("pass at most one of asset_dir, checksums_from, or checksums_json")

    notes_block = ""
    if version:
        if changelog_path is not None and changelog_path.is_file():
            section = extract_changelog_section(changelog_path.read_text(encoding="utf-8"), version)
            if section:
                notes_block = format_notes_block(section, from_generated=False)

        if not notes_block and generated_notes_path is not None and generated_notes_path.is_file():
            generated = generated_notes_path.read_text(encoding="utf-8").strip()
            if generated:
                notes_block = format_notes_block(generated, from_generated=True)

    if not notes_block and fallback_notes_from is not None and fallback_notes_from.is_file():
        preserved = extract_notes_from_body(fallback_notes_from.read_text(encoding="utf-8"))
        if preserved:
            notes_block = preserved

    checksums_block = ""
    if asset_dir is not None:
        checksums_block = build_checksums_from_dir(asset_dir)
    elif checksums_from is not None and checksums_from.is_file():
        checksums_block = extract_checksum_rows_from_body(checksums_from.read_text(encoding="utf-8"))
    elif checksums_json is not None:
        checksums_block = build_checksums_from_json(checksums_json)

    parts = [part for part in (notes_block, checksums_block) if part]
    if not parts:
        return ""
    return "\n\n".join(parts) + "\n"


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Build RELEASE_BODY.md with inline changelog and SHA-256 checksums.")
    checksum_group = parser.add_mutually_exclusive_group()
    checksum_group.add_argument("--dir", dest="asset_dir", type=Path, help="Directory of release assets to hash.")
    checksum_group.add_argument(
        "--checksums-from",
        type=Path,
        help="Existing release body markdown file to preserve the SHA-256 table from.",
    )
    checksum_group.add_argument(
        "--checksums-json",
        type=Path,
        help="JSON file mapping asset filenames to SHA-256 hex digests.",
    )
    parser.add_argument("--version", default="", help="Release version (e.g. 0.5.1 or 0.5.1-rc1).")
    parser.add_argument("--tag", default="", help="Release tag (e.g. v0.5.1); used if --version is omitted.")
    parser.add_argument("--changelog", type=Path, default=Path("CHANGELOG.md"), help="Path to CHANGELOG.md.")
    parser.add_argument(
        "--generated-notes-file",
        type=Path,
        help="Optional fallback markdown file (e.g. from GitHub releases/generate-notes).",
    )
    parser.add_argument(
        "--fallback-notes-from",
        type=Path,
        help="Existing release body markdown file to preserve notes above the checksums table from.",
    )
    parser.add_argument("--out", type=Path, help="Output file path (defaults to stdout).")
    parser.add_argument(
        "--check-changelog",
        action="store_true",
        help="Exit 0 if --changelog has a non-empty section for --version/--tag, else exit 1.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    version = normalize_version(args.version or args.tag)

    if args.check_changelog:
        if not version or not args.changelog.is_file():
            return 1
        section = extract_changelog_section(args.changelog.read_text(encoding="utf-8"), version)
        return 0 if section else 1

    try:
        body = build_release_body(
            version=version,
            changelog_path=args.changelog,
            generated_notes_path=args.generated_notes_file,
            fallback_notes_from=args.fallback_notes_from,
            asset_dir=args.asset_dir,
            checksums_from=args.checksums_from,
            checksums_json=args.checksums_json,
        )
    except (OSError, ValueError, json.JSONDecodeError) as error:
        print(f"Error: {error}", file=sys.stderr)
        return 1

    if args.out is not None:
        args.out.write_text(body, encoding="utf-8")
    else:
        sys.stdout.write(body)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

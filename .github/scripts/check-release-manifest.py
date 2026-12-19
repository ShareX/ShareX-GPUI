#!/usr/bin/env python3
"""Check a release manifest against the assets of its GitHub Release before it is signed.

Usage: check-release-manifest.py <manifest.json> <asset-dir> <tag>

Fails unless the manifest is the one of the tag's version and every artifact it names is in <asset-dir> with the same
size and SHA-256. A manifest replaced or edited on the draft release is never signed.
"""

import hashlib
import json
import os
import sys


def sha256(path: str) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def main() -> int:
    manifest_path, assets, tag = sys.argv[1:4]
    with open(manifest_path, "rb") as f:
        manifest = json.loads(f.read())

    errors = []
    if manifest.get("version") != tag.removeprefix("v"):
        errors.append(f"the manifest is version {manifest.get('version')!r}, the tag is {tag}")

    artifacts = manifest.get("artifacts") or []
    if not artifacts:
        errors.append("the manifest names no artifact")
    for artifact in artifacts:
        name = artifact.get("file", "")
        path = os.path.join(assets, name)
        if os.path.basename(name) != name or not os.path.isfile(path):
            errors.append(f"{name!r} is not an asset of the release")
            continue
        size, digest = os.path.getsize(path), sha256(path)
        if size != artifact.get("size") or digest != artifact.get("sha256"):
            errors.append(
                f"{name}: the release has {size} bytes, SHA-256 {digest}; "
                f"the manifest says {artifact.get('size')}, {artifact.get('sha256')}"
            )
        else:
            print(f"{name}: {size} bytes, SHA-256 {digest}")

    if errors:
        print("\n".join(f"Error: {e}" for e in errors), file=sys.stderr)
        return 1

    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(
                f"Manifest {manifest.get('version')} (seq {manifest.get('seq')}, {manifest.get('channel')}): "
                f"{len(artifacts)} artifacts match the release.\n"
            )
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Writes ThirdPartyNotices.txt, the licences and notices of everything the ShareX packages contain (#1354).

    python3 scripts/third-party-notices.py --output <file>   write the file (the packaging scripts do this)
    python3 scripts/third-party-notices.py --check           exit 1 when it cannot be written (CI)

The file is not committed: each packaging script writes it from the Cargo.lock it packages, so a crate update needs no
second commit. `--check` runs in CI so that a crate the script cannot cover (a notice file in a subfolder not listed in
NESTED, or no licence file and no template) stops the pull request that brings it, not the release.

The crates come from `cargo metadata --locked`: every normal dependency of the shipped executables on every release
target. Their licence files are read from Cargo's source folder. What is not a crate is listed in OTHER below, and the
licence templates for crates that ship no licence file are in packaging/licenses/. Needs Python 3 and Cargo only.
"""

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
TEMPLATES = REPO / "packaging" / "licenses"

# The executables and targets of .github/workflows/release.yml.
BINARIES = ("sharex", "sharex-trigger", "sharex-native-messaging-host", "sharex-launcher")
TARGETS = (
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "aarch64-apple-darwin",
)

# A file whose name says it carries a licence or a notice.
NOTICE_NAME = re.compile(r"licen[sc]e|copying|copyright|unlicense|^notice|^patents|^ofl|third.?party", re.I)
NOT_TEXT = (".rs", ".svg", ".png", ".py", ".sh", ".json", ".toml", ".c", ".h")
# The names that hold a licence's own text; a crate with none of these gets a template for its licence.
LICENSE_TEXT = re.compile(r"licen[sc]e|copying|unlicense", re.I)
# Crates whose COPYRIGHT file holds the whole licence, not only who wrote it.
LICENSE_IN_COPYRIGHT = ("imagequant",)

# Notice files in a crate's subfolders: True for code or data that is built into ShareX, False for the crate's tests,
# documentation and optional parts ShareX does not build. A new one stops the script until it is listed here.
NESTED = {
    ("chrono-tz", "tz/LICENSE"): True,
    # Fonts for cosmic-text's own tests and examples; ShareX embeds none of them.
    ("cosmic-text", "fonts/FiraMono-LICENSE"): False,
    ("cosmic-text", "fonts/Inter-LICENSE"): False,
    ("cosmic-text", "fonts/NotoSans-LICENSE"): False,
    ("fontdb", "tests/fonts/LICENSE.txt"): False,
    ("freetype-sys", "freetype2/LICENSE.TXT"): True,
    ("freetype-sys", "freetype2/src/tools/no-copyright"): False,  # FreeType's maintenance scripts, here and below
    ("freetype-sys", "freetype2/src/tools/update-copyright"): False,
    ("freetype-sys", "freetype2/src/tools/update-copyright-year"): False,
    ("gpui", "examples/image/color.svg.LICENSE"): False,  # GPUI's own image example; `gpui` itself is an unused optional backend (`gpui-fast` is enabled)
    ("libwebp-sys", "vendor/COPYING"): True,
    ("libwebp-sys", "vendor/PATENTS"): True,
    ("markup5ever_rcdom", "html5lib-tests/LICENSE"): False,
    ("markup5ever_rcdom", "html5lib-tests/lint_lib/_vendor/funcparserlib/LICENSE"): False,
    ("markup5ever_rcdom", "xml5lib-tests/LICENSE"): False,
    ("petgraph", "assets/images/LICENSE.md"): False,
    ("regex-syntax", "src/unicode_tables/LICENSE-UNICODE"): True,
    ("ring", "src/polyfill/once_cell/LICENSE-APACHE"): True,
    ("ring", "src/polyfill/once_cell/LICENSE-MIT"): True,
    ("ring", "third_party/fiat/LICENSE"): True,
    ("tiff", "tests/COPYRIGHT"): False,
    ("ttf-parser", "tests/fonts/colr_1_LICENSE"): False,
    ("tracing-core", "src/spin/LICENSE"): True,
    ("ureq", "src/chunked/LICENSE-APACHE"): True,
    ("ureq", "src/chunked/LICENSE-MIT"): True,
    ("wayland-protocols", "protocols/COPYING"): True,
    ("wayland-protocols-plasma", "plasma-wayland-protocols/COPYING.LIB"): True,
}

# For a crate without a licence file: the first of these its `license` field offers.
TEMPLATE_ORDER = ("MIT", "Apache-2.0", "BSD-2-Clause", "BSL-1.0", "AGPL-3.0-or-later")

# What is built or copied into the packages without being a crate: (heading, text before the licence, licence file).
# ONNX Runtime's and DirectML's own files, and libjpeg-turbo_license.txt, are written beside this one by build scripts.
OTHER = (
    (
        "libjpeg-turbo (JPEG writer)",
        "This software is based in part on the work of the Independent JPEG Group.\n\nShareX's JPEG writer adapts code "
        "from libjpeg-turbo (https://libjpeg-turbo.org). Its licence is in libjpeg-turbo_license.txt beside this file.",
        None,
    ),
    (
        "PaddleOCR models (Models/)",
        "The OCR models PP-OCRv6_small_det and PP-OCRv6_small_rec, https://github.com/PaddlePaddle/PaddleOCR\n\n"
        "cyrillic_PP-OCRv5_mobile_rec and korean_PP-OCRv5_mobile_rec of the same project are not in this package. "
        "ShareX downloads them from https://huggingface.co/PaddlePaddle when you ask for them, under the same licence.",
        "packaging/licenses/PaddleOCR.txt",
    ),
    (
        "Inter font",
        "Built into ShareX, with ShareXPasswordMask, a small font made from it.",
        "crates/sharex-ui/assets/fonts/Inter-LICENSE.txt",
    ),
    (
        "Skia",
        "ShareX's path scan converters, hairlines, strokes and some effects are ported from Skia, https://skia.org",
        "packaging/licenses/Skia.txt",
    ),
    (
        ".NET Windows Forms cursors",
        "The image editor's split, no-move and pan cursors are the files of Windows Forms, "
        "https://github.com/dotnet/winforms",
        "packaging/licenses/dotnet.txt",
    ),
    (
        "Unicode data",
        "The emoji catalog's names and the Windows time zone table (from CLDR) are Unicode data.",
        "packaging/licenses/Unicode-3.0.txt",
    ),
    (
        "Rust standard library",
        "Linked into every executable, https://github.com/rust-lang/rust. Used under the MIT licence.",
        ("MIT", "The Rust Project contributors"),
    ),
    ("SQLite", "Built into ShareX. SQLite is in the public domain, https://sqlite.org/copyright.html", None),
)


def fail(message):
    sys.exit(f"third-party-notices: {message}")


def shipped_crates():
    """Every third-party package the executables depend on, on any release target."""
    found = {}
    for target in TARGETS:
        command = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target]
        result = subprocess.run(command, cwd=REPO, stdout=subprocess.PIPE)
        if result.returncode != 0:
            fail(f"cargo metadata failed for {target}")
        metadata = json.loads(result.stdout)
        packages = {p["id"]: p for p in metadata["packages"]}
        dependencies = {n["id"]: n["deps"] for n in metadata["resolve"]["nodes"]}
        queue = [p["id"] for p in metadata["packages"] if p["source"] is None and p["name"] in BINARIES]
        if len(queue) != len(BINARIES):
            fail(f"the workspace lacks one of {', '.join(BINARIES)}")
        seen = set()
        while queue:
            package = queue.pop()
            if package in seen:
                continue
            seen.add(package)
            # `kind` is null for a normal dependency; build and dev dependencies are not part of the executables.
            queue += [d["pkg"] for d in dependencies[package] if any(k["kind"] is None for k in d["dep_kinds"])]
        for package in seen:
            if packages[package]["source"] is not None:
                found[(packages[package]["name"], packages[package]["version"])] = packages[package]
    return [found[key] for key in sorted(found)]


def read(path):
    """The file's text with LF line ends and no trailing spaces, so every system writes the same bytes."""
    data = path.read_bytes()
    try:
        text = data.decode("utf-8-sig")
    except UnicodeDecodeError:
        # Older licence files are in Windows-1252, where a copyright holder's accented name is one byte.
        text = data.decode("cp1252", errors="replace")
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    # A symbolic link that git checked out as a file (Windows without symlink support) holds only its target's
    # relative path; the notice is the file it points to.
    target = text.strip()
    if "\n" not in target and target.startswith("..") and (path.parent / target).is_file():
        return read(path.parent / target)
    return "\n".join(line.rstrip() for line in text.split("\n")).strip("\n")


def is_notice(path):
    return bool(NOTICE_NAME.search(path.name)) and path.suffix.lower() not in NOT_TEXT


def template(licence, holders):
    return read(TEMPLATES / f"{licence}.txt").replace("{holders}", holders)


def crate_notices(package):
    """The (file name, text) pairs of one crate."""
    name, root = package["name"], Path(package["manifest_path"]).parent
    paths = []
    for path in root.rglob("*"):
        if not path.is_file() or not is_notice(path):
            continue
        relative = path.relative_to(root).as_posix()
        if "/" in relative:
            include = NESTED.get((name, relative))
            if include is None:
                fail(f"{name} {package['version']} has {relative}: add it to NESTED as built into ShareX or not")
            if not include:
                continue
        paths.append(path)
    if package.get("license_file"):
        named = (root / package["license_file"]).resolve()
        if named not in [p.resolve() for p in paths]:
            paths.append(named)
    notices = [(p.relative_to(root).as_posix(), read(p)) for p in sorted(paths, key=lambda p: p.relative_to(root).as_posix())]

    has_own = package.get("license_file") or any("/" not in n and LICENSE_TEXT.search(n) for n, _ in notices)
    has_own = has_own or (name in LICENSE_IN_COPYRIGHT and any(n == "COPYRIGHT" for n, _ in notices))
    if not has_own:
        expression = package.get("license") or ""
        offered = re.split(r"\s+OR\s+|/", expression.replace("(", "").replace(")", ""))
        offered = [o.strip() for o in offered]
        choice = next((licence for licence in TEMPLATE_ORDER if licence in offered), None)
        if choice is None or " AND " in expression:
            fail(f"{name} {package['version']} ships no licence file and no template covers '{expression}'")
        authors = [re.sub(r"\s*<[^>]*>", "", a).strip() for a in package.get("authors", [])]
        holders = ", ".join(a for a in authors if a) or f"the {name} developers"
        notices.append((f"{choice} (the crate ships no licence file)", template(choice, holders)))
    return notices


def generate():
    # Identical texts are printed once, under every crate they belong to.
    texts = {}
    crates = shipped_crates()
    for package in crates:
        for file_name, text in crate_notices(package):
            # The same words wrapped or indented differently are one text; the first one met is printed.
            same = texts.setdefault(" ".join(text.split()), (text, []))
            same[1].append(f"{package['name']} {package['version']} ({file_name})")

    rule = "=" * 80
    out = [
        "Third-party notices for ShareX",
        "",
        "ShareX is licensed under the GNU GPL (LICENSE.txt). It contains the third-party work below.",
        "Generated by scripts/third-party-notices.py from Cargo.lock. Do not edit by hand.",
        "",
    ]
    for heading, introduction, licence in OTHER:
        out += [rule, heading, rule, "", introduction, ""]
        if isinstance(licence, tuple):
            out += [template(*licence), ""]
        elif licence:
            out += [read(REPO / licence), ""]

    out += [rule, "Rust crates", rule, ""]
    for package in crates:
        licence = package.get("license") or "see its licence file"
        link = package.get("repository") or f"https://crates.io/crates/{package['name']}"
        out.append(f"{package['name']} {package['version']}: {licence}, {link}")
    out.append("")
    for text, users in sorted(texts.values(), key=lambda item: (sorted(item[1]), item[0])):
        out += [rule, *sorted(users), rule, "", text, ""]
    return "\n".join(out).rstrip("\n") + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--output", type=Path, help="the file to write")
    action.add_argument("--check", action="store_true", help="fail when the notices cannot be written, write nothing")
    arguments = parser.parse_args()
    notices = generate().encode()
    if arguments.check:
        print(f"Third-party notices can be written ({len(notices)} bytes)")
        return
    arguments.output.parent.mkdir(parents=True, exist_ok=True)
    arguments.output.write_bytes(notices)
    print(f"Wrote {arguments.output} ({len(notices)} bytes)")


if __name__ == "__main__":
    main()

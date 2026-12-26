#!/usr/bin/env bash
# Conventional Commits 1.0.0 validation and SemVer bump inference helpers.
# Spec: https://www.conventionalcommits.org/en/v1.0.0/#specification

validate_conventional_commit_header() {
  local header="${1:-}"
  python3 -c '
import re, sys
header = sys.argv[1]
pattern = re.compile(r"^[a-zA-Z][a-zA-Z0-9_-]*(?:\([^()\r\n]+\))?(!)?: \S.*$")
if not pattern.match(header):
    print(
        f"Error: commit header {header!r} does not follow Conventional Commits 1.0.0 "
        "(<type>[optional scope][!]: <description>).",
        file=sys.stderr,
    )
    sys.exit(1)
' "$header"
}

latest_version_commit_range() {
  local last_tag=""
  # Prefer git describe so historical C# v22.* tags in git history do not shadow ShareX-GPUI v0.* tags.
  last_tag="$(git describe --tags --abbrev=0 --match 'v[0-9]*' HEAD 2>/dev/null || true)"
  if [[ -z "$last_tag" ]]; then
    last_tag="$(git tag --merged HEAD --list 'v[0-9]*' --sort=-v:refname | head -n 1 || true)"
  fi
  if [[ -n "$last_tag" ]]; then
    echo "${last_tag}..HEAD"
  else
    echo "HEAD"
  fi
}

infer_semver_bump_from_commits() {
  local source_arg="${1:-}"
  if [[ -z "$source_arg" ]]; then
    source_arg="$(latest_version_commit_range)"
  fi

  local py_infer='
import re, sys
HEADER_RE = re.compile(r"^([a-zA-Z][a-zA-Z0-9_-]*)(?:\([^()\r\n]+\))?(!)?: \S.*$")
BREAKING_FOOTER_RE = re.compile(r"^(?:BREAKING CHANGE|BREAKING-CHANGE):[ \t]+.+", re.MULTILINE)
range_label = sys.argv[1]
data = sys.stdin.read()
records = [r for r in data.split("\x1e") if r.strip()]
bump = "z"
reason = "fixes/other changes (patch)"
count = 0
for rec in records:
    parts = rec.strip("\n\r").split("\x1f", 2)
    if len(parts) < 2:
        continue
    count += 1
    subject = parts[1].strip()
    body = parts[2] if len(parts) > 2 else ""
    m = HEADER_RE.match(subject)
    is_breaking_header = bool(m and m.group(2) == "!")
    is_breaking_footer = bool(BREAKING_FOOTER_RE.search(body))
    if is_breaking_header or is_breaking_footer:
        bump = "x"
        reason = f"breaking change in {subject!r}"
        break
    if m and m.group(1).lower() == "feat" and bump != "y":
        bump = "y"
        reason = f"feat commit {subject!r}"
print(f"Conventional Commits scan ({range_label}, {count} commits): inferred bump={bump} ({reason})", file=sys.stderr)
print(bump)
'

  if [[ "$source_arg" == "--stdin" ]]; then
    python3 -c "$py_infer" "stdin"
  else
    git --no-pager log --no-merges --format='%H%x1f%s%x1f%b%x1e' "$source_arg" | python3 -c "$py_infer" "$source_arg"
  fi
}

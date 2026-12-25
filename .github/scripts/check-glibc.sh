#!/usr/bin/env bash
# Fails when any ELF file (directly, in a directory, or inside a .tar.gz, .deb, .rpm or .AppImage)
# requires a GLIBC symbol version newer than the chosen limit.
#
# Usage: check-glibc.sh [--limit X.Y] <path>...
# Example: .github/scripts/check-glibc.sh --limit 2.36 dist/ShareX-0.4.1-linux-x64.{tar.gz,deb,rpm,AppImage}
set -euo pipefail

limit="2.36"
paths=()

while [ $# -gt 0 ]; do
  case "$1" in
    --limit)
      [ $# -ge 2 ] || { echo "--limit requires a glibc version such as 2.36" >&2; exit 2; }
      limit="$2"
      shift 2
      ;;
    -h|--help)
      sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    --)
      shift
      while [ $# -gt 0 ]; do
        paths+=("$1")
        shift
      done
      ;;
    -*)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
    *)
      paths+=("$1")
      shift
      ;;
  esac
done

if [ "${#paths[@]}" -eq 0 ]; then
  echo "Usage: check-glibc.sh [--limit X.Y] <path>..." >&2
  exit 2
fi

if ! [[ "$limit" =~ ^[0-9]+(\.[0-9]+)+$ ]]; then
  echo "Invalid glibc limit '$limit' (expected numeric version such as 2.36)" >&2
  exit 2
fi

command -v readelf >/dev/null 2>&1 || { echo "readelf (binutils) is required" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Returns 0 if version $1 is strictly greater than version $2.
ver_gt() {
  local a="$1" b="$2"
  local IFS=.
  local -a pa=($a) pb=($b)
  local max="${#pa[@]}"
  if [ "${#pb[@]}" -gt "$max" ]; then
    max="${#pb[@]}"
  fi
  local i av bv
  for ((i = 0; i < max; i++)); do
    av="${pa[i]:-0}"
    bv="${pb[i]:-0}"
    if ((10#$av > 10#$bv)); then
      return 0
    fi
    if ((10#$av < 10#$bv)); then
      return 1
    fi
  done
  return 1
}

is_elf() {
  local magic
  magic="$(od -An -tx1 -N4 "$1" 2>/dev/null | tr -d ' \n')"
  [ "$magic" = "7f454c46" ]
}

# Extracts the highest GLIBC_X.Y version from the ELF Version needs (.gnu.version_r) section.
max_glibc_needed() {
  local file="$1"
  local max=""
  local ver
  while IFS= read -r ver; do
    [ -n "$ver" ] || continue
    if [ -z "$max" ] || ver_gt "$ver" "$max"; then
      max="$ver"
    fi
  done < <(
    readelf -V --wide "$file" 2>/dev/null | awk '
      /^Version needs section/ { in_needs = 1; next }
      /^Version / { in_needs = 0; next }
      in_needs && match($0, /Name: GLIBC_[0-9]+(\.[0-9]+)+/) {
        s = substr($0, RSTART + 12, RLENGTH - 12)
        print s
      }
    '
  )
  printf '%s' "$max"
}

checked=0
overall_max=""
failures=0

check_file() {
  local file="$1"
  local label="$2"
  is_elf "$file" || return 0
  checked=$((checked + 1))

  local max
  max="$(max_glibc_needed "$file")"
  [ -n "$max" ] || return 0

  if [ -z "$overall_max" ] || ver_gt "$max" "$overall_max"; then
    overall_max="$max"
  fi
  if ver_gt "$max" "$limit"; then
    echo "FAIL: $label requires GLIBC_$max (limit: $limit)" >&2
    failures=$((failures + 1))
  fi
}

check_tree() {
  local root="$1"
  local prefix="$2"
  local file rel label
  while IFS= read -r -d '' file; do
    rel="${file#"$root"/}"
    if [ -n "$prefix" ]; then
      label="$prefix: $rel"
    else
      label="$file"
    fi
    check_file "$file" "$label"
  done < <(find "$root" -type f -print0 | sort -z)
}

extract_deb() {
  local deb="$1"
  local dest="$2"
  if command -v dpkg-deb >/dev/null 2>&1; then
    dpkg-deb -x "$deb" "$dest"
    return
  fi
  local ar_dir="$work/deb-ar-$$-$RANDOM"
  mkdir -p "$ar_dir"
  (
    cd "$ar_dir"
    ar x "$deb"
  )
  local data_tar
  data_tar="$(find "$ar_dir" -maxdepth 1 -name 'data.tar.*' | head -n 1)"
  [ -n "$data_tar" ] || { echo "No data.tar.* found in $deb" >&2; return 1; }
  tar -xf "$data_tar" -C "$dest"
}

extract_rpm() {
  local rpm="$1"
  local dest="$2"
  if command -v rpm2cpio >/dev/null 2>&1 && command -v cpio >/dev/null 2>&1; then
    (
      cd "$dest"
      rpm2cpio "$rpm" | cpio -idmu --quiet
    )
    return
  fi
  if command -v bsdtar >/dev/null 2>&1; then
    bsdtar -xf "$rpm" -C "$dest"
    return
  fi
  echo "Need rpm2cpio+cpio or bsdtar to inspect $rpm" >&2
  return 1
}

extract_appimage() {
  local appimage="$1"
  local dest="$2"
  (
    cd "$dest"
    APPIMAGE_EXTRACT_AND_RUN=1 "$appimage" --appimage-extract >/dev/null
  )
}

idx=0
for raw_path in "${paths[@]}"; do
  if [ ! -e "$raw_path" ]; then
    echo "FAIL: path not found: $raw_path" >&2
    failures=$((failures + 1))
    continue
  fi

  abs_path="$(realpath "$raw_path")"
  base="$(basename "$raw_path")"
  idx=$((idx + 1))

  if [ -d "$abs_path" ]; then
    check_tree "$abs_path" "$raw_path"
    continue
  fi

  case "$base" in
    *.tar.gz|*.tgz|*.tar.xz|*.tar.bz2)
      dest="$work/$idx"
      mkdir -p "$dest"
      tar -xf "$abs_path" -C "$dest"
      check_tree "$dest" "$base"
      ;;
    *.deb)
      dest="$work/$idx"
      mkdir -p "$dest"
      extract_deb "$abs_path" "$dest"
      check_tree "$dest" "$base"
      ;;
    *.rpm)
      dest="$work/$idx"
      mkdir -p "$dest"
      extract_rpm "$abs_path" "$dest"
      check_tree "$dest" "$base"
      ;;
    *.AppImage)
      dest="$work/$idx"
      mkdir -p "$dest"
      extract_appimage "$abs_path" "$dest"
      check_tree "$dest" "$base"
      ;;
    *)
      check_file "$abs_path" "$raw_path"
      ;;
  esac
done

if [ "$checked" -eq 0 ]; then
  echo "FAIL: no ELF files found in inputs" >&2
  exit 1
fi

if [ "$failures" -gt 0 ]; then
  echo "FAIL: $failures ELF file(s) exceed GLIBC_$limit (checked $checked, max required: GLIBC_${overall_max:-none})" >&2
  exit 1
fi

echo "OK: checked $checked ELF file(s); max required GLIBC is ${overall_max:-none} (limit: $limit)"

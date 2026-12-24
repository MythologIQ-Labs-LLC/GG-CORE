# shellcheck shell=bash
# Shared helpers for the GG-CORE offline packaging scripts. Sourced, never
# executed. Nothing here downloads, resolves hosts or opens a socket.
#
# Package contract (gg-core-offline-package/v1):
#   <root>/SHA256SUMS            "<64 lowercase hex>  <relative path>" per
#                                file, LF, sorted (C locale); lists every
#                                regular file except itself.
#   <root>/gg-core-package.json  manifest; its "files" array lists every
#                                file except the manifest and SHA256SUMS.
# No symlinks, devices or FIFOs; paths use [A-Za-z0-9._-] segments only.

PKG_SCHEMA="gg-core-offline-package/v1"
PKG_MANIFEST="gg-core-package.json"
PKG_SUMS="SHA256SUMS"
VERSION_RE='^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
HEX64_RE='^[0-9a-f]{64}$'
RELPATH_RE='^[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)*$'
SAFE_ABS_RE='^/[A-Za-z0-9._/-]*$'

die() { echo "error: $*" >&2; exit 1; }
note() { echo "$*" >&2; }

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum -- "$1" | cut -d' ' -f1
  else
    shasum -a 256 -- "$1" | cut -d' ' -f1
  fi
}

valid_version() { [[ "$1" =~ $VERSION_RE ]]; }

# Relative path made only of safe segments, never "." or "..".
valid_relpath() {
  [[ "$1" =~ $RELPATH_RE ]] || return 1
  case "/$1/" in */../* | */./*) return 1 ;; esac
  return 0
}

# Absolute path safe to embed in a rendered unit file (no spaces, quotes,
# "|" or newlines) and free of "." / ".." segments.
valid_abs_path() {
  [[ "$1" =~ $SAFE_ABS_RE ]] || return 1
  case "$1/" in */../* | */./*) return 1 ;; esac
  return 0
}

# "<os>-<arch>" in the same spelling as `gg-core-cli version --json`.
host_target() {
  local os arch
  case "$(uname -s)" in
    Linux*) os=linux ;;
    Darwin*) os=macos ;;
    *) os=windows ;;
  esac
  arch="$(uname -m)"
  case "$arch" in
    amd64) arch=x86_64 ;;
    arm64) arch=aarch64 ;;
  esac
  echo "${os}-${arch}"
}

# One top-level string field of a manifest written by the package builders
# (fixed two-space layout). Fails unless exactly one match exists.
json_str_field() {
  local value count
  value="$(sed -n "s/^  \"$1\": \"\\([^\"]*\\)\",\\{0,1\\}\$/\\1/p" "$2")"
  count="$(printf '%s' "$value" | grep -c '^' || true)"
  [ "$count" = 1 ] || return 1
  printf '%s' "$value"
}

# "path digest size" for each manifest file entry.
manifest_entries() {
  sed -n 's/^    {"path": "\([^"]*\)", "sha256": "\([0-9a-f]*\)", "size": \([0-9]*\)},\{0,1\}$/\1 \2 \3/p' "$1"
}

check_sums() {
  local dir="$1" line digest path count=0
  while IFS= read -r line || [ -n "$line" ]; do
    digest="${line%%  *}"
    path="${line#*  }"
    if ! [[ "$digest" =~ $HEX64_RE ]] || ! valid_relpath "$path"; then
      note "malformed $PKG_SUMS line"; return 1
    fi
    [ "$path" != "$PKG_SUMS" ] || { note "$PKG_SUMS lists itself"; return 1; }
    [ -f "$dir/$path" ] || { note "listed file missing: $path"; return 1; }
    [ "$(sha256_of "$dir/$path")" = "$digest" ] || { note "digest mismatch: $path"; return 1; }
    count=$((count + 1))
  done <"$dir/$PKG_SUMS"
  [ "$count" -gt 0 ] || { note "$PKG_SUMS is empty"; return 1; }
}

# Every regular file must be listed exactly once (SHA256SUMS itself aside).
check_unlisted() {
  local dir="$1" listed actual
  listed="$({ cut -c67- "$dir/$PKG_SUMS"; echo "$PKG_SUMS"; } | LC_ALL=C sort)"
  actual="$(cd "$dir" && find . -type f | sed 's|^\./||' | LC_ALL=C sort)"
  if [ "$listed" != "$actual" ]; then
    note "package files differ from $PKG_SUMS (unlisted, missing or duplicate entries)"
    return 1
  fi
}

check_manifest_sizes() {
  local dir="$1" path digest size
  while read -r path digest size; do
    [ "$(wc -c <"$dir/$path" | tr -d ' ')" = "$size" ] || { note "size mismatch: $path"; return 1; }
  done < <(manifest_entries "$dir/$PKG_MANIFEST")
}

check_manifest() {
  local dir="$1" m="$1/$PKG_MANIFEST" schema version entries sums declared
  schema="$(json_str_field schema "$m")" || { note "manifest schema missing"; return 1; }
  [ "$schema" = "$PKG_SCHEMA" ] || { note "unsupported manifest schema: $schema"; return 1; }
  version="$(json_str_field version "$m")" || { note "manifest version missing"; return 1; }
  valid_version "$version" || { note "manifest version invalid: $version"; return 1; }
  json_str_field target "$m" >/dev/null || { note "manifest target missing"; return 1; }
  entries="$(manifest_entries "$m" | awk '{print $2"  "$1}' | LC_ALL=C sort)"
  declared="$(grep -c '"path": ' "$m" || true)"
  [ "$(printf '%s' "$entries" | grep -c '^' || true)" = "$declared" ] || { note "malformed manifest file entry"; return 1; }
  sums="$(awk -v m="$PKG_MANIFEST" 'substr($0, 67) != m' "$dir/$PKG_SUMS" | LC_ALL=C sort)"
  if [ -z "$entries" ] || [ "$entries" != "$sums" ]; then
    note "manifest file digests disagree with $PKG_SUMS"; return 1
  fi
  check_manifest_sizes "$dir"
}

# Verify a package or installed version directory. Optional second argument
# pins the manifest's SHA-256 (obtained from a trusted channel).
verify_package_dir() {
  local dir="$1" pin="${2:-}"
  if [ ! -d "$dir" ] || [ -L "$dir" ]; then note "not a real directory: $dir"; return 1; fi
  if [ ! -f "$dir/$PKG_SUMS" ] || [ ! -f "$dir/$PKG_MANIFEST" ]; then
    note "package lacks $PKG_SUMS or $PKG_MANIFEST: $dir"; return 1
  fi
  if [ -n "$(find "$dir" ! -type f ! -type d -print -quit)" ]; then
    note "package contains a symlink or special file: $dir"; return 1
  fi
  check_sums "$dir" && check_unlisted "$dir" && check_manifest "$dir" || return 1
  if [ -n "$pin" ] && [ "$(sha256_of "$dir/$PKG_MANIFEST")" != "$pin" ]; then
    note "manifest digest does not match the pinned value"; return 1
  fi
}

# Atomically point <root>/<name> at <target> (a sibling version directory):
# create a temporary symlink, then rename(2) it over the old one.
swap_link() {
  local root="$1" name="$2" target="$3" tmp="$1/.$2.tmp.$$"
  rm -f -- "$tmp"
  ln -s -- "$target" "$tmp" || return 1
  mv -T -- "$tmp" "$root/$name"
}

# Version a pointer symlink names, or empty when absent/invalid.
read_pointer() {
  local value
  [ -L "$1" ] || return 0
  value="$(readlink -- "$1")"
  valid_version "$value" && printf '%s' "$value"
  return 0
}

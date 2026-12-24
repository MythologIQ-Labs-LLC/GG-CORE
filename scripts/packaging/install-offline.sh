#!/usr/bin/env bash
# Install a verified GG-CORE offline package (Linux) into
# <prefix>/gg-core/<version>/ and atomically repoint <prefix>/gg-core/current.
# Never downloads anything and never starts a service unless --start is given.
#
# Usage:
#   install-offline.sh --package DIR|ARCHIVE.tar.gz [--prefix /opt]
#       [--data-dir /var/lib/gg-core] [--config-dir /etc/gg-core]
#       [--user gg-core] [--manifest-sha256 HEX] [--system-unit] [--start]
#       [--no-exec-check]
#
# --manifest-sha256  pin the package manifest digest obtained from a trusted
#                    channel (recommended: the package SHA256SUMS only
#                    detects corruption, not a substituted package).
# --system-unit      copy the rendered unit to /etc/systemd/system (root).
# --start            (re)start gg-core.service; requires --system-unit.
# --no-exec-check    do not run the installed binary's `version --json`
#                    (cross-host staging); identity then rests on digests.
set -euo pipefail
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=lib/pkg-common.sh
. "$SCRIPT_DIR/lib/pkg-common.sh"

PKG="" PREFIX="/opt" DATA="/var/lib/gg-core" CONF="/etc/gg-core" SVC_USER="gg-core"
PIN="" SYSTEM_UNIT=0 START=0 EXEC_CHECK=1 WORK=""

parse_args() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --package) PKG="${2:?}"; shift 2 ;;
      --prefix) PREFIX="${2:?}"; shift 2 ;;
      --data-dir) DATA="${2:?}"; shift 2 ;;
      --config-dir) CONF="${2:?}"; shift 2 ;;
      --user) SVC_USER="${2:?}"; shift 2 ;;
      --manifest-sha256) PIN="${2:?}"; shift 2 ;;
      --system-unit) SYSTEM_UNIT=1; shift ;;
      --start) START=1; shift ;;
      --no-exec-check) EXEC_CHECK=0; shift ;;
      *) die "unknown argument: $1" ;;
    esac
  done
}

validate_args() {
  [ -n "$PKG" ] || die "--package is required"
  local p
  for p in "$PREFIX" "$DATA" "$CONF"; do valid_abs_path "$p" || die "unsafe or relative path: $p"; done
  [[ "$SVC_USER" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || die "invalid --user name"
  [ -z "$PIN" ] || [[ "$PIN" =~ $HEX64_RE ]] || die "--manifest-sha256 must be 64 lowercase hex"
  [ "$START" = 0 ] || [ "$SYSTEM_UNIT" = 1 ] || die "--start requires --system-unit"
  if [ "$SYSTEM_UNIT" = 1 ] && [ "$(id -u)" != 0 ]; then die "--system-unit requires root"; fi
}

cleanup() { [ -z "$WORK" ] || rm -rf -- "$WORK"; }

# Extract an archive privately, refusing absolute/parent paths or >1 root.
open_package() {
  if [ -d "$PKG" ]; then PKG_DIR="$(cd -- "$PKG" && pwd -P)"; return 0; fi
  [ -f "$PKG" ] || die "package not found: $PKG"
  WORK="$(mktemp -d)"
  # List first, then match: `tar | grep -q` under pipefail reports tar's
  # SIGPIPE when grep stops early, and an unsafe path would read as safe.
  local listing
  listing="$(tar -P -tzf "$PKG")" || die "archive cannot be listed"
  if grep -Eq '(^/|(^|/)\.\.(/|$))' <<<"$listing"; then die "archive contains unsafe paths"; fi
  tar --no-same-owner -C "$WORK" -xzf "$PKG" || die "archive extraction failed"
  local roots
  roots="$(find "$WORK" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')"
  [ "$roots" = 1 ] || die "archive must contain exactly one package directory"
  PKG_DIR="$(find "$WORK" -mindepth 1 -maxdepth 1)"
}

verify_source() {
  verify_package_dir "$PKG_DIR" "$PIN" || die "package verification failed; nothing installed"
  VERSION="$(json_str_field version "$PKG_DIR/$PKG_MANIFEST")"
  local target
  target="$(json_str_field target "$PKG_DIR/$PKG_MANIFEST")"
  [ "$target" = "$(host_target)" ] || die "package target $target does not match this host ($(host_target))"
  [ -f "$PKG_DIR/gg-core-cli" ] || die "package has no gg-core-cli"
}

# Copy into a temporary sibling, verify the copy, then rename into place.
# The service user must be able to read and run it, whatever the operator's
# umask (077 is common on hardened hosts) or the package directory's modes.
place_version() {
  umask 022
  ROOT="$PREFIX/gg-core"
  DEST="$ROOT/$VERSION"
  mkdir -p -- "$ROOT"
  if [ -e "$DEST" ]; then
    cmp -s -- "$DEST/$PKG_MANIFEST" "$PKG_DIR/$PKG_MANIFEST" || die "$DEST exists with different content; refusing to overwrite"
    verify_package_dir "$DEST" || die "installed $VERSION is corrupt; remove it after inspection"
    note "version $VERSION already installed and verified"
    return 0
  fi
  local incoming="$ROOT/.incoming.$VERSION.$$"
  cp -R -- "$PKG_DIR" "$incoming"
  chmod -R u=rwX,go=rX -- "$incoming"
  verify_package_dir "$incoming" "$PIN" || { rm -rf -- "$incoming"; die "copied package failed verification"; }
  mv -T -- "$incoming" "$DEST"
}

exec_check() {
  [ "$EXEC_CHECK" = 1 ] || { note "skipping binary execution check (--no-exec-check)"; return 0; }
  local doc commit
  doc="$("$DEST/gg-core-cli" version --json)" || die "installed binary failed to run"
  commit="$(json_str_field commit "$DEST/$PKG_MANIFEST")"
  [[ "$doc" == *"\"version\":\"$VERSION\""* ]] || die "installed binary reports a different version"
  [[ "$doc" == *"\"commit\":\"$commit\""* ]] || die "installed binary reports a different commit"
}

# Base path layout. state/ must be owned by the daemon user with no group or
# other write access (the switch journal refuses anything else).
prepare_data_dir() {
  local owner
  umask 077
  mkdir -p -- "$DATA/models" "$DATA/tokenizers" "$DATA/state"
  chmod 0700 "$DATA/state"
  if [ "$(id -u)" = 0 ]; then
    id -u "$SVC_USER" >/dev/null 2>&1 || die "service user $SVC_USER does not exist (create it first)"
    chown root:"$SVC_USER" "$DATA" "$DATA/models" "$DATA/tokenizers"
    chmod 0750 "$DATA" "$DATA/models" "$DATA/tokenizers"
    chown "$SVC_USER":"$SVC_USER" "$DATA/state"
    owner="$SVC_USER"
  else
    chmod 0700 "$DATA"
    owner="$(id -un)"
  fi
  note "data dir $DATA prepared; state/ is 0700 owned by $owner"
}

render() { # template output
  sed -e "s|@INSTALL_ROOT@|$ROOT|g" -e "s|@DATA_DIR@|$DATA|g" -e "s|@USER@|$SVC_USER|g" \
    -e "s|@GROUP@|$SVC_USER|g" -e "s|@ENV_FILE@|$CONF/gg-core.env|g" "$1" >"$2"
}

write_config() {
  mkdir -p -- "$CONF" "$ROOT/service"
  render "$DEST/templates/gg-core.service.in" "$ROOT/service/gg-core.service"
  chmod 0644 "$ROOT/service/gg-core.service"
  if [ -e "$CONF/gg-core.env" ]; then note "keeping existing $CONF/gg-core.env"; return 0; fi
  (umask 077 && render "$DEST/templates/gg-core.env.in" "$CONF/gg-core.env")
  if [ "$(id -u)" = 0 ]; then chown root:"$SVC_USER" "$CONF/gg-core.env" && chmod 0640 "$CONF/gg-core.env"; fi
  note "created $CONF/gg-core.env without a token; set CORE_AUTH_TOKEN before starting"
}

install_unit() {
  [ "$SYSTEM_UNIT" = 1 ] || { note "unit rendered at $ROOT/service/gg-core.service (not installed)"; return 0; }
  install -m 0644 -- "$ROOT/service/gg-core.service" /etc/systemd/system/gg-core.service
  systemctl daemon-reload
}

switch_current() {
  local old
  old="$(read_pointer "$ROOT/current")"
  if [ "$old" = "$VERSION" ]; then note "current already $VERSION"; return 0; fi
  swap_link "$ROOT" current "$VERSION" || die "could not switch current to $VERSION"
  [ -z "$old" ] || swap_link "$ROOT" previous "$old" || die "could not record previous=$old"
  note "current -> $VERSION${old:+ (previous -> $old)}"
}

main() {
  parse_args "$@"
  validate_args
  trap cleanup EXIT
  open_package
  verify_source
  place_version
  exec_check
  prepare_data_dir
  write_config
  install_unit
  switch_current
  if [ "$START" = 1 ]; then
    grep -q '^CORE_AUTH_TOKEN=.' "$CONF/gg-core.env" || die "refusing --start: CORE_AUTH_TOKEN is not set in $CONF/gg-core.env"
    systemctl restart gg-core.service
    note "gg-core.service (re)started; enable it at boot with: systemctl enable gg-core.service"
  fi
  echo "installed GG-CORE $VERSION at $DEST"
}

main "$@"

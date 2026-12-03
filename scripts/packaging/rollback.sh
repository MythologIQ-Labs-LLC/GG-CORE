#!/usr/bin/env bash
# Roll GG-CORE back to an earlier installed, verified version (Linux).
#
# Usage:
#   rollback.sh [--prefix /opt] [--to VERSION] [--restart]
#
# Without --to, the target is <prefix>/gg-core/previous. The target's
# SHA256SUMS and manifest are re-verified before anything changes; a
# missing, corrupt or wrong-platform target is refused and `current` is left
# untouched. The data directory (models/, tokenizers/, state/) is never read
# or modified: the switch journal stays exactly as the daemon left it.
# --restart runs `systemctl restart gg-core.service` after the switch;
# otherwise the running daemon keeps its old binary until restarted.
set -euo pipefail
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=lib/pkg-common.sh
. "$SCRIPT_DIR/lib/pkg-common.sh"

PREFIX="/opt" TO="" RESTART=0

parse_args() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --prefix) PREFIX="${2:?}"; shift 2 ;;
      --to) TO="${2:?}"; shift 2 ;;
      --restart) RESTART=1; shift ;;
      *) die "unknown argument: $1" ;;
    esac
  done
  valid_abs_path "$PREFIX" || die "unsafe or relative --prefix: $PREFIX"
}

choose_target() {
  CURRENT="$(read_pointer "$ROOT/current")"
  [ -n "$CURRENT" ] || die "no valid current version under $ROOT"
  TARGET="${TO:-$(read_pointer "$ROOT/previous")}"
  [ -n "$TARGET" ] || die "no rollback target: pass --to VERSION (no previous version recorded)"
  valid_version "$TARGET" || die "invalid target version: $TARGET"
  [ "$TARGET" != "$CURRENT" ] || die "target $TARGET is already current"
  [ -d "$ROOT/$TARGET" ] || die "target version $TARGET is not installed under $ROOT"
}

verify_target() {
  local dir="$ROOT/$TARGET" target
  verify_package_dir "$dir" || die "target $TARGET failed verification; current stays $CURRENT"
  [ "$(json_str_field version "$dir/$PKG_MANIFEST")" = "$TARGET" ] ||
    die "target directory $TARGET holds a different version; refused"
  target="$(json_str_field target "$dir/$PKG_MANIFEST")"
  [ "$target" = "$(host_target)" ] || die "target $TARGET is for $target, not this host"
  [ -f "$dir/gg-core-cli" ] || die "target $TARGET has no gg-core-cli"
}

main() {
  parse_args "$@"
  ROOT="$PREFIX/gg-core"
  choose_target
  verify_target
  swap_link "$ROOT" current "$TARGET" || die "could not switch current; it still names $CURRENT"
  swap_link "$ROOT" previous "$CURRENT" || die "current is $TARGET but previous could not be recorded"
  echo "rolled back: current -> $TARGET (previous -> $CURRENT); state directory untouched"
  if [ "$RESTART" = 1 ]; then
    systemctl restart gg-core.service
    echo "gg-core.service restarted"
  else
    echo "restart the daemon (or its supervising host) to run $TARGET"
  fi
}

main "$@"

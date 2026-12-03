#!/usr/bin/env bash
# Operator recovery for a stopped GG-CORE daemon (Linux).
#
# Usage:
#   recover-state.sh [--prefix /opt] [--data-dir /var/lib/gg-core]
#       [--user gg-core] [--service gg-core.service]
#       [--verify-models] [--archive-journal --confirm]
#
# Always: reports the state/ directory owner and mode the switch journal
# requires (a real directory, owned by the daemon user, no group/other write).
# --verify-models  read-only: refuses symlinks under models/ and tokenizers/
#                  and checks every model with a sibling <file>.manifest.json
#                  (or legacy manifest.json) against its sha256/size_bytes.
# --archive-journal --confirm
#                  runs `gg-core-cli models switch-journal-archive --confirm`
#                  from the data directory as the daemon user. The daemon must
#                  be stopped (the CLI also refuses while it holds the lock).
#                  History is renamed beside the journal, never deleted; this
#                  is a replay boundary for switch operation IDs.
set -euo pipefail
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=lib/pkg-common.sh
. "$SCRIPT_DIR/lib/pkg-common.sh"

PREFIX="/opt" DATA="/var/lib/gg-core" SVC_USER="gg-core" SERVICE="gg-core.service"
VERIFY=0 ARCHIVE=0 CONFIRM=0 FAILURES=0

parse_args() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --prefix) PREFIX="${2:?}"; shift 2 ;;
      --data-dir) DATA="${2:?}"; shift 2 ;;
      --user) SVC_USER="${2:?}"; shift 2 ;;
      --service) SERVICE="${2:?}"; shift 2 ;;
      --verify-models) VERIFY=1; shift ;;
      --archive-journal) ARCHIVE=1; shift ;;
      --confirm) CONFIRM=1; shift ;;
      *) die "unknown argument: $1" ;;
    esac
  done
  valid_abs_path "$PREFIX" && valid_abs_path "$DATA" || die "paths must be absolute and safe"
  [ "$ARCHIVE" = 0 ] || [ "$CONFIRM" = 1 ] || die "--archive-journal requires --confirm (replay boundary)"
}

report_state_dir() {
  local state="$DATA/state" mode owner
  if [ ! -e "$state" ]; then echo "state: absent (the daemon creates it 0700 on start)"; return 0; fi
  if [ -L "$state" ] || [ ! -d "$state" ]; then
    echo "state: NOT a real directory: $state"; FAILURES=$((FAILURES + 1)); return 0
  fi
  mode="$(stat -c '%a' -- "$state")"
  owner="$(stat -c '%U' -- "$state")"
  echo "state: $state mode=$mode owner=$owner"
  if (( 8#$mode & 8#022 )); then
    echo "state: FAIL group/other-writable; fix with: chmod 0700 $state"; FAILURES=$((FAILURES + 1))
  fi
  if [ "$(id -u)" = 0 ] && [ "$owner" != "$SVC_USER" ]; then
    echo "state: FAIL owner is not $SVC_USER; fix with: chown $SVC_USER:$SVC_USER $state"
    FAILURES=$((FAILURES + 1))
  fi
}

# Exactly one "key": value in a model manifest, or empty.
manifest_value() { # key file pattern
  local values
  values="$(grep -o "\"$1\"[[:space:]]*:[[:space:]]*$3" "$2" | sed 's/.*:[[:space:]]*//; s/"//g' || true)"
  [ "$(printf '%s' "$values" | grep -c '^' || true)" = 1 ] && printf '%s' "$values" | tr 'A-F' 'a-f'
  return 0
}

model_manifest() {
  if [ -f "$1.manifest.json" ]; then echo "$1.manifest.json"; return 0; fi
  [ ! -f "$(dirname -- "$1")/manifest.json" ] || echo "$(dirname -- "$1")/manifest.json"
}

check_model() {
  local file="$1" manifest want size
  manifest="$(model_manifest "$file")"
  if [ -z "$manifest" ]; then echo "model: UNVERIFIED (no manifest) $file"; return 0; fi
  want="$(manifest_value sha256 "$manifest" '"[0-9a-fA-F]\{64\}"')"
  size="$(manifest_value size_bytes "$manifest" '[0-9]\{1,\}')"
  if [ -z "$want" ] || [ -z "$size" ]; then
    echo "model: FAIL unparseable manifest $manifest"; FAILURES=$((FAILURES + 1)); return 0
  fi
  if [ "$(sha256_of "$file")" != "$want" ] || [ "$(wc -c <"$file" | tr -d ' ')" != "$size" ]; then
    echo "model: FAIL digest/size mismatch $file"; FAILURES=$((FAILURES + 1)); return 0
  fi
  echo "model: OK $file"
}

verify_models() {
  local dir file
  for dir in "$DATA/models" "$DATA/tokenizers"; do
    [ -d "$dir" ] || { echo "models: missing directory $dir"; continue; }
    while IFS= read -r file; do
      echo "models: FAIL symlink or special file (the loader refuses it): $file"
      FAILURES=$((FAILURES + 1))
    done < <(find "$dir" ! -type f ! -type d)
  done
  while IFS= read -r file; do
    check_model "$file"
  done < <(find "$DATA/models" -type f ! -name '*.json' 2>/dev/null | LC_ALL=C sort)
}

daemon_stopped() {
  command -v systemctl >/dev/null 2>&1 || return 0
  if systemctl is-active --quiet "$SERVICE"; then
    die "$SERVICE is active; stop it (systemctl stop $SERVICE) before archiving"
  fi
}

archive_journal() {
  local cli="$PREFIX/gg-core/current/gg-core-cli"
  [ -x "$cli" ] || die "no installed gg-core-cli at $cli"
  daemon_stopped
  cd -- "$DATA"
  if [ "$(id -u)" = 0 ] && [ "$SVC_USER" != root ]; then
    # The journal checks that state/ is owned by the calling euid.
    runuser -u "$SVC_USER" -- "$cli" models switch-journal-archive --confirm
  else
    "$cli" models switch-journal-archive --confirm
  fi
}

main() {
  parse_args "$@"
  [ -d "$DATA" ] || die "data directory not found: $DATA"
  report_state_dir
  [ "$VERIFY" = 0 ] || verify_models
  [ "$ARCHIVE" = 0 ] || archive_journal || FAILURES=$((FAILURES + 1))
  if [ "$FAILURES" -gt 0 ]; then
    echo "recover-state: $FAILURES problem(s) found"
    exit 1
  fi
  echo "recover-state: no problems found"
}

main "$@"

#!/usr/bin/env bash
# Assemble a versioned, offline GG-CORE package from an already-built release
# directory (Linux). Never downloads, builds or signs anything.
#
# Usage:
#   scripts/packaging/build-release-package.sh --release-dir DIR --out DIR
#       [--label dev|release] [--version-json FILE] [--header FILE]
#       [--source-date-epoch N]
#
# --release-dir  holds gg-core-cli (required), libgg_core.so and gg_core.h
#                (optional; --header overrides the header location).
# --version-json file with `gg-core-cli version --json` output; by default
#                the packaged binary itself is run once to obtain it.
# --label        "release" additionally requires the gguf feature and a real
#                full 40-character commit hash. Default: dev.
# Output: <out>/gg-core-v<ver>-<target>-offline/ plus a deterministic
# .tar.gz (GNU tar, sorted names, fixed mtime/owner, gzip -n) and .sha256.
set -euo pipefail
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/../.." && pwd -P)"
# shellcheck source=lib/pkg-common.sh
. "$SCRIPT_DIR/lib/pkg-common.sh"

REL="" OUT="" LABEL="dev" VJSON="" HEADER="" SDE="${SOURCE_DATE_EPOCH:-0}"
DOCS=(
  "docs/RELEASE_SUPPORT_AND_MAINTENANCE.md:docs/RELEASE_SUPPORT_AND_MAINTENANCE.md"
  "docs/operations/OFFLINE_INSTALL_AND_ROLLBACK.md:docs/OFFLINE_INSTALL_AND_ROLLBACK.md"
  "SECURITY.md:docs/SECURITY.md"
  "CHANGELOG.md:docs/CHANGELOG.md"
)
TOOLS=(install-offline.sh rollback.sh recover-state.sh lib/pkg-common.sh)

parse_args() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --release-dir) REL="${2:?}"; shift 2 ;;
      --out) OUT="${2:?}"; shift 2 ;;
      --label) LABEL="${2:?}"; shift 2 ;;
      --version-json) VJSON="${2:?}"; shift 2 ;;
      --header) HEADER="${2:?}"; shift 2 ;;
      --source-date-epoch) SDE="${2:?}"; shift 2 ;;
      *) die "unknown argument: $1" ;;
    esac
  done
  [ -n "$REL" ] && [ -n "$OUT" ] || die "--release-dir and --out are required"
  [ -f "$REL/gg-core-cli" ] || die "gg-core-cli missing from $REL"
  [[ "$SDE" =~ ^[0-9]+$ ]] || die "--source-date-epoch must be a non-negative integer"
  case "$LABEL" in dev | release) ;; *) die "--label must be dev or release" ;; esac
}

json_get() { sed -n "s/.*\"$1\":\"\\([^\"]*\\)\".*/\\1/p" <<<"$2"; }

read_identity() {
  local doc
  if [ -n "$VJSON" ]; then doc="$(cat -- "$VJSON")"; else doc="$("$REL/gg-core-cli" version --json)"; fi
  doc="$(printf '%s' "$doc" | tr -d '\r\n')"
  [ "$(json_get name "$doc")" = "GG-CORE" ] || die "version JSON is not a GG-CORE document"
  VERSION="$(json_get version "$doc")"
  COMMIT="$(json_get commit "$doc")"
  TARGET="$(json_get target "$doc")"
  FEATURES="$(sed -n 's/.*"features":\[\([^]]*\)\].*/\1/p' <<<"$doc")"
  valid_version "$VERSION" || die "invalid version in version JSON: $VERSION"
  [[ "$TARGET" =~ ^linux-[a-z0-9_]+$ ]] || die "this builder packages linux targets only (got: $TARGET)"
  [[ "$FEATURES" =~ ^(\"[a-z0-9-]+\")?(,\"[a-z0-9-]+\")*$ ]] || die "malformed features list"
}

check_release_label() {
  [ "$LABEL" = release ] || return 0
  [[ "$FEATURES" == *'"gguf"'* ]] || die "release package refused: binary lacks the gguf feature"
  [[ "$COMMIT" =~ ^[0-9a-f]{40}$ ]] || die "release package refused: commit must be a full 40-character lowercase Git hash ($COMMIT)"
}

copy_file() { # src dest-rel mode
  [ -f "$1" ] || die "required file missing: $1"
  mkdir -p -- "$STAGE/$(dirname -- "$2")"
  cp -- "$1" "$STAGE/$2"
  chmod "$3" "$STAGE/$2"
}

stage_files() {
  local entry tool header="${HEADER:-$REL/gg_core.h}"
  copy_file "$REL/gg-core-cli" gg-core-cli 0755
  [ ! -f "$REL/libgg_core.so" ] || copy_file "$REL/libgg_core.so" libgg_core.so 0644
  [ ! -f "$header" ] || copy_file "$header" gg_core.h 0644
  copy_file "$REPO_ROOT/LICENSE" LICENSE 0644
  copy_file "$REPO_ROOT/README.md" README.md 0644
  if [[ "$FEATURES" == *'"gguf"'* || -f "$REPO_ROOT/NOTICE" ]]; then
    copy_file "$REPO_ROOT/NOTICE" NOTICE 0644
  fi
  for entry in "${DOCS[@]}"; do copy_file "$REPO_ROOT/${entry%%:*}" "${entry#*:}" 0644; done
  for tool in "${TOOLS[@]}"; do copy_file "$SCRIPT_DIR/$tool" "tools/$tool" 0755; done
  copy_file "$SCRIPT_DIR/templates/gg-core.service.in" templates/gg-core.service.in 0644
  copy_file "$SCRIPT_DIR/templates/gg-core.env.in" templates/gg-core.env.in 0644
}

sorted_files() { (cd "$STAGE" && find . -type f | sed 's|^\./||' | LC_ALL=C sort); }

write_manifest() {
  local path first=1 features_json
  features_json="[${FEATURES}]"
  {
    printf '{\n  "schema": "%s",\n  "name": "GG-CORE",\n' "$PKG_SCHEMA"
    printf '  "version": "%s",\n  "commit": "%s",\n  "target": "%s",\n' "$VERSION" "$COMMIT" "$TARGET"
    printf '  "features": %s,\n  "label": "%s",\n' "$features_json" "$LABEL"
    printf '  "authenticode": "not-applicable",\n  "source_date_epoch": %s,\n  "files": [' "$SDE"
    while IFS= read -r path; do
      valid_relpath "$path" || die "unsafe staged path: $path"
      [ "$first" = 1 ] && printf '\n' || printf ',\n'
      first=0
      printf '    {"path": "%s", "sha256": "%s", "size": %s}' \
        "$path" "$(sha256_of "$STAGE/$path")" "$(wc -c <"$STAGE/$path" | tr -d ' ')"
    done < <(sorted_files)
    printf '\n  ]\n}\n'
  } >"$OUT/.manifest.$$"
  mv -- "$OUT/.manifest.$$" "$STAGE/$PKG_MANIFEST"
}

write_sums() {
  local path
  while IFS= read -r path; do
    printf '%s  %s\n' "$(sha256_of "$STAGE/$path")" "$path"
  done < <(sorted_files) >"$OUT/.sums.$$"
  mv -- "$OUT/.sums.$$" "$STAGE/$PKG_SUMS"
}

write_archive() {
  local name archive
  name="$(basename -- "$STAGE")"
  archive="$OUT/$name.tar.gz"
  tar --version 2>/dev/null | grep -q 'GNU tar' || die "GNU tar is required for a deterministic archive"
  find "$STAGE" -exec touch -h -d "@$SDE" {} +
  tar --sort=name --mtime="@$SDE" --owner=0 --group=0 --numeric-owner \
    --format=gnu -C "$OUT" -cf - "$name" | gzip -n -9 >"$archive.tmp"
  mv -- "$archive.tmp" "$archive"
  (cd "$OUT" && sha256sum -- "$name.tar.gz" >"$name.tar.gz.sha256")
}

main() {
  parse_args "$@"
  read_identity
  check_release_label
  mkdir -p -- "$OUT"
  OUT="$(cd -- "$OUT" && pwd -P)"
  STAGE="$OUT/gg-core-v${VERSION}-${TARGET}-offline"
  [ ! -e "$STAGE" ] || die "refusing to overwrite existing package: $STAGE"
  umask 022
  mkdir -- "$STAGE"
  stage_files
  write_manifest
  write_sums
  verify_package_dir "$STAGE" || die "self-verification of the staged package failed"
  write_archive
  echo "package: $STAGE"
  echo "archive: $STAGE.tar.gz"
  echo "manifest sha256: $(sha256_of "$STAGE/$PKG_MANIFEST")"
}

main "$@"

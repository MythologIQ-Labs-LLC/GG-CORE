#!/usr/bin/env bash
# GG-CORE release-package acceptance: install the packaged archive and run a
# real GGUF model through the shipped daemon + CLI with the platform's
# DEFAULT sandbox. Runs on Linux, macOS and Windows (git-bash).
#
# Usage: scripts/rc-acceptance.sh <gg-core-<ver>-<platform>.tar.gz> <base-dir>
#   <base-dir> must contain models/qwen2.5-0.5b-instruct-q4_k_m.gguf
#   (Qwen2.5-0.5B-Instruct, Q4_K_M, Apache-2.0; see MODEL_SHA256 in release.yml).
# Exit status is non-zero if any check fails. Prints PASS/FAIL/SKIP lines.
set -u
if [ "$#" -ne 2 ]; then
  echo "usage: $0 <gg-core-archive.tar.gz> <model-base-dir>" >&2
  exit 2
fi
# Helper programs belong to this repository, not to the separately supplied
# model fixture directory. Resolve their absolute locations before cd "$BASE"
# so the documented relative invocation also works from another directory.
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)" || exit 1
INSPECT="$SCRIPT_DIR/qualification/daemon_json_contract.py"
IPC_PROBE="$SCRIPT_DIR/rc-ipc-control-acceptance.py"
ARCHIVE="$1"; BASE="$2"
MODEL_REL="models/qwen2.5-0.5b-instruct-q4_k_m.gguf"
pass=0; fail=0
ok()   { echo "PASS: $*"; pass=$((pass+1)); }
bad()  { echo "FAIL: $*"; fail=$((fail+1)); }
skip() { echo "SKIP: $*"; }

case "$(uname -s)" in
  Linux*)  OS=linux ;;
  Darwin*) OS=macos ;;
  *)       OS=windows ;;
esac
# Never proceed to daemon acceptance if the package cannot be extracted.
# The release builder emits exactly one top-level stage directory. Treat
# missing or additional roots as malformed packaging, not a partial PASS.
if ! WORK="$(mktemp -d)"; then
  echo "FAIL: unable to create private package staging directory" >&2
  exit 1
fi
# Read the local file through stdin. GNU tar treats Windows drive letters
# in its archive argument as remote hosts, even when the path is quoted.
if ! tar -C "$WORK" -xzf - < "$ARCHIVE"; then
  echo "FAIL: package archive extraction failed" >&2
  rm -rf -- "$WORK"
  exit 1
fi
shopt -s nullglob dotglob
STAGE_ROOTS=("$WORK"/*)
shopt -u nullglob dotglob
if [ "${#STAGE_ROOTS[@]}" -ne 1 ] || [ ! -d "${STAGE_ROOTS[0]}" ] || [ -L "${STAGE_ROOTS[0]}" ]; then
  echo "FAIL: expected exactly one real package root directory" >&2
  rm -rf -- "$WORK"
  exit 1
fi
STAGE="${STAGE_ROOTS[0]}"
if [ "$OS" = windows ]; then BIN="$STAGE/gg-core-cli.exe"; LIB="$STAGE/gg_core.dll"; else BIN="$STAGE/gg-core-cli"; LIB="$STAGE/libgg_core.$([ "$OS" = macos ] && echo dylib || echo so)"; fi

echo "== package contents =="
[ -x "$BIN" ] && ok "executable present: $(basename "$BIN")" || bad "executable missing"
[ -f "$LIB" ] && ok "native library present: $(basename "$LIB")" || bad "native library missing"
[ -f "$STAGE/gg_core.h" ] && ok "C header present" || bad "C header missing"
VER="$("$BIN" version)"; echo "  version: $VER"
[[ "$VER" == GG-CORE\ * ]] && ok "version command" || bad "version output: $VER"

# Portable timeout (macOS has no coreutils `timeout`).
# The watcher is detached from stdout/stderr: inside a $(...) capture its
# `sleep` would otherwise hold the pipe open until the deadline expires.
with_timeout() {
  local secs="$1"; shift
  "$@" & local p=$!
  ( sleep "$secs"; kill "$p" 2>/dev/null ) >/dev/null 2>&1 & local w=$!
  wait "$p" 2>/dev/null; local rc=$?
  kill "$w" 2>/dev/null; return $rc
}

export CORE_AUTH_TOKEN="rc-accept-$RANDOM$RANDOM"
# Exercise an actual >2048-token Alden-class prompt in the supported
# 4096-token context. This was previously parsed but ignored on model load.
export GG_CORE_N_CTX=4096
export GG_CORE_MAX_CONTEXT=4096
export GG_CORE_MAX_CONTEXT_TOKENS=4096
unset GG_CORE_SANDBOX
if [ "$OS" = windows ]; then export GG_CORE_SOCKET_PATH="\\\\.\\pipe\\gg-core-rc-$RANDOM"; else export GG_CORE_SOCKET_PATH="$WORK/gg.sock"; fi
LOG="$WORK/daemon.log"
cd "$BASE" || exit 1
echo "== daemon (default sandbox) =="
"$BIN" serve --model "$MODEL_REL" --model-id qwen > "$LOG" 2>&1 &
SERVE_PID=$!
for i in $(seq 1 90); do grep -q "IPC server listening" "$LOG" 2>/dev/null && break; kill -0 "$SERVE_PID" 2>/dev/null || break; sleep 1; done
if ! kill -0 "$SERVE_PID" 2>/dev/null; then bad "daemon died at startup"; cat "$LOG"; exit 1; fi
ok "daemon started in ${i}s"
grep -E "Sandbox:|Auth:|Preloaded" "$LOG" | sed 's/^/  /'
case "$OS" in
  linux)   grep -q "Sandbox: SECCOMP" "$LOG" && ok "Linux default sandbox = seccomp" || bad "expected seccomp default";;
  windows) grep -q "Sandbox: ENFORCE" "$LOG" && ok "Windows default sandbox = Job Object (enforce)" || bad "expected enforce default";;
  macos)   grep -q "Sandbox: OFF" "$LOG" && ok "macOS: no daemon sandbox (documented)" || bad "expected OFF notice on macOS";;
esac
[ "$OS" = linux ] && { grep -qE '^Seccomp:\s+2' "/proc/$SERVE_PID/status" && ok "kernel reports seccomp filter mode" || bad "seccomp not active per /proc"; }

echo "== serving surface =="
"$BIN" live >/dev/null 2>&1 && ok "live" || bad "live"
"$BIN" ready >/dev/null 2>&1 && ok "ready" || bad "ready"
# The CLI can exit 0 for an unhealthy daemon. Substring grep could also
# "verify" a different model (other-qwen) or an unrelated metadata field.
# Use exact structural checks, shared with the lightweight smoke scripts.
if command -v python3 >/dev/null 2>&1 && python3 -c 'import sys; sys.exit(sys.version_info[0] != 3)' >/dev/null 2>&1; then
  PYTHON=python3
elif command -v python >/dev/null 2>&1 && python -c 'import sys; sys.exit(sys.version_info[0] != 3)' >/dev/null 2>&1; then
  PYTHON=python
else
  PYTHON=""
fi
STATUS_JSON="$("$BIN" status --json 2>/dev/null)"; STATUS_RC=$?
if [ "$STATUS_RC" -eq 0 ] && [ -n "$PYTHON" ] && [ -f "$INSPECT" ] &&
  printf '%s' "$STATUS_JSON" | "$PYTHON" "$INSPECT" health; then
  ok "status --json (explicitly healthy)"
else
  bad "status --json (not healthy, invalid or parser unavailable)"
fi
MODELS_JSON="$("$BIN" models list --json 2>/dev/null)"; MODELS_RC=$?
if [ "$MODELS_RC" -eq 0 ] && [ -n "$PYTHON" ] && [ -f "$INSPECT" ] &&
  printf '%s' "$MODELS_JSON" | "$PYTHON" "$INSPECT" ready-model qwen; then
  ok "models list (exact qwen, ready)"
else
  bad "models list (exact qwen not ready or invalid)"
fi

echo "== real inference =="
OUT="$(with_timeout 180 "$BIN" infer --model qwen --prompt "What is the capital of France? Answer in one word." --max-tokens 24 2>&1)"; RC=$?
echo "  output: $(echo "$OUT" | tr '\n' ' ' | head -c 200)"
[ $RC -eq 0 ] && echo "$OUT" | grep -qi paris && ok "non-streaming inference (correct answer)" || bad "non-streaming inference rc=$RC"
SOUT="$(with_timeout 180 "$BIN" infer --model qwen --prompt "Count from one to five in words." --max-tokens 32 --stream 2>&1)"; RC=$?
[ $RC -eq 0 ] && [ -n "$SOUT" ] && ok "streaming inference" || bad "streaming inference rc=$RC"

# A real-persona system prompt is commonly longer than llama.cpp's default
# decode batch (512 tokens). Earlier release checks used only short questions,
# allowing an oversized single decode to abort the entire daemon. Keep this
# as a real-model, packaged-binary regression on every qualified platform.
LONG_PROMPT="Read the following harmless note and reply with the word READY: "
n=0
while [ "$n" -lt 100 ]; do
  LONG_PROMPT="$LONG_PROMPT""The brown fox walks beside a clear river under a quiet blue sky. "
  n=$((n+1))
done
LOUT="$(with_timeout 180 "$BIN" infer --model qwen --prompt "$LONG_PROMPT" --max-tokens 8 2>&1)"; RC=$?
[ $RC -eq 0 ] && [ -n "$LOUT" ] && ok "long prompt non-streaming (bounded prefill)" || bad "long prompt non-streaming rc=$RC: $(echo "$LOUT" | tr -s '[:space:]' ' ' | tail -c 200)"
kill -0 "$SERVE_PID" 2>/dev/null && ok "daemon survived long non-streaming prompt" || { bad "daemon died on long prompt"; cat "$LOG"; exit 1; }
LSOUT="$(with_timeout 180 "$BIN" infer --model qwen --prompt "$LONG_PROMPT" --max-tokens 8 --stream 2>&1)"; RC=$?
[ $RC -eq 0 ] && [ -n "$LSOUT" ] && ok "long prompt streaming (bounded prefill)" || bad "long prompt streaming rc=$RC: $(echo "$LSOUT" | tr -s '[:space:]' ' ' | tail -c 200)"
kill -0 "$SERVE_PID" 2>/dev/null && ok "daemon survived long streaming prompt" || { bad "daemon died on long streaming prompt"; cat "$LOG"; exit 1; }

# Deliberately longer than the old 2048-token context (roughly 3k tokens
# for the pinned Qwen fixture). Assert this with the model tokenizer in
# the Rust fixture test. A successful response here also tests that
# GG_CORE_N_CTX actually reached the GGUF backend, not just the config log.
ALDEN_CLASS_PROMPT="Reply with the word READY after reading this note: "
for ((n=0; n<220; n++)); do
  ALDEN_CLASS_PROMPT="$ALDEN_CLASS_PROMPT""The brown fox walks beside a clear river under a quiet blue sky. "
done
AOUT="$(with_timeout 180 "$BIN" infer --model qwen --prompt "$ALDEN_CLASS_PROMPT" --max-tokens 8 2>&1)"; RC=$?
[ $RC -eq 0 ] && [ -n "$AOUT" ] && ok "Alden-class long-context prompt (configured 4096)" || bad "Alden-class prompt rc=$RC: $(echo "$AOUT" | tr -s '[:space:]' ' ' | tail -c 200)"
kill -0 "$SERVE_PID" 2>/dev/null && ok "daemon survived Alden-class context" || { bad "daemon died on long context"; cat "$LOG"; exit 1; }

# A prompt exceeding the context limit must fail as a normal request, never
# reach the native llama assertion or kill the daemon. Repeat the same simple
# text to avoid relying on external fixtures, prompt templates or user data.
OVERFLOW_PROMPT="$LONG_PROMPT"
# Keep the CLI argument under Windows CreateProcess's command-line bound.
# The 100 + 240 repeated phrases are deliberately much larger than 4096
# Qwen tokens; the separate Rust fixture checks tokenizer-based limits.
for ((n=0; n<240; n++)); do
  OVERFLOW_PROMPT="$OVERFLOW_PROMPT""The brown fox walks beside a clear river under a quiet blue sky. "
done
OOUT="$(with_timeout 180 "$BIN" infer --model qwen --prompt "$OVERFLOW_PROMPT" --max-tokens 8 2>&1)"; RC=$?
if [ $RC -ne 0 ] && echo "$OOUT" | grep -Eqi "context|token|prompt"; then
  ok "over-context prompt refused with an explicit error"
else
  bad "over-context prompt did not fail explicitly (rc=$RC)"
fi
kill -0 "$SERVE_PID" 2>/dev/null && ok "daemon survived over-context refusal" || { bad "daemon died on over-context prompt"; cat "$LOG"; exit 1; }
echo "== authenticated real-model IPC controls =="
# The normal CLI smoke test establishes successful generation but does not
# exercise cancellation while native generation is active. The standard-library
# probe talks to the SAME packaged daemon through its actual socket/pipe.
if [ -z "$PYTHON" ]; then
  bad "Python 3 required for cross-platform IPC control acceptance"
elif [ -f "$IPC_PROBE" ] && with_timeout 420 "$PYTHON" "$IPC_PROBE"; then
  ok "packaged IPC authentication, active cancel, deadlines, prefill cancel, isolation"
else
  bad "packaged IPC control acceptance"
fi
kill -0 "$SERVE_PID" 2>/dev/null && ok "daemon alive after inference" || { bad "daemon died during inference"; cat "$LOG"; exit 1; }

echo "== lifecycle + invalid loads =="
"$BIN" models unload qwen >/dev/null 2>&1 && ok "unload" || bad "unload"
"$BIN" ready >/dev/null 2>&1 && bad "ready without model" || ok "not-ready after unload"
"$BIN" models load "$MODEL_REL" --id qwen >/dev/null 2>&1 && ok "authenticated reload" || bad "reload"
"$BIN" models load "models/does-not-exist.gguf" --id ghost >/dev/null 2>&1 && bad "missing model accepted" || ok "missing model refused"
"$BIN" models load "../../etc/passwd" --id esc >/dev/null 2>&1 && bad "traversal accepted" || ok "traversal refused"
# Do not truncate an operator's pre-existing fixture or follow a symlink
# when testing the invalid-GGUF refusal on the installed release candidate.
if [ -e models/rc-fake.gguf ] || [ -L models/rc-fake.gguf ]; then
  bad "refusing to overwrite existing models/rc-fake.gguf fixture"
elif printf 'not a gguf' > models/rc-fake.gguf && [ -s models/rc-fake.gguf ]; then
  "$BIN" models load "models/rc-fake.gguf" --id fake >/dev/null 2>&1 &&
    bad "corrupt model accepted" || ok "corrupt model refused"
  rm -f models/rc-fake.gguf || bad "could not remove test-only corrupt fixture"
else
  bad "could not stage corrupt GGUF fixture; invalid-load test NOT RUN"
fi
# A failed or malformed model-list query must never pass the rollback/cleanup
# check merely because grep failed to find "fake" in empty/invalid output.
REGISTRY_JSON="$("$BIN" models list --json 2>/dev/null)"; REGISTRY_RC=$?
if [ "$REGISTRY_RC" -eq 0 ] && [ -n "$PYTHON" ] && [ -f "$INSPECT" ] &&
  printf '%s' "$REGISTRY_JSON" | "$PYTHON" "$INSPECT" absent-model fake; then
  ok "no partial registry state for refused corrupt model"
else
  bad "partial state, invalid model-list JSON or model-list query failed"
fi
OUT2="$(with_timeout 180 "$BIN" infer --model qwen --prompt "2+2=" --max-tokens 6 2>&1)" && ok "inference after reload" || bad "inference after reload: $OUT2"

echo "== auth boundary =="
CORE_AUTH_TOKEN=wrong "$BIN" infer --model qwen --prompt hi --max-tokens 2 >/dev/null 2>&1 && bad "wrong token accepted" || ok "wrong token rejected"
"$BIN" infer --model nope --prompt hi --max-tokens 2 >/dev/null 2>&1 && bad "unknown model accepted" || ok "unknown model reports error"

echo "== shutdown =="
if [ "$OS" = windows ]; then
  # $! is the MSYS pid, not the Windows PID: use MSYS kill (TerminateProcess
  # for a native child) and bound the wait so a failure cannot stall the job.
  kill -9 "$SERVE_PID" 2>/dev/null
  for i in $(seq 1 40); do kill -0 "$SERVE_PID" 2>/dev/null || break; sleep 0.5; done
  wait "$SERVE_PID" 2>/dev/null
  kill -0 "$SERVE_PID" 2>/dev/null && bad "daemon still alive after terminate" || skip "graceful console-signal shutdown is not drivable from git-bash on Windows (process terminated)"
else
  kill -INT "$SERVE_PID"; wait "$SERVE_PID"; SRC=$?
  [ $SRC -eq 0 ] && ok "graceful SIGINT shutdown, exit 0" || bad "daemon exit code $SRC (159 = SIGSYS)"
fi
( unset CORE_AUTH_TOKEN; "$BIN" serve > "$WORK/notoken.log" 2>&1 ); [ $? -ne 0 ] && grep -q "CORE_AUTH_TOKEN is empty" "$WORK/notoken.log" && ok "serve without token refused" || bad "serve without token"
echo "== RESULT: pass=$pass fail=$fail =="
if [ "$fail" -ne 0 ]; then
  echo "Qualification failed; staging and daemon log retained at: $WORK" >&2
  exit 1
fi
# A successful qualification must not leave temporary unpacked binaries.
# Failure evidence is deliberately retained above for independent inspection.
if ! rm -rf -- "$WORK"; then
  echo "FAIL: could not remove successful qualification staging: $WORK" >&2
  exit 1
fi

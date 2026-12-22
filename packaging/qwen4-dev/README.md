# GG-CORE Qwen4 development package

**DEVELOPMENT BUILD. NOT QUALIFIED AND NOT A RELEASE.** This package runs
Qwen4-35B-A3B GSQ-RCO locally through GG-CORE on one Windows workstation for
development use (#289). It has not passed GG-CORE's native GPU qualification,
and nothing in it changes the frozen v0.10.0-rc.1 or the v1.0.0 release gates.
`PROVENANCE.json` names the exact source, dependencies and build.

This revision requires the repository LICENSE and GGUF NOTICE in the ZIP,
checksum inventory and fresh extraction. Use the matching packaging revision
to verify historical archives. Keep their original receipts unchanged.

## Supported configuration

| Item | Supported |
|---|---|
| OS | Windows 11 Pro x64 |
| GPU | NVIDIA RTX 5070 Ti 16 GB (compute 12.0), driver 621.47 or newer |
| CPU / RAM | Ryzen 7 7800X3D, 64 GB |
| Model | `ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF@38e9fe2`: IQ3_XXS first file plus the Q8_0 n-gram second file |
| Context | 8192 tokens (package acceptance). 16K and 32K passed the development journey too (DEV-RUN, `-Context 16384` or `32768`). |
| Load | One resident model, one request at a time, experts in system RAM, everything else on the GPU |
| Storage | Model files on an internal NVMe SSD. A USB drive makes loading take about half an hour. |

## Install

1. Unpack the zip to a folder on an NVMe drive, for example `C:\gg-core-qwen4-dev`.
2. Verify the package: `.\scripts\Test-Package.ps1`. It checks every file
   against `SHA256SUMS`. It also checks the signatures: `gg-core-cli.exe`
   must be signed by MythologIQ Labs, LLC. NVIDIA ships the three CUDA runtime
   DLLs without an embedded signature, so they are checked by hash only.
3. Put the two model files in a folder and install them:
   `.\scripts\Install-Qwen4Model.ps1 -SourceDir C:\ggcore-models\qwen4`.
   The script checks each file's size and SHA-256 against the bundled
   manifest. It then hard-links the files into `bin\models\qwen4`, or copies
   them if they are on another drive. GG-CORE checks them again on every load.

Smart App Control and Defender stay as they are; the signed executable runs under both.

## Run

Windows PowerShell refuses unsigned local scripts under the default execution
policy. If `.\scripts\...` reports that running scripts is disabled, allow them
for that window only, in each of the two windows:

```powershell
Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass
```

This changes nothing outside the current window.

In one PowerShell window, start the daemon. It stays in the foreground, and
Ctrl+C stops it:

```powershell
.\scripts\Start-GgCore.ps1 -LogFile .\daemon.log
```

The first start creates a per-user auth token in `%USERPROFILE%\.gg-core-qwen4-dev`,
which only your account can read. The daemon is ready when `.\scripts\gg.ps1 status` shows the
model `ready`. Loading hashes both files first, then maps them; from an NVMe drive this took about 30 seconds on the reference workstation.
The launcher prints the active log path. If `daemon.log` exists, the new run
gets a separate file such as `daemon.log.a1b2c3d4.log`. Look for `load-phase:`
lines in the printed file. Omit `-LogFile` to watch startup in the terminal.

If the client reports a missing token, check that the daemon started under the
same Windows account. If it reports an invalid token, stop the daemon, move
the damaged `auth-token` file aside within the private state folder and start
the daemon again. Never paste the token into a terminal command or report.

In a second PowerShell window, from the unpacked package directory, run

```powershell
.\scripts\gg.ps1 ready --wait
.\scripts\gg.ps1 chat
```

`ready --wait` prints progress with a default polling budget of 600 seconds. Pass a positive
number of seconds after `--wait` to change it. A pending CLI probe can delay
exit, but a response after the deadline cannot report success. It exits with code 1 and says
so if no daemon is running in this Windows session or the model is not ready in
time. The wait allows up to 1.5 seconds within that budget for launcher startup.
Plain `ready` checks once. An active launcher can also have an unloaded model.
Check `gg.ps1 models list` and restart the launcher after an unload.
For live replies, run `.\scripts\gg.ps1 chat --stream` instead of `chat`.
In a standard Windows console, press Escape during generation to close just the
current CLI client. Partial text stays visible but is not added to history when
the client is interrupted or exits with an error; the wrapper then waits for the
daemon's admission slot and budget to return to idle (this does not measure GPU
frees). Keys typed while a reply streams are consumed, so wait for the next
prompt. Streaming needs the CLI build that reports terminal receipts; older
builds can still use ordinary chat. Only a completed `stop` reply with positive token usage can save a turn.
If the token limit cuts a reply short, the partial text remains visible. Neither
the question nor its partial reply enters history. Ask again for a shorter answer.

Chat sends each line with conversation history using qwen4-nothink. Answers appear
after generation, with a limit of 512 tokens and a 120-second request timeout.
Use `/status` to inspect the daemon, `/new` to clear history or `/exit` to leave
the model loaded. Only successful replies enter history. If the context fills,
use `/new`. Each request uses a temporary UTF-8 message file in the user state
directory, deleted on close. Console scrollback is not cleared.

To restart, stop the foreground launcher with Ctrl+C and wait for exit before
starting again. After Ctrl+C the launcher prints `GG-CORE stopped cleanly.` or a
warning with the daemon's exit code, and a PowerShell process started only to run
the launcher (`-File` or `-Command`) exits with that same code. A session-local mutex guards against duplicate package launchers.
If startup fails, inspect the log, check the shards and rerun Test-Package.ps1.
Do not delete the auth token or kill unrelated processes.

For individual commands in the second window:

```powershell
.\scripts\gg.ps1 infer --model qwen4 --chat-template qwen4-nothink --prompt "Give me three uses for a paperclip."
.\scripts\gg.ps1 infer --model qwen4 --chat-template qwen4 --max-tokens 1024 --prompt "Why is the sky blue?"
.\scripts\gg.ps1 infer --model qwen4 --chat-template qwen4-nothink --messages .\conversation.json --stream
.\scripts\gg.ps1 status
.\scripts\gg.ps1 models unload qwen4
```

- `qwen4-nothink` returns just the answer. With `qwen4`, the model reasons
  first: the output is the reasoning, then `</think>`, then the answer.
  Give it a larger `--max-tokens`.
- `--messages FILE` takes a JSON array of `{"role": "system"|"user"|"assistant", "content": "..."}` turns. It may start with
  one system turn, then alternates user and assistant, and ends with a user turn.
  The client sends the whole conversation on every request.
- `--stream` prints tokens as they come. Ctrl+C on the client cancels the request, and the daemon stays ready.
- `--temperature 0` is greedy and repeatable.
- `--json` prints the output plus prompt and completion token counts.

## A complete session

| Step | Window | Command |
|---|---|---|
| 1. Start the daemon | A | `.\scripts\Start-GgCore.ps1 -LogFile .\daemon.log` |
| 2. Load the model | B | Loaded at start; `.\scripts\gg.ps1 ready --wait` returns once `qwen4` is ready (about 30 s from NVMe) |
| 3. Prompt | B | `.\scripts\gg.ps1 infer --model qwen4 --chat-template qwen4-nothink --max-tokens 512 --prompt "Explain how a heat pump works."` |
| 4. Stream | B | Add `--stream` to the same command; tokens print as they arrive |
| 5. Status | B | `.\scripts\gg.ps1 status` (`--json` for scripts) |
| 6. Cancel | B | Press Ctrl+C in window B while a `--stream` request is running |
| 7. Next prompt | B | Run step 3 again; the daemon serves it normally |
| 8. Shut down | A | Ctrl+C in window A; the daemon drains and prints `Shutdown complete` |

## Known limitations

- Measured on the reference workstation at 8K with the GPU otherwise idle (DEV-RUN, three repetitions, median):
  about 35 generated tokens per second, about 1.9 s to the first token for a short prompt, and about 650 prompt
  tokens per second for a 4,000-token prompt. The experts run on the CPU. Another program using the GPU at the
  same time (for example a renderer) can cut these several-fold.
- The daemon's working set grows to about 15 GB as the experts are paged in; about 3.4 GB of GPU memory is used.
- Greedy output (`--temperature 0`) matched the pinned llama.cpp reference exactly on the recorded checks,
  with the reference given GG-CORE's fixed repetition penalty (1.1 over the last 64 tokens). Exact parity
  in general is not promised.
- `status` reports request and token counters, the model, the admission memory budget and the admission
  slots in use. Process memory, KV-cache, CPU and thread figures show as N/A (0 in `--json`).
- One request runs at a time, and a second one waits in the queue. A stop (Ctrl+C or a deadline) during a
  long prompt takes effect at the next 512-token prefill chunk.
- The runtime enforces model custody, IPC authentication and resource bounds.
  It is not a network or filesystem sandbox on Windows; see `SECURITY.md` in
  the source.
- Unverified: output parity beyond the recorded greedy checks, and the native GPU qualification gates.
  16K and 32K: see `PROVENANCE.json` and #289 for the current development evidence.

## Verify and roll back

- Run `.\scripts\Test-Package.ps1` at any time to check hashes and signatures.
- Each package is self-contained. To roll back, stop the daemon, delete the
  package folder (model hard links do not delete the source files) and
  unpack the previous package. Every package's build commit is in its folder name and in `PROVENANCE.json`.
- To remove all traces, also delete `%USERPROFILE%\.gg-core-qwen4-dev`.


## Interrupted installs

Stop the daemon before installing. Both shards together require 37,298,401,760 bytes
for a fresh copy. Same-volume installs use hard links by default, so changes
to the original also affect the installed model. Use `-Copy` for new independent
files. Existing verified shards are retained even with `-Copy`.

If startup reports a missing or truncated shard, move any incomplete destination
file to a separate recovery directory and rerun the install command with the
complete source. The installer never replaces existing files. A failure between
the two final moves can leave one verified shard installed. Rerun to finish.
The startup size check is followed by runtime hash verification.

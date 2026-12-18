# GG-CORE Qwen4 development package

**DEVELOPMENT BUILD. NOT QUALIFIED AND NOT A RELEASE.** This package runs
Qwen4-35B-A3B GSQ-RCO locally through GG-CORE on one Windows workstation for
development use (#289). It has not passed GG-CORE's native GPU qualification,
and nothing in it changes the frozen v0.10.0-rc.1 or the v1.0.0 release gates.
`PROVENANCE.json` names the exact source, dependencies and build.

## Supported configuration

| Item | Supported |
|---|---|
| OS | Windows 11 Pro x64 |
| GPU | NVIDIA RTX 5070 Ti 16 GB (compute 12.0), driver 621.47 or newer |
| CPU / RAM | Ryzen 7 7800X3D, 64 GB |
| Model | `ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF@38e9fe2`: IQ3_XXS first file plus the Q8_0 n-gram second file |
| Context | 8192 tokens (verified). 16K and 32K start but are not verified yet. |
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

In one PowerShell window, start the daemon. It stays in the foreground, and
Ctrl+C stops it:

```powershell
.\scripts\Start-GgCore.ps1 -LogFile .\daemon.log
```

The first start creates a per-user auth token in `%USERPROFILE%\.gg-core-qwen4-dev`,
which only your account can read. The daemon is ready when `.\scripts\gg.ps1 status` shows the
model `ready`. Loading hashes both files first, then maps them; from an NVMe drive this took about 30 seconds on the reference workstation.
`daemon.log` shows each phase as a `load-phase:` line.

In a second PowerShell window, from the unpacked package directory, run

```powershell
.\scripts\gg.ps1 ready
.\scripts\gg.ps1 chat
```

Readiness checks for a loaded Qwen4 model and exits with code 1 if unavailable.
While loading, wait for the daemon window to finish initialization and check again.
For live replies, run `.\scripts\gg.ps1 chat --stream` instead of `chat`.
In a standard Windows console, press Escape during generation to close just the
current CLI client. Partial text remains visible but is excluded from history
when the client is interrupted or exits with an error. Check `/status` before
retrying because the daemon may still be finishing cancellation. Keyboard
input during streaming is consumed, so wait for the next prompt before typing.
Streaming requires the matching CLI build with terminal receipts. Only a stop
or length finish with positive token usage saves a turn. Older binaries can
still use ordinary chat. After interruption the wrapper looks for two idle
samples with the original admission budget. This does not measure GPU frees.
On a dedicated idle daemon, run scripts/qualification/probe_qwen4_cancel.py
from the checkout with the CLI path and authenticated IPC environment to
check active admission, client abort, accounting recovery and a follow-up.

Chat sends each line with conversation history using qwen4-nothink. In ordinary chat answers appear
after generation, with a limit of 512 tokens and a 120-second request timeout.
Use `/status` to inspect the daemon, `/new` to clear history or `/exit` to leave
the model loaded. Only successful replies enter history. If the context fills,
use `/new`. Each request uses a temporary UTF-8 message file in the user state
directory, deleted on close. Console scrollback is not cleared.

To restart, stop the foreground launcher with Ctrl+C and wait for exit before
starting again. A session-local mutex guards against duplicate package launchers.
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

## Known limitations

- Measured on the reference workstation at 8K (DEV-RUN, `evidence-functional-8k.json`): 15–22 generated tokens per
  second and about 150 prompt tokens per second for a 6,000-token prompt. The experts run on the CPU.
- The daemon's working set grows to about 13.5 GB as the experts are paged in; about 2.9 GB of GPU memory is used.
- Greedy output matches the pinned llama.cpp reference for the first sentence, then diverges at a near-tie
  (`--temperature 0` is repeatable within GG-CORE, but not bit-identical to the reference).
- `status` reports request and token counters and the model format; KV-cache, memory-limit and CPU figures still read 0.
- One request runs at a time, and a second one waits in the queue.
- The runtime enforces model custody, IPC authentication and resource bounds.
  It is not a network or filesystem sandbox on Windows; see `SECURITY.md` in
  the source.
- Unverified: 16K and 32K contexts, output parity beyond the greedy check
  recorded with this build, and the native GPU qualification gates.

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

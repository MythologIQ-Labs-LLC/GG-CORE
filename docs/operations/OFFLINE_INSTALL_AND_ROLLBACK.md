# Offline install, upgrade, rollback and recovery

**Status: source tooling. Neither installation path is qualified yet.**
A practice run of the Linux path is recorded in [Practice run](#practice-run-2026-12-22);
it used a synthetic model and is not qualification. The scripts in [`scripts/packaging/`](../../scripts/packaging/) and their
tests (`test_packaging.py`) are written but have **not** been run against an
installed release on a clean Windows or Linux host. Treat every step below
as a procedure to qualify, not as a supported installer, until a release
record says otherwise. The release gate and support scope are in
[RELEASE_SUPPORT_AND_MAINTENANCE.md](../RELEASE_SUPPORT_AND_MAINTENANCE.md).

GG-CORE is a local inference runtime that serves authenticated IPC only
(Unix socket or Windows named pipe). It has no HTTP listener and never
fetches models. None of these scripts downloads anything.

## Platforms

| Platform | Package and install path | Daemon confinement |
| --- | --- | --- |
| Linux x86_64 | `build-release-package.sh`, `install-offline.sh`, systemd unit template. Qualification pending. | Default seccomp sandbox plus the unit's systemd hardening |
| Windows x86_64 | `build-release-package.ps1`, `install-offline.ps1`, launcher and a service registration *template*. Qualification pending. | Job Object memory/process limits only. **Not** a network, filesystem or principal sandbox |
| macOS | No offline package or installer | **No daemon sandbox** |

## What a package contains

`gg-core-v<version>-<target>-offline/` (and a deterministic `.tar.gz` with a
`.sha256` beside it). `<target>` is the `target` that
`gg-core-cli version --json` prints, for example `linux-x86_64`.

| Path | Contents |
| --- | --- |
| `gg-core-cli` / `gg-core-cli.exe` | Daemon and CLI (required) |
| `libgg_core.so` / `gg_core.dll`, `gg_core.h` | C FFI library and header, when present in the release directory |
| `msvcp140.dll`, `vcomp140.dll`, `vcruntime140.dll`, `vcruntime140_1.dll`, `MSVC_REDISTRIBUTABLES.json` | Windows app-local Microsoft runtime (required for a release-labelled Windows package) |
| `LICENSE`, `README.md`, `NOTICE` (if present) | Licence and overview |
| `docs/` | This guide, release support, `SECURITY.md`, `CHANGELOG.md` |
| `tools/`, `templates/` | The install, rollback and recovery scripts, and service templates |
| `gg-core-package.json` | Manifest (`gg-core-offline-package/v1`): version, commit, target, features, label, Authenticode status, per-file SHA-256 and size |
| `SHA256SUMS` | SHA-256 of every other file, sorted |

`SHA256SUMS` and the manifest only detect corruption, because anyone who can
alter the package can regenerate both. To detect substitution, compare the
**manifest SHA-256** that the builder prints against a value received over a
trusted channel, and pass it to the installer (`--manifest-sha256` /
`-ManifestSha256`). Verify the outer archive against its `.sha256` or the
published release `SHA256SUMS` before extracting it.

## Build a package

Run the builder from a repository checkout at the release tag. `--release-dir`
can be a `cargo build --locked --release --features "gguf,ffi"` output
directory or an extracted release archive from the release workflow.

```bash
scripts/packaging/build-release-package.sh \
  --release-dir core-runtime/target/release --header core-runtime/include/gg_core.h \
  --out dist --label release --source-date-epoch "$(git log -1 --format=%ct)"
```

```powershell
.\scripts\packaging\build-release-package.ps1 -ReleaseDir <extracted-release-dir> `
  -OutDir dist -Label release -SourceDateEpoch <commit-unix-time>
```

A `release` label requires the `gguf` feature and the full 40-character lowercase Git commit hash. On
Windows it also requires the verified app-local runtime
(`scripts/verify-windows-msvc-runtime.ps1`) and a valid Authenticode
signature with signer `MythologIQ Labs, LLC` on `gg-core-cli.exe` and
`gg_core.dll`. The builder does not sign. Signing follows the company
Windows code-signing standard and happens before packaging. `-Unsigned`
produces an unsigned release-labelled package for development only. Its
manifest records `"authenticode": "unsigned-override"`, and the installer
refuses it unless `-AllowUnsignedRelease` is passed. A package is "signed"
only when `signtool verify /pa` passes and the signer is `MythologIQ Labs, LLC`.

The same inputs and `--source-date-epoch` produce a byte-identical archive
(GNU tar on Linux; System32 `tar.exe` on Windows).

## Install

Layout after installation:

```
<prefix>/gg-core/<version>/     immutable, verified copy of the package
<prefix>/gg-core/current        Linux: symlink, replaced by rename(2)
<prefix>/gg-core/current.txt    Windows: pointer file, replaced by ReplaceFile
<prefix>/gg-core/previous[.txt] the version current named before the last switch
<prefix>/gg-core/bin/gg-core-cli.cmd   Windows launcher that follows current.txt
<prefix>/gg-core/service/       rendered unit or service template
<data-dir>/models, tokenizers   daemon base path (its working directory)
<data-dir>/state                switch journal: owner-only
```

**Linux** (as root for a system service):

```bash
useradd --system --no-create-home --shell /usr/sbin/nologin gg-core   # once
tools/install-offline.sh --package gg-core-v<ver>-linux-x86_64-offline.tar.gz \
  --manifest-sha256 <trusted-hex> --system-unit
# then put CORE_AUTH_TOKEN in /etc/gg-core/gg-core.env (0640 root:gg-core)
systemctl start gg-core.service
```

Defaults: `--prefix /opt`, `--data-dir /var/lib/gg-core`,
`--config-dir /etc/gg-core`, `--user gg-core`. The installer refuses a
package that fails verification, targets another platform or would
overwrite a different installed copy of the same version. It runs the
installed binary's `version --json` and requires the manifest's version
and commit (`--no-exec-check` skips this for cross-host staging). It creates
`state/` as `0700` owned by the service user, because the switch journal
refuses a state directory that is group/other-writable or owned by another
user. It creates the environment file once, without a token, and never
overwrites it. It never starts the service unless `--start` is given. With
`--start` it also refuses to start while `CORE_AUTH_TOKEN` is unset. A
non-root install (for example `--prefix ~/.local --data-dir ~/.local/share/gg-core
--config-dir ~/.config/gg-core`) skips ownership changes and the system unit.

**Windows** (elevated PowerShell for `Program Files`/`ProgramData`):

```powershell
.\tools\install-offline.ps1 -Package .\gg-core-v<ver>-windows-x86_64-offline.tar.gz `
  -ManifestSha256 <trusted-hex> -ServiceAccount <account that runs the daemon>
```

The data directory gets a protected DACL: SYSTEM and Administrators have full
control, and the daemon account has read/execute (full control when it is the
installing user). `state\` gets a protected DACL that grants **only** the
daemon account, matching the owner-only DACL the daemon creates for its
journal. The installer writes `service\register-service.txt` and does not run
it. `gg-core-cli.exe` does not implement the Service Control Manager protocol,
so registering it directly with `sc.exe` fails with error 1053. Either the
consuming host launches `gg-core-cli.exe` as a managed child and stops it with
`CTRL_BREAK_EVENT`, or you register an approved, separately verified
SCM-aware host. `-Start` only starts a service that is already registered.
Enforce the no-network rule with host firewall or AppContainer policy, which
the Job Object does not provide.

## Service hardening (Linux unit template)

`templates/gg-core.service.in` runs `current/gg-core-cli serve` as the
service user with `WorkingDirectory=<data-dir>` (the daemon base path) and
the socket at `/run/gg-core/GG-CORE.sock` (`RuntimeDirectory`, mode `0700`).
It sets `KillSignal=SIGINT`. On Unix the daemon drains on SIGINT and on
SIGTERM; both were observed live under the seccomp filter on 2026-12-22 with
a synthetic model (see "Practice run"). Hardening: `NoNewPrivileges`, an empty capability
set, `PrivateNetwork`, `IPAddressDeny=any`, `RestrictAddressFamilies=AF_UNIX`,
`ProtectSystem=strict` with only `state/` writable, `ProtectHome`,
`PrivateTmp`, `PrivateDevices`, kernel/cgroup/clock/hostname protection,
`RestrictNamespaces`, `MemoryDenyWriteExecute`, `LockPersonality`,
`UMask=0077` and `LimitCORE=0`. GG-CORE installs its own seccomp allowlist;
do not add `SystemCallFilter=` without requalifying. `GG_CORE_SANDBOX=enforce`
needs cgroup writes that `ProtectControlGroups` forbids. Use `MemoryMax=` for
an OS memory cap instead. Every change to the unit needs requalification.

## Upgrade

Install the new package the same way. The old version directory stays, and
`previous` records it. Restart the daemon (or its host) to run the new
binary. The installer never touches models or `state/`.

## Rollback

```bash
tools/rollback.sh [--to <version>] [--restart]
```

```powershell
.\tools\rollback.ps1 [-To <version>] [-Restart]
```

Without `--to`, the target is `previous`. Before switching, the script
re-verifies the target's `SHA256SUMS`, manifest, version and platform, and on
Windows a release-labelled target's signer too. A missing or corrupt target is
refused and `current` is left unchanged. The data directory is never read or
written. If an older version cannot read a journal written by a newer one,
archive the journal (below) rather than editing it. Rollback restores the
previous binary only. Model files and configuration remain the operator's
recorded combination (see the release support guide). Note the prefill split
compatibility change described there.

## Recovery

With the daemon stopped:

```bash
tools/recover-state.sh --verify-models
tools/recover-state.sh --archive-journal --confirm
```

```powershell
.\tools\recover-state.ps1 -VerifyModels
.\tools\recover-state.ps1 -ArchiveJournal -ConfirmArchive   # run as the daemon account
```

Every run reports whether `state/` meets the journal's ownership rules.
`--verify-models` is read-only. It refuses symlinks and reparse points under
`models/` and `tokenizers/` (the loader refuses them too), and checks each
model that has a sibling `<file>.manifest.json` (or legacy `manifest.json`)
against its `sha256` and `size_bytes`. Models without a manifest are reported
as unverified. `--archive-journal` runs
`gg-core-cli models switch-journal-archive --confirm` from the data directory
as the daemon user. It recovers a saturated switch journal
(`journal_capacity_exhausted`). The journal is renamed to
`switch-journal.<unix-seconds>.archive.log` beside it and never deleted. This
is a replay boundary: operation IDs consumed in the archive are released. The
CLI refuses while a daemon holds the journal lock.

## Uninstall

Stop the daemon. On Linux run `systemctl disable --now gg-core.service`,
then remove `/etc/systemd/system/gg-core.service` and run
`systemctl daemon-reload`. On Windows delete any service you registered
(`sc.exe delete gg-core`). Then remove `<prefix>/gg-core`. The data directory
holds operator-owned models and the switch journal history. Archive or
delete it deliberately, never as part of a rollback. Remove the environment
file containing `CORE_AUTH_TOKEN` and rotate the token in the consuming host.

## Practice run (2026-12-22)

Ubuntu 24.04 x86_64, systemd 255 in a private namespace with no network, on a
throwaway copy of the host. Packages were built with `--label release` from
trial merge `3c04edcd` (`c09224da` plus `f4c6cc2e`), and a second one from the
same source with only the version string changed to `1.0.0-rc.1`. The model was
a synthetic random-weight GGUF. This exercises the procedure; it is not an
installed release, a real model or an independent acceptance.

| Step | Result |
| --- | --- |
| Two builds with the same inputs | Byte-identical archives |
| Wrong manifest pin; `--start` without a token | Refused; nothing installed, service not started |
| `systemd-analyze verify` on the installed unit | No findings |
| Start, load, infer, wrong token | Serves as the service user with no capabilities, seccomp mode 2 and its own network namespace; wrong token refused |
| `systemctl stop`, and SIGTERM, with a request in flight | The request completed, then the daemon exited 0 |
| Upgrade, reinstall, rollback | `current`/`previous` switch as documented; switch status persists across both |
| Rollback to an altered version | Refused; `current` unchanged |
| Journal archive while running, then stopped | Refused, then archived; old operation IDs are released |
| `SIGKILL` | systemd restarted the service and it served again |
| Install under `umask 077` | **Failed before the fix in this change:** reported success, but the service user could not run the binary (`203/EXEC`) |

Two packages that carry the same version cannot be installed side by side. The
candidate line has carried `1.0.0-rc.1` since `5c658ea6` (gate M0.3), so it can
be installed beside the published `0.10.0-rc.1`; that upgrade was not run.

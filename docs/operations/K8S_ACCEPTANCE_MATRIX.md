# Kubernetes: requirements and installed acceptance matrix

**Status: HOLD. No installed Kubernetes evidence exists.** This page is the
in-repository form of the
[#164](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/164) deliverable.
It records what the source establishes, what it does not, and the exact
installed checks that remain. Nothing here is a qualification claim.

## Boundary

The v1.0.0 minimum is **Helm manifests plus exec probes over the local IPC
socket**. Out of scope and not provided: an HTTP or gRPC listener, a metrics
exporter or scrape endpoint, a Kubernetes operator or controller, autoscaling,
cloud dependencies, and any model or image download. The canary, blue-green,
Grafana and PrometheusRule templates and the CRDs under `k8s/crds/` are
unqualified source; no controller for them ships in this repository.

Containment follows [SECURITY.md](../../SECURITY.md): the daemon's own
sandbox is a seccomp allowlist on Linux x86_64 only. The Pod settings below
are Kubernetes controls enforced by the cluster, not by GG-CORE.

## What the source establishes (read, not run)

| Area | Source behaviour | Where |
| --- | --- | --- |
| Liveness | `/app/gg-core live` exits 0 when the daemon answers on the socket, 1 otherwise. Unconditional once the listener is up | `cli/health.rs`, `ipc/health_handler.rs` |
| Readiness | `/app/gg-core ready` exits 0 only when the daemon is running (not draining), at least one model is loaded, and the queue is below its limit. Any IPC error exits 1 | `health.rs`, `runtime_init.rs` |
| Startup | Startup probe uses `live`, 60 attempts at 5 s, so slow start does not trip liveness | `templates/_helpers.tpl` |
| Diagnostics | `/app/gg-core health --json` prints state, ready, accepting, model count, memory, queue depth and uptime. No prompts, outputs, tokens or paths | `health.rs` |
| Auth | Health, metrics and model listing are unauthenticated on the socket by design. Inference and model load need the token. Isolation of the unauthenticated calls rests on the `0700` directory and `0600` socket | `SECURITY.md` |
| Pod hardening | Non-root, read-only root filesystem, no privilege escalation, all capabilities dropped, `RuntimeDefault` seccomp, API token automount off, no RBAC by default | `values.yaml`, templates |
| Network | No `containerPort`, `hostPort`, `hostNetwork` or `hostPath`. Services declare `ports: []`. Default-deny NetworkPolicy for ingress and egress | templates |
| Listeners | No TCP or UDP listener or bind call, and no HTTP or WebSocket dependency, in `core-runtime/src` or `Cargo.toml` | source search |
| Resources | CPU and memory requests and limits on every serving container; GPU limit only on explicit opt-in | `gg-core.resources` helper |
| Stop signal | On Unix the daemon waits for SIGTERM and SIGINT; either starts the same drain. A closed listener is an error, not a graceful stop. Unit-tested on Linux and macOS by hosted CI (PR #337, `main` `73409379`) | `stop_signal.rs` |
| Drain | On a stop signal the daemon reports not-ready, stops accepting, and drains for `config.shutdownTimeout` seconds. Every serving container receives that value as `GG_CORE_SHUTDOWN_TIMEOUT` | `runtime_init.rs`, `shutdown`, templates |
| Stop budget | Every serving Pod sets `terminationGracePeriodSeconds` (default 45). Rendering fails unless it is a positive integer greater than `config.shutdownTimeout` (default 30) | `gg-core.terminationGracePeriodSeconds` helper |
| Model delivery | Optional `models.preload.file` and `models.preload.id` add `--model models/<file> --model-id <id>` to `serve` and run the container from the parent of `models.mountPath`, which must end in `/models`. The file is read from the operator's read-only PVC. Empty (the default) passes no model | `gg-core.preload*` helpers |

## Known source gaps

These block installed acceptance. Items 1 to 3 are closed in source and open
in evidence: nothing below has run on a cluster, and this change was not
rendered with Helm.

1. **SIGTERM drain is unit-tested only.** The Unix listener for SIGTERM and
   SIGINT is merged and its unit tests pass on Linux in hosted CI. NOT RUN:
   the daemon draining an in-flight request on SIGTERM end to end; SIGTERM
   under the default seccomp filter (the live seccomp receipt in
   `SECURITY.md` is for SIGINT); a kubelet-initiated stop. The chart sets no
   `command`, so whether the daemon is PID 1 and receives the signal directly
   depends on the image's entrypoint, and no image is defined (item 4).
2. **The stop budget is a chosen value.** `terminationGracePeriodSeconds`
   defaults to 45 against a 30 s drain. The 15 s margin for unload and exit
   after the drain is not measured.
3. **Model delivery is unproven.** The preload path follows the loader's
   rule (`models/` under the working directory) as read from source. NOT RUN:
   a daemon in a Pod loading a file from the PVC that way. The image must
   use an absolute entrypoint (`/app/gg-core`), because the container no
   longer starts in the image's own working directory. The earlier preload
   commit `df1bbac5` is superseded, not integrated: it ran the daemon inside
   the mount and passed a bare file name, which the loader refuses because
   the path is not under `models/`.
4. **No image definition exists.** The repository has no Dockerfile and
   identifies no published image. The chart default tag `0.5.0` is historical.
5. **Readiness has no tier, integrity or memory-pressure input.** It reflects
   run state, model count and queue depth only.
6. **Renamed identifiers break in-place upgrades of rollout modes.** The
   chart, `k8s/crds/` and `k8s/examples/` now agree on the API group
   `gg-core.io` and on `gg-core.io/*` label keys. Those label keys are part
   of the canary and blue-green Deployment selectors, which Kubernetes does
   not allow to change, so a release installed with the earlier keys cannot
   be upgraded in place. See
   [K8S_ROLLOUT_SELECTOR_MIGRATION.md](K8S_ROLLOUT_SELECTOR_MIGRATION.md).
   Rollout modes stay unqualified.
7. **The socket directory needs a root init container.** The chart default
   leaves `socketVolumeInit` off, and with it off a current-source daemon
   cannot bind in the `emptyDir`. The examples turn it on and say why. See
   [K8S_IPC_ONLY_OPERATION.md](K8S_IPC_ONLY_OPERATION.md).

## Installed acceptance (NOT RUN)

Environment: a Linux x86_64 node or VM with no route to any public network; a
Kubernetes cluster whose CNI enforces NetworkPolicy (prove it first with a
control Pod that is blocked); Helm 3.18.6; a pre-staged image built from the
exact source SHA under test; a licensed GGUF model and its manifest on a PVC.
Record the image digest, chart digest, source SHA, and model and manifest
SHA-256 before and after.

```bash
# 0. Source gate (any host with pinned Helm)
helm lint k8s/helm/gg-core
bash scripts/qualification/helm_k8s_security_matrix.sh
python -m unittest discover -s scripts/qualification -p 'test_helm_*.py'

# 1. Install offline. The Secret comes from a file, never a command argument.
kubectl create namespace gg-core
kubectl -n gg-core create secret generic gg-core-ipc-auth --from-file=token=/secure/token
helm install gg-core k8s/helm/gg-core -n gg-core \
  -f k8s/helm/gg-core/examples/values-dev.yaml \
  --set-string image.repository="$IMAGE_REPO" --set-string image.tag="$IMAGE_TAG" \
  --set-string models.preload.file="$MODEL_FILE" --set-string models.preload.id="$MODEL_ID"

# 2. Probes: exit codes, restart count stays 0 through model load
kubectl -n gg-core exec deploy/gg-core -c gg-core -- /app/gg-core live;  echo "live=$?"
kubectl -n gg-core exec deploy/gg-core -c gg-core -- /app/gg-core ready; echo "ready=$?"
kubectl -n gg-core exec deploy/gg-core -c gg-core -- /app/gg-core health --json
kubectl -n gg-core get pod -l app.kubernetes.io/name=gg-core \
  -o jsonpath='{range .items[*]}{.metadata.name} ready={.status.containerStatuses[0].ready} restarts={.status.containerStatuses[0].restartCount}{"\n"}{end}'

# 3. Containment as the kernel and cluster report it
kubectl -n gg-core exec deploy/gg-core -c gg-core -- grep -E 'Seccomp|NoNewPrivs|CapEff' /proc/1/status
kubectl -n gg-core exec deploy/gg-core -c gg-core -- ls -ld /var/run/gg-core /var/run/gg-core/gg-core.sock
kubectl -n gg-core exec deploy/gg-core -c gg-core -- ls /var/run/secrets/kubernetes.io/serviceaccount  # must fail
kubectl -n gg-core get networkpolicy,svc,endpoints -o wide

# 4. Recovery and shutdown
kubectl -n gg-core get deploy gg-core -o jsonpath='{.spec.template.spec.terminationGracePeriodSeconds}{"\n"}'
kubectl -n gg-core delete pod -l app.kubernetes.io/name=gg-core          # replacement becomes ready
kubectl -n gg-core logs deploy/gg-core -c gg-core --previous | grep -i drain
helm -n gg-core rollback gg-core 1                                       # after an upgrade to a second image
```

| Check | Pass condition |
| --- | --- |
| Offline install | Pod starts with `pullPolicy: Never`; no image or model fetch is attempted |
| Startup | Slow model load causes no restart; `restartCount` stays 0 |
| Readiness | `ready` exits 1 before a model is loaded and during drain. Whenever it exits 0, authenticated inference on the intended model succeeds |
| Model delivery | With `models.preload` set, the Pod becomes ready with no client load, `models list` shows the configured id, and the model volume is mounted read-only. A missing file, a file outside `models/` or a manifest digest mismatch aborts startup and the Pod never reports ready |
| Probe failure and recovery | One induced liveness failure restarts the container and it returns to ready |
| Secret negative | Missing or empty Secret: the Pod does not serve. Wrong token: inference is refused and the denial is logged |
| Socket | Directory `0700`, socket `0600`, both owned by the daemon UID; a different-UID container in the same Pod cannot connect |
| Network negative | From the Pod, egress to the API server, DNS and another Pod all fail; ingress from a second Pod fails |
| API token | No projected ServiceAccount token in the Pod |
| Admission | The Pod, including the opt-in `CAP_CHOWN` init container, is admitted or refused as the cluster policy intends, and the outcome is recorded |
| Leakage | Logs and unauthenticated replies contain no prompt, output, token or unrelated model data |
| Shutdown | Pod deletion (SIGTERM from the kubelet) drains an in-flight request and the container exits 0 before the grace period ends, with the seccomp filter active and no SIGKILL or SIGSYS |
| Restart and rollback | Deleted Pod and Helm rollback both return to ready with the pinned model |

A check that was skipped is NOT RUN. Rendering, lint and hosted CI never
substitute for a row in this table.

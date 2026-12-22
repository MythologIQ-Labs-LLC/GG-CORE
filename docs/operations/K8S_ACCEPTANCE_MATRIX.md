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
| Drain | On a stop signal the daemon reports not-ready, stops accepting, and drains for `config.shutdownTimeout` seconds | `runtime_init.rs`, `shutdown` |

## Known source gaps

These block installed acceptance. None is fixed by this page.

1. **SIGTERM is not handled on Linux.** `stop_signal.rs` waits only for
   SIGINT. The kubelet stops containers with SIGTERM, so a Pod deletion,
   rollout or eviction gets no drain: the process is either killed at once or,
   as PID 1, ignores the signal until SIGKILL at the end of the grace period.
   In-flight requests are cut off.
2. **No termination grace period is set.** The Pod default is 30 s, equal to
   the default `config.shutdownTimeout`. Once SIGTERM is handled, the grace
   period must exceed the drain timeout.
3. **The chart requests no model.** It runs `serve` with no `--model` and no
   `GG_CORE_PRELOAD_MODELS`, so a Pod stays not-ready until an authenticated
   same-Pod client loads one. The optional preload change (`df1bbac5`, branch
   `fix/164-mounted-preload`) is not integrated.
4. **No image definition exists.** The repository has no Dockerfile and
   identifies no published image. The chart default tag `0.5.0` is historical.
5. **Readiness has no tier, integrity or memory-pressure input.** It reflects
   run state, model count and queue depth only.
6. **Stale identifiers.** `k8s/crds/` and `k8s/examples/` use legacy API
   groups that differ from the groups in the chart's `canary-cr.yaml`,
   `environment-cr.yaml` and `rbac.yaml`. Rollout modes stay unqualified.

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
python -m unittest discover -s scripts/qualification -p 'test_helm_selector_overlap.py'

# 1. Install offline. The Secret comes from a file, never a command argument.
kubectl create namespace gg-core
kubectl -n gg-core create secret generic gg-core-ipc-auth --from-file=token=/secure/token
helm install gg-core k8s/helm/gg-core -n gg-core \
  -f k8s/helm/gg-core/examples/values-dev.yaml \
  --set-string image.repository="$IMAGE_REPO" --set-string image.tag="$IMAGE_TAG"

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
kubectl -n gg-core delete pod -l app.kubernetes.io/name=gg-core          # replacement becomes ready
kubectl -n gg-core logs deploy/gg-core -c gg-core --previous | grep -i drain
helm -n gg-core rollback gg-core 1                                       # after an upgrade to a second image
```

| Check | Pass condition |
| --- | --- |
| Offline install | Pod starts with `pullPolicy: Never`; no image or model fetch is attempted |
| Startup | Slow model load causes no restart; `restartCount` stays 0 |
| Readiness | `ready` exits 1 before a model is loaded and during drain. Whenever it exits 0, authenticated inference on the intended model succeeds |
| Probe failure and recovery | One induced liveness failure restarts the container and it returns to ready |
| Secret negative | Missing or empty Secret: the Pod does not serve. Wrong token: inference is refused and the denial is logged |
| Socket | Directory `0700`, socket `0600`, both owned by the daemon UID; a different-UID container in the same Pod cannot connect |
| Network negative | From the Pod, egress to the API server, DNS and another Pod all fail; ingress from a second Pod fails |
| API token | No projected ServiceAccount token in the Pod |
| Admission | The Pod, including the opt-in `CAP_CHOWN` init container, is admitted or refused as the cluster policy intends, and the outcome is recorded |
| Leakage | Logs and unauthenticated replies contain no prompt, output, token or unrelated model data |
| Shutdown | Pod deletion drains an in-flight request and exits 0 within the grace period (needs gaps 1 and 2 closed) |
| Restart and rollback | Deleted Pod and Helm rollback both return to ready with the pinned model |

A check that was skipped is NOT RUN. Rendering, lint and hosted CI never
substitute for a row in this table.

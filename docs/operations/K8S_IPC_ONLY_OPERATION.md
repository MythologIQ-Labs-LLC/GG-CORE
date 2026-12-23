# Kubernetes: IPC-only operation model

**Status: describes the source chart. Installed Kubernetes operation is not
qualified** ([#164](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/164)).
Read the [operator preflight](QUICKSTART.md) first.

GG-CORE serves inference over an authenticated **Unix domain socket** only.
The chart at [k8s/helm/gg-core](../../k8s/helm/gg-core/) exposes no HTTP,
gRPC, metrics or WebSocket port, and nothing in this page adds one. Do not
port-forward, add a container port, or front the daemon with an HTTP proxy.

## How the chart places the socket

| Element | Source behaviour |
| --- | --- |
| Socket path | `config.socketPath` (default `/var/run/gg-core/gg-core.sock`), passed as `GG_CORE_SOCKET_PATH` |
| Socket volume | `socket`, an `emptyDir` mounted at `/var/run/gg-core`; it lives and dies with the Pod, so it outlives a restarted container. A container killed without its graceful stop leaves its socket file there; the next `serve` removes it when it is owned by the daemon and refuses connections |
| Directory rule | The daemon binds only when the socket's parent directory is owned by its effective UID and is not group/other-writable. It creates the socket file `0600` |
| Ownership helper | Off by default. `socketVolumeInit.enabled=true` adds the `prepare-socket-dir` init container. It runs `/app/gg-core prepare-k8s-socket-dir --uid <runAsUser>` as root with only `CAP_CHOWN`, sets the emptyDir to mode `0700` and gives it to the daemon UID. It needs an image that ships that subcommand, and cluster admission must allow the init container |
| Auth | `CORE_AUTH_TOKEN` comes only from an existing Secret (`auth.existingSecretName`, `auth.secretKey`). Without it, `serve` refuses to start |
| Probes | Startup and liveness exec `/app/gg-core live`; readiness execs `/app/gg-core ready`. Probes go over the same socket inside the container, not HTTP |
| Network | `networkPolicy.enabled` and `denyAll` (both default `true`) render a NetworkPolicy that denies **all ingress and egress** for the release's Pods. Only an enforcing CNI makes that real |
| API access | `automountServiceAccountToken: false`; `rbac.create` defaults to `false` |
| Services | The canary and blue-green Services declare `ports: []`. They are label selectors for rollout tooling, not a transport. A Kubernetes Service cannot carry a Unix socket |

## Why the example values turn the ownership helper on

The chart default is `socketVolumeInit.enabled=false`. All four files under
`k8s/helm/gg-core/examples/` set it to `true`. The difference is deliberate:

- Kubernetes creates an `emptyDir` owned by root. With `fsGroup` set, as the
  chart does, the directory is also group-writable.
- The daemon binds only when the socket's parent directory is owned by its
  own UID and is not writable by group or others (`ipc/listener.rs`). The
  daemon runs as a non-root UID with every capability dropped, so it cannot
  take ownership itself.
- With the helper off, a daemon built from current source therefore refuses
  to bind, and the Pod never serves. The default is off because the default
  image tag `0.5.0` is historical and has no `prepare-k8s-socket-dir`
  subcommand, and because off keeps a root container out of the default
  render.

What turning it on costs: one init container that runs as UID 0 with
`CAP_CHOWN` as its only capability, no privilege escalation and a read-only
root filesystem. It mounts only the socket `emptyDir`, runs
`/app/gg-core prepare-k8s-socket-dir --uid <runAsUser>` and exits. The serving
container's security context does not change. A namespace that enforces the
`restricted` Pod Security Standard rejects that init container, since it runs
as root and adds a capability. Nothing here has been admitted, refused or run
on a cluster: all of it is NOT RUN.

The chart has no way to give the daemon an owned socket directory without
that init container. That is an open design point for installed acceptance,
not something the examples work around.

## Who can be a client: the sidecar model

A Unix socket in an `emptyDir` is reachable only by containers in the
**same Pod** that mount the same volume. The supported topology is therefore
a consuming application container running as a **sidecar beside the daemon**
in one Pod:

```
Pod (NetworkPolicy: deny all ingress/egress)
├── init: prepare-socket-dir      chown/chmod emptyDir -> daemon UID, 0700
├── gg-core                       /app/gg-core serve, binds /var/run/gg-core/gg-core.sock (0600)
└── consumer (operator-added)     mounts the same "socket" volume, connects, authenticates
```

Constraints that follow from the daemon's ownership checks:

- The consumer must run with the **same UID** as the daemon
  (`securityContext.runAsUser`, default `1000`). The directory is `0700` and
  the socket `0600`, so no other UID can connect. Granting group access would
  break the daemon's parent-directory rule. Do not loosen it.
- The consumer needs the same `CORE_AUTH_TOKEN` from the same Secret, and
  must perform the IPC handshake on every new connection
  ([IPC protocol](../IPC_PROTOCOL_SCHEMA.md)).
- The consumer inherits the Pod's deny-all NetworkPolicy. If it needs
  network access for its own purposes, that is a separate, reviewed policy
  for a different workload. The inference Pod stays isolated.

The source chart has **no value for adding a consumer container** (no
`extraContainers`). Adding one means maintaining a reviewed chart overlay or
post-renderer. Keep the Deployment `selector` and Pod labels unchanged: the
selectors are pinned by
[K8S_ROLLOUT_SELECTOR_MIGRATION.md](K8S_ROLLOUT_SELECTOR_MIGRATION.md).
Re-render and review the result with `helm template`.

A client in another Pod or node **cannot** reach the daemon. Do not work
around that with a hostPath socket, a TCP bridge such as `socat`, or a
shared node directory. Each of those breaks the boundary this design
relies on, and none is supported.

## Models and state in a Pod

- Models mount read-only from `models.pvcName` at `models.mountPath`.
  Stage model files, manifests and licence evidence independently. The
  daemon cannot fetch them, and the chart has no container that does.
- To have `serve` load a model at startup, set `models.preload.file` to a
  plain file name at the root of that volume and `models.preload.id` to the
  id clients will use. The chart then passes
  `--model models/<file> --model-id <id>` and runs the container from the
  parent directory of `models.mountPath`. The daemon accepts model paths only
  under `models/` relative to its working directory, so with a preload
  `models.mountPath` must be an absolute path whose last element is `models`
  (the default `/models` gives working directory `/`). A sibling
  `manifest.json`, when present, is verified at load. A preload failure
  aborts startup. Rendering fails on a file name with a path separator, a
  leading dot or dash, or a missing id.
- Because the working directory is set by the chart when a preload is
  configured, the image must start the daemon by absolute path
  (`/app/gg-core`). No image definition exists, so this is unverified.
- With no preload (the default) the chart passes no model, and the Pod stays
  not-ready until an authenticated same-Pod client loads one.
- The root filesystem is read-only. The switch journal lives in `state/`
  under the daemon's base path (its working directory) and must be owner-only.
  If the daemon cannot create it, it logs `Switch journal UNAVAILABLE` and
  refuses cold model switches, and serving continues. To use switching in a
  Pod, give that path a writable, Pod-private volume owned by the daemon UID,
  and qualify it. Do not place it on a shared or network volume.
- Journal recovery (`gg-core-cli models switch-journal-archive --confirm`)
  must run with the daemon stopped, as the daemon UID, against the same base
  path. In Kubernetes that means scaling the Deployment to zero and running a
  one-off Pod that mounts the same volume. This is an unqualified procedure.

## Rollout and rollback

Roll forward or back by changing the pinned, verified image tag and letting
the Deployment replace Pods. Each new Pod starts not-ready until a model is
loaded. Do not reuse a socket volume across Pods (an `emptyDir` cannot be
reused anyway). The canary and blue-green manifests do not by themselves prove
that traffic shifting works for an IPC-only workload, because no traffic flows
through their Services.

## Probes, shutdown and drain

- `live` answers as soon as the daemon is listening. `ready` needs the daemon
  running, at least one loaded model and a queue below its limit, and turns
  false as soon as a drain starts. Without `models.preload` the chart passes
  no model to `serve`.
- On Unix the daemon starts its drain on **SIGTERM or SIGINT**. The kubelet
  stops containers with SIGTERM. The listener is merged and unit-tested on
  Linux in hosted CI. The daemon draining an in-flight request on SIGTERM end
  to end, and SIGTERM under the seccomp filter, are NOT RUN.
- Every serving Pod sets `terminationGracePeriodSeconds` (default 45), and
  rendering fails unless it exceeds `config.shutdownTimeout` (default 30).
  Raise both together. The kubelet sends SIGKILL when the grace period ends,
  whatever the daemon is doing.
- Do not rely on graceful shutdown in Kubernetes until the shutdown row of
  the [acceptance matrix](K8S_ACCEPTANCE_MATRIX.md) has passed on a cluster.

## What this does not establish

Rendering the chart, or reading this page, does not prove that the image,
socket helper, Secret, NetworkPolicy enforcement, Pod admission, restart
behaviour or real-model IPC work. The release gate stays **HOLD** until an
exact image, model and source tuple passes installed Kubernetes qualification.

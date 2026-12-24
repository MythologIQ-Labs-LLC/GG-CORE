# Helm chart selector migration (#164)

Two changes affect installed releases. Read both before upgrading.

| Chart | Change | Selectors |
| --- | --- | --- |
| 0.9.0 | Rollout modes became mutually exclusive | Unchanged |
| 0.9.0 (later source), 0.10.0 | Label keys renamed to `gg-core.io/*` | **Changed for canary and blue-green Deployments** |

Nothing on this page has been run on a cluster. The chart is unqualified.

## Chart 0.10.0: renamed label keys change rollout selectors

The rename that removed legacy branding (decision D8, recorded with the full
old-to-new table in [REPO_HYGIENE_AUDIT.md](../REPO_HYGIENE_AUDIT.md))
changed every chart label key that carried the legacy domain prefix to the
`gg-core.io/` prefix, and moved the CRDs and custom resources to the API
group `gg-core.io`. It landed in source while the chart still said 0.9.0, so
**two different selector sets exist under the version number 0.9.0**. Chart
0.10.0 is the first version number that always means the `gg-core.io` keys.
Do not rely on the chart version of an installed release; read its selectors:

```bash
kubectl -n <namespace> get deploy -l app.kubernetes.io/name=gg-core \
  -o jsonpath='{range .items[*]}{.metadata.name}{"  "}{.spec.selector.matchLabels}{"\n"}{end}'
```

A release is affected when a rollout Deployment's selector contains a
`deployment-type` or `environment` key whose prefix is not `gg-core.io/`.

| Object | Selector key now | In-place upgrade from the earlier keys |
| --- | --- | --- |
| Default Deployment `<fullname>` | `app.kubernetes.io/name`, `app.kubernetes.io/instance` only | Works. This selector never carried a renamed key |
| `<fullname>-stable`, `<fullname>-canary` | adds `gg-core.io/deployment-type` | **Refused.** `spec.selector` of an `apps/v1` Deployment is immutable, so the API server rejects the patch and `helm upgrade` fails |
| `<fullname>-blue`, `<fullname>-green` | adds `gg-core.io/environment` | **Refused**, same reason |
| Canary, blue-green and preview Services, PodDisruptionBudgets | `gg-core.io/*` | Updated in place. Service and PodDisruptionBudget selectors are mutable. They select no Pods until Pods with the new labels exist |
| CRDs and custom resources | group `gg-core.io`, kinds `GgCore*` | New CRDs are separate objects. Resources of the earlier groups are not converted, and no controller for either ships here |

Moving an affected rollout-mode release to the new keys is a
remove-and-create with a serving gap, never an in-place edit:

1. Record the image, model and values of the running release.
2. Delete the affected Deployments (or uninstall the release). Their Pods
   stop, and nothing serves until step 3 completes.
3. Install or upgrade to chart 0.10.0 and wait for the new Pods to be ready.

This procedure is unqualified: it follows from the Kubernetes selector rule
and has not been rehearsed.

Nothing in the chart patches, deletes or recreates an existing Deployment to
get round the immutable selector, and it must not.

Chart 0.10.0 also changes the Pod template in every mode, so Pods roll once
on upgrade: it adds `terminationGracePeriodSeconds` (default 45, must exceed
`config.shutdownTimeout`), passes `GG_CORE_SHUTDOWN_TIMEOUT` to canary and
blue-green containers, and, only when `models.preload` is set, adds
`workingDir` and the `--model` arguments.

## Chart 0.9.0: mutually exclusive rollout modes

## Problem

Through chart 0.8.1 the default `Deployment` (`<fullname>`) always rendered. Its selector is
`selectorLabels` only (`app.kubernetes.io/name`, `app.kubernetes.io/instance`). With
`canary.enabled` or `bluegreen.enabled`, the chart *also* rendered `-stable`/`-canary` or
`-blue`/`-green` Deployments whose Pods carry those same two labels plus a role label. The
default selector was therefore a subset of every rollout Pod's labels: three controllers
selected overlapping Pods, which Kubernetes documents as unsupported (controllers fight),
and the release ran an extra, unintended serving Deployment. Enabling both modes rendered
five Deployments.

## Correction (bounded)

- The default Deployment renders **only** when neither rollout mode is enabled.
- `canary.enabled` and `bluegreen.enabled` together **fail rendering**.
- **This correction changes no selector.** Deployment selectors are immutable; it left the
  default-mode Deployment and every rollout Deployment with their previous selectors and
  names. The label-key rename above is a separate, later change that does alter the rollout
  selectors.
- Chart version 0.8.1 -> 0.9.0 to signal the behaviour change for rollout-mode users.

## Upgrade compatibility

This table covers the mutual-exclusion change alone, with label keys held constant.

| Installed configuration | Effect of upgrading to 0.9.0 |
| --- | --- |
| Default (no rollout mode) | No selector, name or Pod template change. Only the `helm.sh/chart` metadata label moves to `gg-core-0.9.0` (an ordinary in-place label update). The separately merged startup probe (#164, `d234e5a`) does change the Pod template, so Pods roll once on upgrade; set `probes.startup.enabled=false` to avoid that. |
| `canary.enabled=true` | Helm deletes the extra default Deployment `<fullname>`; `-stable` and `-canary` are unchanged. Serving capacity drops by `replicaCount` Pods. Scale `canary.stable.replicas` first if that capacity was relied on. |
| `bluegreen.enabled=true` | Helm deletes the extra default Deployment `<fullname>`; `-blue` and `-green` are unchanged. Same capacity note (`bluegreen.*.replicas`). |
| Both enabled | Upgrade fails at render time with `mutually exclusive`. Choose one mode first. |

Switching between default mode and a rollout mode is an explicit operator action: the
Deployment objects are different, so it is a remove-and-create, never an in-place selector
edit. Nothing in the chart patches an existing selector.

## Acceptance criteria

1. `helm lint` and `scripts/qualification/helm_k8s_security_matrix.sh` pass with the pinned
   Helm 3.18.6.
2. Rendered Deployment counts: default 1, canary 2, bluegreen 2; both modes refuse to render.
3. `scripts/qualification/helm_selector_overlap.py` reports zero overlaps for default,
   canary, bluegreen and their GPU variants (no Deployment's `matchLabels` is a subset of
   another Deployment's Pod template labels).
4. The default-mode render differs from chart 0.8.1 only in the `helm.sh/chart` metadata
   label (verified by render diff with Helm 3.18.6: 4 changed lines, all that label); the
   Deployment's name, selector and Pod template are identical.
5. Installed acceptance (actual upgrade from 0.8.1 in each mode on a real cluster, CNI,
   Secret, socket init and image) is **separate and not claimed** by the render checks.
   Rollout modes remain unqualified until it is done.

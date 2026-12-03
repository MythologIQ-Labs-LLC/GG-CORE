# Helm chart 0.9.0: mutually exclusive rollout modes (#164)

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
- **No selector changes anywhere.** Deployment selectors are immutable; the default-mode
  Deployment and every rollout Deployment keep exactly their previous selectors and names.
- Chart version 0.8.1 -> 0.9.0 to signal the behaviour change for rollout-mode users.

## Upgrade compatibility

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

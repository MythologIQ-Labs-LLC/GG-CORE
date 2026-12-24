# #164: preserve Kubernetes CPU and memory limits with GPU allocation

Baseline f927b9ef236130f75e1c09a7d52ebaca0bd07446. L2 deployment-template logic, no daemon/security policy or workflow change. Existing chart is unqualified on installed Kubernetes.

## Reproduced defect
All five serving deployment templates render the configured resources mapping then emit a second limits mapping when gpu.enabled is true. A local synthetic YAML fragment reproducing these exact mappings was parsed with PyYAML 6.0.3: ordinary parsing retains only nvidia.com/gpu in limits (CPU/memory limits disappear); strict duplicate-key parsing refuses the document. This is not actual Helm output or cluster acceptance. Existing pinned Helm matrix never enables GPU.

## Blueprint
- Shared gg-core.resources Helm helper takes selected existing resource map and gpu settings. Deep-copy selected resources; when enabled add the positive integral accelerator count to the single limits map, retaining all CPU, memory and other limits/requests. Reject conflicts with explicit accelerator limits or requests rather than silently replacing them. GPU disabled preserves the original map. Keep resourceName, existing GPU opt-in and no new device assumptions.
- Use helper for standard, stable, canary, blue and green deployments, preserving blue/green overrides (empty overrides fall back to global resources). Move each overlong template's non-Deployment documents or deployment documents intact into separate guarded template files so modified files stay <=250 lines. No Service, Pod policy, auth, network, probes, scheduling or resource defaults change.
- Extend existing Helm 3.18.6 source matrix with GPU-enabled standard/canary/bluegreen renders, explicit CPU/memory and resource-count assertions, override checks, disabled GPU no accidental request, and conflicting explicit GPU limit/request rejection. No workflow edit, new dependency or extra installed scope. Actual Kubernetes admission/CNI/OCI/GPU validation remains #164/#224.
- Record manual preimplementation audit on isolated staged branch. Claude's #312 pending ledger append must integrate first; do not open competing PR until the entry is reconciled to actual main. No claim of local Helm execution (CLI unavailable, network blocked) or release qualification.

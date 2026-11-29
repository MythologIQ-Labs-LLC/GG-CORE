# #164: reject GPU resource names that can alias native limits

Baseline 5b3271a2913f4b6eb7d2e7afb55e9e8edf463080. L2 chart-only correction to the existing staged resource helper. With no explicit matching limit/request, gpu.resourceType=cpu or memory writes a native resource instead of requesting a GPU. A Go text/template harness using stand-in map/serialization functions reproduces nine invalid names being accepted. This is not Helm or cluster acceptance.

Add a narrow pre-mutation guard inside gg-core.resources when GPU is enabled: require a basic domain/name shape, reject the reserved kubernetes.io namespace and requests. prefix. Do not claim complete Kubernetes name validation; Kubernetes remains the admission authority. Retain existing quantity/conflict checks, vendor neutrality, disabled behavior, all five call sites, and every other chart value. No runtime, workflow or dependency changes.

Extend the existing Helm matrix with negative render cases for native, reserved and malformed names using absent resource limits to ensure the new guard, not an existing quantity conflict, rejects each; positive AMD and disabled-GPU cases. Run focused before/after template controls, then exact-head Helm and benchmark workflows and independent re-review. Preserve prior audit documents and append branch-local ledger entries only. No merge into the custody branch or release authority.

#!/usr/bin/env bash
# Helm-rendered source acceptance for GG-CORE's IPC-only Kubernetes chart.
# NOT an installed CNI, OCI, Secret, or real-model qualification (#164).
set -euo pipefail
command -v helm >/dev/null || { echo "helm CLI required" >&2; exit 2; }
chart=k8s/helm/gg-core
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

render() {
    local name="$1"
    shift
    helm template gg-core "$chart" --namespace gg-core "$@" > "$tmp/$name.yaml"
}

assert_count() {
    local file="$1" pattern="$2" expected="$3" actual
    actual=$(grep -Ec "$pattern" "$tmp/$file.yaml" || true)
    if [[ "$actual" -ne "$expected" ]]; then
        echo "$file: pattern [$pattern] expected $expected, found $actual" >&2
        exit 1
    fi
}

assert_contains() {
    local file="$1" needle="$2"
    grep -Fq "$needle" "$tmp/$file.yaml" || {
        echo "$file: missing [$needle]" >&2
        exit 1
    }
}

# Check the rendered serving-container defaults, not just the values source.
# These cases leave the optional privileged socket init disabled.
assert_hardened() {
    local file="$1" expected="$2"
    assert_count "$file" '^kind: Deploymentrender default
assert_hardened default 1
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_hardened canary 3
assert_count canary '^kind: NetworkPolicy
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_hardened bluegreen 3
assert_count bluegreen '^kind: NetworkPolicy
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            allowPrivilegeEscalation: falserender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            runAsNonRoot: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            readOnlyRootFilesystem: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^                - ALL$|^              - ALLrender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^              add:' 0
    assert_count "$file" '^            privileged: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 0
}

helm lint "$chart"
render default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            allowPrivilegeEscalation: falserender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            runAsNonRoot: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            readOnlyRootFilesystem: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^                - ALL$|^              - ALLrender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^              add:' 0
    assert_count "$file" '^            privileged: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 0
}

helm lint "$chart"
render default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            allowPrivilegeEscalation: falserender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            runAsNonRoot: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            readOnlyRootFilesystem: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^                - ALL$|^              - ALLrender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^              add:' 0
    assert_count "$file" '^            privileged: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 0
}

helm lint "$chart"
render default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            allowPrivilegeEscalation: falserender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            runAsNonRoot: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^            readOnlyRootFilesystem: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^                - ALL$|^              - ALLrender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 "$expected"
    assert_count "$file" '^              add:' 0
    assert_count "$file" '^            privileged: truerender default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"
 0
}

helm lint "$chart"
render default
assert_count default '^kind: NetworkPolicy$' 1
assert_count default '^kind: Role$' 0
assert_count default '^kind: RoleBinding$' 0
assert_count default '^kind: PrometheusRule$' 0
assert_count default 'grafana-dashboard' 0
assert_count default '^      automountServiceAccountToken: false$' 1
assert_contains default 'ingress: []'
assert_contains default 'egress: []'
assert_contains default 'policyTypes:'

render no_policy --set networkPolicy.enabled=false
assert_count no_policy '^kind: NetworkPolicy$' 0
render no_deny --set networkPolicy.denyAll=false
assert_count no_deny '^kind: NetworkPolicy$' 0

render secret --set-string auth.existingSecretName=gg-core-ipc-auth
assert_count secret 'secretKeyRef:' 1
assert_contains secret 'name: "gg-core-ipc-auth"'
assert_contains secret 'optional: false'
if helm template gg-core "$chart" --namespace gg-core \
    --set-string auth.existingSecretName=gg-core-ipc-auth \
    --set-string auth.secretKey='' > "$tmp/invalid.yaml" 2>/dev/null; then
    echo "missing auth Secret key must fail Helm rendering" >&2
    exit 1
fi

render canary --set canary.enabled=true \
    --set-string canary.canary.version=source-test
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 3
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 3

render monitoring --set monitoring.grafana.dashboard.enabled=true \
    --set monitoring.prometheus.rules.enabled=true
assert_count monitoring '^kind: PrometheusRule$' 1
assert_contains monitoring 'grafana-dashboard'
render rbac --set rbac.create=true
assert_count rbac '^kind: Role$' 1
assert_count rbac '^kind: RoleBinding$' 1

# GPU resources must coexist with CPU/memory in every serving variant.
render gpu --set gpu.enabled=true --set gpu.count=2
assert_count gpu '^            limits:$' 1
assert_count gpu '^              nvidia\.com/gpu: "?2"?$' 1
assert_count gpu '^              cpu: "?2"?$' 1
assert_count gpu '^              memory: 4Gi$' 1
assert_count default 'nvidia\.com/gpu:' 0
render gpu_canary --set gpu.enabled=true --set gpu.count=2 \
    --set canary.enabled=true --set-string canary.canary.version=source-test
assert_count gpu_canary '^            limits:$' 3
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_canary '^              cpu: "?2"?$' 3
assert_count gpu_canary '^              memory: 4Gi$' 3
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 3
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 3
assert_count gpu_bluegreen '^              cpu: "?2"?$' 1
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 1
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
for field in limits requests; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 \
        --set "resources.${field}.nvidia\\.com/gpu=3" > "$tmp/conflict.yaml" 2>"$tmp/conflict.err"; then
        echo "conflicting explicit GPU $field must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq 'conflicts with gpu.count' "$tmp/conflict.err"
done
if helm template gg-core "$chart" --namespace gg-core \
    --set gpu.enabled=true --set gpu.count=0 > "$tmp/invalid-gpu.yaml" 2>"$tmp/invalid-gpu.err"; then
    echo "zero GPU count must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'gpu.count must be a positive integer' "$tmp/invalid-gpu.err"

# Prevent native/reserved resource aliases even without explicit limits.
for name in cpu memory ephemeral-storage hugepages-2Mi kubernetes.io/gpu \
    requests.vendor.com/gpu vendor.kubernetes.io/gpu vendor.com/ vendor.com/gpu/extra; do
    if helm template gg-core "$chart" --namespace gg-core \
        --set gpu.enabled=true --set gpu.count=2 --set resources=null \
        --set-string "gpu.resourceType=$name" > "$tmp/invalid-name.yaml" 2>"$tmp/invalid-name.err"; then
        echo "invalid GPU resource name $name must fail Helm rendering" >&2
        exit 1
    fi
    grep -Fq "gpu.resourceType must be a nonreserved domain-qualified device resource" "$tmp/invalid-name.err"
done
render gpu_amd --set gpu.enabled=true --set gpu.count=2 --set-string gpu.resourceType=amd.com/gpu
assert_count gpu_amd '^              amd\.com/gpu: "?2"?$' 1
assert_count gpu_amd '^              cpu: "?2"?$' 1
assert_count gpu_amd '^              memory: 4Gi$' 1
render gpu_disabled_alias --set gpu.enabled=false --set-string gpu.resourceType=cpu
assert_count gpu_disabled_alias '^              cpu: "?2"?$' 1
assert_count gpu_disabled_alias '^              memory: 4Gi$' 1
assert_count gpu_disabled_alias 'nvidia\.com/gpu:' 0

echo "PASS: Helm source rendering matrix (NOT installed qualification)"

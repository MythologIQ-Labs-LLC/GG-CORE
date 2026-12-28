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

# Every pair of rendered Deployments must have disjoint Pod selectors (#164).
assert_disjoint() {
    python3 "$(dirname "$0")/helm_selector_overlap.py" "$tmp/$1.yaml" >/dev/null || {
        echo "$1: overlapping Deployment selectors" >&2
        exit 1
    }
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
    assert_count "$file" '^kind: Deployment$' "$expected"
    assert_count "$file" '^            allowPrivilegeEscalation: false$' "$expected"
    assert_count "$file" '^            runAsNonRoot: true$' "$expected"
    assert_count "$file" '^            readOnlyRootFilesystem: true$' "$expected"
    assert_count "$file" '^                - ALL$|^              - ALL$' "$expected"
    assert_count "$file" '^              add:' 0
    assert_count "$file" '^            privileged: true$' 0
}

helm lint "$chart"
render default
assert_hardened default 1
assert_count default '^          startupProbe:$' 1
render no_startup --set probes.startup.enabled=false
assert_count no_startup '^          startupProbe:$' 0
assert_disjoint no_startup
assert_disjoint default
# One Deployment selector in default mode (its byte-identity with chart 0.8.1
# is recorded in docs/operations/K8S_ROLLOUT_SELECTOR_MIGRATION.md).
assert_count default '^  selector:$' 1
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
assert_hardened canary 2
assert_count canary '^          startupProbe:$' 2
assert_disjoint canary
assert_count canary '^kind: NetworkPolicy$' 1
assert_count canary '^      automountServiceAccountToken: false$' 2
render bluegreen --set bluegreen.enabled=true \
    --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green
assert_hardened bluegreen 2
assert_count bluegreen '^          startupProbe:$' 2
assert_disjoint bluegreen
assert_count bluegreen '^kind: NetworkPolicy$' 1
assert_count bluegreen '^      automountServiceAccountToken: false$' 2
if helm template gg-core "$chart" --namespace gg-core \
    --set canary.enabled=true --set-string canary.canary.version=source-test \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green > "$tmp/both.yaml" 2>"$tmp/both.err"; then
    echo "canary and bluegreen together must fail Helm rendering" >&2
    exit 1
fi
grep -Fq 'mutually exclusive' "$tmp/both.err"

# Termination and confined preload were added after the original render
# matrix. Assert the effective values in every serving variant, and fail on
# invalid explicit values rather than accidentally accepting a zero cast.
assert_stop_budget() {
    local file="$1" count="$2" grace="$3" drain="$4" actual
    assert_count "$file" "^      terminationGracePeriodSeconds: $grace$" "$count"
    actual=$(awk -v wanted="$drain" '
        /^            - name: GG_CORE_SHUTDOWN_TIMEOUT$/ {
            if (getline > 0 && $1 == "value:" && $2 == sprintf("%c%s%c", 34, wanted, 34) && NF == 2) n++
        }
        END {print n+0}
    ' "$tmp/$file.yaml")
    if [[ "$actual" -ne "$count" ]]; then
        echo "$file: expected $count daemon drain values of $drain, found $actual" >&2
        exit 1
    fi
}

assert_no_preload() {
    assert_count "$1" '^          workingDir:' 0
    assert_count "$1" '^            - --model$|^            - --model-id$' 0
}

assert_preload() {
    local file="$1" count="$2"
    assert_count "$file" '^          workingDir: "/var/lib/gg-core"$' "$count"
    assert_count "$file" '^            - --model$' "$count"
    assert_count "$file" '^            - "models/fixture.gguf"$' "$count"
    assert_count "$file" '^            - --model-id$' "$count"
    assert_count "$file" '^            - "fixture"$' "$count"
    assert_count "$file" '^              mountPath: /var/lib/gg-core/models$' "$count"
}

assert_invalid_render() {
    local message="$1"
    shift
    if helm template gg-core "$chart" --namespace gg-core "$@" > "$tmp/invalid-model.yaml" 2>"$tmp/invalid-model.err"; then
        echo "expected Helm render failure: $message" >&2
        exit 1
    fi
    grep -Fq "$message" "$tmp/invalid-model.err"
}

preload_flags=(
    --set-string models.mountPath=/var/lib/gg-core/models
    --set-string models.preload.file=fixture.gguf
    --set-string models.preload.id=fixture
    --set terminationGracePeriodSeconds=46
    --set config.shutdownTimeout=45
)
for mode in default canary bluegreen; do
    count=2
    mode_flags=()
    case "$mode" in
        default) count=1 ;;
        canary) mode_flags=(--set canary.enabled=true --set-string canary.canary.version=source-test) ;;
        bluegreen) mode_flags=(--set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue --set-string bluegreen.green.version=source-test-green) ;;
    esac
    assert_stop_budget "$mode" "$count" 45 30
    assert_no_preload "$mode"
    render "preload_$mode" "${mode_flags[@]}" "${preload_flags[@]}"
    assert_stop_budget "preload_$mode" "$count" 46 45
    assert_preload "preload_$mode" "$count"
    assert_hardened "preload_$mode" "$count"
    assert_disjoint "preload_$mode"
    assert_invalid_render 'terminationGracePeriodSeconds must exceed config.shutdownTimeout' \
        "${mode_flags[@]}" --set terminationGracePeriodSeconds=30
    assert_invalid_render 'config.shutdownTimeout must be a positive decimal integer' \
        "${mode_flags[@]}" --set-string config.shutdownTimeout=invalid
    assert_invalid_render 'models.preload.id is required with models.preload.file' \
        "${mode_flags[@]}" --set-string models.preload.file=fixture.gguf
done

for bad in 0 -1 '' 1.5 30s 01; do
    assert_invalid_render 'terminationGracePeriodSeconds must be a positive integer' \
        --set-string "terminationGracePeriodSeconds=$bad"
    assert_invalid_render 'config.shutdownTimeout must be a positive decimal integer' \
        --set-string "config.shutdownTimeout=$bad"
done
render budget_ten --set-string terminationGracePeriodSeconds=10 --set-string config.shutdownTimeout=9
assert_stop_budget budget_ten 1 10 9
assert_invalid_render 'terminationGracePeriodSeconds must fit a signed 64-bit integer' \
    --set-string terminationGracePeriodSeconds=9223372036854775808
assert_invalid_render 'terminationGracePeriodSeconds must exceed config.shutdownTimeout' \
    --set terminationGracePeriodSeconds=9 --set config.shutdownTimeout=10
assert_invalid_render 'terminationGracePeriodSeconds must exceed config.shutdownTimeout' \
    --set-string config.shutdownTimeout=18446744073709551615
assert_invalid_render 'models.preload.file must be a plain file name' \
    --set-string models.preload.id=fixture
assert_invalid_render 'models.preload.file must be a plain file name' \
    --set-string models.preload.id=fixture --set-string models.preload.file=../fixture.gguf
assert_invalid_render 'models.preload requires models.mountPath' \
    --set-string models.mountPath=/weights --set-string models.preload.id=fixture \
    --set-string models.preload.file=fixture.gguf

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
assert_count gpu_canary '^            limits:$' 2
assert_count gpu_canary '^              nvidia\.com/gpu: "?2"?$' 2
assert_count gpu_canary '^              cpu: "?2"?$' 2
assert_count gpu_canary '^              memory: 4Gi$' 2
assert_disjoint gpu_canary
render gpu_bluegreen --set gpu.enabled=true --set gpu.count=2 \
    --set bluegreen.enabled=true --set-string bluegreen.blue.version=source-test-blue \
    --set-string bluegreen.green.version=source-test-green \
    --set-string bluegreen.blue.resources.limits.cpu=3 \
    --set-string bluegreen.blue.resources.limits.memory=6Gi \
    --set-string bluegreen.green.resources.limits.cpu=4 \
    --set-string bluegreen.green.resources.limits.memory=8Gi
assert_count gpu_bluegreen '^            limits:$' 2
assert_count gpu_bluegreen '^              nvidia\.com/gpu: "?2"?$' 2
assert_count gpu_bluegreen '^              cpu: "?2"?$' 0
assert_count gpu_bluegreen '^              cpu: "?3"?$' 1
assert_count gpu_bluegreen '^              cpu: "?4"?$' 1
assert_count gpu_bluegreen '^              memory: 4Gi$' 0
assert_count gpu_bluegreen '^              memory: 6Gi$' 1
assert_count gpu_bluegreen '^              memory: 8Gi$' 1
assert_disjoint gpu_bluegreen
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

{{/*
Expand the name of the chart.
*/}}
{{- define "gg-core.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/*
Create a default fully qualified app name.
*/}}
{{- define "gg-core.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- $name := default .Chart.Name .Values.nameOverride }}
{{- if contains $name .Release.Name }}
{{- .Release.Name | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}
{{- end }}

{{/*
Create chart name and version as used by the chart label.
*/}}
{{- define "gg-core.chart" -}}
{{- printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/*
Common labels
*/}}
{{- define "gg-core.labels" -}}
helm.sh/chart: {{ include "gg-core.chart" . }}
{{ include "gg-core.selectorLabels" . }}
{{- if .Chart.AppVersion }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
{{- end }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end }}

{{/*
Selector labels
*/}}
{{- define "gg-core.selectorLabels" -}}
app.kubernetes.io/name: {{ include "gg-core.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{/*
Create the name of the service account to use
*/}}
{{- define "gg-core.serviceAccountName" -}}
{{- if .Values.serviceAccount.create }}
{{- default (include "gg-core.fullname" .) .Values.serviceAccount.name }}
{{- else }}
{{- default "default" .Values.serviceAccount.name }}
{{- end }}
{{- end }}

{{/* Bounded-capability root init: make the emptyDir owner UID match the daemon. */}}
{{- define "gg-core.socketInitContainer" -}}
- name: prepare-socket-dir
  image: "{{ .root.Values.image.repository }}:{{ .tag }}"
  imagePullPolicy: {{ .root.Values.image.pullPolicy }}
  command:
    - /app/gg-core
  args:
    - prepare-k8s-socket-dir
    - --uid
    - {{ required "securityContext.runAsUser must be a non-root UID" .root.Values.securityContext.runAsUser | quote }}
  env:
    - name: GG_CORE_SOCKET_PATH
      value: {{ .root.Values.config.socketPath | quote }}
  securityContext:
    runAsUser: 0
    runAsNonRoot: false
    readOnlyRootFilesystem: true
    allowPrivilegeEscalation: false
    capabilities:
      drop: ["ALL"]
      add: ["CHOWN"]
  volumeMounts:
    - name: socket
      mountPath: /var/run/gg-core
{{- end -}}

{{/* Existing namespaced auth Secret. NEVER render a plaintext token value. */}}
{{- define "gg-core.authTokenEnv" -}}
{{- if .Values.auth.existingSecretName -}}
- name: CORE_AUTH_TOKEN
  valueFrom:
    secretKeyRef:
      name: {{ .Values.auth.existingSecretName | quote }}
      key: {{ required "auth.secretKey is required with auth.existingSecretName" .Values.auth.secretKey | quote }}
      optional: false
{{- end -}}
{{- end -}}

{{/* Render a single resource map; do not mutate shared Helm values. */}}
{{- define "gg-core.resources" -}}
{{- $resources := deepCopy (default (dict) .resources) -}}
{{- if .gpu.enabled -}}
{{- $name := required "gpu.resourceType is required when GPU is enabled" .gpu.resourceType -}}
{{- if or (not (regexMatch "^[a-z0-9]([a-z0-9.-]*[a-z0-9])?/[A-Za-z0-9]([A-Za-z0-9_.-]*[A-Za-z0-9])?$" $name)) (contains "kubernetes.io/" $name) (hasPrefix "requests." $name) -}}
{{- fail "gpu.resourceType must be a nonreserved domain-qualified device resource" -}}
{{- end -}}
{{- $count := toString .gpu.count -}}
{{- if not (regexMatch "^[1-9][0-9]*$" $count) -}}
{{- fail "gpu.count must be a positive integer" -}}
{{- end -}}
{{- $limits := default (dict) $resources.limits -}}
{{- $requests := default (dict) $resources.requests -}}
{{- if and (hasKey $limits $name) (ne (toString (get $limits $name)) $count) -}}
{{- fail "explicit GPU limit conflicts with gpu.count" -}}
{{- end -}}
{{- if and (hasKey $requests $name) (ne (toString (get $requests $name)) $count) -}}
{{- fail "explicit GPU request conflicts with gpu.count" -}}
{{- end -}}
{{- $_ := set $limits $name $count -}}
{{- $_ := set $resources "limits" $limits -}}
{{- end -}}
{{- toYaml $resources -}}
{{- end -}}

{{/* Startup checks daemon liveness, not model readiness. */}}
{{- define "gg-core.startupProbe" -}}
{{- if .Values.probes.startup.enabled -}}
startupProbe:
  exec:
    command:
      - /app/gg-core
      - live
  initialDelaySeconds: {{ .Values.probes.startup.initialDelaySeconds }}
  periodSeconds: {{ .Values.probes.startup.periodSeconds }}
  timeoutSeconds: {{ .Values.probes.startup.timeoutSeconds }}
  failureThreshold: {{ .Values.probes.startup.failureThreshold }}
{{- end -}}
{{- end -}}

{{/* Paths passed to serve are relative to the process working directory. */}}
{{- define "gg-core.preloadArgs" -}}
{{- with .Values.models.preload }}
{{- if or (not (regexMatch "^[A-Za-z0-9_][A-Za-z0-9_.-]*$" (default "" .file))) (not (regexMatch "^[A-Za-z0-9_][A-Za-z0-9_-]*$" (default "" .id))) }}
{{- fail "models.preload requires a model filename and id" }}
{{- end }}
- --model
- {{ .file | quote }}
- --model-id
- {{ .id | quote }}
{{- end }}
{{- end }}

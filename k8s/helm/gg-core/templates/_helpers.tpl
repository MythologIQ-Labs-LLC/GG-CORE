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

{{/*
Pod stop budget. The kubelet sends SIGTERM, the daemon drains for at most
config.shutdownTimeout seconds, then SIGKILL follows at the end of this period.
A period that does not exceed the drain would cut in-flight requests off.
*/}}
{{- define "gg-core.terminationGracePeriodSeconds" -}}
{{- $grace := toString .Values.terminationGracePeriodSeconds -}}
{{- if not (regexMatch "^[1-9][0-9]*$" $grace) -}}
{{- fail "terminationGracePeriodSeconds must be a positive integer" -}}
{{- end -}}
{{- if or (gt (len $grace) 19) (and (eq (len $grace) 19) (gt $grace "9223372036854775807")) -}}
{{- fail "terminationGracePeriodSeconds must fit a signed 64-bit integer" -}}
{{- end -}}
{{- $drain := toString .Values.config.shutdownTimeout -}}
{{- if not (regexMatch "^[1-9][0-9]*$" $drain) -}}
{{- fail "config.shutdownTimeout must be a positive decimal integer" -}}
{{- end -}}
{{- /* Compare canonical decimal strings by length then digits. Never cast invalid
     text to zero or overflow; the strict runtime expects the same positive
     decimal drain value that the chart passes through the environment. */ -}}
{{- if or (lt (len $grace) (len $drain)) (and (eq (len $grace) (len $drain)) (le $grace $drain)) -}}
{{- fail "terminationGracePeriodSeconds must exceed config.shutdownTimeout" -}}
{{- end -}}
{{- $grace -}}
{{- end -}}

{{/*
One pre-staged model for `serve`. The daemon only loads paths under models/
relative to its working directory, so the operator volume must be mounted at
a directory named "models" and the container runs from its parent. The chart
never downloads, copies or generates a model.
*/}}
{{- define "gg-core.preloadChecked" -}}
{{- $preload := default (dict) .Values.models.preload -}}
{{- if or $preload.file $preload.id -}}
{{- if not (regexMatch "^(/[A-Za-z0-9_][A-Za-z0-9_.-]*)*/models$" (toString .Values.models.mountPath)) -}}
{{- fail "models.preload requires models.mountPath to be an absolute path whose last element is models" -}}
{{- end -}}
{{- if not (regexMatch "^[A-Za-z0-9_][A-Za-z0-9_.-]*$" (toString (default "" $preload.file))) -}}
{{- fail "models.preload.file must be a plain file name at the root of the model volume" -}}
{{- end -}}
{{- if not (regexMatch "^[A-Za-z0-9_][A-Za-z0-9_.-]*$" (toString (default "" $preload.id))) -}}
{{- fail "models.preload.id is required with models.preload.file" -}}
{{- end -}}
true
{{- end -}}
{{- end -}}

{{- define "gg-core.preloadWorkingDir" -}}
{{- if include "gg-core.preloadChecked" . -}}
workingDir: {{ dir (toString .Values.models.mountPath) | quote }}
{{- end -}}
{{- end -}}

{{- define "gg-core.preloadArgs" -}}
{{- if include "gg-core.preloadChecked" . -}}
- --model
- {{ printf "models/%s" (toString .Values.models.preload.file) | quote }}
- --model-id
- {{ toString .Values.models.preload.id | quote }}
{{- end -}}
{{- end -}}

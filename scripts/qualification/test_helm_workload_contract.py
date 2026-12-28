"""Static source contract for the Helm serving workloads (#164).

Reads the chart templates as text. This is NOT `helm template`, and it is not
installed Kubernetes evidence: it only pins that every serving Deployment
carries the stop budget and the model-delivery hooks, and that the helper's
path rules reject anything outside the confined models/ directory.
"""
import re
import unittest
from pathlib import Path

CHART = Path(__file__).resolve().parents[2] / "k8s" / "helm" / "gg-core"
WORKLOADS = {"deployment.yaml": 1, "canary-deployment.yaml": 2,
             "bluegreen-deployment.yaml": 2}
GRACE = ('      terminationGracePeriodSeconds: '
         '{{ include "gg-core.terminationGracePeriodSeconds" . }}')
WORKDIR = '          {{- include "gg-core.preloadWorkingDir" . | nindent 10 }}'
ARGS = ('          args:\n            - serve\n'
        '            {{- include "gg-core.preloadArgs" . | nindent 12 }}\n')
DRAIN_ENV = ('            - name: GG_CORE_SHUTDOWN_TIMEOUT\n'
             '              value: "{{ .Values.config.shutdownTimeout }}"\n')


def read(relative):
    return (CHART / relative).read_text(encoding="utf-8").replace("\r\n", "\n")


def deployments(text):
    """Each Deployment document of a template, from its `kind:` line on."""
    return text.split("kind: Deployment\n")[1:]


def pod_spec_head(document):
    """Pod-spec lines before the container list, or None when absent."""
    match = re.search(r"\n    spec:\n(.*?)\n      containers:\n", document, re.S)
    return match.group(1) if match else None


def problems(document):
    """Contract violations of one Deployment document."""
    found = []
    head = pod_spec_head(document)
    if head is None or head.split("\n").count(GRACE) != 1:
        found.append("grace period missing from the Pod spec")
    if len(re.findall(r"^\s*terminationGracePeriodSeconds:", document, re.M)) != 1:
        found.append("grace period not rendered exactly once")
    if document.count(WORKDIR + "\n          args:\n") != 1:
        found.append("preload working directory missing")
    if document.count(ARGS) != 1 or document.count("- serve") != 1:
        found.append("preload arguments missing after serve")
    if document.count(DRAIN_ENV) != 1:
        found.append("drain timeout not passed to the daemon")
    return found


def scalar(text, key, indent=""):
    match = re.search(rf"^{indent}{key}:[ \t]*([^#\n]*)", text, re.M)
    return match.group(1).strip().strip('"') if match else None


def helper_patterns(name):
    """regexMatch literals inside one named helper of _helpers.tpl."""
    body = read("templates/_helpers.tpl").split(f'define "{name}"')[1]
    body = body.split("{{- define ")[0]
    return re.findall(r'regexMatch "([^"]+)"', body)


class WorkloadContract(unittest.TestCase):
    def test_every_serving_deployment_meets_the_contract(self):
        for name, expected in WORKLOADS.items():
            docs = deployments(read(f"templates/{name}"))
            self.assertEqual(len(docs), expected, name)
            for index, document in enumerate(docs):
                with self.subTest(template=name, deployment=index):
                    self.assertEqual(problems(document), [])

    def test_checker_rejects_each_omission(self):
        document = deployments(read("templates/canary-deployment.yaml"))[1]
        self.assertEqual(problems(document), [])
        mutations = {
            "grace period missing": document.replace(GRACE + "\n", ""),
            "grace period not rendered": document.replace(
                "      containers:\n", "      containers:\n" + GRACE + "\n", 1),
            "working directory": document.replace(WORKDIR + "\n", ""),
            "preload arguments": document.replace(ARGS, ARGS.split("{{")[0]),
            "drain timeout": document.replace(DRAIN_ENV, ""),
        }
        for expected, mutated in mutations.items():
            with self.subTest(expected=expected):
                self.assertNotEqual(mutated, document)
                self.assertTrue(any(expected in p for p in problems(mutated)),
                                problems(mutated))

    def test_grace_period_on_container_level_is_not_accepted(self):
        document = deployments(read("templates/deployment.yaml"))[0]
        moved = document.replace(GRACE + "\n", "").replace(
            "          args:\n", "    " + GRACE + "\n          args:\n")
        self.assertIn("grace period missing from the Pod spec", problems(moved))


class GracePeriod(unittest.TestCase):
    def test_default_exceeds_the_default_drain(self):
        values = read("values.yaml")
        grace = int(scalar(values, "terminationGracePeriodSeconds"))
        drain = int(scalar(values, "shutdownTimeout", indent="  "))
        self.assertGreater(grace, drain)

    def test_helper_checks_both_effective_values_before_comparison(self):
        body = read("templates/_helpers.tpl").split(
            'define "gg-core.terminationGracePeriodSeconds"')[1].split("{{- define ")[0]
        self.assertIn('$drain := toString .Values.config.shutdownTimeout', body)
        self.assertIn('regexMatch "^[1-9][0-9]*$" $grace', body)
        self.assertIn('regexMatch "^[1-9][0-9]*$" $drain', body)
        self.assertIn('gt (len $grace) 19', body)
        self.assertIn('and (eq (len $grace) 19) (gt $grace "9223372036854775807")', body)
        self.assertIn('or (lt (len $grace) (len $drain)) '
                      '(and (eq (len $grace) (len $drain)) (le $grace $drain))', body)
        self.assertNotRegex(body, r"\b(?:int|int64|atoi|default|float64)\s")
        self.assertEqual(body.count("{{- fail "), 4)

    def test_helper_decimal_comparison_boundaries_reference(self):
        """Reference for canonical decimal length/digit comparison, not Helm."""
        grace_pattern, drain_pattern = helper_patterns("gg-core.terminationGracePeriodSeconds")

        def accepts(grace, drain):
            if not re.fullmatch(grace_pattern, grace) or not re.fullmatch(drain_pattern, drain):
                return False
            if len(grace) > 19 or (len(grace) == 19 and grace > "9223372036854775807"):
                return False
            return len(grace) > len(drain) or (len(grace) == len(drain) and grace > drain)

        for bad in ("0", "-1", "1.5", "", "30s", "<nil>", "01", " 1", "1\n"):
            with self.subTest(bad=repr(bad)):
                self.assertFalse(accepts(bad, "1"))
                self.assertFalse(accepts("45", bad))
        for grace, drain in (("30", "30"), ("29", "30"), ("9", "10"),
                             ("9223372036854775808", "1"),
                             ("999999999999999999999", "1"),
                             ("9223372036854775807", "18446744073709551615")):
            self.assertFalse(accepts(grace, drain), (grace, drain))
        for grace, drain in (("45", "30"), ("10", "9"), ("46", "45"),
                             ("9223372036854775807", "9223372036854775806")):
            self.assertTrue(accepts(grace, drain), (grace, drain))

    def test_examples_do_not_lower_the_default_below_their_drain(self):
        for path in sorted((CHART / "examples").glob("values-*.yaml")):
            text = path.read_text(encoding="utf-8")
            grace = scalar(text, "terminationGracePeriodSeconds") or "45"
            drain = scalar(text, "shutdownTimeout", indent="  ") or "30"
            with self.subTest(example=path.name):
                self.assertGreater(int(grace), int(drain))


class ModelDelivery(unittest.TestCase):
    def setUp(self):
        self.mount, self.file, self.model_id = helper_patterns("gg-core.preloadChecked")

    def test_preload_is_off_by_default(self):
        block = read("values.yaml").split("\n  preload:\n")[1]
        self.assertTrue(block.startswith('    file: ""\n    id: ""\n'))

    def test_file_must_be_a_plain_name(self):
        for bad in ("", "../m.gguf", "a/b.gguf", "/models/m.gguf", ".hidden",
                    "-flag", "m.gguf\n--model", "m gguf", "http://x/m.gguf", "m,n"):
            self.assertIsNone(re.fullmatch(self.file, bad), repr(bad))
        for good in ("m.gguf", "qwen2.5-0.5b-instruct-q4_k_m.gguf"):
            self.assertIsNotNone(re.fullmatch(self.file, good), good)

    def test_model_id_is_required_and_plain(self):
        for bad in ("", "a b", "a/b", "-x", "--model"):
            self.assertIsNone(re.fullmatch(self.model_id, bad), repr(bad))
        self.assertIsNotNone(re.fullmatch(self.model_id, "local-model"))

    def test_mount_must_be_a_directory_named_models(self):
        for bad in ("/weights", "models", "/models/", "/a/../models", "/models/x",
                    "", "/a//models"):
            self.assertIsNone(re.fullmatch(self.mount, bad), repr(bad))
        for good in ("/models", "/var/lib/gg-core/models"):
            self.assertIsNotNone(re.fullmatch(self.mount, good), good)

    def test_patterns_are_anchored(self):
        for pattern in (self.mount, self.file, self.model_id):
            self.assertTrue(pattern.startswith("^") and pattern.endswith("$"), pattern)

    def test_argument_is_confined_to_the_models_directory(self):
        helpers = read("templates/_helpers.tpl")
        args = helpers.split('define "gg-core.preloadArgs"')[1].split("{{- define ")[0]
        self.assertIn('printf "models/%s"', args)
        self.assertIn('include "gg-core.preloadChecked"', args)
        workdir = helpers.split('define "gg-core.preloadWorkingDir"')[1].split(
            "{{- define ")[0]
        self.assertIn("workingDir: {{ dir (toString .Values.models.mountPath)", workdir)

    def test_model_volume_stays_read_only_and_operator_provided(self):
        for name, expected in WORKLOADS.items():
            text = read(f"templates/{name}")
            mount = ("            - name: models\n"
                     "              mountPath: {{ .Values.models.mountPath }}\n"
                     "              readOnly: true\n")
            claim = ("        - name: models\n          persistentVolumeClaim:\n"
                     "            claimName: {{ .Values.models.pvcName }}\n")
            self.assertEqual(text.count(mount), expected, name)
            self.assertEqual(text.count(claim), expected, name)

    def test_chart_has_no_fetching_container_or_network_source(self):
        fetchers = re.compile(r"curl|wget|https?://|s3://|git clone|huggingface|"
                              r"hostPath|containerPort|hostNetwork", re.I)
        names = list(WORKLOADS) + ["_helpers.tpl"]
        for name in names:
            text = read(f"templates/{name}")
            self.assertIsNone(fetchers.search(text), name)
            self.assertEqual(text.count("initContainers:"),
                             text.count("{{- if .Values.socketVolumeInit.enabled }}"), name)
        helpers = read("templates/_helpers.tpl")
        self.assertEqual(helpers.count("- name: prepare-socket-dir"), 1)
        self.assertEqual(len(re.findall(r"^- name: ", helpers, re.M)), 2)  # init + token env


class Examples(unittest.TestCase):
    def test_socket_init_deviation_is_explained_where_it_is_enabled(self):
        self.assertEqual(scalar(read("values.yaml").split("\nsocketVolumeInit:\n")[1],
                                "enabled", indent="  "), "false")
        for path in sorted((CHART / "examples").glob("values-*.yaml")):
            text = path.read_text(encoding="utf-8")
            enabled = scalar(text.split("\nsocketVolumeInit:\n")[1], "enabled", indent="  ")
            with self.subTest(example=path.name):
                self.assertEqual(enabled, "true")
                self.assertIn("DIFFERS FROM THE CHART DEFAULT", text)
                self.assertIn("K8S_IPC_ONLY_OPERATION.md", text)


if __name__ == "__main__":
    unittest.main()

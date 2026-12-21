"""Controls for helm_selector_overlap.py on synthetic `helm template` output."""
import unittest

import helm_selector_overlap as hso


def deployment(name, selector, labels):
    sel = "".join(f"      {k}: {v}\n" for k, v in selector.items())
    lab = "".join(f"        {k}: {v}\n" for k, v in labels.items())
    return (f"---\n# Source: x\napiVersion: apps/v1\nkind: Deployment\nmetadata:\n"
            f"  name: {name}\n  labels:\n    a: b\nspec:\n  replicas: 1\n  selector:\n"
            f"    matchLabels:\n{sel}  template:\n    metadata:\n      labels:\n{lab}"
            f"    spec:\n      containers:\n        - name: c\n")


BASE = {"app.kubernetes.io/name": "gg-core", "app.kubernetes.io/instance": "gg-core"}


def typed(kind):
    return dict(BASE, **{"gg-core.hearthlink.ai/deployment-type": kind})


class Overlap(unittest.TestCase):
    def check(self, text):
        return hso.overlaps(list(hso.deployments(text)))

    def test_parses_selector_and_template_labels(self):
        (name, sel, lab), = hso.deployments(deployment("d", BASE, typed("stable")))
        self.assertEqual((name, sel, lab), ("d", BASE, typed("stable")))

    def test_shared_default_selector_overlaps_typed_pods(self):
        text = deployment("default", BASE, BASE) + deployment("stable", typed("stable"),
                                                              typed("stable"))
        self.assertEqual(self.check(text), ["default selects pods of stable"])

    def test_disjoint_typed_selectors_pass(self):
        text = (deployment("stable", typed("stable"), typed("stable"))
                + deployment("canary", typed("canary"), typed("canary")))
        self.assertEqual(self.check(text), [])

    def test_missing_selector_fails(self):
        self.assertEqual(self.check(deployment("d", {}, BASE)), ["d: no matchLabels"])

    def test_empty_matrix_is_not_disjoint_evidence(self):
        self.assertTrue(self.check("---\nkind: Service\n"))

    def test_selector_must_match_own_pods(self):
        for labels in ({}, typed("blue")):
            with self.subTest(labels=labels):
                self.assertTrue(self.check(deployment("d", typed("green"), labels)))

    def test_duplicate_deployment_names_are_not_ignored(self):
        self.assertTrue(self.check(deployment("d", BASE, BASE) * 2))

    def test_find_does_not_borrow_labels_from_later_sibling(self):
        text = deployment("d", BASE, BASE).replace(
            "    metadata:\n      labels:", "    metadata:\n    other:\n      labels:")
        self.assertTrue(self.check(text))

    def test_single_quoted_labels_match_unquoted(self):
        text = deployment("first", {"app": "'a'"}, {"app": "'a'"})
        text += deployment("second", {"app": "a"}, {"app": "a"})
        self.assertEqual(len(self.check(text)), 2)

    def test_non_deployments_are_ignored(self):
        text = "---\nkind: Service\nmetadata:\n  name: s\nspec:\n  selector:\n    a: b\n"
        self.assertEqual(list(hso.deployments(text)), [])


if __name__ == "__main__":
    unittest.main()

"""D4 candidate identity only. No source admission or cargo-deny waiver.

Python 3.11+. Run against a checkout with unittest. To also check the
resolved graph, pass a cargo metadata --locked --all-features --format-version 1
JSON file as the sole argument when executing this module directly.
"""
import json
from pathlib import Path
import sys
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
URL = "https://github.com/dialai-ca/llama-cpp-rs"
REV = "8057364c9055b371cd81a5a37d4b3c1cf5e7df7b"
NATIVE = "1579b02545274244eb159d204218d8dfab37baf0"
SOURCE = f"git+{URL}?rev={REV}#{REV}"
NAMES = ("llama-cpp-2", "llama-cpp-sys-2")


def check_graph(packages):
    # Count duplicates. A matching entry must not hide a second resolution.
    actual = sorted((p["name"], p["version"], p.get("source") or "")
                    for p in packages if p["name"] in NAMES or (p.get("source") or "").startswith("git+"))
    if actual != sorted((name, "0.1.162", SOURCE) for name in NAMES):
        raise ValueError("D4 Git package identity differs from reviewed candidate")


def check_manifest(dep):
    if dep != {"git": URL, "rev": REV, "optional": True}:
        raise ValueError("D4 binding declaration changed")


class CandidateIdentity(unittest.TestCase):
    def setUp(self):
        runtime = ROOT / "core-runtime"
        self.dep = tomllib.loads((runtime / "Cargo.toml").read_text("utf-8"))["dependencies"][NAMES[0]]
        self.packages = tomllib.loads((runtime / "Cargo.lock").read_text("utf-8"))["package"]

    def test_checkout(self):
        check_manifest(self.dep)
        check_graph(self.packages)
        lines = (ROOT / "NOTICE").read_text("utf-8").splitlines()
        self.assertIn(f"{URL}/tree/{REV}", lines)
        self.assertIn(f"https://github.com/ggml-org/llama.cpp/tree/{NATIVE}", lines)

    def test_partial_drift(self):
        for name in NAMES:
            for source in (None, SOURCE.replace(REV, "0"*40, 1), SOURCE.split("#")[0]+"#"+"0"*40):
                with self.subTest(name=name, source=source), self.assertRaises(ValueError):
                    check_graph([dict(p, source=source) if p["name"] == name else p for p in self.packages])

    def test_extra_or_missing(self):
        for name in NAMES + ("other",):
            with self.assertRaises(ValueError):
                check_graph(self.packages + [dict(name=name, version="0.1.162", source=SOURCE)])
        with self.assertRaises(ValueError):
            check_graph([p for p in self.packages if p["name"] != NAMES[1]])

    def test_declaration_drift(self):
        for change in (dict(branch="main"), dict(rev=REV[:8]), dict(git=URL+".git")):
            with self.assertRaises(ValueError):
                check_manifest(dict(self.dep, **change))


if __name__ == "__main__":
    if len(sys.argv) == 2:
        check_graph(json.loads(Path(sys.argv.pop()).read_bytes())["packages"])
    unittest.main()

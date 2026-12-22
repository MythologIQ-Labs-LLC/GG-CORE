import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import d4_native_source as d
from test_d4_source_identity import NAMES, SOURCE


class NativeSource(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "llama.cpp"
        self.root.mkdir()
        self.file = self.root / "a.cpp"
        self.file.write_bytes(b"original")

    def test_content_and_path_changes(self):
        expected = d.inventory(self.root)
        self.file.write_bytes(b"modified")
        self.assertNotEqual(expected, d.inventory(self.root))
        self.file.write_bytes(b"original")
        self.file.rename(self.root / "b.cpp")
        self.assertNotEqual(expected, d.inventory(self.root))

    def test_git_bookkeeping_only(self):
        expected = d.inventory(self.root)
        (self.root / ".git").write_bytes(b"metadata")
        self.assertEqual(expected, d.inventory(self.root))
        (self.root / ".other").touch()
        self.assertNotEqual(expected, d.inventory(self.root))

    def test_only_empty_regular_root_marker_is_ignored(self):
        expected = d.inventory(self.root)
        marker = self.root / ".cargo-ok"
        marker.touch()
        self.assertEqual(expected, d.inventory(self.root))
        marker.write_bytes(b"x")
        with self.assertRaises(ValueError):
            d.inventory(self.root)
        marker.unlink()
        marker.mkdir()
        with self.assertRaises(ValueError):
            d.inventory(self.root)
        marker.rmdir()
        folder = self.root / "nested"
        folder.mkdir()
        (folder / marker.name).touch()
        self.assertNotEqual(expected, d.inventory(self.root))

    def test_marker_link_refused(self):
        target = self.root / "empty"
        target.touch()
        try:
            (self.root / ".cargo-ok").symlink_to(target)
        except OSError:
            self.skipTest("symlink creation unavailable")
        with self.assertRaises(ValueError):
            d.inventory(self.root)

    def test_graph_and_inventory(self):
        manifest = self.root.parent / "Cargo.toml"
        manifest.touch()
        graph = [dict(name=n, source=SOURCE, version="0.1.162",
                      manifest_path=str(manifest)) for n in NAMES]
        with self.assertRaises(ValueError):
            d.verify(graph)
        with patch.object(d, "inventory", return_value=(4895, d.PIN)):
            self.assertEqual(d.verify(graph)["native"], d.NATIVE)
            with self.assertRaises(ValueError):
                d.verify(graph[:-1])

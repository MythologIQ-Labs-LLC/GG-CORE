from pathlib import Path
import tempfile
import unittest

from onnx_fixture_pin import require_sibling_tokenizer


class OnnxFixturePin(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.model = self.root / "model.onnx"
        self.model.write_bytes(b"model")
        self.tokenizer = self.root / "tokenizer.json"
        self.tokenizer.write_bytes(b"tokenizer")

    def test_runtime_sibling(self):
        require_sibling_tokenizer(self.model, self.tokenizer)

    def test_wrong_name(self):
        other = self.root / "approved.json"
        other.write_bytes(self.tokenizer.read_bytes())
        with self.assertRaises(ValueError):
            require_sibling_tokenizer(self.model, other)

    def test_missing_sibling(self):
        self.tokenizer.unlink()
        with self.assertRaises(ValueError):
            require_sibling_tokenizer(self.model, self.tokenizer)

    def test_symlink_sibling(self):
        other = self.root / "approved.json"
        other.write_bytes(self.tokenizer.read_bytes())
        self.tokenizer.unlink()
        try:
            self.tokenizer.symlink_to(other)
        except OSError:
            self.skipTest("symlinks unavailable")
        with self.assertRaises(ValueError):
            require_sibling_tokenizer(self.model, other)
        with self.assertRaises(ValueError):
            require_sibling_tokenizer(self.model, self.tokenizer)

    def test_wrong_directory(self):
        other = self.root / "other" / "tokenizer.json"
        other.parent.mkdir()
        other.write_bytes(self.tokenizer.read_bytes())
        with self.assertRaises(ValueError):
            require_sibling_tokenizer(self.model, other)


if __name__ == "__main__":
    unittest.main()

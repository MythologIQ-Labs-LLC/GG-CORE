import unittest

from glimmer_verify import verify


def fixture(mode="true"):
    lines = []
    for n in (2047, 2048, 2049, 2559, 2560, 2561, 6144):
        for size in (8192, 2560):
            lines.append("llama_kv_cache_iswa: creating non-SWA KV cache, size = 8192 cells")
            lines.append(f"llama_kv_cache_iswa: creating     SWA KV cache, size = {size} cells")
        lines.append(f"GG335 prompt={n} matched=16 reduced_build={mode}")
    lines.append("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;")
    return lines


class LogTests(unittest.TestCase):
    def test_complete(self):
        verify(fixture(), True)
        verify(fixture("false"), False)

    def test_wrong_build(self):
        with self.assertRaises(ValueError):
            verify(fixture(), False)

    def test_invalid_events(self):
        lines = fixture()
        for index, old, new in [(0, "8192", "2560"), (3, "2560", "8192"),
                                (4, "16", "15"), (4, "2047", "2048"),
                                (-1, "1 passed", "0 passed"), (-1, "ok", "FAILED")]:
            changed = lines.copy()
            changed[index] = changed[index].replace(old, new)
            with self.subTest(index=index), self.assertRaises(ValueError):
                verify(changed, True)

    def test_missing_or_duplicate(self):
        lines = fixture()
        for i in range(len(lines)):
            for altered in (lines[:i] + lines[i+1:], lines[:i+1] + lines[i:]):
                with self.subTest(index=i), self.assertRaises(ValueError):
                    verify(altered, True)

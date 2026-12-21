import io
import struct
import unittest

from glimmer_chat import InvalidTurn
from glimmer_vocab import BYTE, SPECIAL, TokenTrace, load_vocab


def string(value):
    return struct.pack("<Q", len(value)) + value


def fixture():
    header = struct.pack("<4sIQQ", b"GGUF", 3, 731, 4)
    for key, val in [(b"general.architecture", b"muse-glimmer"),
                     (b"tokenizer.ggml.model", b"gpt2"), (b"tokenizer.ggml.pre", b"llama4")]:
        header += string(key) + struct.pack("<I", 8) + string(val)
    header += string(b"tokenizer.ggml.tokens") + struct.pack("<IIQ", 9, 8, 202048)
    table = dict(SPECIAL)
    table.update({0: b"assistant", 1: "Ġto=self".encode(), 2: b"fixture",
                  3: "Ġto=user".encode(), 4: b"caf", 5: "Ã".encode(), 6: "©".encode()})
    return header + b"".join(string(table.get(i, b"x")) for i in range(202048))


class TokenTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = fixture()
        cls.vocab = load_vocab(io.BytesIO(cls.data))

    def test_vocabulary(self):
        self.assertEqual(set(BYTE.values()), set(range(256)))
        for data in (self.data[:-1], self.data.replace(b"<|message|>", b"<|unknown|>"),
                     self.data.replace(b"llama4", b"llama3")):
            with self.assertRaises(ValueError):
                load_vocab(io.BytesIO(data))

    def test_replay(self):
        trace = TokenTrace(self.vocab, [200000, 200022, 0])
        for token in [1, 200023, 2, 200007, 200022, 0, 3, 200023, 4, 5]:
            trace.sampled(token)
        trace.emitted("caf")
        trace.sampled(6)
        trace.sampled(200008)
        trace.emitted("é")
        trace.complete("café", "café")

    def test_bad_ids(self):
        for token in (True, -1, 200000, 200001, 200018, 202048, 200007):
            with self.assertRaises(InvalidTurn):
                TokenTrace(self.vocab, [200000]).sampled(token)

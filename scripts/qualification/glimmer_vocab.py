"""#335 model-free replay from GGUF v3 vocabulary and sampled token IDs.

Use only the independently SHA256-verified ggml-org Glimmer 1.5 Q4_K_M.
Read metadata only. Do not persist raw generated IDs or intermediate text.
"""

from glimmer_chat import Control, PublicTrace, check_prompt

WIDTH = {0: 1, 1: 1, 2: 2, 3: 2, 4: 4, 5: 4, 6: 4, 7: 1, 10: 8, 11: 8, 12: 8}
MARKERS = {200007: Control.EOM, 200008: Control.EOT,
           200022: Control.START, 200023: Control.MESSAGE}
SPECIAL = {200000: b"<|begin_of_text|>", 200001: b"<|end_of_text|>",
           200007: b"<|eom|>", 200008: b"<|eot|>",
           200022: b"<|start|>", 200023: b"<|message|>"}


def byte_map():
    # GPT-2 byte alphabet. Decode bytes across tokens, never per-piece UTF-8.
    direct = [*range(33, 127), *range(161, 173), *range(174, 256)]
    result = {chr(b): b for b in direct}
    missing = [b for b in range(256) if chr(b) not in result]
    result.update({chr(256 + i): b for i, b in enumerate(missing)})
    return result


BYTE = byte_map()


def read(stream, count):
    if count > 16 << 20 or stream.tell() + count > 64 << 20:
        raise ValueError("GGUF metadata limit")
    data = stream.read(count)
    if len(data) != count:
        raise ValueError("short GGUF metadata")
    return data


def uint(stream, width=8):
    return int.from_bytes(read(stream, width), "little")


def string(stream):
    return read(stream, uint(stream))


def field(stream, kind, keep):
    if kind == 8:
        return string(stream)
    if kind in WIDTH:
        return read(stream, WIDTH[kind])
    if kind != 9:
        raise ValueError("unsupported GGUF type")
    item, count = uint(stream, 4), uint(stream)
    if count > 1000000 or (keep and (count != 202048 or item != 8)):
        raise ValueError("unexpected GGUF array")
    if item == 8:
        if keep:
            return tuple(string(stream) for _ in range(count))
        for _ in range(count):
            string(stream)
    elif item in WIDTH:
        read(stream, count * WIDTH[item])
    else:
        raise ValueError("unsupported GGUF array")


def load_vocab(stream):
    if read(stream, 8) != b"GGUF\x03\0\0\0" or uint(stream) != 731:
        raise ValueError("expected Glimmer 1.5 Q4_K_M")
    count = uint(stream)
    if count > 4096:
        raise ValueError("too many fields")
    meta = {}
    for _ in range(count):
        key = string(stream)
        if key in meta:
            raise ValueError("duplicate metadata")
        meta[key] = field(stream, uint(stream, 4), key == b"tokenizer.ggml.tokens")
    tokens = meta.get(b"tokenizer.ggml.tokens")
    if (meta.get(b"general.architecture") != b"muse-glimmer"
            or meta.get(b"tokenizer.ggml.model") != b"gpt2"
            or meta.get(b"tokenizer.ggml.pre") != b"llama4"
            or not isinstance(tokens, tuple)
            or any(tokens[i] != marker for i, marker in SPECIAL.items())):
        raise ValueError("incompatible Glimmer vocabulary")
    return tokens


class TokenTrace(PublicTrace):
    """Feed sampled IDs including EOT, before GG-CORE strips the stop token."""

    def __init__(self, vocab, prompt):
        check_prompt(prompt)
        super().__init__()
        self.vocab = vocab

    def sampled(self, token):
        self._active()
        if type(token) is not int or token < 0:
            self._fail()
        if token in MARKERS:
            return self.generated(MARKERS[token])
        if token >= 200000:
            self._fail()
        try:
            data = bytes(BYTE[c] for c in self.vocab[token].decode("utf-8"))
        except (KeyError, UnicodeError, IndexError):
            data = None
        if not data:
            self._fail()
        self.generated(data)

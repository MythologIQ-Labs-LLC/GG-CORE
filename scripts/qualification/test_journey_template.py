"""Negative controls for the chat template marker-family check (no model needed)."""
import re
import struct
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import journey_cli as cli
import journey_template as template

CHATML = "{% for m in messages %}<|im_start|>{{ m.role }}\n{{ m.content }}<|im_end|>\n{% endfor %}"
ZEPHYR = "{% for m in messages %}<|user|>\n{{ m.content }}</s>\n{% endfor %}"
TINYLLAMA = ("{% for m in messages %}{{ '<|' + m.role + '|>' }}{% if m.role == 'user' %}"
             "{{ '<|user|>\n' + m.content + eos_token }}{% endif %}{% endfor %}{{ '<|assistant|>' }}")


def text(value):
    raw = value.encode()
    return struct.pack("<Q", len(raw)) + raw


def gguf(pairs, magic=b"GGUF", version=3):
    body = b"".join(text(key) + value for key, value in pairs)
    return struct.pack("<4sIQQ", magic, version, 0, len(pairs)) + body


def string(value):
    return struct.pack("<I", 8) + text(value)


VOCAB = struct.pack("<IIQ", 9, 8, 2) + text("a") + text("b")
SCALARS = [("general.alignment", struct.pack("<II", 4, 32)), ("x.flag", struct.pack("<IB", 7, 1)),
           ("x.scores", struct.pack("<IIQ3f", 9, 6, 3, 1.0, 2.0, 3.0))]


class Embedded(unittest.TestCase):
    def write(self, raw):
        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / "m.gguf"
        path.write_bytes(raw)
        return path

    def model(self, chat):
        return self.write(gguf(SCALARS + [("tokenizer.ggml.tokens", VOCAB),
                                         (template.KEY, string(chat))]))

    def test_reads_template_after_scalars_and_string_arrays(self):
        self.assertEqual(template.embedded_template(self.model(CHATML)), CHATML)

    def test_matching_family_passes_and_other_families_fail(self):
        path = self.model(CHATML)
        for good in ("chatml", "qwen2.5"):
            template.require_marker_family(path, good)
        for bad in ("phi3", "llama3", "gemma", "qwen4", "qwen4-nothink"):
            with self.assertRaisesRegex(cli.JourneyError, "chat-template-mismatch"):
                template.require_marker_family(path, bad)

    def test_foreign_separator_and_commented_markers_are_mismatches(self):
        phi4 = "<|im_start|>{{ m.role }}<|im_sep|>{{ m.content }}<|im_end|>"
        commented = "{# <|im_start|> <|im_end|> #}[INST] {{ m.content }} [/INST]"
        reasoning = CHATML + "<|im_start|>assistant\n<think>"
        for chat in (phi4, commented, reasoning):
            for declared in ("chatml", "qwen2.5"):
                with self.assertRaisesRegex(cli.JourneyError, "chat-template-mismatch"):
                    template.require_marker_family(self.model(chat), declared)
        template.require_marker_family(self.model(reasoning), "qwen4")

    def test_families_are_mutually_exclusive(self):
        llama3 = "<|start_header_id|>{{ m.role }}<|end_header_id|>{{ m.content }}<|eot_id|>"
        gemma = "<start_of_turn>{{ m.role }}\n{{ m.content }}<end_of_turn>"
        dead = "{% if false %}<|im_start|><|im_end|>{% endif %}"
        literal = "{% set unused = '<|im_start|><|im_end|>' %}"
        for chat in (llama3 + dead, llama3 + literal, gemma + dead):
            for declared in ("chatml", "qwen2.5", "qwen4"):
                with self.assertRaisesRegex(cli.JourneyError, "chat-template-mismatch"):
                    template.require_marker_family(self.model(chat), declared)
        zephyr = ZEPHYR + "<|assistant|>{% set stop = '<|end|>' %}"
        with self.assertRaisesRegex(cli.JourneyError, "chat-template-mismatch"):
            template.require_marker_family(self.model(zephyr), "phi3")
        template.require_marker_family(self.model(llama3), "llama3")
        template.require_marker_family(self.model(gemma), "gemma")

    def zephyr_model(self, chat, tokens=("<s>", "</s>"), eos=1, kinds=(3, 3), vocab=None):
        packed = struct.pack("<IIQ", 9, 8, len(tokens or ())) + b"".join(map(text, tokens or ()))
        pairs = [(template.KEY, string(chat))]
        pairs += [(template.TOKENS, packed if vocab is None else vocab)] if tokens is not None else []
        if kinds is not None:
            pairs.append((template.TYPES, struct.pack(f"<IIQ{len(kinds)}i", 9, 5, len(kinds), *kinds)))
        if eos is not None:
            pairs.append((template.EOS_ID, struct.pack("<II", 4, eos)))
        return self.write(gguf(SCALARS + pairs))

    def refused(self, code, path, declared="zephyr"):
        with self.assertRaisesRegex(cli.JourneyError, code):
            template.require_marker_family(path, declared)

    def test_zephyr_needs_its_markers_a_closer_and_the_sequence_token(self):
        template.require_marker_family(self.zephyr_model(TINYLLAMA), "zephyr")
        template.require_marker_family(self.zephyr_model(ZEPHYR + "<|assistant|>"), "zephyr")
        phi3 = "<|user|>\n{{ m.content }}<|end|>\n<|assistant|>\n{{ eos_token }}"
        mistral = "[INST] {{ m.content }} [/INST]<|user|><|assistant|>{{ eos_token }}"
        for chat in (phi3, mistral, "<|user|>\n{{ m.content }}\n<|assistant|>\n", CHATML):
            self.refused("chat-template-mismatch", self.zephyr_model(chat))
        for other in ("phi3", "chatml", "llama3", "gemma"):
            self.refused("chat-template-mismatch", self.zephyr_model(TINYLLAMA), other)

    def test_zephyr_refuses_a_model_whose_sequence_token_is_not_the_one_written(self):
        for tokens in (("<s>", "<|endoftext|>"), ("<s>", "</s>x")):
            self.refused("chat-template-eos-mismatch", self.zephyr_model(TINYLLAMA, tokens=tokens))
        self.refused("gguf-eos-not-control", self.zephyr_model(TINYLLAMA, kinds=(3, 1)))
        for missing in ({"eos": None}, {"eos": 2}, {"tokens": None}, {"kinds": None}, {"kinds": (3,)}):
            self.refused("gguf-eos-unknown", self.zephyr_model(TINYLLAMA, **missing))

    def test_zephyr_metadata_of_the_wrong_shape_is_a_coded_failure(self):
        numbers = struct.pack("<IIQ2I", 9, 4, 2, 0, 1)
        oversize = struct.pack("<IIQ", 9, 8, template.MAX_STRINGS + 1)
        self.refused("gguf-metadata-type", self.zephyr_model(TINYLLAMA, vocab=numbers))
        with self.assertRaisesRegex(cli.JourneyError, "gguf-metadata-type"):
            template.eos_text(self.zephyr_model(TINYLLAMA, vocab=oversize))
        wrong_kind = gguf([(template.KEY, string(TINYLLAMA)), (template.EOS_ID, string("1"))])
        self.refused("gguf-metadata-type", self.write(wrong_kind))

    def test_duplicate_template_keys_fail(self):
        twice = gguf([(template.KEY, string(CHATML)), (template.KEY, string(ZEPHYR))])
        with self.assertRaisesRegex(cli.JourneyError, "gguf-template-type"):
            template.embedded_template(self.write(twice))

    def test_every_cli_template_id_has_markers(self):
        source = Path(__file__).resolve().parents[2] / "core-runtime/src/chat_template.rs"
        ids = set(re.findall(r'"([^"]+)" => Ok\(Self::', source.read_text(encoding="utf-8")))
        self.assertGreaterEqual(len(ids), 8)
        self.assertEqual(ids, set(template.MARKERS))

    def test_non_string_template_id_is_a_coded_failure(self):
        for bad in (["chatml"], {"a": 1}, 7, True, ""):
            with self.assertRaisesRegex(cli.JourneyError, "chat-template-unknown-id"):
                template.require_marker_family(self.model(CHATML), bad)

    def test_partial_marker_overlap_is_a_mismatch(self):
        # A zephyr-style model shares <|user|> with phi3 but not its end marker.
        with self.assertRaisesRegex(cli.JourneyError, "chat-template-mismatch"):
            template.require_marker_family(self.model(ZEPHYR), "phi3")

    def test_unknown_id_and_missing_template_fail(self):
        with self.assertRaisesRegex(cli.JourneyError, "chat-template-unknown-id"):
            template.require_marker_family(self.model(CHATML), "raw")
        bare = self.write(gguf(SCALARS))
        with self.assertRaisesRegex(cli.JourneyError, "chat-template-not-embedded"):
            template.require_marker_family(bare, "chatml")

    def test_version_two_header_is_read(self):
        path = self.write(gguf([(template.KEY, string(CHATML))], version=2))
        self.assertEqual(template.embedded_template(path), CHATML)

    def test_malformed_files_fail_closed(self):
        good = gguf([(template.KEY, string(CHATML))])
        cases = {"gguf-header": gguf([], magic=b"GGML"), "gguf-truncated": good[:-5],
                 "gguf-unknown-type": gguf([("k", struct.pack("<I", 99))]),
                 "gguf-template-type": gguf([(template.KEY, struct.pack("<II", 4, 1))]),
                 "gguf-unsupported-array": gguf([("k", struct.pack("<IIQ", 9, 9, 1))]),
                 "gguf-array-too-large": gguf([("k", struct.pack("<IIQ", 9, 8, 1 << 40))]),
                 "gguf-truncated$": gguf([("k", struct.pack("<IIQ", 9, 4, 1 << 40))]),
                 "gguf-string-too-large": gguf([("k", struct.pack("<IQ", 8, 1 << 40))])}
        for code, raw in cases.items():
            with self.assertRaisesRegex(cli.JourneyError, code):
                template.embedded_template(self.write(raw))


class Step(unittest.TestCase):
    def journey(self, declared, chat=CHATML):
        stage = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (stage / "m.gguf").write_bytes(gguf([(template.KEY, string(chat))]))
        a = {"id": "qa", "path": "m.gguf"}
        if declared is not None:
            a["chat_template"] = declared
        return SimpleNamespace(a=a, stage=stage, binary=None, env={})

    def test_undeclared_template_is_not_run(self):
        self.assertEqual(template.chat_template(self.journey(None)),
                         "NOT_RUN:no-chat-template-declared")

    def test_wrong_template_fails_before_any_inference(self):
        with patch.object(cli, "invoke", side_effect=AssertionError("must not infer")):
            with self.assertRaisesRegex(cli.JourneyError, "chat-template-mismatch"):
                template.chat_template(self.journey("llama3"))

    def test_correct_template_serves_unary_and_streaming(self):
        reply = subprocess.CompletedProcess([], 0, b"text", b"")
        with patch.object(cli, "invoke", return_value=reply) as invoke:
            self.assertIsNone(template.chat_template(self.journey("chatml")))
        sent = [call.args[2] for call in invoke.call_args_list]
        self.assertEqual(len(sent), 2)
        self.assertTrue(all(args[args.index("--chat-template") + 1] == "chatml" for args in sent))
        self.assertEqual([("--stream" in args) for args in sent], [False, True])

    def test_empty_templated_output_fails(self):
        reply = subprocess.CompletedProcess([], 0, b"\n", b"")
        with patch.object(cli, "invoke", return_value=reply):
            with self.assertRaisesRegex(cli.JourneyError, "templated-infer-failed"):
                template.chat_template(self.journey("chatml"))


if __name__ == "__main__":
    unittest.main()

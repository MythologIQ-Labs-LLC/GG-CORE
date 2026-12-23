"""Chat template marker-family check for the standalone journey (#161, M1.4).

The packaged CLI formats a prompt from an operator-chosen template ID. This
checks that the GGUF's own embedded ``tokenizer.chat_template`` uses that ID's
turn markers and none of the separators that mark a different family. It reads
the hash-pinned file's metadata only; it never loads the model.

Limit: a marker-family match is necessary, not sufficient. It does not render
either template, so role names, whitespace, the system form and default system
text are not compared. It cannot tell ``qwen2.5`` from ``chatml``.
"""
import os
import re
import struct

import journey_cli as cli
from journey_cli import JourneyError

KEY = "tokenizer.chat_template"
# Turn markers each CLI template ID emits (core-runtime/src/chat_template.rs).
CHATML = ("<|im_start|>", "<|im_end|>")
MARKERS = {
    "qwen2.5": CHATML, "chatml": CHATML, "qwen4": CHATML + ("<think>",),
    "qwen4-nothink": CHATML + ("<think>",), "phi3": ("<|user|>", "<|assistant|>", "<|end|>"),
    "llama3": ("<|start_header_id|>", "<|end_header_id|>", "<|eot_id|>"),
    "gemma": ("<start_of_turn>", "<end_of_turn>"),
}
# Separators of a different family that share an ID's own markers.
FOREIGN = {"qwen2.5": ("<|im_sep|>", "<think>"), "chatml": ("<|im_sep|>", "<think>"),
           "qwen4": ("<|im_sep|>",), "qwen4-nothink": ("<|im_sep|>",)}
JINJA_COMMENT = re.compile(r"\{#.*?#\}", re.S)
SCALAR = {0: 1, 1: 1, 2: 2, 3: 2, 4: 4, 5: 4, 6: 4, 7: 1, 10: 8, 11: 8, 12: 8}
STRING, ARRAY, MAX_STRING, MAX_KEYS, MAX_STRINGS = 8, 9, 1 << 24, 1 << 16, 1 << 22


def _take(data, size):
    chunk = data.read(size)
    if len(chunk) != size:
        raise JourneyError("gguf-truncated")
    return chunk


def _string(data):
    size = struct.unpack("<Q", _take(data, 8))[0]
    if size > MAX_STRING:
        raise JourneyError("gguf-string-too-large")
    return _take(data, size)


def _skip_array(data, size):
    inner, count = struct.unpack("<IQ", _take(data, 12))
    if inner in SCALAR:  # one bounded seek, never a per-element loop
        if count * SCALAR[inner] > size - data.tell():
            raise JourneyError("gguf-truncated")
        data.seek(count * SCALAR[inner], os.SEEK_CUR)
    elif inner != STRING:  # nested arrays are valid GGUF but unused by tokenizers
        raise JourneyError("gguf-unsupported-array")
    elif count > MAX_STRINGS:
        raise JourneyError("gguf-array-too-large")
    else:
        for _ in range(count):
            _string(data)


def _skip(data, kind, size):
    if kind in SCALAR:
        _take(data, SCALAR[kind])
    elif kind == STRING:
        _string(data)
    elif kind == ARRAY:
        _skip_array(data, size)
    else:
        raise JourneyError("gguf-unknown-type")


def embedded_template(path):
    """The GGUF's own chat template text, or ``None`` when it carries none."""
    size = os.path.getsize(path)
    with open(path, "rb") as data:
        magic, version, _tensors, keys = struct.unpack("<4sIQQ", _take(data, 24))
        if magic != b"GGUF" or version not in (2, 3) or keys > MAX_KEYS:
            raise JourneyError("gguf-header")
        for _ in range(keys):
            key = _string(data)
            kind = struct.unpack("<I", _take(data, 4))[0]
            if key.decode("utf-8", "replace") != KEY:
                _skip(data, kind, size)
            elif kind != STRING:
                raise JourneyError("gguf-template-type")
            else:
                return _string(data).decode("utf-8", "replace")
    return None


def require_marker_family(path, template_id):
    """The model's own template uses ``template_id``'s markers and no foreign separator."""
    if not isinstance(template_id, str) or template_id not in MARKERS:
        raise JourneyError("chat-template-unknown-id")
    embedded = embedded_template(path)
    if embedded is None:
        raise JourneyError("chat-template-not-embedded")
    active = JINJA_COMMENT.sub("", embedded)
    if (not all(marker in active for marker in MARKERS[template_id])
            or any(marker in active for marker in FOREIGN.get(template_id, ()))):
        raise JourneyError("chat-template-mismatch")


def chat_template(journey):
    """Model A: declared template fits the model's marker family, then serves both ways."""
    a = journey.a
    declared = a.get("chat_template")
    if declared is None:
        return "NOT_RUN:no-chat-template-declared"
    require_marker_family(journey.stage / a["path"], declared)
    for stream in (False, True):
        cli.require_infer(journey.binary, journey.env, a["id"], "templated-infer-failed",
                          stream=stream, chat_template=declared)
    return None

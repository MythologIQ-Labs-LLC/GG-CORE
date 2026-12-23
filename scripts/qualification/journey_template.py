"""Chat template marker-family check for the standalone journey (#161, M1.4).

The packaged CLI formats a prompt from an operator-chosen template ID. This
checks that the GGUF's own embedded ``tokenizer.chat_template`` contains every
turn marker of that ID and no marker of any other family (families are mutually
exclusive: a marker anywhere outside a Jinja comment counts as present, even in
a dead branch). It reads the hash-pinned file's metadata only; it never loads
the model.

Limit: a marker-family match is necessary, not sufficient. It does not render
either template, so role names, whitespace, the system form and default system
text are not compared, and a marker built by string concatenation is not seen.
It cannot tell ``qwen2.5`` from ``chatml``, or ``qwen4`` from ``qwen4-nothink``
or any other ChatML template that mentions ``<think>``.

``zephyr`` writes a literal ``</s>`` after every turn, so for that ID the model's
own template must also close turns with its end-of-sequence token and the GGUF's
end-of-sequence token must be a control token whose text is exactly ``</s>``.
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
    "gemma": ("<start_of_turn>", "<end_of_turn>"), "zephyr": ("<|user|>", "<|assistant|>"),
}
# Turn closers an ID needs one of; never foreign to that ID.
CLOSERS = {"zephyr": ("eos_token", "</s>")}
# The end-of-sequence token text an ID writes literally.
EOS_TEXT = {"zephyr": "</s>"}
EOS_ID, TOKENS, TYPES = "tokenizer.ggml.eos_token_id", "tokenizer.ggml.tokens", "tokenizer.ggml.token_type"
CONTROL = 3  # llama.cpp token type of a control token
# Markers foreign to every ID that does not list them as its own closer.
UNSUPPORTED = ("<|im_sep|>", "[INST]", "</s>")


def foreign(template_id):
    """Every marker that belongs to another family and not to ``template_id``."""
    own = MARKERS[template_id]
    other = {marker for markers in MARKERS.values() for marker in markers}
    return sorted((other | set(UNSUPPORTED)) - set(own) - set(CLOSERS.get(template_id, ())))


JINJA_COMMENT = re.compile(r"\{#.*?#\}", re.S)
SCALAR = {0: 1, 1: 1, 2: 2, 3: 2, 4: 4, 5: 4, 6: 4, 7: 1, 10: 8, 11: 8, 12: 8}
UINT32, INT32, STRING, ARRAY, MAX_STRING, MAX_KEYS, MAX_STRINGS = 4, 5, 8, 9, 1 << 24, 1 << 16, 1 << 22
KINDS = {KEY: STRING, EOS_ID: UINT32, TOKENS: ARRAY, TYPES: ARRAY}
INNER = {TOKENS: STRING, TYPES: INT32}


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


def _value(data, key):
    if KINDS[key] == STRING:
        return _string(data).decode("utf-8", "replace")
    if KINDS[key] == UINT32:
        return struct.unpack("<I", _take(data, 4))[0]
    inner, count = struct.unpack("<IQ", _take(data, 12))
    if inner != INNER[key] or count > MAX_STRINGS:
        raise JourneyError("gguf-metadata-type")
    if inner == INT32:
        return struct.unpack(f"<{count}i", _take(data, 4 * count))
    return [_string(data) for _ in range(count)]


def metadata(path, wanted):
    """The values of the ``wanted`` keys the GGUF carries; a repeated key fails."""
    size, found = os.path.getsize(path), {}
    with open(path, "rb") as data:
        magic, version, _tensors, keys = struct.unpack("<4sIQQ", _take(data, 24))
        if magic != b"GGUF" or version not in (2, 3) or keys > MAX_KEYS:
            raise JourneyError("gguf-header")
        for _ in range(keys):
            key = _string(data).decode("utf-8", "replace")
            kind = struct.unpack("<I", _take(data, 4))[0]
            if key not in wanted:
                _skip(data, kind, size)
            elif kind != KINDS[key] or key in found:
                raise JourneyError("gguf-template-type" if key == KEY else "gguf-metadata-type")
            else:
                found[key] = _value(data, key)
    return found


def embedded_template(path):
    """The GGUF's own chat template text, or ``None`` when it carries none."""
    return metadata(path, (KEY,)).get(KEY)


def eos_text(path):
    """The text of the GGUF's end-of-sequence token, which must be a control token."""
    found = metadata(path, (EOS_ID, TOKENS, TYPES))
    tokens, kinds, index = found.get(TOKENS), found.get(TYPES), found.get(EOS_ID)
    if tokens is None or kinds is None or index is None or index >= min(len(tokens), len(kinds)):
        raise JourneyError("gguf-eos-unknown")
    if kinds[index] != CONTROL:
        raise JourneyError("gguf-eos-not-control")
    return tokens[index].decode("utf-8", "replace")


def require_marker_family(path, template_id):
    """The model's own template uses ``template_id``'s markers and no foreign separator."""
    if not isinstance(template_id, str) or template_id not in MARKERS:
        raise JourneyError("chat-template-unknown-id")
    embedded = embedded_template(path)
    if embedded is None:
        raise JourneyError("chat-template-not-embedded")
    active = JINJA_COMMENT.sub("", embedded)
    closers = CLOSERS.get(template_id)
    if (not all(marker in active for marker in MARKERS[template_id])
            or any(marker in active for marker in foreign(template_id))
            or (closers and not any(closer in active for closer in closers))):
        raise JourneyError("chat-template-mismatch")
    if template_id in EOS_TEXT and eos_text(path) != EOS_TEXT[template_id]:
        raise JourneyError("chat-template-eos-mismatch")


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

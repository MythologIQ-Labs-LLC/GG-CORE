"""Typed ONNX, cross-backend switch and S9 drain steps for the standalone journey (#171, #137).

Each step drives the packaged CLI only and raises ``JourneyError`` with a
stable code. ``journey`` is a ``standalone_journey.Journey``. A missing
optional fixture is ``NOT_RUN``, never a pass.
"""
from daemon_json_contract import strict_document
import math
import secrets

import journey_cli as cli
from journey_cli import JourneyError


def decode_reply(out, verb):
    if out.returncode != 0:
        raise JourneyError(verb + "-refused")
    try:
        reply = strict_document(out.stdout)
    except (ValueError, UnicodeError) as exc:
        raise JourneyError(verb + "-invalid-json") from exc
    if not isinstance(reply, dict):
        raise JourneyError(verb + "-invalid-shape")
    return reply


def typed_reply(journey, verb, model_id, *texts):
    args = [verb, "--model", model_id]
    for text in texts:
        args += ["--text", text]
    return decode_reply(cli.invoke(journey.binary, journey.env, args, timeout=180), verb)


def finite_number(value):
    if type(value) not in (int, float):
        return False
    try:
        return math.isfinite(value)
    except OverflowError:
        return False


def validate_embedding(reply, dimensions):
    vector = reply.get("vector") if isinstance(reply, dict) else None
    if (not isinstance(reply, dict) or reply.get("kind") != "embedding"
            or type(dimensions) is not int or dimensions <= 0
            or type(reply.get("dimensions")) is not int
            or reply["dimensions"] != dimensions or not isinstance(vector, list)
            or len(vector) != dimensions or not all(finite_number(v) for v in vector)):
        raise JourneyError("embedding-shape")


def require_embedding(journey, model_id, dimensions):
    validate_embedding(typed_reply(journey, "embed", model_id, "x"), dimensions)


def validate_classification(reply, expected_labels):
    if not isinstance(reply, dict) or reply.get("kind") != "classification":
        raise JourneyError("classification-shape")
    entries = reply.get("all_labels")
    if not isinstance(entries, list) or not entries:
        raise JourneyError("classification-shape")
    scores = {}
    for entry in entries:
        if not isinstance(entry, dict):
            raise JourneyError("classification-shape")
        label, score = entry.get("label"), entry.get("confidence")
        if (not isinstance(label, str) or not label or label in scores
                or not finite_number(score) or not 0 <= score <= 1):
            raise JourneyError("classification-shape")
        scores[label] = score
    if set(scores) != set(expected_labels):
        raise JourneyError("classification-shape")
    label, confidence = reply.get("label"), reply.get("confidence")
    if (not isinstance(label, str) or label not in scores
            or not finite_number(confidence) or not 0 <= confidence <= 1
            or confidence != scores[label] or confidence != max(scores.values())):
        raise JourneyError("classification-top-label")


def load(journey, fixture, code):
    args = ["models", "load", fixture["path"], "--id", fixture["id"]]
    if cli.invoke(journey.binary, journey.env, args, timeout=300).returncode != 0:
        raise JourneyError(code + "-load-refused")


def unload(journey, model_id, code):
    args = ["models", "unload", model_id]
    if cli.invoke(journey.binary, journey.env, args, timeout=120).returncode != 0:
        raise JourneyError(code + "-unload-refused")


def typed_onnx(journey):
    onnx = journey.spec.get("onnx_embedding")
    if not onnx:
        return "NOT_RUN:no-onnx-fixture"
    load(journey, onnx, "onnx")
    require_embedding(journey, onnx["id"], onnx["dimensions"])
    out = cli.invoke(journey.binary, journey.env, ["embed", "--model", onnx["id"], "--stdin"],
                     timeout=180, stdin_bytes=b"line one\nline two\n")
    validate_embedding(decode_reply(out, "stdin-embed"), onnx["dimensions"])
    unload(journey, onnx["id"], "onnx")
    return None


def typed_classify(journey):
    clf = journey.spec.get("onnx_classifier")
    if not clf:
        return "NOT_RUN:no-classifier-fixture"
    load(journey, clf, "classifier")
    reply = typed_reply(journey, "classify", clf["id"], "This is wonderful.")
    validate_classification(reply, clf["labels"])
    unload(journey, clf["id"], "classifier")
    return None


def switch_to(journey, src_id, dst, key):
    """Cold switch ``src_id`` -> ``dst`` and wait until only ``dst`` is ready."""
    handle = cli.list_models(journey.binary, journey.env)[src_id][0]
    op = journey.ops[key] = secrets.token_hex(32)
    args = ["models", "switch", src_id, str(handle), dst["path"], dst["id"],
            "--wait-ms", "60000", "--operation-id", op]
    if cli.invoke(journey.binary, journey.env, args, timeout=600).returncode != 0:
        raise JourneyError("switch-not-loaded")
    cli.wait_ready(journey.binary, journey.env, journey.daemon, [dst["id"]], 120)


def switch_to_onnx(journey):
    """GGUF A -> ONNX embedding: typed inference serves, A is not served."""
    onnx = journey.spec["onnx_embedding"]
    switch_to(journey, journey.a["id"], onnx, "to_onnx")
    require_embedding(journey, onnx["id"], onnx["dimensions"])
    cli.require_not_served(journey.binary, journey.env, cli.infer_args(journey.a["id"]),
                           "gguf-source-still-served")


def switch_from_onnx(journey):
    """ONNX -> GGUF A restored: generation serves, ONNX is not served."""
    onnx = journey.spec["onnx_embedding"]
    switch_to(journey, onnx["id"], journey.a, "from_onnx")
    journey.serves_a("restored-a-does-not-serve")
    cli.require_not_served(journey.binary, journey.env,
                           ["embed", "--model", onnx["id"], "--text", "x"],
                           "onnx-source-still-served")


# Shorter than any held stream lives: with GPU offload a small model finishes the whole
# 2000-token stream about 1.5 s after its first byte, so a 1500 ms window drained and the
# switch rightly went ahead (observed on an RTX 5070 Ti, 2026-12-23).
DRAIN_WAIT_MS = "250"


def drain_refusal(journey):
    """S9 production policy: a switch that cannot drain in time is refused, A keeps serving."""
    a, b = journey.a, journey.b
    handle = cli.list_models(journey.binary, journey.env)[a["id"]][0]
    with cli.held_stream(journey.binary, journey.env, a["id"], chat_template=journey.a_template) as stream:
        op = journey.ops["drain"] = secrets.token_hex(32)
        args = ["models", "switch", a["id"], str(handle), b["path"], b["id"],
                "--wait-ms", DRAIN_WAIT_MS, "--operation-id", op]
        res = cli.invoke(journey.binary, journey.env, args, timeout=300)
        if res.returncode != 1 or b"still serving" not in res.stdout or stream.poll() is not None:
            raise JourneyError("drain-timeout-not-refused")
        listed = cli.list_models(journey.binary, journey.env)
        if listed.get(a["id"], (None,))[0] != handle or b["id"] in listed:
            raise JourneyError("drain-refusal-changed-registry")
    journey.serves_a("a-not-serving-after-drain-refusal")

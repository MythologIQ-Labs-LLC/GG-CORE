"""Typed ONNX, cross-backend switch and S9 drain steps for the standalone journey (#171, #137).

Each step drives the packaged CLI only and raises ``JourneyError`` with a
stable code. ``journey`` is a ``standalone_journey.Journey``. A missing
optional fixture is ``NOT_RUN``, never a pass.
"""
import json
import secrets

import journey_cli as cli
from journey_cli import JourneyError


def typed_reply(journey, verb, model_id, *texts):
    args = [verb, "--model", model_id]
    for text in texts:
        args += ["--text", text]
    out = cli.invoke(journey.binary, journey.env, args, timeout=180)
    if out.returncode != 0:
        raise JourneyError(verb + "-refused")
    return json.loads(out.stdout)


def require_embedding(journey, model_id, dimensions):
    reply = typed_reply(journey, "embed", model_id, "x")
    vector = reply.get("vector", [])
    if reply.get("dimensions") != dimensions or len(vector) != dimensions:
        raise JourneyError("embedding-shape")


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
                     timeout=180, stdin_bytes="line one
line two
".encode())
    reply = json.loads(out.stdout) if out.returncode == 0 else {}
    if reply.get("dimensions") != onnx["dimensions"]:
        raise JourneyError("stdin-embedding-shape")
    unload(journey, onnx["id"], "onnx")
    return None


def typed_classify(journey):
    clf = journey.spec.get("onnx_classifier")
    if not clf:
        return "NOT_RUN:no-classifier-fixture"
    load(journey, clf, "classifier")
    reply = typed_reply(journey, "classify", clf["id"], "This is wonderful.")
    labels = {item.get("label") for item in reply.get("all_labels", [])}
    if reply.get("kind") != "classification" or labels != set(clf["labels"]):
        raise JourneyError("classification-shape")
    if reply.get("label") not in labels or not 0.0 <= reply.get("confidence", -1) <= 1.0:
        raise JourneyError("classification-top-label")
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
    if cli.infer(journey.binary, journey.env, journey.a["id"])[0] == 0:
        raise JourneyError("gguf-source-still-served")


def switch_from_onnx(journey):
    """ONNX -> GGUF A restored: generation serves, ONNX is not served."""
    onnx = journey.spec["onnx_embedding"]
    switch_to(journey, onnx["id"], journey.a, "from_onnx")
    cli.require_infer(journey.binary, journey.env, journey.a["id"], "restored-a-does-not-serve")
    probe = cli.invoke(journey.binary, journey.env,
                       ["embed", "--model", onnx["id"], "--text", "x"], timeout=60)
    if probe.returncode == 0:
        raise JourneyError("onnx-source-still-served")


def drain_refusal(journey):
    """S9 production policy: a switch that cannot drain in time is refused, A keeps serving."""
    a, b = journey.a, journey.b
    handle = cli.list_models(journey.binary, journey.env)[a["id"]][0]
    with cli.held_stream(journey.binary, journey.env, a["id"]):
        op = journey.ops["drain"] = secrets.token_hex(32)
        args = ["models", "switch", a["id"], str(handle), b["path"], b["id"],
                "--wait-ms", "1500", "--operation-id", op]
        res = cli.invoke(journey.binary, journey.env, args, timeout=300)
        if res.returncode != 1 or b"still serving" not in res.stdout:
            raise JourneyError("drain-timeout-not-refused")
        listed = cli.list_models(journey.binary, journey.env)
        if listed.get(a["id"], (None,))[0] != handle or b["id"] in listed:
            raise JourneyError("drain-refusal-changed-registry")
    cli.require_infer(journey.binary, journey.env, a["id"], "a-not-serving-after-drain-refusal")

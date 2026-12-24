"""Hash-pinned journey inputs (#161): every file must sit inside the stage."""
import hashlib

from journey_cli import JourneyError
from onnx_fixture_pin import require_sibling_tokenizer


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as data:
        for chunk in iter(lambda: data.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def pinned(stage, rel, digest):
    path = (stage / rel).resolve(strict=True)
    if not path.is_relative_to(stage.resolve()) or not path.is_file():
        raise JourneyError("input-outside-stage")
    if sha256_file(path) != digest:
        raise JourneyError("input-sha-mismatch")
    return path


def verify_spec(spec, stage):
    binary = pinned(stage, spec["binary"], spec["binary_sha256"])
    for key in ("model_a", "model_b"):
        pinned(stage, spec[key]["path"], spec[key]["sha256"])
    for key in ("onnx_embedding", "onnx_classifier"):
        fixture = spec.get(key)
        if fixture:
            model = pinned(stage, fixture["path"], fixture["path_sha256"])
            pinned(stage, fixture["manifest"], fixture["manifest_sha256"])
            tokenizer = pinned(stage, fixture["tokenizer"], fixture["tokenizer_sha256"])
            require_sibling_tokenizer(model, tokenizer)
    return binary


def input_record(spec):
    """Hashes (and declared chat templates) of the inputs ``verify_spec`` pinned."""
    out = {}
    for key in ("model_a", "model_b"):
        declared = spec[key].get("chat_template")
        if declared is not None and not isinstance(declared, str):
            raise JourneyError("chat-template-unknown-id")
        out[key] = {"sha256": spec[key]["sha256"], "chat_template": declared}
    for key in ("onnx_embedding", "onnx_classifier"):
        fixture = spec.get(key)
        if fixture:
            out[key] = {name: fixture[name]
                        for name in ("path_sha256", "manifest_sha256", "tokenizer_sha256")}
    return out


def gpu_layers(spec):
    """The layer offload the daemon was started with. Only the spec's ``daemon_env`` sets
    it: GG_CORE_* names in the shell are dropped, so a CUDA cell run without it is a CPU run."""
    return str(spec.get("daemon_env", {}).get("GG_CORE_N_GPU_LAYERS", "0"))

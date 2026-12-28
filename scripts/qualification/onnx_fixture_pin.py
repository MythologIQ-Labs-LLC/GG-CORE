"""Bind verified ONNX tokenizer bytes to the actual runtime lookup path."""
from pathlib import Path


def require_sibling_tokenizer(model, tokenizer):
    expected = Path(model).with_name("tokenizer.json")
    if (expected.is_symlink() or not expected.is_file()
            or Path(tokenizer) != expected):
        raise ValueError("onnx-tokenizer-not-runtime-sibling")


# Source: retained Windows gate at 609c629158555db7a711e60ed3205e51a4085edc,
# .github/workflows/qual-v1-a-retained-windows.yml. Historical approved bytes;
# this is not a request to download or stage anything.
APPROVED_FIXTURES = {
    "embedding": {
        "revision": "08a308f628bc9d6774b7922f319eb1b65afa1a82",
        "license": "Apache-2.0",
        "model_sha256": "759c3cd2b7fe7e93933ad23c4c9181b7396442a2ed746ec7c1d46192c469c46e",
        "tokenizer_sha256": "da0e79933b9ed51798a3ae27893d3c5fa4a201126cef75586296df9b4d2c62a0",
        "model_size": 90387606, "tokenizer_size": 711661,
        "tokenizer_blob": "c17ed520ed8438736732a54957a69306b8822215",
    },
    "classification": {
        "revision": "4643665f84c6760e3cbf6adaace6c398592270af",
        "license": "Apache-2.0",
        "model_sha256": "252cf7048af94a1599019fef35961b2bd3d6db13df0b0a4b032b92baeae31939",
        "tokenizer_sha256": "d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66",
        "model_size": 267955711, "tokenizer_size": 711396,
        "tokenizer_blob": "688882a79f44442ddc1f60d70334a7ff5df0fb47",
    },
}

MAX_MANIFEST = 1_048_576


def actual_manifest(model):
    """Mirror backend_dispatch::read_sibling_manifest precedence exactly.

    A present dedicated manifest (including a broken link) never falls back
    to a valid legacy manifest. Only regular, non-symlink files are eligible.
    """
    import stat
    model = Path(model)
    dedicated = model.with_name(model.name + ".manifest.json")
    legacy = model.with_name("manifest.json")
    try:
        meta = dedicated.lstat()
        selected = dedicated
    except FileNotFoundError:
        selected = legacy
        meta = selected.lstat()
    if not stat.S_ISREG(meta.st_mode) or selected.is_symlink() or meta.st_size > MAX_MANIFEST:
        raise ValueError("onnx-runtime-manifest-invalid")
    return selected


def require_runtime_manifest(model, manifest, task, entry):
    """Require the bytes actually selected by the daemon, not a decoy pin."""
    from daemon_json_contract import strict_document
    selected = actual_manifest(model)
    if Path(manifest) != selected:
        raise ValueError("onnx-manifest-not-runtime-sibling")
    with selected.open("rb") as stream:
        raw = stream.read(MAX_MANIFEST + 1)
    if len(raw) > MAX_MANIFEST:
        raise ValueError("onnx-runtime-manifest-invalid")
    import hashlib
    if hashlib.sha256(raw).hexdigest() != entry["manifest_sha256"]:
        raise ValueError("onnx-runtime-manifest-sha-mismatch")
    doc = strict_document(raw, require_object=True)
    cap = "embedding" if task == "embedding" else "text_classification"
    if (doc.get("architecture") != "onnx" or doc.get("capabilities") != [cap]
            or doc.get("model_id") != entry["id"] or doc.get("license") != entry["license"]
            or doc.get("sha256") != entry["model_sha256"]
            or type(doc.get("size_bytes")) is not int
            or doc["size_bytes"] <= 0 or doc["size_bytes"] != Path(model).stat().st_size
            or any(not isinstance(doc.get(k), str) or not doc[k].strip()
                   for k in ("name", "version"))
            or doc.get("shards", []) != []):
        raise ValueError("onnx-runtime-manifest-contract")
    labels = doc.get("labels")
    if (task == "classification" and labels != ["NEGATIVE", "POSITIVE"]
            or task == "embedding" and labels is not None):
        raise ValueError("onnx-runtime-manifest-label-order")


def fixture_profile(spec, root):
    """Called only after all fixture hashes/manifest selection were verified.

    Custom staged models can still be exercised, but cannot be mistaken for
    the historical approved MiniLM + DistilBERT baseline.
    """
    import hashlib
    metadata = ("revision", "license", "model_sha256", "tokenizer_sha256")
    if any(spec[task].get(k) != approved[k]
           for task, approved in APPROVED_FIXTURES.items() for k in metadata):
        return "custom-staged"
    for task, approved in APPROVED_FIXTURES.items():
        entry = spec[task]
        model, tokenizer = (Path(root) / entry[k] for k in ("model", "tokenizer"))
        if (model.stat().st_size != approved["model_size"]
                or tokenizer.stat().st_size != approved["tokenizer_size"]):
            raise ValueError("approved-onnx-fixture-size")
        with tokenizer.open("rb") as stream:
            raw = stream.read(approved["tokenizer_size"] + 1)
        if len(raw) != approved["tokenizer_size"]:
            raise ValueError("approved-onnx-fixture-size")
        blob = hashlib.sha1(("blob " + str(len(raw)) + "\0").encode() + raw).hexdigest()
        if blob != approved["tokenizer_blob"]:
            raise ValueError("approved-onnx-tokenizer-blob")
    return "historical-approved-baseline"

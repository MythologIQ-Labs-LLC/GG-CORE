"""Identify the local CLI and adjacent packaged CUDA files, not loaded modules."""
import hashlib

NAMES = ("gg-core-cli.exe", "cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll")


def fingerprint(binary):
    if binary.name.lower() != NAMES[0]:
        raise ValueError("unexpected-cli-name")
    result = {}
    for name in NAMES:
        path = binary.parent / name
        if not path.is_file() or path.stat().st_size == 0:
            raise ValueError("missing-or-empty:" + name)
        h = hashlib.sha256()
        with path.open("rb") as stream:
            for block in iter(lambda: stream.read(1 << 20), b""):
                h.update(block)
        result["bin/" + name] = h.hexdigest()
    return result


def capture(receipt, binary, phase):
    try:
        current = fingerprint(binary)
    except (OSError, ValueError) as exc:
        receipt["stage_error"] = phase + ":" + (str(exc) if isinstance(exc, ValueError) else "read-failed")
        return False
    if phase == "before":
        receipt["stage_sha256"] = current
        return True
    if current != receipt["stage_sha256"]:
        receipt["stage_error"] = "stage-changed-during-run"
        return False
    receipt["stage_rechecked"] = True
    return True

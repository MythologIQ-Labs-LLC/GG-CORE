"""Public-CLI helpers for the integrated standalone journey (#161).

Every call goes through the packaged ``gg-core-cli`` binary, never a library,
so the journey exercises the operator contract. Helpers return stable,
non-sensitive codes; prompts, generated text and tokens never leave here.
"""
import contextlib
from daemon_json_contract import strict_document
import subprocess
import threading
import time


class JourneyError(Exception):
    """A step failed with a stable, non-sensitive code."""


def invoke(binary, env, args, timeout=120, stdin_bytes=None):
    try:
        return subprocess.run([str(binary), *args], env=env, capture_output=True,
                              timeout=timeout, check=False, cwd=str(binary.parent),
                              input=stdin_bytes)
    except subprocess.TimeoutExpired as exc:
        raise JourneyError("command-timeout-" + args[0]) from exc


def parse_models(payload):
    """Return {model_id: (handle, state)} from an authenticated ``models list --json``.

    Keyed by the operator-assigned ``model_id`` (what ``infer``/``embed`` and
    ``switch`` address); ``name`` is the file stem and is only a fallback for
    a daemon that omits ``model_id`` (e.g. ``models/minilm/model.onnx``
    lists as name ``model``).
    """
    try:
        report = strict_document(payload)
    except (ValueError, UnicodeError) as exc:
        raise JourneyError("models-list-invalid-json") from exc
    models = report.get("models") if isinstance(report, dict) else None
    if not isinstance(models, list):
        raise JourneyError("models-list-shape")
    out = {}
    for entry in models:
        if not isinstance(entry, dict):
            raise JourneyError("models-list-entry")
        name, handle = entry.get("model_id") or entry.get("name"), entry.get("handle_id")
        if not isinstance(name, str) or type(handle) is not int or handle < 1:
            raise JourneyError("models-list-entry")
        if name in out:
            raise JourneyError("models-list-duplicate-name")
        out[name] = (handle, entry.get("state"))
    return out


def list_models(binary, env):
    result = invoke(binary, env, ["models", "list", "--json"], timeout=15)
    if result.returncode != 0:
        raise JourneyError("models-list-refused")
    return parse_models(result.stdout)


def wait_ready(binary, env, daemon, names, timeout, sleep=time.sleep, clock=time.monotonic):
    """Poll until exactly ``names`` are listed and every one is ready."""
    deadline, last = clock() + timeout, "not-listed"
    while True:
        if daemon is not None and daemon.poll() is not None:
            raise JourneyError("daemon-exited-before-ready")
        if clock() >= deadline:
            raise JourneyError("ready-timeout-" + last)
        try:
            listed = list_models(binary, env)
            if set(listed) == set(names) and all(s == "ready" for _, s in listed.values()):
                return listed
            last = "set-or-state-mismatch"
        except JourneyError as exc:
            last = str(exc)
        sleep(1)


def infer(binary, env, model, max_tokens=24, stream=False, timeout=180, chat_template=None):
    args = ["infer", "--model", model, "--prompt", "Name three colors.",
            "--max-tokens", str(max_tokens)]
    if chat_template is not None:
        args += ["--chat-template", chat_template]
    if stream:
        args.append("--stream")
    result = invoke(binary, env, args, timeout=timeout)
    return result.returncode, len(result.stdout.strip())


def require_infer(binary, env, model, code, **kw):
    rc, size = infer(binary, env, model, **kw)
    if rc != 0 or size == 0:
        raise JourneyError(code)


@contextlib.contextmanager
def held_stream(binary, env, model, first_output_timeout=120):
    """A long stream that has produced output and is still running (holds a lease)."""
    args = [str(binary), "infer", "--model", model, "--prompt", "Count slowly from one.",
            "--max-tokens", "2000", "--stream"]
    proc = subprocess.Popen(args, env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            cwd=str(binary.parent))
    first = []
    reader = threading.Thread(target=lambda: first.append(proc.stdout.read(1)), daemon=True)
    reader.start()
    try:
        reader.join(first_output_timeout)
        if not first or not first[0]:
            raise JourneyError("held-stream-no-output")
        if proc.poll() is not None:
            raise JourneyError("held-stream-ended-early")
        yield proc
    finally:
        proc.kill()
        proc.wait(timeout=30)
        proc.stdout.close()


def abort_stream(binary, env, model, first_output_timeout=120):
    """Start a long stream, kill the client once output arrives (client abort)."""
    with held_stream(binary, env, model, first_output_timeout):
        return True


def refused(result, phrases=()):
    """A refusal: non-zero exit and, when given, one stable phrase in stderr."""
    if result.returncode == 0:
        return False
    text = result.stderr.decode("utf-8", "replace").lower()
    return not phrases or any(p in text for p in phrases)

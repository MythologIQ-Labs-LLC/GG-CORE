"""Public-CLI helpers for the integrated standalone journey (#161).

Every call goes through the packaged ``gg-core-cli`` binary, never a library,
so the journey exercises the operator contract. Helpers return stable,
non-sensitive codes; prompts, generated text and tokens never leave here.
"""
import contextlib
from daemon_json_contract import strict_document
from pathlib import Path
import subprocess
import sys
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


def infer_args(model, max_tokens=24, stream=False, chat_template=None):
    args = ["infer", "--model", model, "--prompt", "Name three colors.",
            "--max-tokens", str(max_tokens)]
    if chat_template is not None:
        args += ["--chat-template", chat_template]
    return args + ["--stream"] if stream else args


def infer(binary, env, model, max_tokens=24, stream=False, timeout=180, chat_template=None):
    args = infer_args(model, max_tokens, stream, chat_template)
    result = invoke(binary, env, args, timeout=timeout)
    return result.returncode, len(result.stdout.strip())


def require_infer(binary, env, model, code, **kw):
    rc, size = infer(binary, env, model, **kw)
    if rc != 0 or size == 0:
        raise JourneyError(code)


# Must keep generating well past the drain wait, with or without a chat template: a
# templated model answers a counting prompt in a line or abbreviates it.
LONG_PROMPT = "Write a very long, detailed story about a lighthouse keeper. Do not stop early."


@contextlib.contextmanager
def held_stream(binary, env, model, first_output_timeout=120, chat_template=None):
    """A long stream that has produced output and is still running (holds a lease)."""
    args = [str(binary), "infer", "--model", model, "--prompt", LONG_PROMPT,
            "--max-tokens", "2000", "--stream"]
    if chat_template is not None:
        args += ["--chat-template", chat_template]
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


def abort_stream(binary, env, model, first_output_timeout=120, chat_template=None):
    """Start a long stream, kill the client once output arrives (client abort)."""
    with held_stream(binary, env, model, first_output_timeout, chat_template):
        return True


# Stable reasons the packaged CLI prints (lower case); a refusal must name one.
# The daemon's own verdict on the token. The CLI's "authentication failed" prefix is not
# enough: it also wraps a connection-limit rejection sent before any token is read.
AUTH = "invalid handshake token"
NOT_LOADED = "model not loaded"
PATH_DENIED = "model path not allowed"
NOT_A_FILE = "model must be a regular file"
REUSED_OPERATION = "operation_id was already used"


def refused(result, phrases):
    """A refusal: exit 1 and a stable reason in stderr. A crash, a timeout
    exit or an unrelated error is never proof that the request was refused."""
    if not phrases:
        raise ValueError("a refusal needs an expected reason")
    text = result.stderr.decode("utf-8", "replace").lower()
    return result.returncode == 1 and any(p in text for p in phrases)


def require_not_served(binary, env, args, code):
    """``args`` addresses a model that must be gone: refused as not loaded, no output."""
    result = invoke(binary, env, args, timeout=120)
    if result.stdout.strip() or not refused(result, (NOT_LOADED,)):
        raise JourneyError(code)


def open_log(path, receipt=None):
    """Daemon output sink. Unredacted local diagnostics the daemon controls: it is
    never the receipt, and ``finish_daemon`` fails the gate if it holds the token."""
    if not path:
        return subprocess.DEVNULL
    if receipt is not None and Path(path).resolve() == Path(receipt).resolve():
        raise JourneyError("daemon-log-is-receipt")
    return open(path, "ab")


def stop_process(proc, grace=30):
    if proc is None or proc.poll() is not None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=grace)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=grace)


def log_holds(path, secret):
    if not path or not secret or not Path(path).is_file():
        return False
    needle, tail = secret.encode(), b""
    with open(path, "rb") as data:
        for chunk in iter(lambda: data.read(1 << 20), b""):
            if needle in tail + chunk:
                return True
            tail = chunk[-len(needle):]
    return False


def finish_daemon(proc, grace, log_path, token):
    """Stop the daemon; a log holding the session token fails the gate. An error
    already in flight is kept: this only adds a failure, never hides one."""
    stop_process(proc, grace)
    if sys.exc_info()[0] is None and log_holds(log_path, token):
        raise JourneyError("daemon-log-holds-token")

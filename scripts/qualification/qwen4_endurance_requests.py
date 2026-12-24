"""Endurance request helper: time each request and classify a failure without keeping
the client's own text (#289)."""
import re
import time

import journey_cli as cli
from qwen4_steps import require_text

FAILURE_CLASSES = (("deadline", r"deadline|timed? ?out"), ("admission", r"queue|busy|capacity|refused"),
                   ("ipc", r"pipe|connect|socket|auth"))


def failure_class(text):
    """A fixed category for a failed request; the client's own text is not kept."""
    for name, pattern in FAILURE_CLASSES:
        if re.search(pattern, text, re.IGNORECASE):
            return name
    return "other"


def timed_ask(run, row, index):
    start = time.monotonic()
    try:
        return require_text(run.ask(["--prompt", f"Count from one to {3 + index % 5}."], 32,
                                    timeout=120), "empty-answer")
    except cli.JourneyError as exc:
        code, _, detail = str(exc).partition(":")
        row["failed_request"] = {"index": index, "code": code[:40], "class": failure_class(detail),
                                 "seconds": round(time.monotonic() - start, 2)}
        raise

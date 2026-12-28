"""Minimal local authenticated IPC client for daemon-side negatives (#171).

Frames are length-prefixed strict UTF-8 JSON. Reply bytes and credentials are
never printed. The watchdog bounds caller waiting; after a timeout no further
messages may be sent by the helper. An in-flight native pipe operation may
remain blocked until the owned test daemon closes, so callers must tear down
their daemon on failure rather than retry the workload.
"""
import json
import math
import os
from pathlib import Path
import socket
import struct
import threading
import time

from daemon_json_contract import unique_json_pairs, reject_non_json_constant

MAX_REPLY = 16 * 1024 * 1024
PIPE_BUSY = 231


class RawIpcError(Exception):
    """Stable, non-sensitive failure code."""


def _connect(path):
    if not isinstance(path, str) or not path:
        raise RawIpcError("raw-ipc-local-endpoint-required")
    if os.name != "nt":
        if not Path(path).is_absolute():
            raise RawIpcError("raw-ipc-local-endpoint-required")
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            sock.connect(path)
            return sock.makefile("rwb", buffering=0)
    if not path.lower().startswith("\\\\.\\pipe\\") or len(path) <= 9:
        raise RawIpcError("raw-ipc-local-endpoint-required")
    for _ in range(50):
        try:
            return open(path, "r+b", buffering=0)
        except OSError as exc:
            if getattr(exc, "winerror", None) != PIPE_BUSY:
                raise
            time.sleep(0.1)
    raise RawIpcError("raw-ipc-connect")


def _read(stream, size):
    data = bytearray()
    while len(data) < size:
        chunk = stream.read(size - len(data))
        if not chunk:
            raise RawIpcError("raw-ipc-closed")
        data.extend(chunk)
    return bytes(data)


def send(stream, message):
    try:
        if not isinstance(message, dict) or not isinstance(message.get("type"), str):
            raise ValueError()
        body = json.dumps(message, allow_nan=False).encode("utf-8")
    except (ValueError, TypeError, UnicodeError, RecursionError) as exc:
        raise RawIpcError("raw-ipc-request-shape") from exc
    if not 0 < len(body) <= MAX_REPLY:
        raise RawIpcError("raw-ipc-request-too-large")
    frame = struct.pack("<I", len(body)) + body
    pos = 0
    while pos < len(frame):
        sent = stream.write(frame[pos:])
        if type(sent) is not int or not 0 < sent <= len(frame) - pos:
            raise RawIpcError("raw-ipc-short-write")
        pos += sent
    stream.flush()


def _finite_float(value):
    result = float(value)
    if not math.isfinite(result):
        raise ValueError("nonfinite number")
    return result


def receive(stream):
    size = struct.unpack("<I", _read(stream, 4))[0]
    if size > MAX_REPLY:
        raise RawIpcError("raw-ipc-reply-too-large")
    if size == 0:
        raise RawIpcError("raw-ipc-reply-shape")
    try:
        reply = json.loads(_read(stream, size).decode("utf-8"),
                           object_pairs_hook=unique_json_pairs,
                           parse_constant=reject_non_json_constant, parse_float=_finite_float)
    except (ValueError, UnicodeError, RecursionError) as exc:
        raise RawIpcError("raw-ipc-reply-json") from exc
    if not isinstance(reply, dict) or not isinstance(reply.get("type"), str) or not reply["type"]:
        raise RawIpcError("raw-ipc-reply-shape")
    return reply


def exchange(stream, message):
    send(stream, message)
    return receive(stream)


def require_handshake(ack, typed=False):
    if (ack.get("type") != "handshake_ack" or ack.get("protocol_version") != "V1"
            or not isinstance(ack.get("session_id"), str) or not ack["session_id"]):
        raise RawIpcError("raw-ipc-handshake-refused")
    if typed:
        features = ack.get("features")
        if (not isinstance(features, list) or not all(isinstance(f, str) for f in features)
                or len(set(features)) != len(features) or "typed_inference_v1" not in features):
            raise RawIpcError("raw-ipc-typed-feature-absent")


def _converse(env, messages, authenticate, typed, pipelined, stopped):
    def check():
        if stopped.is_set():
            raise RawIpcError("raw-ipc-timeout")
    with _connect(env["GG_CORE_SOCKET_PATH"]) as stream:
        check()
        if authenticate:
            ack = exchange(stream, {"type": "handshake", "token": env["CORE_AUTH_TOKEN"],
                                    "protocol_version": "V1"})
            require_handshake(ack, typed)
        replies = []
        if pipelined:
            for message in messages:
                check()
                send(stream, message)
            for _ in messages:
                check()
                replies.append(receive(stream))
        else:
            for message in messages:
                check()
                replies.append(exchange(stream, message))
        return replies


def _run(env, messages, authenticate, typed, pipelined, stopped, out):
    try:
        out.append(_converse(env, messages, authenticate, typed, pipelined, stopped))
    except RawIpcError as exc:
        out.append(exc)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, struct.error, OverflowError):
        out.append(RawIpcError("raw-ipc-transport"))


def session(env, messages, authenticate=True, timeout=120, *, require_typed=False, pipelined=False):
    """One bounded connection. Pipeline at most two frames for a stop race.

    Responses in pipeline mode are not ordered by request; the caller must
    match their exact types and IDs. This never retries a submitted request.
    """
    if (not isinstance(messages, (tuple, list)) or not 1 <= len(messages) <= 128
            or type(timeout) not in (int, float) or not 0 < timeout <= 900
            or (pipelined and len(messages) != 2) or (require_typed and not authenticate)):
        raise RawIpcError("raw-ipc-invalid-session")
    out = []
    stopped = threading.Event()
    worker = threading.Thread(target=_run,
                              args=(env, messages, authenticate, require_typed, pipelined, stopped, out),
                              daemon=True)
    worker.start()
    worker.join(timeout)
    if worker.is_alive() or not out:
        stopped.set()
        raise RawIpcError("raw-ipc-timeout")
    if isinstance(out[0], RawIpcError):
        raise out[0]
    return out[0]


def _cancel_message(request_id):
    return {"type": "cancel_request", "request_id": request_id}


def require_cancel_noop(reply, request_id):
    if (reply != {"type": "cancel_response", "request_id": request_id, "cancelled": False}
            or type(reply.get("request_id")) is not int or reply.get("cancelled") is not False):
        raise RawIpcError("raw-ipc-cancel-noop")


def _isolation_converse(env, work, fence_id, duplicate, owner_recovery, foreign_recovery, stopped):
    def check():
        if stopped.is_set():
            raise RawIpcError("raw-ipc-timeout")

    def write(stream, message):
        check()
        send(stream, message)

    def read(stream):
        check()
        reply = receive(stream)
        check()
        return reply

    def request(stream, message):
        write(stream, message)
        return read(stream)

    def authenticate(stream):
        ack = request(stream, {"type": "handshake", "token": env["CORE_AUTH_TOKEN"],
                               "protocol_version": "V1"})
        require_handshake(ack, True)
        return ack["session_id"]

    path = env["GG_CORE_SOCKET_PATH"]
    rid = work["request_id"]
    with _connect(path) as owner:
        check()
        owner_id = authenticate(owner)
        check()
        with _connect(path) as foreign:
            check()
            foreign_id = authenticate(foreign)
            if owner_id == foreign_id:
                raise RawIpcError("raw-ipc-isolation-session-alias")

            # Same originating socket: receiving the unrelated cancel ACK proves
            # its preceding typed request was handled by the connection loop.
            write(owner, work)
            write(owner, _cancel_message(fence_id))
            first = read(owner)
            early = []
            if first.get("type") == "typed_inference_response":
                if type(first.get("request_id")) is not int or first["request_id"] != rid:
                    raise RawIpcError("raw-ipc-isolation-owner-identity")
                early.append(first)
                fence = read(owner)
            else:
                fence = first
            require_cancel_noop(fence, fence_id)

            # Different authenticated connection, same request ID. Validate
            # its false ACK *before* issuing the owner's post-foreign witness.
            foreign_ack = request(foreign, _cancel_message(rid))
            require_cancel_noop(foreign_ack, rid)

            # Duplicate the ID with an empty text. It cannot start native work
            # if the original finished before this probe was admitted; the
            # daemon then owes a specific input_invalid terminal, not a 409.
            write(owner, duplicate)
            owner_replies = early + [read(owner) for _ in range(2 - len(early))]
            owner_reply = request(owner, owner_recovery)
            foreign_reply = request(foreign, foreign_recovery)
            return {
                "distinct_sessions": True, "early_terminal": bool(early),
                "fence": fence, "foreign_ack": foreign_ack,
                "owner_replies": owner_replies,
                "owner_recovery": owner_reply, "foreign_recovery": foreign_reply,
            }


def cancel_isolation(env, work, fence_id, duplicate, owner_recovery, foreign_recovery, timeout=150):
    """One bounded, ordered two-connection isolation measurement; never retry.

    The duplicate is deliberately invalid, so it cannot add native workload
    if the original has already finished. Do not infer isolation from a false
    foreign ACK alone: the consumer validates the actual original terminal and
    duplicate witness before making an OBSERVED / NOT_OBSERVED decision.
    """
    messages = (work, duplicate, owner_recovery, foreign_recovery)
    if (type(timeout) not in (int, float) or not 0 < timeout <= 900
            or any(not isinstance(m, dict) or m.get("type") != "typed_inference_request"
                   or type(m.get("request_id")) is not int or m["request_id"] <= 0
                   for m in messages)
            or type(fence_id) is not int or fence_id <= 0
            or work.get("task") != "embedding"
            or duplicate != dict(work, input={"text": ""})
            or len({work["request_id"], fence_id, owner_recovery["request_id"],
                    foreign_recovery["request_id"]}) != 4):
        raise RawIpcError("raw-ipc-isolation-invalid-probe")
    stopped = threading.Event()
    out = []

    def run():
        try:
            out.append(_isolation_converse(env, work, fence_id, duplicate,
                                           owner_recovery, foreign_recovery, stopped))
        except RawIpcError as exc:
            out.append(exc)
        except (OSError, ValueError, KeyError, TypeError, AttributeError, struct.error, OverflowError):
            out.append(RawIpcError("raw-ipc-isolation-transport"))

    worker = threading.Thread(target=run, daemon=True)
    worker.start()
    worker.join(timeout)
    if worker.is_alive() or not out:
        stopped.set()
        raise RawIpcError("raw-ipc-timeout")
    if isinstance(out[0], RawIpcError):
        raise out[0]
    return out[0]

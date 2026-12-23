"""Minimal authenticated IPC client for daemon-side negatives (#171).

The packaged CLI refuses some malformed requests itself, before sending. This
client sends such a request anyway, so a gate can prove the daemon refuses it
too. Wire form: a 4-byte little-endian length, then one JSON message.
Local named pipe or Unix socket only; replies are returned, never logged.
"""
import json
import os
import socket
import struct
import threading
import time

MAX_REPLY = 16 * 1024 * 1024
PIPE_BUSY = 231  # ERROR_PIPE_BUSY: every instance is briefly in use


class RawIpcError(Exception):
    """Stable, non-sensitive failure code."""


def _connect(path):
    if os.name != "nt":
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            sock.connect(path)
            return sock.makefile("rwb", buffering=0)  # keeps the descriptor open
    for _ in range(50):
        try:
            return open(path, "r+b", buffering=0)
        except OSError as exc:
            if getattr(exc, "winerror", None) != PIPE_BUSY:
                raise
            time.sleep(0.1)
    raise RawIpcError("raw-ipc-connect")


def _read(stream, size):
    data = b""
    while len(data) < size:
        chunk = stream.read(size - len(data))
        if not chunk:
            raise RawIpcError("raw-ipc-closed")
        data += chunk
    return data


def exchange(stream, message):
    body = json.dumps(message).encode("utf-8")
    stream.write(struct.pack("<I", len(body)) + body)
    stream.flush()
    size = struct.unpack("<I", _read(stream, 4))[0]
    if size > MAX_REPLY:
        raise RawIpcError("raw-ipc-reply-too-large")
    reply = json.loads(_read(stream, size))
    if not isinstance(reply, dict):
        raise RawIpcError("raw-ipc-reply-shape")
    return reply


def _converse(env, messages, authenticate):
    with _connect(env["GG_CORE_SOCKET_PATH"]) as stream:
        if authenticate:
            ack = exchange(stream, {"type": "handshake", "token": env["CORE_AUTH_TOKEN"]})
            if ack.get("type") != "handshake_ack":
                raise RawIpcError("raw-ipc-handshake-refused")
        return [exchange(stream, message) for message in messages]


def _run(env, messages, authenticate, out):
    try:
        out.append(_converse(env, messages, authenticate))
    except RawIpcError as exc:
        out.append(exc)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, struct.error):
        out.append(RawIpcError("raw-ipc-transport"))


def session(env, messages, authenticate=True, timeout=120):
    """Replies to ``messages`` sent in order on one connection, bounded in time."""
    out = []
    worker = threading.Thread(target=_run, args=(env, messages, authenticate, out), daemon=True)
    worker.start()
    worker.join(timeout)
    if not out:
        raise RawIpcError("raw-ipc-timeout")
    if isinstance(out[0], RawIpcError):
        raise out[0]
    return out[0]

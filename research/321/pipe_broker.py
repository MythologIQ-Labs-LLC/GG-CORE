"""Bounded Windows client transport for the isolated #321 collector.

A single short-lived broker owns the blocking pipe handle. A parent watchdog
bounds each command (including open and writes), and kills/reaps that broker
on failure. The protocol transports bytes only; the collector still owns V1
framing, authentication, request identity and evidence. No reconnect/retry.
"""
import os
from pathlib import Path
import queue
import re
import struct
import subprocess
import sys
import threading
import time

# Includes the four-byte V1 prefix, unlike the V1 body limit.
MAX_TRANSFER = 16 * 1024**2 + 4
_HEADER = struct.Struct("<cI")
_LOCAL_PIPE = re.compile(r"\\\\\.\\pipe\\[A-Za-z0-9][A-Za-z0-9._-]{0,127}", re.IGNORECASE | re.ASCII)
_QUIT = object()
_CLEANUP_SECONDS = 1.0


def local_pipe(endpoint):
    """Reject UNC servers, device aliases, nested names and path traversal."""
    return isinstance(endpoint, str) and _LOCAL_PIPE.fullmatch(endpoint) is not None


def _read_exact(stream, length):
    parts = bytearray()
    while len(parts) < length:
        item = stream.read(length - len(parts))
        if not item:
            raise EOFError("broker channel closed")
        if len(item) > length - len(parts):
            raise OSError("broker read length")
        parts.extend(item)
    return bytes(parts)


def _write_all(stream, data):
    view = memoryview(data)
    while view:
        n = stream.write(view)
        if type(n) is not int or not 0 < n <= len(view):
            raise OSError("broker short write")
        view = view[n:]
    stream.flush()


def _send_reply(channel, payload=b""):
    if len(payload) > MAX_TRANSFER:
        raise OSError("broker payload too large")
    _write_all(channel, _HEADER.pack(b"K", len(payload)))
    _write_all(channel, payload)


def serve(open_stream, incoming, outgoing):
    """Internal byte relay with an injectable stream seam for model-free tests."""
    # No error strings or peer bytes are logged; an error closes the broker.
    try:
        with open_stream() as pipe:
            _send_reply(outgoing)
            while True:
                try:
                    op, count = _HEADER.unpack(_read_exact(incoming, _HEADER.size))
                except EOFError:
                    return 0
                if not 0 < count <= MAX_TRANSFER:
                    return 1
                if op == b"W":
                    data = _read_exact(incoming, count)
                    _write_all(pipe, data)
                    _send_reply(outgoing)
                elif op == b"R":
                    data = pipe.read(count)
                    if not isinstance(data, bytes) or len(data) > count:
                        return 1
                    _send_reply(outgoing, data)
                    if not data:
                        return 0
                else:
                    return 1
    except (EOFError, OSError, ValueError, TypeError):
        return 1


def _open_windows_pipe(endpoint):
    if os.name != "nt" or not local_pipe(endpoint):
        raise ValueError("local Windows pipe required")
    # Import only in the Windows worker. SECURITY_IDENTIFICATION limits the
    # pipe server to identification rather than impersonation of this client.
    # It is not proof of server identity; use the operator-owned endpoint.
    import ctypes
    from ctypes import wintypes
    import msvcrt

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    create = kernel.CreateFileW
    create.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
                       ctypes.c_void_p, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
    create.restype = wintypes.HANDLE
    close = kernel.CloseHandle
    close.argtypes = [wintypes.HANDLE]
    close.restype = wintypes.BOOL
    generic_read_write = 0x80000000 | 0x40000000
    open_existing = 3
    security_sqos_present_identification = 0x00100000 | 0x00010000
    handle = create(endpoint, generic_read_write, 0, None, open_existing,
                    security_sqos_present_identification, None)
    if handle in (None, ctypes.c_void_p(-1).value):
        raise OSError("pipe open failed")
    try:
        fd = msvcrt.open_osfhandle(handle, os.O_RDWR | os.O_BINARY | os.O_NOINHERIT)
    except BaseException:
        close(handle)
        raise
    try:
        return os.fdopen(fd, "r+b", buffering=0)
    except BaseException:
        os.close(fd)
        raise


def _guard_windows_parent(parent_pid):
    """Watch the parent's live process handle even during blocked pipe I/O."""
    import ctypes
    from ctypes import wintypes

    if os.getppid() != parent_pid:
        raise OSError("broker parent changed")
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    open_process = kernel.OpenProcess
    open_process.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    open_process.restype = wintypes.HANDLE
    wait = kernel.WaitForSingleObject
    wait.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    wait.restype = wintypes.DWORD
    handle = open_process(0x00100000, False, parent_pid)  # SYNCHRONIZE only.
    if not handle:
        raise OSError("broker parent unavailable")
    if wait(handle, 0) != 0x102:  # WAIT_TIMEOUT means parent is still alive.
        raise OSError("broker parent unavailable")

    def watch():
        wait(handle, 0xFFFFFFFF)
        # Terminate on parent exit or wait failure; closes outstanding handles.
        os._exit(1)

    threading.Thread(target=watch, daemon=True).start()


class BrokerStream:
    """Socket-like serial stream over one owned, deadline-supervised worker."""

    def __init__(self, argv, timeout):
        self.closed = False
        self.settimeout(timeout)
        self._requests = queue.Queue(maxsize=1)
        self._responses = queue.Queue(maxsize=1)
        start = time.monotonic()
        # Never inherit CORE_AUTH_TOKEN into the broker environment. The one
        # authenticated V1 request travels only through private process pipes.
        env = {k: v for k, v in os.environ.items() if k.upper() != "CORE_AUTH_TOKEN"}
        self._proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                      stderr=subprocess.DEVNULL, bufsize=0, close_fds=True,
                                      env=env)
        self._thread = threading.Thread(target=self._relay, daemon=True)
        try:
            self._thread.start()
            if self._await(start + timeout, 0) != b"":
                raise OSError("invalid broker readiness")
        except BaseException:
            self.close()
            raise

    @classmethod
    def connect(cls, endpoint, timeout):
        if os.name != "nt" or not local_pipe(endpoint):
            raise ValueError("local Windows pipe required")
        return cls([sys.executable, "-I", "-S", "-u", str(Path(__file__).resolve()), endpoint,
                    str(os.getpid())], timeout)

    def _reply(self, limit):
        code, length = _HEADER.unpack(_read_exact(self._proc.stdout, _HEADER.size))
        if code != b"K" or length > limit:
            raise OSError("invalid broker reply")
        return _read_exact(self._proc.stdout, length)

    def _relay(self):
        try:
            self._responses.put((True, self._reply(0)))
            while True:
                item = self._requests.get()
                if item is _QUIT:
                    return
                op, value = item
                if op == b"W":
                    _write_all(self._proc.stdin, _HEADER.pack(op, len(value)))
                    _write_all(self._proc.stdin, value)
                    answer = self._reply(0)
                else:
                    _write_all(self._proc.stdin, _HEADER.pack(op, value))
                    answer = self._reply(value)
                self._responses.put((True, answer))
        except (EOFError, OSError, ValueError):
            # At most one outstanding request. Do not leak exception contents.
            try:
                self._responses.put_nowait((False, b""))
            except queue.Full:
                pass

    def _await(self, deadline, limit):
        # Check both sides of the queue read: a ready late reply must not
        # bypass an absolute deadline.
        try:
            budget = deadline - time.monotonic()
            if budget <= 0:
                raise queue.Empty
            ok, value = self._responses.get(timeout=budget)
            if time.monotonic() >= deadline:
                raise queue.Empty
        except queue.Empty:
            self.close()
            raise TimeoutError("pipe broker deadline") from None
        if not ok or len(value) > limit:
            self.close()
            raise OSError("pipe broker interrupted")
        return value

    def settimeout(self, timeout):
        if type(timeout) not in (int, float) or not 0 < timeout <= 900.0:
            raise ValueError("invalid broker timeout")
        self.timeout = timeout

    def _exchange(self, op, value, limit):
        if self.closed:
            raise OSError("pipe broker closed")
        deadline = time.monotonic() + self.timeout
        try:
            self._requests.put_nowait((op, value))
        except queue.Full:
            self.close()
            raise OSError("broker command already pending") from None
        return self._await(deadline, limit)

    def sendall(self, data):
        if not isinstance(data, bytes) or not 0 < len(data) <= MAX_TRANSFER:
            raise ValueError("invalid broker write")
        self._exchange(b"W", data, 0)

    def recv(self, length):
        if type(length) is not int or not 0 < length <= MAX_TRANSFER:
            raise ValueError("invalid broker read")
        result = self._exchange(b"R", length, length)
        if not result:
            self.close()
        return result

    def close(self):
        if self.closed:
            return
        self.closed = True  # Permanently poisoned, including timeout paths.
        try:
            self._requests.put_nowait(_QUIT)
        except queue.Full:
            pass
        # Terminate only the client broker, never the daemon. Killing the
        # process aborts a blocked synchronous named-pipe read/write/open.
        try:
            if self._proc.poll() is None:
                try:
                    self._proc.kill()
                except OSError:
                    if self._proc.poll() is None:
                        raise
            self._proc.wait(timeout=_CLEANUP_SECONDS)
        except (OSError, subprocess.TimeoutExpired):
            raise OSError("broker termination unconfirmed") from None
        if self._thread.ident is not None:
            self._thread.join(timeout=_CLEANUP_SECONDS)
            if self._thread.is_alive():
                # Do not close a stream still in use by a blocked thread.
                raise OSError("broker relay termination unconfirmed")
        self._proc.stdin.close()
        self._proc.stdout.close()


def _main():
    # This internal entry point never accepts credentials, arbitrary
    # commands or nonlocal endpoints; stderr is discarded by the parent.
    try:
        if os.name != "nt" or len(sys.argv) != 3 or not local_pipe(sys.argv[1]):
            return 1
        _guard_windows_parent(int(sys.argv[2]))
        return serve(lambda: _open_windows_pipe(sys.argv[1]), sys.stdin.buffer, sys.stdout.buffer)
    except (ValueError, OSError):
        return 1


if __name__ == "__main__":
    sys.exit(_main())

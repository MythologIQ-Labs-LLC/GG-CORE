"""Synthetic NumPy attention and a single-process lease model, not a native runtime.

Inputs are finite contiguous float32 tensors. A single head and one decode
query per row; tail lengths are independent. No model, auth, GPU allocator,
thread-safe cache or production dependency is provided.
"""
from __future__ import annotations

from dataclasses import dataclass
import hashlib
import re

import numpy as np

MAX_ROWS, MAX_TOKENS, MAX_HEAD = 64, 8192, 256
MAX_KV_BYTES = 64 << 20


def check(condition, message):
    if not condition:
        raise ValueError(message)


def tensor(value, ndim):
    check(type(value) is np.ndarray and value.dtype == np.float32
          and value.ndim == ndim and value.flags.c_contiguous
          and value.nbytes <= MAX_KV_BYTES and np.isfinite(value).all(),
          "invalid finite contiguous float32 tensor")
    return value


def inputs(q, pk, pv, tk, tv, lengths):
    for x, n in ((q, 2), (pk, 2), (pv, 2), (tk, 3), (tv, 3)):
        tensor(x, n)
    b, d = q.shape
    check(1 <= b <= MAX_ROWS and 1 <= d <= MAX_HEAD, "query shape")
    check(pk.shape == pv.shape and pk.shape[1] == d and tk.shape == tv.shape
          and tk.shape[0] == b and tk.shape[2] == d, "KV shape")
    p, t = pk.shape[0], tk.shape[1]
    check(p + t <= MAX_TOKENS, "context bound")
    check(type(lengths) is tuple and len(lengths) == b
          and all(type(n) is int and 0 <= n <= t and p + n > 0 for n in lengths),
          "invalid or empty context")
    return b, d, p, t


def _logits(q, k, d, batched=False):
    with np.errstate(over="raise", invalid="raise"):
        values = (np.einsum("bd,btd->bt", q, k, optimize=False)
                  if batched else q @ k.T)
        values *= np.float32(d ** -0.5)
    check(np.isfinite(values).all(), "nonfinite attention logits")
    return values


def _mask_tail(scores, lengths, offset=0):
    valid = np.arange(offset, offset + scores.shape[1])[None, :] < np.asarray(lengths)[:, None]
    scores[~valid] = -np.inf
    return scores


def _finish(result):
    check(np.isfinite(result).all(), "nonfinite attention output")
    return result


def dense_reference(q, pk, pv, tk, tv, lengths):
    """Independent float64 per-row concatenated-context oracle."""
    b, d, _, _ = inputs(q, pk, pv, tk, tv, lengths)
    out = []
    for i, n in enumerate(lengths):
        k = np.concatenate((pk, tk[i, :n])).astype(np.float64)
        v = np.concatenate((pv, tv[i, :n])).astype(np.float64)
        score = (k @ q[i].astype(np.float64)) / np.sqrt(d)
        w = np.exp(score - score.max())
        out.append((w @ v) / w.sum())
    return _finish(np.array(out))


def grouped_full(q, pk, pv, tk, tv, lengths):
    """Sharing-capable control; one shared K/V, full score tensor per row."""
    b, d, p, _ = inputs(q, pk, pv, tk, tv, lengths)
    prefix = _logits(q, pk, d)
    tail = _mask_tail(_logits(q, tk, d, True), lengths)
    scores = np.concatenate((prefix, tail), axis=1)
    scores -= scores.max(axis=1, keepdims=True)
    np.exp(scores, out=scores)
    scores /= scores.sum(axis=1, keepdims=True)
    with np.errstate(over="raise", invalid="raise"):
        output = scores[:, :p] @ pv + np.einsum("bt,btd->bd", scores[:, p:], tv, optimize=False)
    return _finish(output)


def _merge(m, z, a, scores, values, batched):
    """Merge one score block into running max, denominator, weighted sum.

    All-masked rows contribute exactly zero, including when previous state
    was empty. No separately normalized prefix/tail outputs are added.
    """
    mb = scores.max(axis=1)
    new_m = np.maximum(m, mb)
    safe = np.where(np.isfinite(new_m), new_m, np.float32(0))
    old_scale = np.exp(m - safe)
    with np.errstate(over="raise", invalid="raise"):
        scores -= safe[:, None]
        np.exp(scores, out=scores)
        weight = (np.einsum("bt,btd->bd", scores, values, optimize=False)
                  if batched else scores @ values)
        a = a * old_scale[:, None] + weight
        z = z * old_scale + scores.sum(axis=1)
    return new_m, z, a


def grouped_blocked(q, pk, pv, tk, tv, lengths, *, tile=256):
    """Grouped, tiled online softmax; no full-context score concatenation."""
    b, d, p, t = inputs(q, pk, pv, tk, tv, lengths)
    check(type(tile) is int and 1 <= tile <= MAX_TOKENS, "invalid tile")
    m = np.full(b, -np.inf, dtype=np.float32)
    z = np.zeros(b, dtype=np.float32)
    a = np.zeros((b, d), dtype=np.float32)
    for start in range(0, p, tile):
        stop = min(p, start + tile)
        score = _logits(q, pk[start:stop], d)
        m, z, a = _merge(m, z, a, score, pv[start:stop], False)
    for start in range(0, t, tile):
        stop = min(t, start + tile)
        score = _mask_tail(_logits(q, tk[:, start:stop], d, True), lengths, start)
        m, z, a = _merge(m, z, a, score, tv[:, start:stop], True)
    check(np.isfinite(z).all() and (z > 0).all(), "invalid normalization")
    return _finish(a / z[:, None])


@dataclass(frozen=True)
class PrefixIdentity:
    # Caller supplied, NOT authenticated by this toy.
    domain: str
    model: str
    tokenizer: str
    adapter: str
    context_config: str
    tokens: tuple[int, ...]

    def __post_init__(self):
        check(type(self.domain) is str and 0 < len(self.domain) <= 128, "invalid domain")
        check(all(type(v) is str and re.fullmatch(r"[0-9a-f]{64}", v)
                  for v in (self.model, self.tokenizer, self.adapter, self.context_config)),
              "invalid identity digest")
        check(type(self.tokens) is tuple and len(self.tokens) <= MAX_TOKENS
              and all(type(x) is int and 0 <= x <= 2**32-1 for x in self.tokens),
              "invalid tokens")


@dataclass
class _Entry:
    k: np.ndarray
    v: np.ndarray
    digest: bytes
    refs: int


@dataclass(frozen=True, eq=False)
class Lease:
    """Opaque, object-identity handle; caller cannot forge it by copying an ID."""


class PrefixPool:
    """Private single-process reference model: no auth or thread safety.

    Retains exact owned read-only K/V once per identity while live leases
    exist. No warm storage after last release. Caller tensors not owned or
    included in the payload budget; Python/NumPy temporaries excluded.
    """
    def __init__(self, budget_bytes, max_leases=MAX_ROWS):
        check(type(budget_bytes) is int and 0 <= budget_bytes <= MAX_KV_BYTES
              and type(max_leases) is int and 1 <= max_leases <= MAX_ROWS,
              "invalid pool limits")
        self.budget = budget_bytes
        self._max_leases = max_leases
        self._entries = {}
        self._live = {}
        self.closed = False

    @property
    def payload_bytes(self):
        return sum(e.k.nbytes + e.v.nbytes for e in self._entries.values())

    @property
    def live_count(self):
        return len(self._live)

    @staticmethod
    def _digest(k, v):
        h = hashlib.sha256()
        h.update(f"float32:{k.shape}:".encode("ascii"))
        h.update(memoryview(k).cast("B") if k.size else b"")
        h.update(memoryview(v).cast("B") if v.size else b"")
        return h.digest()

    def acquire(self, identity, k, v):
        check(not self.closed and type(identity) is PrefixIdentity
              and len(self._live) < self._max_leases, "pool closed or lease limit")
        tensor(k, 2)
        tensor(v, 2)
        check(k.shape == v.shape and k.shape[0] == len(identity.tokens)
              and 1 <= k.shape[1] <= MAX_HEAD, "prefix identity shape")
        pin = self._digest(k, v)
        existing = self._entries.get(identity)
        if existing is not None:
            check(existing.digest == pin, "conflicting prefix content")
        else:
            check(self.payload_bytes + k.nbytes + v.nbytes <= self.budget,
                  "prefix payload cap exceeded")
            # Immutable bytes, no writeable alias to the caller's array.
            k_owned = np.frombuffer(k.tobytes(), dtype=np.float32).reshape(k.shape)
            v_owned = np.frombuffer(v.tobytes(), dtype=np.float32).reshape(v.shape)
            check(self._digest(k_owned, v_owned) == pin, "prefix changed during copy")
            existing = _Entry(k_owned, v_owned, pin, 0)
            self._entries[identity] = existing
        lease = Lease()
        existing.refs += 1
        self._live[lease] = identity
        return lease

    def attend(self, leases, q, tk, tv, lengths, *, tile=256):
        check(not self.closed and type(leases) is tuple and 1 <= len(leases) <= MAX_ROWS
              and all(type(x) is Lease and x in self._live for x in leases)
              and len(set(leases)) == len(leases), "stale or duplicate lease")
        identity = self._live[leases[0]]
        check(all(self._live[x] == identity for x in leases), "mixed prefix identity")
        check(type(q) is np.ndarray and q.ndim == 2 and q.shape[0] == len(leases),
              "lease/query mismatch")
        # No array view is returned; only the new output tensor.
        entry = self._entries[identity]
        return grouped_blocked(q, entry.k, entry.v, tk, tv, lengths, tile=tile)

    def release(self, lease):
        check(not self.closed and type(lease) is Lease and lease in self._live,
              "stale or foreign lease")
        identity = self._live.pop(lease)
        entry = self._entries[identity]
        entry.refs -= 1
        if entry.refs == 0:
            del self._entries[identity]

    cancel = release  # Synchronous invalidation only; no active native work.

    def close(self):
        self._live.clear()
        self._entries.clear()
        self.closed = True

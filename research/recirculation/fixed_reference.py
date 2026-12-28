"""Model-free, synthetic causal recirculation reference (issue #333).

This deliberately represents serial token processing, not a production model,
optimized attention implementation, or a reproduction of Gemma decoding.
"""
from dataclasses import dataclass
import math

import numpy as np


def _vector(value, width):
    arr = np.asarray(value)
    if arr.shape != (width,) or arr.dtype.kind not in "fiu":
        raise ValueError("expected a real vector of the configured width")
    arr = arr.astype(np.float64, copy=True)
    if not np.isfinite(arr).all():
        raise ValueError("non-finite vector")
    return arr


def _coefficient(value):
    if isinstance(value, (bool, np.bool_)) or not isinstance(
        value, (int, float, np.integer, np.floating)
    ):
        raise ValueError("expected a finite nonnegative coefficient")
    try:
        value = float(value)
    except OverflowError as exc:
        raise ValueError("coefficient overflow") from exc
    if not math.isfinite(value) or value < 0:
        raise ValueError("expected a finite nonnegative coefficient")
    return value


def mix(destination, source, *, alpha, beta=1.0):
    """Match the feedback norm to the destination before weighted addition."""
    dst = np.asarray(destination)
    if dst.ndim != 1 or not dst.size:
        raise ValueError("expected nonempty residual vectors")
    dst = _vector(dst, dst.size)
    src = _vector(source, dst.size)
    alpha, beta = _coefficient(alpha), _coefficient(beta)
    try:
        with np.errstate(over="raise", divide="raise", invalid="raise", under="ignore"):
            if alpha == 0:
                return beta * dst
            source_max = np.max(np.abs(src))
            if source_max == 0:
                raise ValueError("undefined normalization of zero feedback source")
            dest_max = np.max(np.abs(dst))
            if dest_max == 0:
                matched = np.zeros_like(dst)
            else:
                source_scaled = src / source_max
                matched = (source_scaled / np.linalg.norm(source_scaled)
                           * np.linalg.norm(dst / dest_max)) * dest_max
            result = beta * dst + alpha * matched
    except FloatingPointError as exc:
        raise ValueError("non-finite mixing result") from exc
    if not np.isfinite(result).all():
        raise ValueError("non-finite mixing result")
    return result


@dataclass(frozen=True)
class Config:
    width: int = 4
    layers: int = 4
    destination: int = 0
    source: int = 2
    alpha: float = 0.2
    beta: float = 1.0
    seed: int = 17

    def __post_init__(self):
        ints = (self.width, self.layers, self.destination, self.source, self.seed)
        if any(type(x) is not int for x in ints):
            raise ValueError("indices, dimensions, and seed must be integers")
        if (self.width < 1 or not 0 <= self.destination < self.source < self.layers
                or self.seed < 0):
            raise ValueError("require positive width and 0 <= destination < source < layers")
        _coefficient(self.alpha)
        _coefficient(self.beta)


@dataclass(frozen=True)
class Step:
    readout: np.ndarray
    first_residuals: tuple
    injected_residual: np.ndarray | None


class FrozenStack:
    """Fixed toy single-head causal attention with a nonlinear residual update."""

    def __init__(self, config):
        self.config = config
        self._active_sequences = set()
        rng = np.random.default_rng(config.seed)
        self._weights = tuple(
            tuple(rng.normal(0, 0.3 / math.sqrt(config.width),
                             (config.width, config.width)) for _ in range(4))
            for _ in range(config.layers)
        )
        for layer in self._weights:
            for matrix in layer:
                matrix.setflags(write=False)

    def open_sequence(self, sequence_id, *, replay=True):
        if not isinstance(sequence_id, str) or not sequence_id:
            raise ValueError("expected a nonempty sequence identifier")
        if type(replay) is not bool:
            raise ValueError("replay must be a bool")
        if not replay and (self.config.alpha != 0 or self.config.beta != 1):
            raise ValueError("baseline requires alpha=0 and beta=1")
        if sequence_id in self._active_sequences:
            raise ValueError("sequence identifier already active")
        sequence = _Sequence(self, sequence_id, replay)
        self._active_sequences.add(sequence_id)
        return sequence

    def _layer(self, layer, residual, prior):
        q, k, v, out = self._weights[layer]
        key = residual @ k
        value = residual @ v
        # The current slot is represented once; prior contains only older slots.
        keys = np.stack([item[0] for item in prior] + [key])
        values = np.stack([item[1] for item in prior] + [value])
        logits = keys @ (residual @ q) / math.sqrt(self.config.width)
        probabilities = np.exp(logits - logits.max())
        probabilities /= probabilities.sum()
        updated = residual + np.tanh((probabilities @ values) @ out)
        if not all(np.isfinite(x).all() for x in (key, value, logits, updated)):
            raise ValueError("non-finite attention computation")
        return updated, (key, value)


class _Sequence:
    """One independent cache, with strictly consecutive token positions."""

    def __init__(self, stack, sequence_id, replay):
        self._stack, self._sequence_id, self._replay = stack, sequence_id, replay
        self._cache = tuple(() for _ in range(stack.config.layers))
        self._closed = False

    @property
    def length(self):
        return len(self._cache[0])

    def close(self):
        if not self._closed:
            self._stack._active_sequences.remove(self._sequence_id)
            self._closed = True

    def snapshot(self):
        """Copy all cache entries for diagnostics (no mutable state alias)."""
        return tuple(tuple((k.copy(), v.copy()) for k, v in layer)
                     for layer in self._cache)

    def step(self, sequence_id, position, embedding):
        config = self._stack.config
        if self._closed or sequence_id != self._sequence_id:
            raise ValueError("closed sequence or wrong sequence identifier")
        if type(position) is not int or position != self.length:
            raise ValueError("expected next consecutive position")
        residual = _vector(embedding, config.width)
        first, entries = [], []
        injected = None
        # Compute all tentative results before advancing any cache.
        try:
            with np.errstate(over="raise", divide="raise", invalid="raise", under="ignore"):
                for layer in range(config.layers):
                    residual, entry = self._stack._layer(layer, residual, self._cache[layer])
                    first.append(residual.copy())
                    entries.append(entry)
                readout = residual.copy()
                if self._replay:
                    injected = mix(first[config.destination], first[config.source],
                                   alpha=config.alpha, beta=config.beta)
                    residual = injected
                    # Indices describe *outputs* of layers. Keep the lower-layer
                    # entries; replay the upper layers on the SAME position.
                    for layer in range(config.destination + 1, config.layers):
                        residual, entries[layer] = self._stack._layer(
                            layer, residual, self._cache[layer])
        except FloatingPointError as exc:
            raise ValueError("non-finite attention computation") from exc
        self._cache = tuple(layer + (entry,) for layer, entry in zip(self._cache, entries))
        return Step(readout, tuple(first), None if injected is None else injected.copy())

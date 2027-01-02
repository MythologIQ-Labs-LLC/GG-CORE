#!/usr/bin/env python3
"""Deterministic original synthetic ONNX classifier, no third-party package.

The graph looks up the first token's two logits via two opset-13 Gather nodes.
It tests the serving path, not sentiment, language understanding, or quality.
"""
import argparse
import struct
from pathlib import Path


def varint(value):
    result = bytearray()
    while value >= 128:
        result.append((value & 127) | 128)
        value >>= 7
    result.append(value)
    return bytes(result)


def integer(field, value):
    return varint(field << 3) + varint(value)


def data(field, value):
    if isinstance(value, str):
        value = value.encode("utf-8")
    return varint((field << 3) | 2) + varint(len(value)) + value


def shape(dims):
    return b"".join(
        data(1, integer(1, dim) if isinstance(dim, int) else data(2, dim))
        for dim in dims
    )


def value_info(name, dtype, dims):
    return data(1, name) + data(2, data(1, integer(1, dtype) + data(2, shape(dims))))


def gather(source, indices, destination, axis):
    # NodeProto: repeated input=1/output=2; op_type=4; attribute=5.
    # AttributeProto: name=1; i=3; type=20 (INT=2).
    return (
        data(1, source) + data(1, indices) + data(2, destination)
        + data(4, "Gather")
        + data(5, data(1, "axis") + integer(3, axis) + integer(20, 2))
    )


def model_bytes():
    # ONNX TensorProto: dims=1; data_type=2; float_data=4;
    # int64_data=7; name=8. A scalar has no dims field.
    first = integer(2, 7) + integer(7, 0) + data(8, "first_position")
    # Rows keyed by tokenizer IDs 0..6. "hello" (3) => class_a,
    # "good" (6) => class_b. Distinct logit gaps prove input sensitivity.
    logits = [0, 0, 0, 0, 0, 0, 2, 0, 0, 1, 1, 0, 0, 3]
    table = (
        integer(1, 7) + integer(1, 2) + integer(2, 1)
        + data(4, struct.pack("<14f", *logits)) + data(8, "logit_table")
    )
    # GraphProto: nodes=1; name=2; initializers=5; inputs=11; outputs=12.
    graph = (
        data(1, gather("input_ids", "first_position", "first_token", 1))
        + data(1, gather("logit_table", "first_token", "logits", 0))
        + data(2, "tiny_classifier")
        + data(5, first) + data(5, table)
        + b"".join(
            data(11, value_info(name, 7, [1, "seq"]))
            for name in ("input_ids", "attention_mask", "token_type_ids")
        )
        + data(12, value_info("logits", 1, [1, 2]))
    )
    # ModelProto: ir_version=1, producer_name=2, graph=7, opset_import=8.
    return (
        integer(1, 8) + data(2, "gg-core-fixture-gen")
        + data(7, graph) + data(8, integer(2, 13))
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    target = Path(__file__).with_name("model.onnx")
    expected = model_bytes()
    if args.check:
        if target.read_bytes() != expected:
            raise SystemExit("committed ONNX graph does not match generator")
    else:
        target.write_bytes(expected)


if __name__ == "__main__":
    main()

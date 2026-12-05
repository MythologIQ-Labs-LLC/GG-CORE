"""Bind verified ONNX tokenizer bytes to the actual runtime lookup path."""
from pathlib import Path


def require_sibling_tokenizer(model, tokenizer):
    expected = Path(model).with_name("tokenizer.json")
    if (expected.is_symlink() or not expected.is_file()
            or Path(tokenizer) != expected):
        raise ValueError("onnx-tokenizer-not-runtime-sibling")

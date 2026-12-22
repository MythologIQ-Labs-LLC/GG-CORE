"""Python consumer reference for typed inference in the gg_core wheel.

A reference, not a test: nothing in CI runs it. It needs an installed wheel
built with the ``onnx`` feature and locally staged ONNX models:

    cd core-runtime/python && maturin build --release -F onnx
    pip install --no-index --find-links ../target/wheels gg-core
    CORE_AUTH_TOKEN=... python typed_consumer.py /srv/gg-core \
        models/embedder.onnx models/classifier.onnx

Model paths are relative to the base path and must lie under ``models/``.
The embedded load contract registers a model under its file stem, so use
distinct stems, and keep each model's sibling tokenizer and manifest.
"""
import os
import pathlib
import sys

import gg_core


def stem(rel):
    return pathlib.PurePosixPath(rel).stem


def main(argv):
    if len(argv) != 4:
        print(f"usage: {argv[0]} BASE EMBEDDER CLASSIFIER", file=sys.stderr)
        return 2
    token = os.environ.get("CORE_AUTH_TOKEN")
    if not token:
        print("CORE_AUTH_TOKEN is not set", file=sys.stderr)
        return 2
    base, embedder, classifier = argv[1:]
    runtime = gg_core.Runtime(auth_token=token, base_path=base)
    print("gg_core", gg_core.__version__)
    try:
        with runtime.session() as session:
            session.load_model(embedder)
            session.load_model(classifier)
            vector = runtime.embed(stem(embedder), "hello world")
            verdict = runtime.classify(stem(classifier), "a great film")
            print("embedding dimensions:", len(vector))
            print("label:", verdict["label"], "confidence:", verdict["confidence"])
            session.unload_model(stem(classifier))
            session.unload_model(stem(embedder))
    except (gg_core.CoreError, RuntimeError) as exc:
        # Lifecycle refusals from load/unload surface as builtin RuntimeError.
        print(f"gg_core error: {type(exc).__name__}: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

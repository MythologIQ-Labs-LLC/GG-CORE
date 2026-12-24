"""GG-CORE - Greatest Good - Contained Offline Restricted Execution for Python

Local, offline inference runtime bindings. Every call goes through the
runtime's secure facade (input validation, ingress scan, admission, egress).

Example usage:

    import gg_core

    runtime = gg_core.Runtime(auth_token="your-secret-token", base_path="/models")

    # Text generation (GGUF) through a session
    with runtime.session() as session:
        result = session.infer("model-id", "Hello world")
        print(result.output)

    # Typed inference (ONNX embedding / classification models)
    vector = runtime.embed("embedder-id", "hello")            # list[float]
    rows = runtime.embed("embedder-id", ["a", "b"])           # list[list[float]]
    verdict = runtime.classify("classifier-id", "great film")
    print(verdict["label"], verdict["confidence"], verdict["all_labels"])
"""

from ._core import (
    # Main classes
    Runtime,
    Session,
    AsyncSession,
    InferenceParams,
    InferenceResult,
    StreamingResult,
    ModelInfo,
    # Exceptions
    CoreError,
    AuthenticationError,
    InferenceError,
    ModelError,
    TimeoutError,
    CancellationError,
    # Metadata
    __version__,
)

__all__ = [
    # Main classes
    "Runtime",
    "Session",
    "AsyncSession",
    "InferenceParams",
    "InferenceResult",
    "StreamingResult",
    "ModelInfo",
    # Exceptions
    "CoreError",
    "AuthenticationError",
    "InferenceError",
    "ModelError",
    "TimeoutError",
    "CancellationError",
    # Metadata
    "__version__",
]

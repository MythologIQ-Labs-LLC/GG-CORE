"""Type stubs for gg_core._core native module."""

from typing import Awaitable, Dict, List, Optional, Tuple, Union

__version__: str

# Exceptions
class CoreError(Exception):
    """Base exception for all GG-CORE errors."""
    pass

class AuthenticationError(CoreError):
    """Authentication or session validation failed."""
    pass

class InferenceError(CoreError):
    """Error during inference execution."""
    pass

class ModelError(CoreError):
    """Error loading or managing models."""
    pass

class TimeoutError(CoreError):
    """Operation timed out."""
    pass

class CancellationError(CoreError):
    """Operation was cancelled."""
    pass

# Classes
class Runtime:
    """Main runtime entry point for GG-CORE."""

    def __init__(
        self,
        auth_token: str,
        base_path: Optional[str] = None,
        max_context_length: int = 4096,
        max_queue_depth: int = 1000,
    ) -> None:
        """Create a new runtime instance.

        Args:
            auth_token: Authentication token for session validation
            base_path: Optional path to models directory
            max_context_length: Maximum context window (default: 4096)
            max_queue_depth: Maximum request queue depth (default: 1000)
        """
        ...

    def session(self) -> Session:
        """Create a synchronous session."""
        ...

    def session_async(self) -> AsyncSession:
        """Create an async session immediately; use it with async with."""
        ...

    def model_count(self) -> int:
        """Get number of loaded models."""
        ...

    def is_healthy(self) -> bool:
        """Check if runtime is healthy."""
        ...

    def embed(
        self,
        model_id: str,
        text: Union[str, List[str], Tuple[str, ...]],
        timeout_ms: Optional[int] = None,
    ) -> Union[List[float], List[List[float]]]:
        """Embed text through the secure typed inference path.

        A str returns one vector; a list/tuple of 1..=32 str returns one
        vector per input, in input order. Each text must be non-empty and at
        most 65536 UTF-8 bytes. timeout_ms must be > 0 when given.

        Raises:
            InferenceError: validation, security rejection, unknown model,
                unsupported task, timeout or execution failure
            TypeError: text is not a str or a list/tuple of str
        """
        ...

    def classify(
        self,
        model_id: str,
        text: str,
        timeout_ms: Optional[int] = None,
    ) -> Dict[str, object]:
        """Classify one text through the secure typed inference path.

        Returns a dict: {"label": str, "confidence": float,
        "all_labels": List[Tuple[str, float]]} (highest confidence first).
        """
        ...

    @staticmethod
    def version() -> str:
        """Get runtime version."""
        ...

class Session:
    """Synchronous session for inference operations."""

    def infer(
        self,
        model_id: str,
        prompt: str,
        params: Optional[InferenceParams] = None,
    ) -> InferenceResult:
        """Run text generation on a model.

        Args:
            model_id: Model identifier
            prompt: Text prompt
            params: Optional inference parameters

        Returns:
            InferenceResult with generated text
        """
        ...

    def load_model(self, model_path: str) -> int:
        """Load a model (path relative to base_path); returns its handle ID."""
        ...

    def unload_model(self, model_id: str) -> None:
        """Unload a model by identifier."""
        ...

    def __enter__(self) -> Session:
        ...

    def __exit__(self, exc_type: object, exc_val: object, exc_tb: object) -> bool:
        ...

class AsyncSession:
    """Async session for asyncio-based inference."""

    async def infer(
        self,
        model_id: str,
        prompt: str,
        params: Optional[InferenceParams] = None,
    ) -> InferenceResult:
        """Async text generation (same secure path as Session.infer)."""
        ...

    def __aenter__(self) -> Awaitable[AsyncSession]:
        ...

    def __aexit__(self, exc_type: object, exc_val: object, exc_tb: object) -> Awaitable[bool]:
        ...

class InferenceParams:
    """Inference parameters for controlling generation."""

    max_tokens: int
    temperature: float
    top_p: float
    top_k: int
    stream: bool
    timeout_ms: Optional[int]

    def __init__(
        self,
        max_tokens: int = 256,
        temperature: float = 0.7,
        top_p: float = 0.9,
        top_k: int = 40,
        stream: bool = False,
        timeout_ms: Optional[int] = None,
    ) -> None:
        ...

class InferenceResult:
    """Result from a text generation operation."""

    output: str
    tokens_generated: int
    finished: bool
    prompt_tokens: Optional[int]
    """Tokenized prompt length, or None when the backend did not report it."""
    completion_tokens: int
    """Generated tokens (equals tokens_generated)."""
    finish_reason: Optional[str]
    """"stop", "length", "cancelled" or "deadline"; None when unknown."""

    def usage(self) -> Dict[str, object]:
        """Usage as {"prompt_tokens": Optional[int], "completion_tokens": int,
        "finish_reason": Optional[str]}."""
        ...

    def __len__(self) -> int:
        ...

    def __str__(self) -> str:
        ...

class StreamingResult:
    """A single streaming result chunk (text-based)."""

    text: str
    is_final: bool
    error: Optional[str]

    @property
    def is_error(self) -> bool:
        """Check if this result indicates an error."""
        ...

class ModelInfo:
    """Information about a loaded model."""

    name: str
    size_bytes: int

    def __init__(self, name: str, size_bytes: int) -> None:
        ...

    @property
    def size_human(self) -> str:
        """Get human-readable size string."""
        ...

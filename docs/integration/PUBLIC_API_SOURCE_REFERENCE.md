# GG-CORE public API source reference (review draft)

Source: [`da911d97a6a772faa5c22ac6dbb635d27ff9e7ea`](https://github.com/MythologIQ-Labs-LLC/GG-CORE/tree/da911d97a6a772faa5c22ac6dbb635d27ff9e7ea).

**Source inventory only; not an approved supported API, a binary ABI check, installed qualification, or release authorization.** The crate version is `1.0.0-rc.1` at this source. Confirm exact installed artifact and feature support independently.

Declared Cargo feature names: `default`, `onnx`, `gguf`, `gguf-cuda`, `gguf-metal`, `llama-cpp-backend`, `cuda`, `metal`, `advanced`, `full`, `gpu`, `ffi`, `python`. Feature declaration is not evidence of a compiled, installed or usable backend.

## Embedded Rust

Use the secure Runtime facade, not direct inference-engine access. The following source entry points are observed; `infer_stream` requires `gguf`. Build identity is exposed separately in `build_identity.rs`.

```rust
pub fn new(config: RuntimeConfig) -> Self
pub async fn infer( &self, model_id: &str, prompt: &str, params: &InferenceParams, ) -> Result<InferenceResult, InferenceError>
pub fn infer_stream( &self, model_id: &str, prompt: &str, config: &InferenceConfig, ) -> Result<TokenStream, InferenceError>
```

Public root modules (visibility is NOT owner-approved stability): `build_identity`, `config`, `engine`, `health`, `ipc`, `memory`, `models`, `sandbox`, `scheduler`, `security`, `shutdown`, `telemetry`, `ab_testing`, `k8s`, `cli`, `deployment`, `shim`, `ffi`, `python`. Types, transitive methods and feature-gated visibility must be reviewed separately.

## C header (32 function declarations)

Requires `ffi`. Use the matching installed header and binary. These are header declarations, not verified exported symbols, ordinals, struct layout or calling convention.

```c
CoreErrorCode core_authenticate(struct CoreRuntime *runtime, const char *token, struct CoreSession **out_session);
CoreErrorCode core_session_validate(struct CoreRuntime *runtime, struct CoreSession *session);
void core_session_release(struct CoreSession *session);
const char *core_session_id(const struct CoreSession *session);
CoreErrorCode core_get_build_identity_json(char **out_json);
const char *core_get_last_error(void);
void core_clear_last_error(void);
CoreErrorCode core_health_check(struct CoreRuntime *runtime, struct CoreHealthReport *out_report);
bool core_is_alive(struct CoreRuntime *runtime);
bool core_is_ready(struct CoreRuntime *runtime);
CoreErrorCode core_get_metrics_json(struct CoreRuntime *runtime, char **out_json);
CoreErrorCode core_infer(struct CoreRuntime *runtime, struct CoreSession *session, const char *model_id, const char *prompt, const struct CoreInferenceParams *params, struct CoreInferenceResult *out_result);
CoreErrorCode core_infer_with_timeout(struct CoreRuntime *runtime, struct CoreSession *session, const char *model_id, const char *prompt, const struct CoreInferenceParams *params, uint64_t timeout_ms, struct CoreInferenceResult *out_result);
void core_free_result(struct CoreInferenceResult *result);
CoreErrorCode core_infer_bounded(struct CoreRuntime *runtime, struct CoreSession *session, const char *model_id, const char *prompt, const struct CoreInferenceParams *params, uint8_t *out_buf, size_t buf_len, size_t *out_len);
CoreErrorCode core_infer_with_usage(struct CoreRuntime *runtime, struct CoreSession *session, const char *model_id, const char *prompt, const struct CoreInferenceParams *params, struct CoreInferenceResult *out_result, struct CoreInferenceUsage *out_usage);
CoreErrorCode core_model_load(struct CoreRuntime *runtime, const char *model_path, uint64_t *out_handle_id);
CoreErrorCode core_model_unload(struct CoreRuntime *runtime, uint64_t handle_id);
CoreErrorCode core_model_info(struct CoreRuntime *runtime, uint64_t handle_id, struct CoreModelMetadata *out_metadata);
void core_free_model_metadata(struct CoreModelMetadata *metadata);
CoreErrorCode core_model_list(struct CoreRuntime *runtime, uint64_t *out_handles, uint32_t max_count, uint32_t *out_count);
CoreErrorCode core_model_count(struct CoreRuntime *runtime, uint32_t *out_count);
void core_config_default(struct CoreConfig *config);
CoreErrorCode core_runtime_create(const struct CoreConfig *config, struct CoreRuntime **out_runtime);
void core_runtime_destroy(struct CoreRuntime *runtime);
CoreErrorCode core_infer_streaming(struct CoreRuntime *runtime, struct CoreSession *session, const char *model_id, const char *prompt, const struct CoreInferenceParams *params, CoreStreamCallback callback, void *user_data);
void core_free_string(char *s);
CoreErrorCode core_embed(struct CoreRuntime *runtime, struct CoreSession *session, const char *model_id, const char *text, uint64_t timeout_ms, struct CoreEmbeddingResult *out_result);
CoreErrorCode core_embed_batch(struct CoreRuntime *runtime, struct CoreSession *session, const char *model_id, const char *const *texts, size_t text_count, uint64_t timeout_ms, struct CoreEmbeddingResult *out_result);
CoreErrorCode core_classify(struct CoreRuntime *runtime, struct CoreSession *session, const char *model_id, const char *text, uint64_t timeout_ms, struct CoreClassificationResult *out_result);
void core_free_embedding_result(struct CoreEmbeddingResult *result);
void core_free_classification_result(struct CoreClassificationResult *result);
```

The retained header exposes 3 value macros, the owner-approved typed limits: `MAX_TEXT_BYTES=65536`, `MAX_BATCH_SIZE=32`, `MAX_MODEL_ID_BYTES=1024`. The 34 internal macros were intentionally excluded rather than promised as public API. This pre-v1 source migration does not remove an exported binary function; the historical header is a test fixture only. The 31 previous declarations and type-layout source fingerprint are checked separately by `sdk112_c_identity_gate.py`. The additive model-free `core_get_build_identity_json` returns an owned UTF-8 JSON C string on success and clears a valid output slot on error. Free the returned string with the same loaded producer's `core_free_string`. Free other owned objects with their corresponding release functions; the writable output slot must not hold a live allocation requiring release. Check error codes and thread-local last error.

Native Windows C-only development verification was recorded at exact producer [`50a4c97f69ee1f63562789b2c7e8698847f0a5f8`](https://github.com/MythologIQ-Labs-LLC/GG-CORE/commit/50a4c97f69ee1f63562789b2c7e8698847f0a5f8) ([run 52383324132](https://github.com/MythologIQ-Labs-LLC/GG-CORE/actions/runs/52383324132)); the retained header bytes derive from that run. The retained-source anchor above is a different commit, not an independently qualified producer or approved release. The historical consumer was rebuilt, not a previously distributed executable. See [SDK112_C_IDENTITY_CONSOLIDATED.md](SDK112_C_IDENTITY_CONSOLIDATED.md).

## Python package (14 exported names)

Package `gg_core`; native module `gg_core._core` (feature `python`). These are source stub signatures, not verified runtime behavior. Native-only registered names: `StreamingIterator`.

```python
class Runtime:
    def __init__(self, auth_token: str, base_path: Optional[str]=None, max_context_length: int=4096, max_queue_depth: int=1000) -> None: ...
    def session(self) -> Session: ...
    def session_async(self) -> AsyncSession: ...
    def model_count(self) -> int: ...
    def is_healthy(self) -> bool: ...
    def embed(self, model_id: str, text: Union[str, List[str], Tuple[str, ...]], timeout_ms: Optional[int]=None) -> Union[List[float], List[List[float]]]: ...
    def classify(self, model_id: str, text: str, timeout_ms: Optional[int]=None) -> Dict[str, object]: ...
    @staticmethod
    def version() -> str: ...
class Session:
    def infer(self, model_id: str, prompt: str, params: Optional[InferenceParams]=None) -> InferenceResult: ...
    def load_model(self, model_path: str) -> int: ...
    def unload_model(self, model_id: str) -> None: ...
    def __enter__(self) -> Session: ...
    def __exit__(self, exc_type: object, exc_val: object, exc_tb: object) -> bool: ...
class AsyncSession:
    async def infer(self, model_id: str, prompt: str, params: Optional[InferenceParams]=None) -> InferenceResult: ...
    def __aenter__(self) -> Awaitable[AsyncSession]: ...
    def __aexit__(self, exc_type: object, exc_val: object, exc_tb: object) -> Awaitable[bool]: ...
class InferenceParams:
    max_tokens: int
    temperature: float
    top_p: float
    top_k: int
    stream: bool
    timeout_ms: Optional[int]
    def __init__(self, max_tokens: int=256, temperature: float=0.7, top_p: float=0.9, top_k: int=40, stream: bool=False, timeout_ms: Optional[int]=None) -> None: ...
class InferenceResult:
    output: str
    tokens_generated: int
    finished: bool
    prompt_tokens: Optional[int]
    completion_tokens: int
    finish_reason: Optional[str]
    def usage(self) -> Dict[str, object]: ...
    def __len__(self) -> int: ...
    def __str__(self) -> str: ...
class StreamingResult:
    text: str
    is_final: bool
    error: Optional[str]
    @property
    def is_error(self) -> bool: ...
class ModelInfo:
    name: str
    size_bytes: int
    def __init__(self, name: str, size_bytes: int) -> None: ...
    @property
    def size_human(self) -> str: ...
class CoreError(Exception):
    ...
class AuthenticationError(CoreError):
    ...
class InferenceError(CoreError):
    ...
class ModelError(CoreError):
    ...
class TimeoutError(CoreError):
    ...
class CancellationError(CoreError):
    ...
__version__: str
```

The source async context contract now declares `Runtime.session_async()` as a synchronous factory and returns awaitables from `AsyncSession.__aenter__`/`__aexit__`. The native source uses the running event loop's future and exit does not suppress exceptions. The separate Windows native Python wheel at `00e08443d1072a91259a7400977f729311e8f329` passed the five async-context installed tests; that evidence does not qualify this retained-source anchor. Lifecycle refusals and runtime/stub parity still require exact installed consumer acceptance.

## Local IPC (40 explicit frame tags)

Protocol types declare current/minimum V1 and support V1/V2 negotiation. The transport codec is JSON; no HTTP listener. Authenticate for protected operations and discover optional capabilities on that connection; compiled features do not prove installed model or device readiness. The per-operation permission matrix still requires separate acceptance. Use the exact payload definitions in the pinned protocol files below, rather than assuming all frames share the historical IPC schema page.

| Wire tag | Rust variant |
| --- | --- |
| `handshake` | `Handshake` |
| `handshake_ack` | `HandshakeAck` |
| `inference_request` | `InferenceRequest` |
| `inference_response` | `InferenceResponse` |
| `stream_chunk` | `StreamChunk` |
| `health_check` | `HealthCheck` |
| `health_response` | `HealthResponse` |
| `metrics_request` | `MetricsRequest` |
| `metrics_response` | `MetricsResponse` |
| `prometheus_request` | `PrometheusMetricsRequest` |
| `prometheus_response` | `PrometheusMetricsResponse` |
| `spans_request` | `SpansRequest` |
| `spans_response` | `SpansResponse` |
| `cancel_request` | `CancelRequest` |
| `cancel_response` | `CancelResponse` |
| `warmup_request` | `WarmupRequest` |
| `warmup_response` | `WarmupResponse` |
| `models_request` | `ModelsRequest` |
| `models_response` | `ModelsResponse` |
| `model_load_request` | `ModelLoadRequest` |
| `model_load_response` | `ModelLoadResponse` |
| `model_unload_request` | `ModelUnloadRequest` |
| `model_unload_response` | `ModelUnloadResponse` |
| `typed_inference_request` | `TypedInferenceRequest` |
| `typed_inference_response` | `TypedInferenceResponse` |
| `structured_inference_request` | `StructuredInferenceRequest` |
| `structured_inference_response` | `StructuredInferenceResponse` |
| `model_release_wait_request` | `ModelReleaseWaitRequest` |
| `model_release_wait_response` | `ModelReleaseWaitResponse` |
| `capabilities_request` | `CapabilitiesRequest` |
| `capabilities_response` | `CapabilitiesResponse` |
| `model_switch_request` | `ModelSwitchRequest` |
| `model_switch_response` | `ModelSwitchResponse` |
| `model_switch_status_request` | `ModelSwitchStatusRequest` |
| `model_switch_status_response` | `ModelSwitchStatusResponse` |
| `selection_trace_request` | `SelectionTraceRequest` |
| `selection_trace_response` | `SelectionTraceResponse` |
| `adaptive_status_request` | `AdaptiveStatusRequest` |
| `adaptive_status_response` | `AdaptiveStatusResponse` |
| `error` | `Error` |

The owner approved non-exhaustive Rust IpcMessage and nullable latency quantiles in #112. Consumers must include wildcard Rust matches; unknown latency is JSON null or human N/A, not zero. Quantile types: `p50_latency_ms: Option<f64>`, `p95_latency_ms: Option<f64>`, `p99_latency_ms: Option<f64>`.

## Exact reviewed input files

SHA-256 of original bytes; even comment-only edits require review. This is a scoped inventory, not all transitive Rust API, implementation sources, generated ABI or runtime behavior. No change is approved merely because a refreshed reference matches.

| Path | SHA-256 |
| --- | --- |
| `core-runtime/Cargo.toml` | `ebfec18d389e0ebce53e2a56df7f628fa2caf0d851c6e6091b37f9546fbfda61` |
| `core-runtime/cbindgen.toml` | `a0acdf05ac882b4bf1ebed953d9f2e1c063e02d7ad702baae8fc84910cbca062` |
| `core-runtime/include/gg_core.h` | `401c12e7fab4d8fd10be2ee1265d277aae0a2bf87bcfcdc71daf6dbec5769707` |
| `core-runtime/src/lib.rs` | `ab23902ea2795028c7b8670f8107fac28a5990d4da77e02c099ef44caa02fa81` |
| `core-runtime/src/runtime_facade.rs` | `52b1f49ccc6555e1d5239f1b0d470661a3cc471b3165ebc0518562aa04e71d44` |
| `core-runtime/src/build_identity.rs` | `c9f3ccb4fb72c074800b33e9887f5dfe57d26cf03a9551c96a4297ca6e2635a5` |
| `core-runtime/src/version_info.rs` | `2b301605cc9f5f59ee226225b389a367da2fb33184775c5f1802f61682e195a3` |
| `core-runtime/src/ffi/mod.rs` | `c96ddb89a8bbc33db0f01683ea6d84eca21aa84b86321daf2f69cab45b6f9392` |
| `core-runtime/src/ffi/build_identity.rs` | `b7f909cf9fae2bffd0c13cb7eef1fc9233ff188cedd266378f0488066f2a2ef2` |
| `core-runtime/src/ffi/types.rs` | `566f14c0669a02d1dbb5dc6c24b5862331f0662d4873083273ae73f26006e4d2` |
| `core-runtime/src/python/mod.rs` | `31873b017fc27abcccbed3ec19fefac6a997deb26c9dbd8477d19c7c023c98b4` |
| `core-runtime/src/python/runtime.rs` | `82a197605cbe515f48417fa2ccc228d7ae934596ba533aff2b2d9d393e55c15f` |
| `core-runtime/src/python/session.rs` | `debee7b55faf5eddd61571592269bf1056dbe33d7863ad17d9041033ad4b0953` |
| `core-runtime/src/python/streaming.rs` | `2ba443954e8a2a595bfb71e67b7ddf659136cc2a8b40aa543a63334b098688c7` |
| `core-runtime/python/gg_core/_core.pyi` | `92f1184a08f122ef9b5409a0c498bd7bde1e37383633018401b01ce7846a3c06` |
| `core-runtime/python/gg_core/__init__.py` | `9c1b2858d1d37522ac5f773516425933b7226c189972e1e12f53e38cd9fe2ffc` |
| `core-runtime/python/pyproject.toml` | `b886d48b2c7bc7659bad644550fbbe7cbdf3675193ca92eb1a8e4500f8579915` |
| `core-runtime/src/cli/status.rs` | `7110687caba4431e76ba675f8fae65dbfc3e310cef6655cf742e53cd3e49c7a0` |
| `core-runtime/src/ipc/mod.rs` | `b1c45c4530fc3c94c10de87bbd42413aed5907442b0d4bdc4320edac6dd20cff` |
| `core-runtime/src/ipc/protocol.rs` | `bea806001331572b6ae7a50c608d5480750a56212ae69f01c3828b3da0a427d4` |
| `core-runtime/src/ipc/protocol_types.rs` | `27fa9c057ef4fea1b15c4c9d4bd247f04434e1dafb2ca687506c7dcb48786599` |
| `core-runtime/src/ipc/protocol_compat.rs` | `13763de1c429aac7b06a4f4696faf924ea83dbeb2036214e00a4d28ad6d635e0` |
| `core-runtime/src/ipc/protocol_codec.rs` | `a2eeb5c356714957de40a772df3d1587e5eee60e8ca491678f698e2c20483d48` |
| `core-runtime/src/ipc/protocol_typed.rs` | `745538f7942a44075f12d4d5116438ce865bbec2e079c8c05f660d4ee9be44b0` |
| `core-runtime/src/ipc/protocol_structured.rs` | `41f6f3fb9c0837f3ca95c457fbc8ce61700d3f3359fa28cb237a6a428f335491` |
| `core-runtime/src/ipc/protocol_capability_types.rs` | `34e29b5b8a0c084bb23ff566ccdcb0b69abb434007b698f2648f0afab866de45` |
| `core-runtime/src/ipc/protocol_model_types.rs` | `e4a50fe47a1fc367248fdee765fb2913d8a79c07b578d92c3ab834c01aa1ada5` |
| `core-runtime/src/ipc/protocol_usage_types.rs` | `0fcd871fe983706f6de165d09463f953c3f6ad2880bc73cfdbe342d79e3f39e2` |
| `core-runtime/src/ipc/protocol_release_types.rs` | `5a1eb6062017b5dd4cb72b2916ac5961db34f0c13d5c1e81015af017b483a694` |
| `core-runtime/src/ipc/protocol_switch_types.rs` | `69dc273a71073671387f7f854bd145c9811285497c3daccf1f51c784c7f4eab7` |
| `core-runtime/src/ipc/protocol_selection_types.rs` | `cb64c9dc5c0655f97d2c76f6b8ffcd93b6ebd39c1c6cf4ed7bf6889965c867ac` |
| `core-runtime/src/ipc/protocol_adaptive_types.rs` | `748ce264aade4928d7fdede0f5b54135936ed8db8260d316f8d6ca190ae8c321` |

## Verify

From repository root with Python 3.12 (reference generator version): `python scripts/qualification/public_api_reference.py --check`. For a candidate diff, run `--render` (stdout only); inspect differences, do not overwrite this reference automatically. Deliberate baseline refresh requires a new source anchor, review and disposition under #112. This checker never grants release GO.

Remaining: detailed supported-surface and compatibility/deprecation disposition within owner-approved OD-9, exact installed CLI/IPC/Rust/C/Python conformance, genuine previous installed consumer/application-state migration, upgrade/rollback and independent acceptance. See the existing December 23 owner-approved Windows 11 x64 CPU/CUDA v1 scope in [V1_MILESTONE_GATES.md](../release/V1_MILESTONE_GATES.md); deferred platform evidence remains in the complete matrix. No additional platform or compatibility gate is waived.

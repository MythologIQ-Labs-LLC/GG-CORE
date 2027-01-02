# Tiny ONNX classifier (synthetic qualification fixture)

Original deterministic two-class synthetic graph, licensed under the repository's
Apache-2.0 license. It is not trained and does not measure model quality.

- ONNX IR 8, standard opset 13; 400-byte model.
- Gather the first token at position zero along sequence axis 1, then Gather
  that token ID's row from a seven-row, two-column float32 logit table.
- Inputs are int64 tensors of shape `[1, seq]` for `input_ids`,
  `attention_mask` and `token_type_ids`; the latter two are unused. The graph
  outputs `logits` of shape `[1, 2]`.
- The sibling tokenizer is byte-identical to the existing tiny embedder's
  committed WordPiece tokenizer. It has no post-processor and inserts no special
  tokens. Ordered classifier labels: `["class_a", "class_b"]`.

| Text | Token IDs | Logits | Winner | Softmax confidence |
| --- | --- | --- | --- | --- |
| hello world | 3, 4 | 2, 0 | class_a | 0.880797078 |
| good world | 6, 4 | 0, 3 | class_b | 0.952574127 |

The unequal winners and margins prevent a constant-output mock from satisfying
both positive checks. Tests assert the complete ordered score arrays, the
wrong-task refusal and fixture digest identity. The Unix IPC test also checks
authentication and ingress security rejection without echoing the prompt.

**Reproduce** with Python 3 standard library only:

```sh
python generate.py
python generate.py --check
sha256sum model.onnx tokenizer.json
```

Expected SHA-256:

- model.onnx: `cdf9301e39a8e1f98fe372793af332cb06334554f735087e0eeb0ee74a3cff9c`
- tokenizer.json: `fc04318be39a8b94432a8f8502fb728a6708a7810ba90cba4952eaab5cf071cf`

Native acceptance requires both named IPC and C-ABI classifier tests to execute
on the exact candidate. This fixture does **not** replace independently licensed
real MiniLM/DistilBERT artifacts, installed-package, supported-platform,
cancellation/quiescence, resource-reclamation, quality or release gates.

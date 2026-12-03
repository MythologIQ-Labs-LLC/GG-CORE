# Typed CLI input from standard input

Use `--stdin` to send a single UTF-8 text document to an already loaded embedding or classification model without placing the document in process arguments.

```sh
gg-core-cli embed --model minilm --stdin < document.txt
gg-core-cli classify --model classifier --stdin < document.txt
```

The identifiers are examples; use an installed, authorized model with the requested capability. Input is read until EOF, preserved exactly (including newlines), and limited to 65,536 bytes. Empty, oversized, invalid UTF-8, repeated `--stdin` or mixed `--stdin` and `--text` input is refused. This is a single-document input mode, not line-delimited batching. Existing repeated `--text` embedding behavior is unchanged. The daemon still negotiates the typed IPC feature, authenticates, validates, screens, and admits the request using the existing policy. Do not put credentials or sensitive text into shell arguments. Standard input avoids argv exposure but does not protect output, terminal scrollback, source files, or other local access.

The daemon request deadline starts after input collection; producers must close the stream. This is not a new transport or a new wire capability.

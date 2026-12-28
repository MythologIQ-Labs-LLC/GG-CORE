//! Shared fixture identity and analytical golden results for #171.

use std::path::PathBuf;

pub const ID: &str = "tiny-classifier";
pub const MODEL_SHA256: &str = "cdf9301e39a8e1f98fe372793af332cb06334554f735087e0eeb0ee74a3cff9c";
pub const TOKENIZER_SHA256: &str =
    "fc04318be39a8b94432a8f8502fb728a6708a7810ba90cba4952eaab5cf071cf";
pub const LABELS: [&str; 2] = ["class_a", "class_b"];
pub const CASES: [(&str, &str, &str, f32); 2] = [
    ("hello world", LABELS[0], LABELS[1], 0.880_797_1),
    ("good world", LABELS[1], LABELS[0], 0.952_574_13),
];

/// Always assert fixture presence and byte identity, never skip.
pub fn fixture_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/models/onnx")
        .join(ID);
    for (name, digest) in [
        ("model.onnx", MODEL_SHA256),
        ("tokenizer.json", TOKENIZER_SHA256),
    ] {
        let path = dir.join(name);
        assert_eq!(
            gg_core::models::integrity::file_sha256_hex(&path)
                .expect("committed classifier fixture must be readable"),
            digest,
            "classifier fixture changed: {path:?}"
        );
    }
    dir
}

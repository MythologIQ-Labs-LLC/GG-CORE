//! `infer` argument parsing tests (sidecar of `infer_args.rs`).

use super::parse;

fn argv(flags: &[&str]) -> Vec<String> {
    ["gg-core-cli", "infer"]
        .iter()
        .chain(flags)
        .map(|s| s.to_string())
        .collect()
}

#[test]
fn single_prompt_flags_parse_as_before() {
    let args = parse(&argv(&[
        "--model",
        "m",
        "--prompt",
        "hi",
        "--max-tokens",
        "9",
        "--stream",
        "--timeout-ms",
        "5",
    ]))
    .unwrap();
    assert_eq!((args.model_id.as_str(), args.max_tokens), ("m", 9));
    assert!(args.stream && !args.json);
    assert_eq!(args.timeout_ms, 5);
    assert_eq!(args.temperature, None);
    let greedy = parse(&argv(&[
        "--model",
        "m",
        "--prompt",
        "hi",
        "--temperature",
        "0",
    ]));
    assert_eq!(greedy.unwrap().temperature, Some(0.0));
    assert_eq!(args.prompt().unwrap(), "hi");
}

#[test]
fn invalid_or_incomplete_arguments_refuse() {
    for flags in [
        &["--model", "m"][..],
        &["--prompt", "hi"],
        &["--model", "m", "--prompt"],
        &["--model", "m", "--prompt", "hi", "--bogus", "x"],
        &["--model", "m", "--prompt", "hi", "--timeout-ms", "0"],
        &["--model", "m", "--prompt", "hi", "--temperature", "2.5"],
        &["--model", "m", "--prompt", "hi", "--temperature", "NaN"],
        &["--model", "m", "--prompt", "hi", "--messages", "f.json"],
        &[
            "--model",
            "m",
            "--prompt",
            "hi",
            "--chat-template",
            "chatml",
            "--chat-template",
            "chatml",
        ],
    ] {
        assert!(parse(&argv(flags)).is_err(), "{flags:?}");
    }
}

#[test]
fn messages_need_a_template_and_no_separate_system() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.json");
    let file = path.to_str().unwrap();
    std::fs::write(&path, r#"[{"role":"user","content":"hi"}]"#).unwrap();
    let raw = parse(&argv(&["--model", "m", "--messages", file])).unwrap();
    assert!(raw.prompt().is_err());
    let with_system = parse(&argv(&[
        "--model",
        "m",
        "--messages",
        file,
        "--chat-template",
        "chatml",
        "--system",
        "s",
    ]))
    .unwrap();
    assert!(with_system.prompt().is_err());
    let chat = parse(&argv(&[
        "--model",
        "m",
        "--messages",
        file,
        "--chat-template",
        "chatml",
    ]))
    .unwrap();
    let expected = "<|im_start|>user\nhi<|im_end|>\n<|im_start|>assistant\n";
    assert_eq!(chat.prompt().unwrap(), expected);
}

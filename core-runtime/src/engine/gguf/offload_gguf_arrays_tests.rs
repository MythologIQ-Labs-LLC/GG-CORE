//! Array metadata reader tests over synthetic GGUF streams.

use super::super::tests::Synth;
use super::*;

fn array_bytes(element_type: u32, items: &[&[u8]]) -> Vec<u8> {
    let mut out = element_type.to_le_bytes().to_vec();
    out.extend_from_slice(&(items.len() as u64).to_le_bytes());
    items.iter().for_each(|item| out.extend_from_slice(item));
    out
}

fn keys(names: &[&str]) -> Vec<String> {
    names.iter().map(|k| (*k).to_owned()).collect()
}

fn read(file: &[u8], names: &[&str]) -> Result<HashMap<String, String>, String> {
    parse_arrays(file, file.len() as u64, &keys(names))
}

#[test]
fn integer_and_boolean_arrays_format_like_gguf_kv_to_str() {
    let ratios = array_bytes(
        5,
        &[
            &0i32.to_le_bytes(),
            &4i32.to_le_bytes(),
            &(-1i32).to_le_bytes(),
        ],
    );
    let flags = array_bytes(7, &[&[1], &[0]]);
    let file = Synth::new()
        .kv_u32("qwen4exp.block_count", 2)
        .kv_raw("qwen4exp.attention.compress_ratios", TYPE_ARRAY, &ratios)
        .kv_raw("qwen4exp.attention.recurrent_layers", TYPE_ARRAY, &flags)
        .kv_strings("tokenizer.ggml.tokens", &["a"])
        .tensor("token_embd.weight", 32)
        .build();
    let wanted = [
        "qwen4exp.attention.compress_ratios",
        "qwen4exp.attention.recurrent_layers",
        "qwen4exp.ple.layers",
    ];
    let found = read(&file, &wanted).expect("readable arrays");
    assert_eq!(found["qwen4exp.attention.compress_ratios"], "[0, 4, -1]");
    assert_eq!(
        found["qwen4exp.attention.recurrent_layers"],
        "[true, false]"
    );
    assert!(!found.contains_key("qwen4exp.ple.layers"));
}

#[test]
fn wanted_scalars_are_skipped_and_bad_arrays_refuse() {
    let floats = array_bytes(6, &[&1.0f32.to_le_bytes()]);
    let float_file = Synth::new()
        .kv_raw("a.ratios", TYPE_ARRAY, &floats)
        .tensor("t", 32)
        .build();
    assert!(read(&float_file, &["a.ratios"]).is_err());
    let scalar_file = Synth::new().kv_u32("a.ratios", 4).tensor("t", 32).build();
    assert!(read(&scalar_file, &["a.ratios"]).unwrap().is_empty());
    let strings = Synth::new()
        .kv_strings("a.ratios", &["4"])
        .tensor("t", 32)
        .build();
    assert!(read(&strings, &["a.ratios"]).is_err());
    let one = array_bytes(4, &[&4u32.to_le_bytes()]);
    let twice = Synth::new()
        .kv_raw("a.ratios", TYPE_ARRAY, &one)
        .kv_raw("a.ratios", TYPE_ARRAY, &one)
        .tensor("t", 32)
        .build();
    assert!(read(&twice, &["a.ratios"]).is_err());
}

#[test]
fn oversized_or_truncated_arrays_refuse() {
    let mut huge = 4u32.to_le_bytes().to_vec();
    huge.extend_from_slice(&u64::MAX.to_le_bytes());
    let file = Synth::new()
        .kv_raw("a.ratios", TYPE_ARRAY, &huge)
        .tensor("t", 32)
        .build();
    assert!(read(&file, &["a.ratios"]).is_err());
    let ok = Synth::new()
        .kv_raw(
            "a.ratios",
            TYPE_ARRAY,
            &array_bytes(4, &[&4u32.to_le_bytes()]),
        )
        .tensor("t", 32)
        .build();
    assert!(parse_arrays(&ok[..30], 30, &keys(&["a.ratios"])).is_err());
}

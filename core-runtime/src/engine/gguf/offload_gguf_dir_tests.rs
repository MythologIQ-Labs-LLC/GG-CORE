//! Model-free GGUF tensor-directory tests over synthetic byte streams.

use super::*;

/// Minimal GGUF v3 writer: metadata entries, tensor infos, padded data.
pub(crate) struct Synth {
    kv: Vec<u8>,
    n_kv: u64,
    tensors: Vec<(String, u64)>,
    alignment: u64,
    version: u32,
}

fn put_string(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u64).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

impl Synth {
    pub(crate) fn new() -> Self {
        Self {
            kv: Vec::new(),
            n_kv: 0,
            tensors: Vec::new(),
            alignment: DEFAULT_ALIGNMENT,
            version: 3,
        }
    }

    pub(crate) fn kv_raw(mut self, key: &str, value_type: u32, value: &[u8]) -> Self {
        put_string(&mut self.kv, key);
        self.kv.extend_from_slice(&value_type.to_le_bytes());
        self.kv.extend_from_slice(value);
        self.n_kv += 1;
        self
    }

    pub(crate) fn kv_u32(self, key: &str, value: u32) -> Self {
        self.kv_raw(key, TYPE_U32, &value.to_le_bytes())
    }

    pub(crate) fn kv_strings(mut self, key: &str, values: &[&str]) -> Self {
        put_string(&mut self.kv, key);
        self.kv.extend_from_slice(&TYPE_ARRAY.to_le_bytes());
        self.kv.extend_from_slice(&TYPE_STRING.to_le_bytes());
        self.kv
            .extend_from_slice(&(values.len() as u64).to_le_bytes());
        for value in values {
            put_string(&mut self.kv, value);
        }
        self.n_kv += 1;
        self
    }

    pub(crate) fn tensor(mut self, name: &str, bytes: u64) -> Self {
        self.tensors.push((name.into(), bytes));
        self
    }

    fn infos(&self) -> (Vec<u8>, u64) {
        let mut out = Vec::new();
        let mut offset = 0u64;
        for (name, bytes) in &self.tensors {
            put_string(&mut out, name);
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&bytes.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
            offset += bytes.next_multiple_of(self.alignment);
        }
        (out, offset)
    }

    pub(crate) fn build(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&(self.tensors.len() as u64).to_le_bytes());
        out.extend_from_slice(&self.n_kv.to_le_bytes());
        out.extend_from_slice(&self.kv);
        let (infos, data_len) = self.infos();
        out.extend_from_slice(&infos);
        out.resize(out.len().next_multiple_of(self.alignment as usize), 0);
        out.resize(out.len() + data_len as usize, 0xAB);
        out
    }
}

fn parse_bytes(bytes: &[u8]) -> Result<Vec<TensorExtent>, String> {
    parse(bytes, bytes.len() as u64)
}

fn extent_of(extents: &[TensorExtent], name: &str) -> u64 {
    extents.iter().find(|t| t.name == name).expect(name).bytes
}

#[test]
fn extents_are_padded_upper_bounds_of_each_tensor() {
    let file = Synth::new()
        .kv_strings("tokenizer.ggml.tokens", &["a", "bb", "ccc"])
        .kv_u32("llama.block_count", 2)
        .tensor("token_embd.weight", 100)
        .tensor("blk.0.attn_q.weight", 64)
        .tensor("output.weight", 33)
        .build();
    let extents = parse_bytes(&file).expect("valid synthetic GGUF");
    assert_eq!(extents.len(), 3);
    assert_eq!(extent_of(&extents, "token_embd.weight"), 128);
    assert_eq!(extent_of(&extents, "blk.0.attn_q.weight"), 64);
    assert_eq!(extent_of(&extents, "output.weight"), 64);
}

#[test]
fn explicit_alignment_is_honoured_and_invalid_alignment_refused() {
    let mut synth = Synth::new()
        .kv_u32(ALIGNMENT_KEY, 64)
        .tensor("a", 10)
        .tensor("b", 70);
    synth.alignment = 64;
    let extents = parse_bytes(&synth.build()).expect("64-byte alignment");
    assert_eq!(extent_of(&extents, "a"), 64);
    assert_eq!(extent_of(&extents, "b"), 128);
    for bad in [0, 3, 48] {
        let file = Synth::new()
            .kv_u32(ALIGNMENT_KEY, bad)
            .tensor("a", 32)
            .build();
        assert!(parse_bytes(&file).is_err(), "alignment {bad}");
    }
}

#[test]
fn malformed_headers_refuse() {
    let good = Synth::new().tensor("a", 32).build();
    assert!(parse_bytes(&good).is_ok());
    let mut bad_magic = good.clone();
    bad_magic[0] = b'X';
    assert!(parse_bytes(&bad_magic).is_err());
    let mut v1 = Synth::new().tensor("a", 32);
    v1.version = 1;
    assert!(parse_bytes(&v1.build()).is_err());
    assert!(parse_bytes(&good[..20]).is_err(), "truncated header");
    assert!(parse_bytes(&[]).is_err());
    assert!(parse_bytes(&Synth::new().build()).is_err(), "no tensors");
}

#[test]
fn truncated_data_and_duplicate_names_refuse() {
    let file = Synth::new().tensor("a", 32).tensor("b", 32).build();
    assert!(parse_bytes(&file[..file.len() - 32]).is_err(), "b past end");
    let dup = Synth::new().tensor("a", 32).tensor("a", 32).build();
    assert!(parse_bytes(&dup).is_err());
}

#[test]
fn declared_length_bounds_every_read() {
    let file = Synth::new()
        .kv_strings("k", &["x"; 4])
        .tensor("a", 32)
        .build();
    // The stream holds the bytes, but the declared length says otherwise.
    assert!(parse(&file[..], 30).is_err());
}

#[test]
fn unknown_metadata_types_and_nested_arrays_refuse() {
    let mut unknown = Synth::new().tensor("a", 32);
    put_string(&mut unknown.kv, "k");
    unknown.kv.extend_from_slice(&99u32.to_le_bytes());
    unknown.n_kv += 1;
    assert!(parse_bytes(&unknown.build()).is_err());
    let mut nested = Synth::new().tensor("a", 32);
    put_string(&mut nested.kv, "k");
    nested.kv.extend_from_slice(&TYPE_ARRAY.to_le_bytes());
    nested.kv.extend_from_slice(&TYPE_ARRAY.to_le_bytes());
    nested.kv.extend_from_slice(&1u64.to_le_bytes());
    nested.n_kv += 1;
    assert!(parse_bytes(&nested.build()).is_err());
}

#[test]
fn reads_a_real_file_from_disk() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("synthetic.gguf");
    std::fs::write(&path, Synth::new().tensor("a", 40).build()).expect("write");
    let extents = read_tensor_extents(&path).expect("parse from disk");
    assert_eq!(
        extents,
        vec![TensorExtent {
            name: "a".into(),
            bytes: 64
        }]
    );
    assert!(read_tensor_extents(&dir.path().join("absent.gguf")).is_err());
}

#[test]
fn split_models_refuse_but_single_shard_markers_pass() {
    let single = Synth::new()
        .kv_raw(SPLIT_KEY, TYPE_U16, &1u16.to_le_bytes())
        .tensor("a", 32)
        .build();
    assert!(parse_bytes(&single).is_ok());
    let split = Synth::new()
        .kv_raw(SPLIT_KEY, TYPE_U16, &3u16.to_le_bytes())
        .tensor("a", 32)
        .build();
    assert!(parse_bytes(&split).is_err());
    let wrong_type = Synth::new().kv_u32(SPLIT_KEY, 1).tensor("a", 32).build();
    assert!(parse_bytes(&wrong_type).is_err());
}

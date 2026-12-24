//! Bounded GGUF tensor-directory reader for the pre-weight GPU projection:
//! header, skipped metadata (only `general.alignment` is kept), then each
//! tensor's name and offset. A tensor's extent is the distance to the next
//! offset (or the end of the file): an upper bound on its size (at most
//! `alignment - 1` padding) that needs no per-quantization size table.
//! Nothing is mapped and no native code runs. Version 1, unknown or nested
//! types, oversized counts/strings, non-UTF-8 names, duplicate names or
//! offsets and unaligned or out-of-file offsets all refuse. Split metadata
//! (`split.no`, `split.count`, `split.tensors.count`) is read with its exact
//! upstream types; the test-only `read_tensor_extents` still refuses a multi-file model,
//! whose complete directory only `offload_gguf_split.rs` may assemble.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

#[path = "offload_gguf_cursor.rs"]
mod cursor;
use cursor::Cursor;
#[path = "offload_gguf_split_meta.rs"]
mod split_meta;
#[cfg(test)]
use split_meta::single_file;
use split_meta::SplitFields;
pub(crate) use split_meta::{read_split_meta, SplitMeta};
#[path = "offload_gguf_arrays.rs"]
mod arrays;
#[cfg(feature = "gguf")]
pub(crate) use arrays::read_arrays;

const MAGIC: [u8; 4] = *b"GGUF";
const MAX_TENSORS: u64 = 1 << 20;
const MAX_KV: u64 = 1 << 20;
const MAX_NAME: u64 = 1 << 16;
const MAX_STRING: u64 = 1 << 26;
const MAX_DIMS: u32 = 4;
const DEFAULT_ALIGNMENT: u64 = 32;
const ALIGNMENT_KEY: &str = "general.alignment";
#[cfg(test)]
const SPLIT_KEY: &str = "split.count";
#[cfg(test)]
const TYPE_U16: u32 = 2;
const TYPE_U32: u32 = 4;
const TYPE_STRING: u32 = 8;
const TYPE_ARRAY: u32 = 9;

/// One tensor's name and the upper bound of its stored bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TensorExtent {
    pub name: String,
    pub bytes: u64,
}

/// Upper-bound tensor extents of a single-file GGUF at `path`.
#[cfg(test)]
pub(crate) fn read_tensor_extents(path: &Path) -> Result<Vec<TensorExtent>, String> {
    let (split, extents) = read_file(path)?;
    single_file(split)?;
    Ok(extents)
}

/// Split metadata and this file's own extents, without the single-file rule.
pub(crate) fn read_file(path: &Path) -> Result<(SplitMeta, Vec<TensorExtent>), String> {
    let file = File::open(path).map_err(|e| format!("GGUF open failed: {e}"))?;
    let len = file
        .metadata()
        .map_err(|e| format!("GGUF stat failed: {e}"))?
        .len();
    parse_file(BufReader::new(file), len)
}

/// Parse a single-file GGUF stream of `file_len` bytes (testable without a file).
#[cfg(test)]
pub(crate) fn parse<R: Read>(reader: R, file_len: u64) -> Result<Vec<TensorExtent>, String> {
    let (split, extents) = parse_file(reader, file_len)?;
    single_file(split)?;
    Ok(extents)
}

/// Parse one GGUF stream: its split metadata and its own tensor extents.
pub(crate) fn parse_file<R: Read>(
    reader: R,
    file_len: u64,
) -> Result<(SplitMeta, Vec<TensorExtent>), String> {
    let mut cursor = Cursor {
        inner: reader,
        pos: 0,
        len: file_len,
    };
    let (n_tensors, n_kv) = header(&mut cursor)?;
    let (alignment, split) = skip_metadata(&mut cursor, n_kv)?;
    let infos = tensor_infos(&mut cursor, n_tensors, alignment)?;
    let data_start = cursor
        .pos
        .checked_next_multiple_of(alignment)
        .filter(|start| *start <= file_len)
        .ok_or("GGUF tensor data section starts past the end of the file")?;
    Ok((split, extents(infos, file_len - data_start)?))
}

fn header<R: Read>(cursor: &mut Cursor<R>) -> Result<(u64, u64), String> {
    let mut magic = [0u8; 4];
    cursor.exact(&mut magic)?;
    if magic != MAGIC {
        return Err("not a GGUF file".into());
    }
    let version = cursor.u32()?;
    if !(2..=3).contains(&version) {
        return Err(format!("unsupported GGUF version {version}"));
    }
    let n_tensors = cursor.u64()?;
    let n_kv = cursor.u64()?;
    if n_tensors == 0 || n_tensors > MAX_TENSORS || n_kv > MAX_KV {
        return Err("GGUF tensor or metadata count is out of bounds".into());
    }
    Ok((n_tensors, n_kv))
}

/// Skip every metadata value; return the (validated) tensor alignment and
/// the split metadata (each key at most once, with its exact type).
fn skip_metadata<R: Read>(cursor: &mut Cursor<R>, n_kv: u64) -> Result<(u64, SplitMeta), String> {
    let mut alignment = None;
    let mut split = SplitFields::default();
    for _ in 0..n_kv {
        let key = cursor.string(MAX_NAME)?;
        let value_type = cursor.u32()?;
        if split.take(cursor, &key, value_type)? {
            continue;
        }
        if key != ALIGNMENT_KEY {
            skip_value(cursor, value_type)?;
            continue;
        }
        let value = (value_type == TYPE_U32).then(|| cursor.u32()).transpose()?;
        let valid = value.filter(|a| a.is_power_of_two()).map(u64::from);
        if alignment.is_some() || valid.is_none() {
            return Err("GGUF general.alignment is duplicated or invalid".into());
        }
        alignment = valid;
    }
    Ok((alignment.unwrap_or(DEFAULT_ALIGNMENT), split.finish()?))
}

/// Fixed byte width of a scalar GGUF value type.
fn scalar_width(value_type: u32) -> Option<u64> {
    match value_type {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

fn skip_value<R: Read>(cursor: &mut Cursor<R>, value_type: u32) -> Result<(), String> {
    if let Some(width) = scalar_width(value_type) {
        return cursor.skip(width);
    }
    match value_type {
        TYPE_STRING => {
            let len = cursor.string_len(MAX_STRING)?;
            cursor.skip(len)
        }
        TYPE_ARRAY => skip_array(cursor),
        other => Err(format!("unknown GGUF metadata type {other}")),
    }
}

fn skip_array<R: Read>(cursor: &mut Cursor<R>) -> Result<(), String> {
    let element = cursor.u32()?;
    let count = cursor.u64()?;
    if let Some(width) = scalar_width(element) {
        let bytes = count.checked_mul(width).ok_or("GGUF array size overflow")?;
        return cursor.skip(bytes);
    }
    if element != TYPE_STRING || count > cursor.remaining() / 8 {
        return Err("GGUF array type or length is unsupported".into());
    }
    for _ in 0..count {
        let len = cursor.string_len(MAX_STRING)?;
        cursor.skip(len)?;
    }
    Ok(())
}

fn tensor_infos<R: Read>(
    cursor: &mut Cursor<R>,
    n_tensors: u64,
    alignment: u64,
) -> Result<Vec<(String, u64)>, String> {
    let mut infos = Vec::new();
    for _ in 0..n_tensors {
        let name = cursor.string(MAX_NAME)?;
        let n_dims = cursor.u32()?;
        if n_dims == 0 || n_dims > MAX_DIMS {
            return Err(format!("GGUF tensor {name} has {n_dims} dimensions"));
        }
        cursor.skip(8 * u64::from(n_dims))?;
        let _ggml_type = cursor.u32()?;
        let offset = cursor.u64()?;
        if !offset.is_multiple_of(alignment) {
            return Err(format!("GGUF tensor {name} offset is not aligned"));
        }
        infos.push((name, offset));
    }
    Ok(infos)
}

/// Distance from each offset to the next distinct one (or to the end).
fn extents(mut infos: Vec<(String, u64)>, data_len: u64) -> Result<Vec<TensorExtent>, String> {
    let mut names = HashSet::new();
    if !infos.iter().all(|(name, _)| names.insert(name.clone())) {
        return Err("GGUF tensor names are not unique".into());
    }
    infos.sort_by_key(|(_, offset)| *offset);
    let mut ends: Vec<u64> = infos.iter().skip(1).map(|(_, at)| *at).collect();
    ends.push(data_len);
    infos
        .into_iter()
        .zip(ends)
        .map(|((name, start), end)| match end.checked_sub(start) {
            Some(bytes) if bytes > 0 => Ok(TensorExtent { name, bytes }),
            _ => Err("GGUF tensor offsets overlap or exceed the file".into()),
        })
        .collect()
}

#[cfg(test)]
#[path = "offload_gguf_dir_tests.rs"]
pub(crate) mod tests;

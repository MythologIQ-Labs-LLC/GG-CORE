//! Integer and boolean metadata arrays of one GGUF file (sidecar of
//! `offload_gguf_dir.rs`). llama.cpp 1579b02 keeps no array values in the
//! string map behind `llama_model_meta_val_str` (`load_hparams` skips every
//! array key), so the hybrid working-memory bound reads the arrays it needs
//! from the file's own key/value section. Values are formatted as
//! `gguf_kv_to_str` formats them: `[a, b, ...]`, booleans as `true`/`false`.
//! Only wanted keys whose value is an array are returned (a scalar is left
//! to `meta_val_str`). A duplicated wanted key, or a wanted array of floats,
//! strings or nested arrays, refuses.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use super::{header, skip_value, Cursor, MAX_NAME, TYPE_ARRAY};

/// Longest array this reader formats (per-layer arrays are far shorter).
const MAX_ELEMENTS: u64 = 1 << 16;

/// The `keys` present in the GGUF file at `path`, formatted as above.
pub(crate) fn read_arrays(path: &Path, keys: &[String]) -> Result<HashMap<String, String>, String> {
    let file = File::open(path).map_err(|e| format!("GGUF open failed: {e}"))?;
    let len = file
        .metadata()
        .map_err(|e| format!("GGUF stat failed: {e}"))?
        .len();
    parse_arrays(BufReader::new(file), len, keys)
}

/// Stream form of [`read_arrays`] (testable without a file).
pub(crate) fn parse_arrays<R: Read>(
    reader: R,
    len: u64,
    keys: &[String],
) -> Result<HashMap<String, String>, String> {
    let mut cursor = Cursor {
        inner: reader,
        pos: 0,
        len,
    };
    let (_, n_kv) = header(&mut cursor)?;
    let mut found = HashMap::new();
    let mut seen = HashSet::new();
    for _ in 0..n_kv {
        let key = cursor.string(MAX_NAME)?;
        let value_type = cursor.u32()?;
        if !keys.contains(&key) {
            skip_value(&mut cursor, value_type)?;
            continue;
        }
        if !seen.insert(key.clone()) {
            return Err(format!("GGUF {key} is duplicated"));
        }
        if value_type != TYPE_ARRAY {
            skip_value(&mut cursor, value_type)?;
            continue;
        }
        let value = array(&mut cursor, &key)?;
        found.insert(key, value);
    }
    Ok(found)
}

fn array<R: Read>(cursor: &mut Cursor<R>, key: &str) -> Result<String, String> {
    let element_type = cursor.u32()?;
    let count = cursor.u64()?;
    if count > MAX_ELEMENTS || count > cursor.remaining() {
        return Err(format!("GGUF {key} array length is out of bounds"));
    }
    let mut values = Vec::new();
    for _ in 0..count {
        values.push(element(cursor, element_type, key)?);
    }
    Ok(format!("[{}]", values.join(", ")))
}

fn element<R: Read>(cursor: &mut Cursor<R>, ty: u32, key: &str) -> Result<String, String> {
    Ok(match ty {
        0 => byte(cursor)?.to_string(),
        1 => (byte(cursor)? as i8).to_string(),
        2 => cursor.u16()?.to_string(),
        3 => (cursor.u16()? as i16).to_string(),
        4 => cursor.u32()?.to_string(),
        5 => (cursor.u32()? as i32).to_string(),
        7 => (if byte(cursor)? != 0 { "true" } else { "false" }).to_owned(),
        10 => cursor.u64()?.to_string(),
        11 => (cursor.u64()? as i64).to_string(),
        other => return Err(format!("GGUF {key} has unsupported element type {other}")),
    })
}

fn byte<R: Read>(cursor: &mut Cursor<R>) -> Result<u8, String> {
    let mut raw = [0u8; 1];
    cursor.exact(&mut raw)?;
    Ok(raw[0])
}

#[cfg(test)]
#[path = "offload_gguf_arrays_tests.rs"]
mod tests;

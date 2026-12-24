//! Split metadata of one GGUF file (sidecar of `offload_gguf_dir.rs`):
//! `split.count` and `split.no` as `u16`, `split.tensors.count` as `i32`,
//! exactly as llama.cpp's `gguf-split` writes and its loader reads them.

use std::io::Read;

use super::Cursor;

const SPLIT_KEY: &str = "split.count";
const SPLIT_NO_KEY: &str = "split.no";
const SPLIT_TENSORS_KEY: &str = "split.tensors.count";
const TYPE_U16: u32 = 2;
const TYPE_I32: u32 = 5;

/// Split metadata of one GGUF file. `count` is 1 when `split.count` is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SplitMeta {
    pub count: u16,
    pub no: Option<u16>,
    pub tensors: Option<i32>,
}

impl Default for SplitMeta {
    fn default() -> Self {
        Self {
            count: 1,
            no: None,
            tensors: None,
        }
    }
}

/// A file that is not part of a multi-file model (`split.count` absent or 1).
#[cfg(test)]
pub(super) fn single_file(split: SplitMeta) -> Result<(), String> {
    if split.count != 1 || split.no.is_some_and(|no| no != 0) {
        return Err("split GGUF models are not projected from one file; refusing".into());
    }
    Ok(())
}

/// The three split keys as read, each at most once.
#[derive(Default)]
pub(super) struct SplitFields {
    count: Option<u16>,
    no: Option<u16>,
    tensors: Option<i32>,
}

impl SplitFields {
    /// Consume `key` if it is a split key; refuse a wrong type or a repeat.
    pub(super) fn take<R: Read>(
        &mut self,
        c: &mut Cursor<R>,
        key: &str,
        ty: u32,
    ) -> Result<bool, String> {
        let duplicate = || format!("GGUF {key} is duplicated or has the wrong type");
        match key {
            SPLIT_KEY if ty == TYPE_U16 && self.count.is_none() => self.count = Some(c.u16()?),
            SPLIT_NO_KEY if ty == TYPE_U16 && self.no.is_none() => self.no = Some(c.u16()?),
            SPLIT_TENSORS_KEY if ty == TYPE_I32 && self.tensors.is_none() => {
                self.tensors = Some(c.u32()? as i32)
            }
            SPLIT_KEY | SPLIT_NO_KEY | SPLIT_TENSORS_KEY => return Err(duplicate()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn finish(self) -> Result<SplitMeta, String> {
        let count = self.count.unwrap_or(1);
        if count == 0 {
            return Err("GGUF split.count is zero".into());
        }
        Ok(SplitMeta {
            count,
            no: self.no,
            tensors: self.tensors,
        })
    }
}

/// Split metadata from the header and key/value section only, or `None`
/// for bytes llama.cpp cannot parse as GGUF at all (too short for a header,
/// or no magic), for which it opens no other file. The tensor directory is
/// not read, so single-file models keep llama.cpp's own tensor checks.
pub(crate) fn read_split_meta<R: Read>(reader: R, len: u64) -> Result<Option<SplitMeta>, String> {
    const HEADER_BYTES: u64 = 24;
    if len < HEADER_BYTES {
        return Ok(None);
    }
    let mut cursor = Cursor {
        inner: reader,
        pos: 0,
        len,
    };
    let mut magic = [0u8; 4];
    cursor.exact(&mut magic)?;
    if magic != super::MAGIC {
        return Ok(None);
    }
    if !(2..=3).contains(&cursor.u32()?) {
        return Err("unsupported GGUF version".into());
    }
    let _tensors = cursor.u64()?;
    let n_kv = cursor.u64()?;
    if n_kv > super::MAX_KV {
        return Err("GGUF metadata count is out of bounds".into());
    }
    Ok(Some(super::skip_metadata(&mut cursor, n_kv)?.1))
}

//! Byte-counting GGUF header reader (sidecar of `offload_gguf_dir.rs`).

use std::io::{self, Read};

/// Byte-counting reader that never reads past the declared file length.
pub(super) struct Cursor<R> {
    pub(super) inner: R,
    pub(super) pos: u64,
    pub(super) len: u64,
}

impl<R: Read> Cursor<R> {
    pub(super) fn remaining(&self) -> u64 {
        self.len.saturating_sub(self.pos)
    }

    pub(super) fn exact(&mut self, buf: &mut [u8]) -> Result<(), String> {
        if (buf.len() as u64) > self.remaining() {
            return Err("GGUF header is truncated".into());
        }
        self.inner
            .read_exact(buf)
            .map_err(|e| format!("GGUF header read failed: {e}"))?;
        self.pos += buf.len() as u64;
        Ok(())
    }

    pub(super) fn u16(&mut self) -> Result<u16, String> {
        let mut raw = [0u8; 2];
        self.exact(&mut raw)?;
        Ok(u16::from_le_bytes(raw))
    }

    pub(super) fn u32(&mut self) -> Result<u32, String> {
        let mut raw = [0u8; 4];
        self.exact(&mut raw)?;
        Ok(u32::from_le_bytes(raw))
    }

    pub(super) fn u64(&mut self) -> Result<u64, String> {
        let mut raw = [0u8; 8];
        self.exact(&mut raw)?;
        Ok(u64::from_le_bytes(raw))
    }

    pub(super) fn skip(&mut self, n: u64) -> Result<(), String> {
        if n > self.remaining() {
            return Err("GGUF metadata runs past the end of the file".into());
        }
        let copied = io::copy(&mut (&mut self.inner).take(n), &mut io::sink())
            .map_err(|e| format!("GGUF header read failed: {e}"))?;
        if copied != n {
            return Err("GGUF header is truncated".into());
        }
        self.pos += n;
        Ok(())
    }

    pub(super) fn string_len(&mut self, max: u64) -> Result<u64, String> {
        let len = self.u64()?;
        if len > max || len > self.remaining() {
            return Err("GGUF string length is out of bounds".into());
        }
        Ok(len)
    }

    pub(super) fn string(&mut self, max: u64) -> Result<String, String> {
        let len = self.string_len(max)?;
        let mut raw = vec![0u8; len as usize];
        self.exact(&mut raw)?;
        String::from_utf8(raw).map_err(|_| "GGUF name is not UTF-8".into())
    }
}

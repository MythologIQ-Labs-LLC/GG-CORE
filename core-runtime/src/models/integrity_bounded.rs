//! Exact-length, bounded SHA-256 over an opened source (#50).
//!
//! The source's reported length is read before and after hashing and at most
//! one byte more than the expected size is consumed. A source that grows,
//! shrinks or reports a different length at either point is refused, so a
//! file appended or truncated while it is being read never yields a digest.
//! A same-length in-place rewrite is caught only by the caller's digest
//! comparison. Generic over [`SizedRead`] so tests can script a source whose
//! length or bytes change between the size check and the end of hashing;
//! production callers pass the opened [`File`].

use std::fs::File;
use std::io::{self, Read};

use sha2::{Digest, Sha256};

/// A readable source that can report its current length.
pub(crate) trait SizedRead: Read {
    fn current_len(&self) -> io::Result<u64>;
}

impl SizedRead for File {
    fn current_len(&self) -> io::Result<u64> {
        self.metadata().map(|metadata| metadata.len())
    }
}

/// Why no digest was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamFault {
    /// The length could not be queried or a read failed.
    Unavailable,
    /// The length before, during or after hashing was not `size`.
    SizeChanged,
}

/// Lowercase hex SHA-256 of exactly `size` bytes of `source`.
pub(crate) fn sha256_exact<R: SizedRead>(mut source: R, size: u64) -> Result<String, StreamFault> {
    let initial = source.current_len().map_err(|_| StreamFault::Unavailable)?;
    if initial != size {
        return Err(StreamFault::SizeChanged);
    }
    let mut digest = Sha256::new();
    let total = read_bounded(&mut source, size.saturating_add(1), &mut digest)?;
    let final_size = source.current_len().map_err(|_| StreamFault::Unavailable)?;
    if total != size || final_size != size {
        return Err(StreamFault::SizeChanged);
    }
    Ok(hex::encode(digest.finalize()))
}

/// Feed at most `limit` bytes into `digest`; returns the bytes consumed.
fn read_bounded<R: Read>(source: R, limit: u64, digest: &mut Sha256) -> Result<u64, StreamFault> {
    let mut bounded = source.take(limit);
    let mut buffer = [0u8; 65_536];
    let mut total = 0u64;
    loop {
        let n = bounded
            .read(&mut buffer)
            .map_err(|_| StreamFault::Unavailable)?;
        if n == 0 {
            return Ok(total);
        }
        total += n as u64;
        digest.update(&buffer[..n]);
    }
}

#[cfg(test)]
#[path = "integrity_bounded_tests.rs"]
pub(super) mod tests;

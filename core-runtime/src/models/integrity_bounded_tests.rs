//! Deterministic growth, shrink and mutation cases for [`sha256_exact`].
//! Scripted sources stand in for a file whose length or bytes change between
//! the size check and the end of hashing; one case appends to a real file.

use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{self, Read, Write};

use super::*;

/// Yields `chunks` in order and reports `lens` on successive length queries
/// (the last value repeats). `fail_after` makes the next read an I/O error
/// once that many chunks were served.
pub(crate) struct Scripted {
    chunks: VecDeque<Vec<u8>>,
    lens: Vec<u64>,
    queries: Cell<usize>,
    fail_after: Option<usize>,
    served: usize,
}

impl Scripted {
    pub(crate) fn new(chunks: &[&[u8]], lens: &[u64]) -> Self {
        Self {
            chunks: chunks.iter().map(|c| c.to_vec()).collect(),
            lens: lens.to_vec(),
            queries: Cell::new(0),
            fail_after: None,
            served: 0,
        }
    }
}

impl Read for Scripted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.fail_after == Some(self.served) {
            return Err(io::Error::other("scripted read failure"));
        }
        let Some(mut chunk) = self.chunks.pop_front() else {
            return Ok(0);
        };
        let n = chunk.len().min(buf.len());
        buf[..n].copy_from_slice(&chunk[..n]);
        if n < chunk.len() {
            self.chunks.push_front(chunk.split_off(n));
        }
        self.served += 1;
        Ok(n)
    }
}

impl SizedRead for Scripted {
    fn current_len(&self) -> io::Result<u64> {
        let i = self.queries.get();
        self.queries.set(i + 1);
        let last = self.lens.len().saturating_sub(1);
        Ok(self.lens[i.min(last)])
    }
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[test]
fn stable_source_hashes_exactly_its_bytes() {
    let source = Scripted::new(&[b"hel", b"lo"], &[5]);
    assert_eq!(sha256_exact(source, 5), Ok(sha(b"hello")));
}

#[test]
fn length_mismatch_before_reading_is_refused() {
    let source = Scripted::new(&[b"hello"], &[6]);
    assert_eq!(sha256_exact(source, 5), Err(StreamFault::SizeChanged));
}

#[test]
fn growth_during_read_is_refused_even_with_stable_reported_length() {
    // The size check saw 5 bytes; the reader then yields 8.
    let source = Scripted::new(&[b"hel", b"lo", b"XYZ"], &[5, 5]);
    assert_eq!(sha256_exact(source, 5), Err(StreamFault::SizeChanged));
}

#[test]
fn growth_after_the_last_read_is_refused() {
    let source = Scripted::new(&[b"hello"], &[5, 8]);
    assert_eq!(sha256_exact(source, 5), Err(StreamFault::SizeChanged));
}

#[test]
fn truncation_during_read_is_refused() {
    let source = Scripted::new(&[b"hel"], &[5, 5]);
    assert_eq!(sha256_exact(source, 5), Err(StreamFault::SizeChanged));
    let reported = Scripted::new(&[b"hello"], &[5, 3]);
    assert_eq!(sha256_exact(reported, 5), Err(StreamFault::SizeChanged));
}

#[test]
fn same_length_mutation_yields_a_different_digest() {
    // Bytes change after the first chunk; the length never moves, so only
    // the caller's digest comparison can refuse it.
    let source = Scripted::new(&[b"hel", b"XX"], &[5, 5]);
    let digest = sha256_exact(source, 5).expect("length is stable");
    assert_ne!(digest, sha(b"hello"));
    assert_eq!(digest, sha(b"helXX"));
}

#[test]
fn read_failure_mid_stream_is_unavailable() {
    let mut source = Scripted::new(&[b"hel", b"lo"], &[5]);
    source.fail_after = Some(1);
    assert_eq!(sha256_exact(source, 5), Err(StreamFault::Unavailable));
}

/// A real file that appends to itself (through a second handle) on its first
/// read, after the size check has passed.
struct AppendsOnFirstRead {
    file: File,
    path: std::path::PathBuf,
    appended: bool,
}

impl Read for AppendsOnFirstRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.appended {
            self.appended = true;
            let mut writer = std::fs::OpenOptions::new().append(true).open(&self.path)?;
            writer.write_all(b" and more")?;
        }
        self.file.read(buf)
    }
}

impl SizedRead for AppendsOnFirstRead {
    fn current_len(&self) -> io::Result<u64> {
        self.file.current_len()
    }
}

#[test]
fn real_file_appended_after_the_size_check_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grows.bin");
    std::fs::write(&path, b"hello").unwrap();
    let file = super::super::open_nofollow(&path).unwrap();
    let source = AppendsOnFirstRead {
        file,
        path: path.clone(),
        appended: false,
    };
    assert_eq!(sha256_exact(source, 5), Err(StreamFault::SizeChanged));
    let unchanged = super::super::open_nofollow(&path).unwrap();
    let len = unchanged.current_len().unwrap();
    assert_eq!(len, 14, "the append really happened");
    assert_eq!(sha256_exact(unchanged, len), Ok(sha(b"hello and more")));
}

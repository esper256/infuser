//! File descriptions and hashing shared by publishing and build validation.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, BufRead};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReuseFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

pub fn sha256_file(path: &std::path::Path) -> anyhow::Result<String> {
    let file = std::fs::File::open(path)?;
    Ok(sha256(io::BufReader::with_capacity(64 * 1024, file))?)
}

/// Accept a buffered file or an already resident byte slice without copying it.
pub(crate) fn sha256(mut input: impl BufRead) -> io::Result<String> {
    let mut digest = Sha256::new();
    loop {
        let chunk = input.fill_buf()?;
        let len = chunk.len();
        if len == 0 {
            break;
        }
        digest.update(chunk);
        input.consume(len);
    }
    Ok(finish_sha256(digest))
}

pub(crate) fn finish_sha256(digest: Sha256) -> String {
    digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

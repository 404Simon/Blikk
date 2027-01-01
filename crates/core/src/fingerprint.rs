use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SAMPLE: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fingerprint(pub i64);

impl Fingerprint {
    pub fn of<E>(
        bytes: u64,
        mut read: impl FnMut(u64, u64) -> Result<Vec<u8>, E>,
    ) -> Result<Self, E> {
        let start = bytes.min(SAMPLE);
        let end = (bytes - start).min(SAMPLE);
        let mut hash = Sha256::new();
        hash.update(bytes.to_le_bytes());
        hash.update(read(0, start)?);
        hash.update(read(bytes - end, end)?);
        let hash: [u8; 32] = hash.finalize().into();
        let (words, _) = hash.as_chunks();
        Ok(Self(
            words
                .iter()
                .fold(0, |mixed, word| mixed ^ i64::from_le_bytes(*word)),
        ))
    }

    pub fn of_file(file: &File) -> io::Result<Self> {
        Self::of(file.metadata()?.len(), |offset, length| {
            let mut sample = vec![0; usize::try_from(length).map_err(io::Error::other)?];
            file.read_exact_at(&mut sample, offset)?;
            Ok(sample)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn of(content: &[u8]) -> Fingerprint {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(content).unwrap();
        Fingerprint::of_file(&file).unwrap()
    }

    #[test]
    fn files_differ_when_their_start_end_or_size_does() {
        let content = vec![7; 300_000];
        let print = of(&content);
        assert_eq!(print, of(&content));
        assert_ne!(print, of(&content[1..]));
        for changed in [0, 65_535, 299_999] {
            let mut other = content.clone();
            other[changed] = 8;
            assert_ne!(print, of(&other), "{changed}");
        }
    }

    #[test]
    fn every_byte_of_a_small_file_counts() {
        let content = vec![7; 100_000];
        for changed in (0..content.len()).step_by(9_999) {
            let mut other = content.clone();
            other[changed] = 8;
            assert_ne!(of(&content), of(&other), "{changed}");
        }
        assert_eq!(of(&[]), of(&[]));
    }
}

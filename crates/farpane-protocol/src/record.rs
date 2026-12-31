//! Apple's encrypted records.
//!
//! ```text
//! wire       u16 ciphertext_len || AES-128-CBC(plaintext)
//! plaintext  u16 body_len || body || zero filler || SHA1(u32 sequence || all before it)
//! ```
//!
//! Each direction has one cipher chain and one sequence counter for the whole
//! session. Neither restarts between records. The checksum has no key of its
//! own, so records are encrypted but not strongly authenticated.

use std::io::{self, Read};

use aes::Aes128;
use aes::cipher::{BlockCipherDecrypt as _, BlockCipherEncrypt as _, KeyInit as _};
use sha1::{Digest as _, Sha1};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{Error, Result};

const BLOCK: usize = 16;
const TRAILER: usize = 20;
const BODY_LEN: usize = 2;
const MAX_CIPHERTEXT: usize = (u16::MAX as usize / BLOCK) * BLOCK;
const MIN_CIPHERTEXT: usize = 2 * BLOCK;
/// The most one record carries. Longer messages continue in the next record.
pub const MAX_BODY: usize = MAX_CIPHERTEXT - BODY_LEN - TRAILER;
/// `u32 generation`, then the wrapped key and initial vector.
pub const REKEY_LEN: usize = 4 + 2 * BLOCK;

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Keys {
    pub key: [u8; BLOCK],
    pub iv: [u8; BLOCK],
}

/// Unwrap the key the Mac sends after `SetEncryption`.
pub fn unwrap_rekey(session_key: &[u8; BLOCK], body: &[u8; REKEY_LEN]) -> Keys {
    let cipher = Aes128::new(session_key.into());
    let unwrap = |at: usize| {
        let mut block: [u8; BLOCK] = body[at..at + BLOCK].try_into().expect("one block");
        cipher.decrypt_block((&mut block).into());
        block
    };
    Keys {
        key: unwrap(4),
        iv: unwrap(4 + BLOCK),
    }
}

struct Chain {
    cipher: Aes128,
    previous: [u8; BLOCK],
    sequence: u32,
}

impl Chain {
    fn new(keys: &Keys) -> Self {
        Self {
            cipher: Aes128::new(&keys.key.into()),
            previous: keys.iv,
            sequence: 0,
        }
    }

    fn encrypt(&mut self, data: &mut [u8]) {
        for block in data.as_chunks_mut::<BLOCK>().0 {
            for (byte, previous) in block.iter_mut().zip(self.previous) {
                *byte ^= previous;
            }
            self.cipher.encrypt_block(block.into());
            self.previous = *block;
        }
    }

    fn decrypt(&mut self, data: &mut [u8]) {
        for block in data.as_chunks_mut::<BLOCK>().0 {
            let ciphertext = *block;
            self.cipher.decrypt_block(block.into());
            for (byte, previous) in block.iter_mut().zip(self.previous) {
                *byte ^= previous;
            }
            self.previous = ciphertext;
        }
    }

    fn checksum(&mut self, covered: &[u8]) -> [u8; TRAILER] {
        let mut hash = Sha1::new();
        hash.update(self.sequence.to_be_bytes());
        hash.update(covered);
        self.sequence = self.sequence.wrapping_add(1);
        hash.finalize().into()
    }
}

pub struct Sealer(Chain);

impl Sealer {
    pub fn new(keys: &Keys) -> Self {
        Self(Chain::new(keys))
    }

    /// Append `message` to `out` as one or more records.
    pub fn seal(&mut self, message: &[u8], out: &mut Vec<u8>) {
        for body in message.chunks(MAX_BODY) {
            let len = (BODY_LEN + body.len() + TRAILER).next_multiple_of(BLOCK);
            out.extend_from_slice(&(len as u16).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(&(body.len() as u16).to_be_bytes());
            out.extend_from_slice(body);
            out.resize(start + len - TRAILER, 0);
            let checksum = self.0.checksum(&out[start..]);
            out.extend_from_slice(&checksum);
            self.0.encrypt(&mut out[start..]);
        }
    }
}

pub struct Opener(Chain);

impl Opener {
    pub fn new(keys: &Keys) -> Self {
        Self(Chain::new(keys))
    }

    /// Decrypt one record in place and return its body. An error is final:
    /// the chain no longer matches the Mac's.
    pub fn open<'a>(&mut self, record: &'a mut [u8]) -> Result<&'a [u8]> {
        if record.len() < MIN_CIPHERTEXT || !record.len().is_multiple_of(BLOCK) {
            return Err(Error::malformed(format!(
                "a {}-byte encrypted record",
                record.len()
            )));
        }
        let number = self.0.sequence;
        self.0.decrypt(record);
        let (covered, trailer) = record.split_at(record.len() - TRAILER);
        if self.0.checksum(covered) != trailer {
            return Err(Error::RecordIntegrity { record: number });
        }
        let len = usize::from(u16::from_be_bytes([covered[0], covered[1]]));
        covered[BODY_LEN..]
            .get(..len)
            .ok_or_else(|| Error::malformed("a record is shorter than the body it claims"))
    }
}

/// Reads records and yields their bodies as one stream, since a message can
/// span records. Nothing is handed out before its record has been checked.
pub struct RecordReader<R> {
    inner: R,
    opener: Opener,
    record: Vec<u8>,
    /// Verified body remaining in the record, excluding header and trailer.
    ready: std::ops::Range<usize>,
    failed: bool,
}

impl<R: Read> RecordReader<R> {
    /// `inner` must be the same buffered reader the clear part used. It may
    /// already hold the first record.
    pub fn new(inner: R, keys: &Keys) -> Self {
        Self {
            inner,
            opener: Opener::new(keys),
            record: Vec::new(),
            ready: 0..0,
            failed: false,
        }
    }

    /// Load the next record. `false` is a close between two records.
    fn next(&mut self) -> io::Result<bool> {
        let mut len = [0u8; 2];
        if self.inner.read(&mut len[..1])? == 0 {
            return Ok(false);
        }
        self.inner.read_exact(&mut len[1..])?;
        self.record.resize(u16::from_be_bytes(len).into(), 0);
        self.inner.read_exact(&mut self.record)?;
        let body = self
            .opener
            .open(&mut self.record)
            .map_err(io::Error::other)?;
        self.ready = BODY_LEN..BODY_LEN + body.len();
        Ok(true)
    }
}

impl<R: Read> Read for RecordReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.failed {
            return Err(io::Error::other("the encrypted stream already failed"));
        }
        while self.ready.is_empty() && !out.is_empty() {
            match self.next() {
                Ok(true) => {}
                Ok(false) => return Ok(0),
                Err(error) => {
                    self.failed = true;
                    return Err(error);
                }
            }
        }
        let count = out.len().min(self.ready.len());
        let start = self.ready.start;
        out[..count].copy_from_slice(&self.record[start..start + count]);
        self.ready.start += count;
        Ok(count)
    }
}

/// Seals input events that the Mac decrypts separately from the record, under
/// the same key.
pub struct InputCipher(Aes128);

impl InputCipher {
    pub fn new(keys: &Keys) -> Self {
        Self(Aes128::new(&keys.key.into()))
    }

    pub(crate) fn encrypt(&self, block: &mut [u8; BLOCK]) {
        self.0.encrypt_block(block.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Keys {
        Keys {
            key: [3; 16],
            iv: [5; 16],
        }
    }

    fn sealed(messages: &[&[u8]]) -> Vec<u8> {
        let mut sealer = Sealer::new(&keys());
        let mut wire = Vec::new();
        for message in messages {
            sealer.seal(message, &mut wire);
        }
        wire
    }

    #[test]
    fn a_message_spanning_records_reads_back_whole() {
        let long: Vec<u8> = (0..MAX_BODY * 2 + 77).map(|i| (i % 251) as u8).collect();
        let wire = sealed(&[b"first", &long, b"last"]);
        let mut read = Vec::new();
        RecordReader::new(&wire[..], &keys())
            .read_to_end(&mut read)
            .unwrap();
        assert_eq!(read, [b"first", &long[..], b"last"].concat());
    }

    #[test]
    fn a_changed_or_repeated_record_ends_the_stream() {
        let wire = sealed(&[b"pointer", b"key"]);
        let first = 2 + usize::from(u16::from_be_bytes([wire[0], wire[1]]));
        let mut changed = wire.clone();
        changed[first + 5] ^= 1;
        let repeated = [&wire[..first], &wire[..first]].concat();
        for bad in [changed, repeated] {
            let mut reader = RecordReader::new(&bad[..], &keys());
            let mut out = Vec::new();
            let error = reader.read_to_end(&mut out).unwrap_err();
            assert_eq!(out, b"pointer");
            assert!(matches!(
                error.get_ref().and_then(|e| e.downcast_ref::<Error>()),
                Some(Error::RecordIntegrity { record: 1 })
            ));
            assert!(reader.read(&mut [0; 1]).is_err(), "a failure is final");
        }
    }

    #[test]
    fn a_connection_cut_inside_a_record_is_not_a_clean_close() {
        let wire = sealed(&[b"pointer"]);
        for cut in [1, 2, wire.len() - 1] {
            let mut reader = RecordReader::new(&wire[..cut], &keys());
            assert!(reader.read_to_end(&mut Vec::new()).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn impossible_record_lengths_are_refused() {
        for len in [0u16, 16, 33] {
            let mut wire = len.to_be_bytes().to_vec();
            wire.resize(2 + usize::from(len), 0);
            let mut reader = RecordReader::new(&wire[..], &keys());
            assert!(reader.read(&mut [0; 1]).is_err(), "length {len}");
        }
    }
}

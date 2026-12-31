//! Bounds-checked big-endian reading and the length-prefixed fields SRP uses.

use std::io::{self, Read, Write};

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::{Error, Result};

/// The next `N` bytes of a stream.
pub fn read_array<const N: usize>(reader: &mut (impl Read + ?Sized)) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Leaves out the next `length` bytes of a stream, which must have that many.
pub fn skip(reader: &mut impl Read, length: u64) -> io::Result<()> {
    let copied = io::copy(&mut reader.by_ref().take(length), &mut io::sink())?;
    if copied < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

pub(crate) struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    pub fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(count).ok_or_else(|| {
            Error::malformed(format!(
                "a field needs {count} bytes but {} are left",
                self.0.len()
            ))
        })?;
        self.0 = rest;
        Ok(head)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("take returned N bytes"))
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    /// A value with a `u16` length: a big number or a string.
    pub fn long(&mut self) -> Result<&'a [u8]> {
        let len = self.u16()?;
        self.take(len.into())
    }

    /// A value with a `u32` length.
    pub fn counted(&mut self) -> Result<&'a [u8]> {
        let len = self.u32()?;
        self.take(len as usize)
    }

    /// An opaque value with a `u8` length.
    pub fn short(&mut self) -> Result<&'a [u8]> {
        let len = self.u8()?;
        self.take(len.into())
    }

    pub fn string(&mut self) -> Result<String> {
        String::from_utf8(self.long()?.to_vec())
            .map_err(|_| Error::malformed("a text field is not UTF-8"))
    }

    pub fn rest(self) -> &'a [u8] {
        self.0
    }

    pub fn finish(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error::malformed(format!(
                "{} unexpected bytes after the last field",
                self.0.len()
            )))
        }
    }
}

pub(crate) fn put_long(out: &mut Vec<u8>, value: &[u8]) -> Result<()> {
    let len = u16::try_from(value.len()).map_err(|_| Error::malformed("a field is too long"))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(value);
    Ok(())
}

pub(crate) fn put_short(out: &mut Vec<u8>, value: &[u8]) -> Result<()> {
    let len = u8::try_from(value.len()).map_err(|_| Error::malformed("a field is too long"))?;
    out.push(len);
    out.extend_from_slice(value);
    Ok(())
}

/// `u32 length` followed by the bytes.
pub(crate) fn prefixed(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + body.len());
    put(&mut out, body);
    out
}

pub(crate) fn put_u32(out: &mut Vec<u8>, number: u32) {
    out.extend_from_slice(&number.to_be_bytes());
}

/// `u32 length` followed by the bytes.
pub(crate) fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    put_u32(out, bytes.len() as u32);
    out.extend_from_slice(bytes);
}

/// The data as a stream that only flushes, as Apple's own client also ends it at such
/// a boundary and not with the stream.
pub(crate) fn flushed(data: &[u8], level: Compression) -> Option<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), level);
    encoder.write_all(data).ok()?;
    encoder.flush().ok()?;
    Some(std::mem::take(encoder.get_mut()))
}

//! Little-endian byte reader and writer. Hand-written, bounds-checked, no serde on the wire.
//!
//! Adapted from ReVIvedMP `crates/revived-proto/src/codec.rs` (GPL-3.0-or-later), commit
//! 60ea182faa435df8e221008595c40b3746dcb779. Changes: u16 length-prefixed byte blobs, a string
//! validator that rejects control characters, and finite-float readers.

use std::fmt;

/// Why a packet could not be decoded or encoded. Every malformed input maps to one of these;
/// decoding never panics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Ran out of bytes.
    Short,
    BadMagic,
    /// A peer speaking another protocol version.
    BadProtocol(u16),
    UnknownKind(u8),
    UnknownEvent(u16),
    /// A field had a value the protocol does not allow.
    BadValue(&'static str),
    /// Bytes left after the body.
    Trailing(usize),
    /// The encoded packet or event would exceed its size limit.
    TooBig(usize),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Short => write!(f, "packet too short"),
            Error::BadMagic => write!(f, "bad magic"),
            Error::BadProtocol(v) => write!(f, "protocol version {v} not supported"),
            Error::UnknownKind(k) => write!(f, "unknown message kind {k}"),
            Error::UnknownEvent(t) => write!(f, "unknown event type {t}"),
            Error::BadValue(what) => write!(f, "invalid value: {what}"),
            Error::Trailing(n) => write!(f, "{n} trailing bytes"),
            Error::TooBig(n) => write!(f, "{n} bytes exceeds the size limit"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Default, Debug, Clone)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    pub fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn bytes(&mut self, v: &[u8]) {
        self.buf.extend_from_slice(v);
    }
    /// `u8` length + UTF-8. Longer strings are cut at a char boundary to `max` bytes (max 255).
    pub fn str(&mut self, s: &str, max: usize) {
        let mut end = s.len().min(max).min(255);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        self.u8(end as u8);
        self.bytes(&s.as_bytes()[..end]);
    }
    /// `u16` length + bytes. Callers check the limit before encoding.
    pub fn blob(&mut self, v: &[u8]) {
        let n = v.len().min(u16::MAX as usize);
        self.u16(n as u16);
        self.bytes(&v[..n]);
    }
}

pub struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }
    pub fn remaining(&self) -> usize {
        self.buf.len()
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.buf.len() < n {
            return Err(Error::Short);
        }
        let (a, b) = self.buf.split_at(n);
        self.buf = b;
        Ok(a)
    }
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    /// A finite f32 (NaN and infinities are rejected: client state is untrusted).
    pub fn f32(&mut self) -> Result<f32> {
        let v = f32::from_le_bytes(self.array()?);
        if v.is_finite() { Ok(v) } else { Err(Error::BadValue("non-finite f32")) }
    }
    /// A finite f64.
    pub fn f64(&mut self) -> Result<f64> {
        let v = f64::from_le_bytes(self.array()?);
        if v.is_finite() { Ok(v) } else { Err(Error::BadValue("non-finite f64")) }
    }
    /// `u8` length + UTF-8 of at most `max` bytes, without control characters.
    pub fn str(&mut self, max: usize) -> Result<String> {
        let n = self.u8()? as usize;
        if n > max {
            return Err(Error::BadValue("string too long"));
        }
        let s = std::str::from_utf8(self.take(n)?).map_err(|_| Error::BadValue("string not UTF-8"))?;
        if s.chars().any(char::is_control) {
            return Err(Error::BadValue("control character in string"));
        }
        Ok(s.to_owned())
    }
    /// `u16` length + bytes, at most `max`.
    pub fn blob(&mut self, max: usize) -> Result<Vec<u8>> {
        let n = self.u16()? as usize;
        if n > max {
            return Err(Error::BadValue("blob too long"));
        }
        Ok(self.take(n)?.to_vec())
    }
    pub fn finish(&self) -> Result<()> {
        if self.buf.is_empty() { Ok(()) } else { Err(Error::Trailing(self.buf.len())) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_short_reads() {
        let mut w = Writer::new();
        w.u8(1);
        w.u16(2);
        w.u32(3);
        w.u64(4);
        w.f32(5.5);
        w.f64(-6.25);
        w.str("héllo", 32);
        w.blob(&[9, 9]);
        let mut r = Reader::new(&w.buf);
        assert_eq!(r.u8().unwrap(), 1);
        assert_eq!(r.u16().unwrap(), 2);
        assert_eq!(r.u32().unwrap(), 3);
        assert_eq!(r.u64().unwrap(), 4);
        assert_eq!(r.f32().unwrap(), 5.5);
        assert_eq!(r.f64().unwrap(), -6.25);
        assert_eq!(r.str(32).unwrap(), "héllo");
        assert_eq!(r.blob(8).unwrap(), vec![9, 9]);
        r.finish().unwrap();
        assert_eq!(r.u8(), Err(Error::Short));
    }

    #[test]
    fn rejects_non_finite_and_control_chars() {
        let mut w = Writer::new();
        w.f32(f32::NAN);
        assert!(Reader::new(&w.buf).f32().is_err());
        let mut w = Writer::new();
        w.str("a\u{7}b", 32);
        assert!(Reader::new(&w.buf).str(32).is_err());
    }

    #[test]
    fn string_cut_at_char_boundary() {
        let mut w = Writer::new();
        w.str("ééé", 3); // 2-byte chars: cut to 2 bytes
        assert_eq!(Reader::new(&w.buf).str(3).unwrap(), "é");
    }
}

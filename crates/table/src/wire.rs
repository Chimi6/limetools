//! Options and programs as the host sends them: little-endian numbers and
//! length-prefixed bytes. Every read is checked.

use crate::{Error, Result};

pub struct Wire<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Wire<'a> {
    pub fn new(b: &'a [u8]) -> Wire<'a> {
        Wire { b, at: 0 }
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let to = self.at.checked_add(n).ok_or(Error::BadOptions)?;
        let s = self.b.get(self.at..to).ok_or(Error::BadOptions)?;
        self.at = to;
        Ok(s)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Result<u16> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    pub fn u32(&mut self) -> Result<u32> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from(self.u32()?) | u64::from(self.u32()?) << 32)
    }

    /// Bytes behind a `u32` length.
    pub fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }

    /// A `u32` count of such strings.
    pub fn list(&mut self) -> Result<Vec<Vec<u8>>> {
        let n = self.count(4)?;
        (0..n).map(|_| Ok(self.bytes()?.to_vec())).collect()
    }

    /// A `u32` count of items of at least `size` bytes, no more than can be
    /// there.
    pub fn count(&mut self, size: usize) -> Result<usize> {
        let n = self.u32()? as usize;
        if n > (self.b.len() - self.at) / size {
            return Err(Error::BadOptions);
        }
        Ok(n)
    }

    pub fn u32s(&mut self) -> Result<Vec<u32>> {
        let n = self.count(4)?;
        (0..n).map(|_| self.u32()).collect()
    }

    pub fn end(&self) -> Result<()> {
        if self.at == self.b.len() {
            Ok(())
        } else {
            Err(Error::BadOptions)
        }
    }
}

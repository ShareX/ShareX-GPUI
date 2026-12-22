//! A buffered, forward-seeking view of a file for the image readers and strippers, so they read headers and
//! metadata chunks and step over pixel data instead of loading the whole file.
//!
//! The position is logical: skipping past the end is allowed (as an index past the end of a slice is, for the
//! readers' bounds checks), and the reader is moved there only when bytes are next read.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};

/// The read buffer, and the size of each piece a copy moves.
const BUFFER: usize = 64 * 1024;

pub(super) struct Source {
    reader: BufReader<File>,
    /// Where the next byte is read from.
    pos: u64,
    /// Where the reader actually is (`None` after a failed read or seek, so the next read seeks from the start).
    physical: Option<u64>,
    /// The file's length (lowered if the file turns out to be shorter while it is read).
    len: u64,
}

impl Source {
    pub fn open(path: &std::path::Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Source { reader: BufReader::with_capacity(BUFFER, file), pos: 0, physical: Some(0), len })
    }

    #[cfg(test)]
    pub fn pos(&self) -> u64 {
        self.pos
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// The bytes from the position to the end of the file (none when the position is past it).
    pub fn remaining(&self) -> u64 {
        self.len.saturating_sub(self.pos)
    }

    /// Moves the position to `pos` (which may be past the end).
    pub fn seek(&mut self, pos: u64) {
        self.pos = pos;
    }

    /// Moves the position on by `n` (which may go past the end).
    pub fn skip(&mut self, n: u64) {
        self.pos = self.pos.saturating_add(n);
    }

    /// Moves the position on by `n`, failing when fewer than `n` bytes are left.
    pub fn skip_exact(&mut self, n: u64) -> io::Result<()> {
        if n > self.remaining() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.pos += n;
        Ok(())
    }

    /// Brings the reader to the position, inside its buffer when the jump is short.
    fn sync(&mut self) -> io::Result<()> {
        match self.physical {
            Some(p) if p == self.pos => Ok(()),
            Some(p) if self.pos.abs_diff(p) <= BUFFER as u64 => {
                let delta = if self.pos >= p { (self.pos - p) as i64 } else { -((p - self.pos) as i64) };
                if let Err(e) = self.reader.seek_relative(delta) {
                    return Err(self.lost(e));
                }
                self.physical = Some(self.pos);
                Ok(())
            }
            _ => {
                if let Err(e) = self.reader.seek(SeekFrom::Start(self.pos)) {
                    return Err(self.lost(e));
                }
                self.physical = Some(self.pos);
                Ok(())
            }
        }
    }

    /// A read or seek failed part of the way: where the reader is is no longer known.
    fn lost(&mut self, e: io::Error) -> io::Error {
        self.physical = None;
        e
    }

    /// The file ended early (it was cut while being read): treat the end as reached here.
    fn truncated_at(&mut self, at: u64) {
        self.len = self.len.min(at);
    }

    /// The next byte, or `None` at the end of the file. The position moves on by one either way, as `d.get(pos)`
    /// followed by `pos += 1` does.
    pub fn byte(&mut self) -> io::Result<Option<u8>> {
        if self.pos >= self.len {
            self.skip(1);
            return Ok(None);
        }
        self.sync()?;
        let mut b = [0u8; 1];
        let n = loop {
            match self.reader.read(&mut b) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(self.lost(e)),
                Ok(n) => break n,
            }
        };
        let at = self.pos;
        self.pos += 1;
        if n == 0 {
            self.physical = Some(at);
            self.truncated_at(at);
            return Ok(None);
        }
        self.physical = Some(self.pos);
        Ok(Some(b[0]))
    }

    /// The next byte, failing at the end of the file.
    pub fn byte_exact(&mut self) -> io::Result<u8> {
        self.byte()?.ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }

    /// Up to `n` bytes from the position (fewer at the end of the file), moving the position on by `n`, as
    /// `&d[pos.min(len)..(pos + n).min(len)]` followed by `pos += n` does. Callers bound `n`.
    pub fn bytes(&mut self, n: usize) -> io::Result<Vec<u8>> {
        let take = (n as u64).min(self.remaining());
        let mut out = Vec::with_capacity(take.min(BUFFER as u64) as usize);
        if take > 0 {
            self.sync()?;
            let got = match (&mut self.reader).take(take).read_to_end(&mut out) {
                Ok(n) => n as u64,
                Err(e) => return Err(self.lost(e)),
            };
            let end = self.pos + got;
            self.physical = Some(end);
            if got < take {
                self.truncated_at(end);
            }
        }
        self.skip(n as u64);
        Ok(out)
    }

    /// Fills `buf` from the position, failing when the file ends first.
    pub fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        if buf.len() as u64 > self.remaining() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.sync()?;
        if let Err(e) = self.reader.read_exact(buf) {
            return Err(self.lost(e));
        }
        self.pos += buf.len() as u64;
        self.physical = Some(self.pos);
        Ok(())
    }

    /// Copies the next `n` bytes to `out` directly from the read buffer, failing when fewer than `n` are left.
    pub fn copy_to(&mut self, out: &mut dyn Write, mut n: u64) -> io::Result<()> {
        if n > self.remaining() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if n == 0 {
            return Ok(());
        }
        self.sync()?;
        while n > 0 {
            let buf = match self.reader.fill_buf() {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(self.lost(e)),
            };
            if buf.is_empty() {
                self.truncated_at(self.pos);
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let piece = n.min(buf.len() as u64) as usize;
            out.write_all(&buf[..piece])?;
            self.reader.consume(piece);
            self.pos += piece as u64;
            self.physical = Some(self.pos);
            n -= piece as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str, bytes: &[u8]) -> (std::path::PathBuf, Source) {
        let path = sharex_test_support::temp_path(format!("stream-{name}"));
        std::fs::write(&path, bytes).unwrap();
        let s = Source::open(&path).unwrap();
        (path, s)
    }

    #[test]
    fn reads_like_slice_indexing_past_the_end() {
        let (path, mut s) = source("slice", &[1, 2, 3, 4, 5]);
        assert_eq!(s.byte().unwrap(), Some(1));
        s.skip(1);
        assert_eq!(s.bytes(10).unwrap(), vec![3, 4, 5]);
        assert_eq!(s.pos(), 12);
        assert_eq!(s.remaining(), 0);
        assert_eq!(s.byte().unwrap(), None);
        assert_eq!(s.pos(), 13);
        assert!(s.bytes(4).unwrap().is_empty());
        s.seek(1);
        assert_eq!(s.byte_exact().unwrap(), 2);
        assert!(s.skip_exact(4).is_err());
        assert!(s.skip_exact(3).is_ok());
        assert!(s.byte_exact().is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn seeks_backwards_and_far_and_copies_in_pieces() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let (path, mut s) = source("seek", &data);
        s.seek(250_000);
        assert_eq!(s.byte().unwrap(), Some(data[250_000]));
        s.seek(3);
        assert_eq!(s.byte().unwrap(), Some(data[3]));
        s.seek(100);
        let mut out = Vec::new();
        s.copy_to(&mut out, 200_000).unwrap();
        assert_eq!(out, &data[100..200_100]);
        assert!(s.copy_to(&mut out, 100_000).is_err(), "only 99,900 bytes are left");
        let mut four = [0u8; 4];
        s.read_exact(&mut four).unwrap();
        assert_eq!(four, data[200_100..200_104]);
        std::fs::remove_file(path).unwrap();
    }
}

//! The data an upload sends: bytes in memory (a capture, a text) or a file on disk, which is read as it is sent
//! instead of being loaded whole (`FileStream` in `UploadFile`), so a video of several gigabytes is never held in
//! memory.

use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Upload data: cheap to clone, read from the start, or a range of it, as many times as an uploader needs (a retry, a
/// hash before the upload, chunks).
#[derive(Clone, Debug)]
pub struct UploadData(Source);

#[derive(Clone, Debug)]
enum Source {
    Bytes(Arc<[u8]>),
    /// A file and the length it had when the upload began. Reads stop at that length, so a file that grows while it
    /// uploads still sends what its `Content-Length` said.
    File { path: Arc<Path>, len: u64 },
}

impl UploadData {
    /// The file at `path`, read when it is sent.
    pub fn from_file(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path: PathBuf = path.into();
        let len = std::fs::metadata(&path)?.len();
        Ok(Self(Source::File { path: path.into(), len }))
    }

    pub fn len(&self) -> u64 {
        match &self.0 {
            Source::Bytes(b) => b.len() as u64,
            Source::File { len, .. } => *len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes, when they are in memory.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match &self.0 {
            Source::Bytes(b) => Some(b),
            Source::File { .. } => None,
        }
    }

    /// Whether the data is read from the file at `path`, which must then not be written before the data was read.
    pub(crate) fn is_file_at(&self, path: &Path) -> bool {
        match &self.0 {
            Source::Bytes(_) => false,
            Source::File { path: source, .. } => {
                std::fs::canonicalize(source).is_ok_and(|source| std::fs::canonicalize(path).is_ok_and(|path| path == source))
            }
        }
    }

    /// A reader of all the data.
    pub fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        self.range_reader(0, self.len())
    }

    /// A reader of `len` bytes from `position` (fewer at the end of the data). A file that is shorter than it was when
    /// the upload began is an `UnexpectedEof` error, never a short read, so a request whose `Content-Length` was sent
    /// fails at once instead of waiting for bytes that never come.
    pub fn range_reader(&self, position: u64, len: u64) -> io::Result<Box<dyn Read + Send>> {
        let total = self.len();
        let start = position.min(total);
        let len = len.min(total - start);
        match &self.0 {
            Source::Bytes(b) => {
                let mut cursor = Cursor::new(b.clone());
                cursor.set_position(start);
                Ok(Box::new(cursor.take(len)))
            }
            Source::File { path, .. } => {
                let mut file = File::open(path)?;
                file.seek(SeekFrom::Start(start))?;
                Ok(Box::new(Exact { inner: file.take(len), remaining: len }))
            }
        }
    }

    /// `len` bytes from `position`, read into memory: one chunk of a chunked upload. A file shorter than it was is an
    /// error (`UnexpectedEof`), not a short chunk.
    pub fn read_range(&self, position: u64, len: u64) -> io::Result<Vec<u8>> {
        let expected = len.min(self.len().saturating_sub(position));
        let mut out = Vec::with_capacity(usize::try_from(expected).unwrap_or(0));
        self.range_reader(position, len)?.read_to_end(&mut out)?;
        Ok(out)
    }

    /// All the data in memory, for an uploader that has to have it whole (a text, an email attachment). Bytes already
    /// in memory are shared, not copied.
    pub fn read_all(&self) -> io::Result<Arc<[u8]>> {
        match &self.0 {
            Source::Bytes(b) => Ok(b.clone()),
            Source::File { .. } => Ok(self.read_range(0, self.len())?.into()),
        }
    }

    /// The data as text (`TextUploader.UploadCoreAsync`'s `StreamReader`): UTF-8 with what is invalid replaced, or what
    /// its byte order mark says, without the mark. Windows PowerShell writes UTF-16.
    pub fn text(&self) -> io::Result<String> {
        Ok(sharex_core::files::decode_text(&self.read_all()?))
    }

    /// Feeds the data to `f` in blocks, as it is read: a hash of a file without loading it.
    pub fn for_each_block(&self, f: impl FnMut(&[u8])) -> io::Result<()> {
        self.for_each_block_in(0, self.len(), f)
    }

    /// [`Self::for_each_block`] for `len` bytes from `position` (fewer at the end of the data).
    pub fn for_each_block_in(&self, position: u64, len: u64, mut f: impl FnMut(&[u8])) -> io::Result<()> {
        let start = position.min(self.len());
        let expected = len.min(self.len() - start);
        if let Some(b) = self.as_bytes() {
            f(&b[start as usize..(start + expected) as usize]);
            return Ok(());
        }
        let mut reader = self.range_reader(start, expected)?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            f(&buf[..n]);
        }
    }
}

/// A reader of exactly `remaining` bytes: an end before them is an error.
struct Exact<R> {
    inner: R,
    remaining: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let n = self.inner.read(buf)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}

impl From<Arc<[u8]>> for UploadData {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self(Source::Bytes(bytes))
    }
}

impl From<Vec<u8>> for UploadData {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Source::Bytes(bytes.into()))
    }
}

impl From<&[u8]> for UploadData {
    fn from(bytes: &[u8]) -> Self {
        Self(Source::Bytes(bytes.into()))
    }
}

impl<const N: usize> From<&[u8; N]> for UploadData {
    fn from(bytes: &[u8; N]) -> Self {
        Self(Source::Bytes(bytes.as_slice().into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(mut r: Box<dyn Read + Send>) -> Vec<u8> {
        let mut out = Vec::new();
        r.read_to_end(&mut out).unwrap();
        out
    }

    #[test]
    fn a_text_is_read_in_its_encoding() {
        let text = |bytes: &[u8]| UploadData::from(bytes.to_vec()).text().unwrap();
        assert_eq!(text(b"\xFF\xFEh\0\xE9\0"), "h\u{e9}");
        assert_eq!(text(b"\xEF\xBB\xBFh\xC3\xA9"), "h\u{e9}");
        assert_eq!(text(b"h\xFF"), "h\u{fffd}");
    }

    #[test]
    fn bytes_and_files_read_the_same() {
        let dir = sharex_test_support::temp_dir("upload-data");
        let path = dir.join("a.bin");
        std::fs::write(&path, b"0123456789").unwrap();
        for data in [UploadData::from(b"0123456789"), UploadData::from_file(&path).unwrap()] {
            assert_eq!(data.len(), 10);
            assert_eq!(read(data.reader().unwrap()), b"0123456789");
            assert_eq!(read(data.range_reader(3, 4).unwrap()), b"3456");
            assert_eq!(read(data.range_reader(8, 100).unwrap()), b"89");
            assert_eq!(read(data.range_reader(20, 5).unwrap()), b"");
            assert_eq!(data.read_range(6, 4).unwrap(), b"6789");
            assert_eq!(&*data.read_all().unwrap(), b"0123456789");
            let mut all = Vec::new();
            data.for_each_block(|b| all.extend_from_slice(b)).unwrap();
            assert_eq!(all, b"0123456789");
            let mut part = Vec::new();
            data.for_each_block_in(7, 5, |b| part.extend_from_slice(b)).unwrap();
            assert_eq!(part, b"789");
        }
    }

    #[test]
    fn a_file_that_shrank_is_an_error() {
        let dir = sharex_test_support::temp_dir("upload-data");
        let path = dir.join("a.bin");
        std::fs::write(&path, b"0123456789").unwrap();
        let data = UploadData::from_file(&path).unwrap();
        std::fs::write(&path, b"01234").unwrap();
        assert!(data.read_all().is_err());
        assert!(data.for_each_block(|_| {}).is_err());
        let mut sent = Vec::new();
        assert_eq!(data.reader().unwrap().read_to_end(&mut sent).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        // A file that grew sends the length it had.
        std::fs::write(&path, b"0123456789abc").unwrap();
        assert_eq!(&*data.read_all().unwrap(), b"0123456789");
    }
}

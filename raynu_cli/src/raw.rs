//! Flat raw disk images.

use crate::error::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub fn virtual_size(path: &Path) -> Result<u64> {
    let meta = std::fs::metadata(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
    let n = meta.len();
    if n == 0 || n % 512 != 0 {
        return Err(Error::general("raw image size must be a positive multiple of 512"));
    }
    Ok(n)
}

pub struct Reader {
    file: File,
    size: u64,
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self> {
        let size = virtual_size(path)?;
        let file = File::open(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
        Ok(Self { file, size })
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        self.file
            .seek(SeekFrom::Start(off))
            .map_err(|e| Error::general(e.to_string()))?;
        self.file
            .read_exact(buf)
            .map_err(|e| Error::general(format!("raw read: {e}")))
    }
}

pub fn read_at(path: &Path, off: u64, buf: &mut [u8]) -> Result<()> {
    Reader::open(path)?.read_at(off, buf)
}

pub struct RawWriter {
    file: File,
    size: u64,
}

impl RawWriter {
    pub fn create(path: &Path, size: u64) -> Result<Self> {
        let file = File::create(path).map_err(|e| Error::general(format!("{}: {e}", path.display())))?;
        file.set_len(size)
            .map_err(|e| Error::general(e.to_string()))?;
        Ok(Self { file, size })
    }

    pub fn write_at(&mut self, off: u64, buf: &[u8]) -> Result<()> {
        if off + buf.len() as u64 > self.size {
            return Err(Error::general("raw write past end"));
        }
        self.file
            .seek(SeekFrom::Start(off))
            .map_err(|e| Error::general(e.to_string()))?;
        self.file
            .write_all(buf)
            .map_err(|e| Error::general(e.to_string()))
    }

    pub fn finish(mut self) -> Result<()> {
        self.file.flush().map_err(|e| Error::general(e.to_string()))
    }
}

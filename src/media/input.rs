// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Independent read positions over one open file, or a caller's byte snapshot.
use std::fs::File;
use std::io::BufReader;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::{self};
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::time::SystemTime;

use i18n_embed_fl::fl;

use super::animation::Bytes;
use crate::i18n::LOADER;

#[derive(Clone)]
pub(crate) enum Input {
    Memory(Bytes),
    File {
        file: Arc<File>,
        len: u64,
        modified: SystemTime,
    },
}

impl Input {
    pub fn file(file: File, meta: &std::fs::Metadata) -> io::Result<Self> {
        Ok(Self::File {
            file: Arc::new(file),
            len: meta.len(),
            modified: meta.modified()?,
        })
    }

    pub fn buffered(&self) -> crate::Result<&[u8]> {
        match self {
            Self::Memory(bytes) => Ok(bytes),
            Self::File { .. } => Err("expected buffered image".into()),
        }
    }

    pub fn len(&self) -> u64 {
        match self {
            Self::Memory(bytes) => bytes.len() as u64,
            Self::File { len, .. } => *len,
        }
    }

    pub fn check(&self) -> crate::Result<()> {
        if let Self::File { file, len, modified } = self {
            // Renames and unlinks change ctime, but leave these fields intact.
            let meta = file.metadata()?;
            if meta.len() != *len || meta.modified()? != *modified {
                return Err(fl!(LOADER, "error-input-changed").into());
            }
        }

        Ok(())
    }

    pub fn cursor(&self) -> Reader {
        Reader {
            input: self.clone(),
            pos: 0,
        }
    }

    pub fn reader(&self) -> BufReader<Reader> {
        BufReader::new(self.cursor())
    }
}

pub(crate) struct Reader {
    input: Input,
    pos: u64,
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.input.len().saturating_sub(self.pos);
        let n = remaining.min(buf.len() as u64) as usize;
        if n == 0 {
            return Ok(0);
        }

        let read = match &self.input {
            Input::Memory(bytes) => {
                let start = self.pos as usize;
                buf[..n].copy_from_slice(&bytes[start..start + n]);
                n
            }
            Input::File { file, .. } => file.read_at(&mut buf[..n], self.pos)?,
        };
        self.pos += read as u64;
        Ok(read)
    }
}

impl Seek for Reader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.pos = seek_position(self.pos, self.input.len(), from)?;
        Ok(self.pos)
    }
}

pub(crate) fn seek_position(pos: u64, length: u64, from: SeekFrom) -> io::Result<u64> {
    match from {
        SeekFrom::Start(pos) => Some(pos),
        SeekFrom::Current(delta) => pos.checked_add_signed(delta),
        SeekFrom::End(delta) => length.checked_add_signed(delta),
    }
    .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

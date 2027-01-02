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
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use i18n_embed_fl::fl;

use super::animation::Bytes;
use crate::i18n::LOADER;

// Set O_NONBLOCK at open time, before we can inspect the descriptor. A path
// can become a FIFO even between a history stamp check and reopening it.
pub(crate) fn open_input(path: &Path) -> io::Result<File> {
    #[cfg(test)]
    super::animation::trace::record("open");

    File::options()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)
}

/// A one-way stop signal. It publishes no other state.
#[derive(Clone, Default)]
pub(crate) struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> io::Result<()> {
        if self.stopped() {
            // Interrupted would cause read_exact and read_to_end to retry.
            return Err(io::Error::other("decode cancelled"));
        }

        Ok(())
    }
}

#[derive(Clone)]
pub(crate) enum Input {
    Memory(Bytes),
    File {
        file: Arc<File>,
        len: u64,
        modified: SystemTime,
        cancel: Cancel,
    },
}

impl Input {
    pub fn file(file: File, meta: &std::fs::Metadata, cancel: &Cancel) -> io::Result<Self> {
        Ok(Self::File {
            file: Arc::new(file),
            cancel: cancel.clone(),
            len: meta.len(),
            modified: meta.modified()?,
        })
    }

    pub fn len(&self) -> u64 {
        match self {
            Self::Memory(bytes) => bytes.len() as u64,
            Self::File { len, .. } => *len,
        }
    }

    pub fn check(&self) -> crate::Result<()> {
        if let Self::File {
            file,
            len,
            modified,
            cancel,
        } = self
        {
            cancel.check()?;
            // Renames and unlinks change ctime, but leave these fields intact.
            let meta = file.metadata()?;
            if meta.len() != *len || meta.modified()? != *modified {
                return Err(fl!(LOADER, "error-input-changed").into());
            }
        }

        Ok(())
    }

    pub fn cancelled(&self) -> bool {
        matches!(self, Self::File {cancel, ..} if cancel.stopped())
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
            Input::File { file, cancel, .. } => {
                cancel.check()?;
                // Bound the time between checks for large codec range reads.
                file.read_at(&mut buf[..n.min(64 * 1024)], self.pos)?
            }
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

// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::os::unix::fs::MetadataExt;
use std::path::Path;

// Check identity as well as size: editors often replace a file via rename.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    device: u64,
    inode: u64,
    pub(crate) len: u64,
    changed: (i64, i64),
}

pub(crate) fn stamp(path: &Path) -> Option<Stamp> {
    Stamp::from_metadata(&path.metadata().ok()?)
}

impl Stamp {
    pub(crate) fn from_metadata(m: &std::fs::Metadata) -> Option<Self> {
        if !m.is_file() {
            return None;
        }
        Some(Stamp {
            device: m.dev(),
            inode: m.ino(),
            len: m.len(),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

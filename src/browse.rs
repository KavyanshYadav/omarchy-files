use std::{
    ffi::{OsStr, OsString},
    fs::{self, Metadata},
    io,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};

use crate::Cancellation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
    Symlink,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: OsString,
    pub kind: EntryKind,
}

#[derive(Debug)]
pub struct Snapshot {
    directory: PathBuf,
    entries: Vec<Entry>,
}

impl Snapshot {
    pub fn scan(directory: PathBuf, cancel: &Cancellation) -> io::Result<Self> {
        Self::scan_with_preview(directory, cancel, |_| {})
    }

    /// The callback runs once with up to 128 entries in filesystem order.
    /// The returned snapshot is sorted bytewise by name, with directories first.
    pub fn scan_with_preview(
        directory: PathBuf,
        cancel: &Cancellation,
        preview: impl FnOnce(&[Entry]),
    ) -> io::Result<Self> {
        cancel.check()?;
        let directory = fs::canonicalize(directory)?;
        let mut preview = Some(preview);
        let mut entries = Vec::new();
        for entry in fs::read_dir(&directory)? {
            if entries.len().is_multiple_of(128) {
                cancel.check()?;
            }
            let entry = match entry {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                result => result?,
            };
            let kind = match entry.file_type() {
                Ok(kind) if kind.is_dir() => EntryKind::Directory,
                Ok(kind) if kind.is_file() => EntryKind::File,
                Ok(kind) if kind.is_symlink() => EntryKind::Symlink,
                Ok(_) => EntryKind::Other,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            entries.push(Entry {
                name: entry.file_name(),
                kind,
            });
            if entries.len() == 128 {
                preview.take().unwrap()(&entries);
            }
        }
        cancel.check()?;
        if let Some(preview) = preview {
            preview(&entries);
        }
        entries.sort_unstable_by(|a, b| {
            (b.kind == EntryKind::Directory)
                .cmp(&(a.kind == EntryKind::Directory))
                .then_with(|| a.name.as_bytes().cmp(b.name.as_bytes()))
        });
        cancel.check()?;
        Ok(Self { directory, entries })
    }

    pub fn directory(&self) -> &std::path::Path {
        &self.directory
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// ASCII case-insensitive substring matching over the original filename bytes.
    pub fn filter<'a>(&'a self, query: &'a OsStr) -> impl Iterator<Item = &'a Entry> + 'a {
        self.filter_indices(query).map(|index| &self.entries[index])
    }

    /// Returns matching indices in snapshot order for virtualized consumers.
    pub fn filter_indices<'a>(&'a self, query: &'a OsStr) -> impl Iterator<Item = usize> + 'a {
        let query = query.as_bytes();
        let anchor = query
            .last()
            .map(|byte| (byte.to_ascii_lowercase(), byte.to_ascii_uppercase()));
        self.entries
            .iter()
            .enumerate()
            .filter_map(move |(index, entry)| {
                let Some((lower, upper)) = anchor else {
                    return Some(index);
                };
                let name = entry.name.as_bytes();
                let tail = name.get(query.len() - 1..)?;
                memchr::memchr2_iter(lower, upper, tail)
                    .any(|start| name[start..start + query.len()].eq_ignore_ascii_case(query))
                    .then_some(index)
            })
    }

    /// Fetches current metadata for one entry. Symlinks are inspected without following them.
    pub fn metadata(&self, index: usize) -> io::Result<Metadata> {
        let entry = self.entries.get(index).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "entry index out of range")
        })?;
        fs::symlink_metadata(self.directory.join(&entry.name))
    }
}

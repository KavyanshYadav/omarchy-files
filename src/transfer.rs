use std::{
    collections::HashSet,
    fs, io,
    os::unix::fs::{DirBuilderExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use rustix::{
    fs::{CWD, RenameFlags, renameat_with},
    io::Errno,
};

use crate::{Cancellation, copy::copy_file};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferMode {
    /// Moves on the same mount and copies across mounts.
    Auto,
    Copy,
    /// Moves atomically within a mount. Cross-mount moves report a conflict.
    Move,
    CopyKeepBoth,
}

#[derive(Debug, Default)]
pub struct TransferReport {
    pub moved: usize,
    pub copied: usize,
    pub failures: Vec<(PathBuf, io::Error)>,
    pub outputs: Vec<PathBuf>,
    pub cancelled: bool,
}

static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

struct Stage(PathBuf);

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn transfer(
    paths: Vec<PathBuf>,
    folder: &Path,
    mode: TransferMode,
    cancel: &Cancellation,
    mut progress: impl FnMut(u64, usize),
) -> io::Result<TransferReport> {
    cancel.check()?;
    let folder = fs::canonicalize(folder)?;
    if !folder.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "drop target must be a folder",
        ));
    }
    let selected: HashSet<_> = paths.iter().map(PathBuf::as_path).collect();
    let mut seen = HashSet::new();
    let mut report = TransferReport::default();
    let mut previous_bytes = 0_u64;
    let mut completed = 0_usize;
    for source in &paths {
        if cancel.check().is_err() {
            report.cancelled = true;
            break;
        }
        if !seen.insert(source)
            || source
                .ancestors()
                .skip(1)
                .any(|ancestor| selected.contains(ancestor))
        {
            continue;
        }
        let mut source_bytes = 0_u64;
        let outcome = transfer_one(source, &folder, mode, cancel, &mut |amount| {
            source_bytes += amount;
            progress(previous_bytes + source_bytes, completed);
        });
        previous_bytes += source_bytes;
        completed += 1;
        progress(previous_bytes, completed);
        match outcome {
            Ok((mode, output)) => {
                if mode == TransferMode::Auto {
                    report.moved += 1;
                } else {
                    report.copied += 1;
                }
                report.outputs.push(output);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted && cancel.check().is_err() => {
                report.cancelled = true;
                break;
            }
            Err(error) => report.failures.push((source.clone(), error)),
        }
    }
    Ok(report)
}

fn transfer_one(
    source: &Path,
    folder: &Path,
    mode: TransferMode,
    cancel: &Cancellation,
    progress: &mut impl FnMut(u64),
) -> io::Result<(TransferMode, PathBuf)> {
    let name = source.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot transfer the filesystem root",
        )
    })?;
    let kind = fs::symlink_metadata(source)?.file_type();
    if kind.is_dir() && folder.starts_with(fs::canonicalize(source)?) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot put a folder inside itself",
        ));
    }
    let mut destination = folder.join(name);
    if mode == TransferMode::CopyKeepBoth {
        let stem = if kind.is_dir() {
            name
        } else {
            source.file_stem().unwrap_or(name)
        };
        let mut suffix = 1;
        loop {
            cancel.check()?;
            match fs::symlink_metadata(&destination) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                Err(error) => return Err(error),
                Ok(_) => {
                    let mut alternate = stem.to_owned();
                    alternate.push(format!(" ({suffix})"));
                    if !kind.is_dir()
                        && let Some(extension) = source.extension()
                    {
                        alternate.push(".");
                        alternate.push(extension);
                    }
                    destination = folder.join(alternate);
                    suffix += 1;
                }
            }
        }
    }
    if source == destination {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "item is already in this folder",
        ));
    }
    if matches!(mode, TransferMode::Auto | TransferMode::Move) {
        cancel.check()?;
        match renameat_with(CWD, source, CWD, &destination, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok((TransferMode::Auto, destination)),
            Err(Errno::XDEV) if mode == TransferMode::Auto => {}
            Err(error) => return Err(error.into()),
        }
    }
    if kind.is_file() {
        let mut previous = 0;
        copy_file(source, &destination, cancel, |bytes| {
            progress(bytes - previous);
            previous = bytes;
        })?;
    } else if kind.is_symlink() {
        symlink(fs::read_link(source)?, &destination)?;
    } else if kind.is_dir() {
        copy_directory(source, &destination, folder, cancel, progress)?;
    } else {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this type of file cannot be copied",
        ));
    }
    Ok((TransferMode::Copy, destination))
}

fn copy_directory(
    source: &Path,
    destination: &Path,
    folder: &Path,
    cancel: &Cancellation,
    progress: &mut impl FnMut(u64),
) -> io::Result<()> {
    match fs::symlink_metadata(destination) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination exists",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let stage = loop {
        cancel.check()?;
        let id = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!(".file-engine-transfer-{}-{id}", std::process::id()));
        if path == destination {
            continue;
        }
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => break Stage(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let payload = stage.0.join("payload");
    fs::create_dir(&payload)?;
    let mut pending = vec![(source.to_path_buf(), payload.clone())];
    while let Some((from, to)) = pending.pop() {
        for entry in fs::read_dir(from)? {
            cancel.check()?;
            let entry = entry?;
            let kind = entry.file_type()?;
            let target = to.join(entry.file_name());
            if kind.is_dir() {
                fs::create_dir(&target)?;
                pending.push((entry.path(), target));
            } else if kind.is_file() {
                let mut previous = 0;
                copy_file(&entry.path(), &target, cancel, |bytes| {
                    progress(bytes - previous);
                    previous = bytes;
                })?;
            } else if kind.is_symlink() {
                symlink(fs::read_link(entry.path())?, target)?;
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "folder contains a special file",
                ));
            }
        }
    }
    cancel.check()?;
    renameat_with(CWD, &payload, CWD, destination, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

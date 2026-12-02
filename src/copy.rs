use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use rustix::{
    fs::{Mode, OFlags, copy_file_range, open},
    io::Errno,
};

use crate::Cancellation;

static NEXT_COPY_ID: AtomicU64 = AtomicU64::new(0);

struct TemporaryFile(PathBuf);

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(crate) fn copy_file(
    source: &Path,
    destination: &Path,
    cancel: &Cancellation,
    mut progress: impl FnMut(u64),
) -> io::Result<u64> {
    cancel.check()?;
    let fd = open(
        source,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let mut source = File::from(fd);
    let metadata = source.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "source must be a regular file",
        ));
    }
    let parent = destination
        .parent()
        .filter(|_| destination.file_name().is_some())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid destination"))?;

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

    let (temporary, mut output) = loop {
        cancel.check()?;
        let id = NEXT_COPY_ID.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".file-engine-copy-{}-{id}", std::process::id()));
        if path.file_name() == destination.file_name() {
            continue;
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => break (TemporaryFile(path), file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };

    let mut bytes = 0;
    let mut use_kernel_copy = true;
    let mut buffer = Vec::new();
    loop {
        cancel.check()?;
        let count = if use_kernel_copy {
            match copy_file_range(&source, None, &output, None, 1024 * 1024) {
                Ok(count) => count,
                Err(Errno::INTR) => continue,
                Err(Errno::XDEV | Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
                    use_kernel_copy = false;
                    buffer.resize(256 * 1024, 0);
                    continue;
                }
                Err(error) => return Err(error.into()),
            }
        } else {
            let count = match source.read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            output.write_all(&buffer[..count])?;
            count
        };
        if count == 0 {
            break;
        }
        bytes += count as u64;
        progress(bytes);
    }
    output.set_permissions(fs::Permissions::from_mode(
        metadata.permissions().mode() & 0o777,
    ))?;
    output.sync_all()?;
    cancel.check()?;
    // A hard link publishes the completed file atomically and fails if the name exists.
    fs::hard_link(&temporary.0, destination)?;
    Ok(bytes)
}

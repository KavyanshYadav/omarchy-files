use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::Duration,
};

use rustix::fs::{CWD, RenameFlags, renameat_with};

use crate::Cancellation;

static NEXT_EXTRACTION: AtomicU64 = AtomicU64::new(0);

struct Staging(Option<PathBuf>);

impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_dir_all(path);
        }
    }
}

/// Whether a displayed member name can be passed as an unambiguous literal selector.
pub fn archive_member_supported(member: &str) -> bool {
    !member
        .chars()
        .any(|ch| matches!(ch, '*' | '?' | '[' | ']' | '\\' | '\u{fffd}') || ch.is_control())
        && member
            .split('/')
            .all(|part| !part.is_empty() && !matches!(part, "." | ".."))
}

/// Extract regular files and directories with libarchive's path checks enabled.
pub(crate) fn extract(
    source: &Path,
    destination: &Path,
    member: Option<&str>,
    cancel: &Cancellation,
) -> io::Result<usize> {
    cancel.check()?;
    if member.is_some_and(|name| !archive_member_supported(name)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported archive member name",
        ));
    }
    let source = fs::canonicalize(source)?;
    if !source.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "archive must be a regular file",
        ));
    }
    let parent = destination
        .parent()
        .filter(|_| destination.file_name().is_some())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid extraction destination",
            )
        })?;
    match fs::symlink_metadata(destination) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "extraction destination already exists",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut stage = loop {
        cancel.check()?;
        let id = NEXT_EXTRACTION.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".file-engine-extract-{}-{id}", std::process::id()));
        if path == destination {
            continue;
        }
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => break Staging(Some(path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };

    let stage_path = stage.0.as_ref().expect("staging directory was created");
    // Keep libarchive's default path checks. In particular, never pass -P.
    let mut command = Command::new("bsdtar");
    command
        .args(["-x", "--no-same-owner", "--no-same-permissions", "-f"])
        .arg(&source)
        .arg("-C")
        .arg(stage_path);
    if let Some(member) = member {
        command.arg("-k").arg("--include").arg(member);
    }
    run_bsdtar(&mut command, cancel)?;

    let selected = member.map(|name| stage_path.join(name));
    if let Some(selected) = &selected
        && fs::symlink_metadata(selected).is_err()
    {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "archive member was not found",
        ));
    }
    let mut pending = vec![stage_path.clone()];
    let mut files = 0;
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            cancel.check()?;
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if selected.as_ref().is_some_and(|selected| {
                !path.starts_with(selected) && !(kind.is_dir() && selected.starts_with(&path))
            }) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive selection contains unexpected entries",
                ));
            }
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                files += 1;
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive contains links or special files",
                ));
            }
        }
    }
    cancel.check()?;
    renameat_with(CWD, stage_path, CWD, destination, RenameFlags::NOREPLACE)
        .map_err(io::Error::from)?;
    stage.0.take();
    Ok(files)
}

/// Create a ZIP from direct children of a single directory.
pub(crate) fn create_zip(
    folder: &Path,
    names: &[std::ffi::OsString],
    destination: &Path,
    cancel: &Cancellation,
) -> io::Result<()> {
    use std::path::Component;

    if names.is_empty()
        || names.iter().any(|name| {
            let mut components = Path::new(name).components();
            !matches!(components.next(), Some(Component::Normal(part)) if part == name)
                || components.next().is_some()
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid archive selection",
        ));
    }
    // Use a private directory on the destination filesystem for the temporary archive.
    let stage = loop {
        cancel.check()?;
        let id = NEXT_EXTRACTION.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!(".file-engine-zip-{}-{id}", std::process::id()));
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => break Staging(Some(path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let output = stage.0.as_ref().unwrap().join("archive.zip");
    run_bsdtar(
        Command::new("bsdtar")
            .args(["-c", "--format", "zip", "-f"])
            .arg(&output)
            .arg("-C")
            .arg(folder)
            .arg("--")
            .args(names.iter().map(|name| Path::new(".").join(name))),
        cancel,
    )?;
    cancel.check()?;
    renameat_with(CWD, &output, CWD, destination, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

fn run_bsdtar(command: &mut Command, cancel: &Cancellation) -> io::Result<()> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|error| {
            io::Error::new(error.kind(), format!("could not start bsdtar: {error}"))
        })?;
    let status = loop {
        match cancel.check().and_then(|()| child.try_wait()) {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    };
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("archive tool failed ({status})")))
    }
}

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use file_engine::TransferMode;
use gpui::{Context, Window};
use rustix::fs::{FlockOperation, flock};
use serde_json::{Value, json};

use super::{browser::Browser, session};

#[derive(Clone)]
pub(crate) enum Restart {
    Copy(Vec<PathBuf>),
    Extract(PathBuf, Option<String>),
}

pub(crate) struct Marker {
    path: PathBuf,
    _lease: File,
}

pub(crate) struct Interrupted {
    pub label: String,
    pub destination: PathBuf,
    pub restart: Option<Restart>,
    marker: Marker,
}

const MAX_RECORD: u64 = 2 * 1024 * 1024;

fn directory() -> Option<PathBuf> {
    session::location()?
        .parent()
        .map(|parent| parent.join("jobs"))
}

fn path_from(value: &Value) -> Option<PathBuf> {
    let path = PathBuf::from(session::decode(value)?);
    path.is_absolute().then_some(path)
}

impl Marker {
    pub fn write(
        id: usize,
        label: &str,
        destination: &Path,
        restart: Option<&Restart>,
    ) -> io::Result<Self> {
        let directory = directory().ok_or_else(|| io::Error::other("No job state directory"))?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let name = format!("{}-{time}-{id}", std::process::id());
        let path = directory.join(format!("{name}.json"));
        let pending = directory.join(format!("{name}.pending"));
        let result = (|| {
            let mut file = OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .mode(0o600)
                .open(&pending)?;
            flock(&file, FlockOperation::NonBlockingLockExclusive)?;
            let restart = match restart {
                Some(Restart::Copy(paths)) => json!({
                    "copy": paths.iter().take(4096).map(|p| session::encode(p.as_os_str())).collect::<Vec<_>>(),
                }),
                Some(Restart::Extract(source, member)) => {
                    json!({"extract": session::encode(source.as_os_str()), "member": member})
                }
                None => Value::Null,
            };
            let mut record = json!({
                "label": label,
                "destination": session::encode(destination.as_os_str()),
                "restart": restart,
            });
            let mut bytes = serde_json::to_vec(&record)?;
            if bytes.len() as u64 > MAX_RECORD {
                record["restart"] = Value::Null;
                bytes = serde_json::to_vec(&record)?;
            }
            file.write_all(&bytes)?;
            file.sync_data()?;
            fs::rename(&pending, &path)?;
            Ok(Marker { path, _lease: file })
        })();
        if result.is_err() {
            let _ = fs::remove_file(pending);
        }
        result
    }

    pub fn finish(self) {
        if let Err(error) = fs::remove_file(&self.path)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("Could not retire file job record: {error}");
        }
    }
}

pub(crate) fn interrupted() -> Vec<Interrupted> {
    directory()
        .and_then(|dir| fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()?.to_str()? != "json" {
                return None;
            }
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
                .open(&path)
                .ok()?;
            flock(&file, FlockOperation::NonBlockingLockExclusive).ok()?;
            let mut bytes = Vec::new();
            (&mut file)
                .take(MAX_RECORD + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 > MAX_RECORD {
                return None;
            }
            let item = serde_json::from_slice::<Value>(&bytes).ok()?;
            let restart = &item["restart"];
            let restart = if let Some(paths) = restart["copy"].as_array() {
                let paths: Vec<_> = paths.iter().filter_map(path_from).collect();
                (!paths.is_empty()).then_some(Restart::Copy(paths))
            } else {
                path_from(&restart["extract"]).map(|source| {
                    Restart::Extract(source, restart["member"].as_str().map(str::to_owned))
                })
            };
            Some(Interrupted {
                label: item["label"].as_str()?.to_owned(),
                destination: path_from(&item["destination"])?,
                restart,
                marker: Marker { path, _lease: file },
            })
        })
        .take(64)
        .collect()
}

impl Browser {
    pub(crate) fn review_interrupted(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(job) = self.interrupted.get(index) else {
            return;
        };
        let path = if job.destination.is_dir() {
            job.destination.clone()
        } else {
            job.destination
                .parent()
                .unwrap_or(&job.destination)
                .to_owned()
        };
        self.add_tab_at(path, window, cx);
    }

    pub(crate) fn dismiss_interrupted(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.interrupted.len() {
            self.interrupted.remove(index).marker.finish();
            cx.notify();
        }
    }

    pub(crate) fn restart_interrupted(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(job) = self.interrupted.get(index) else {
            return;
        };
        let Some(restart) = job.restart.clone() else {
            return;
        };
        let destination = job.destination.clone();
        match restart {
            Restart::Copy(paths) => {
                self.transfer_files(paths, destination, TransferMode::Copy, cx);
            }
            Restart::Extract(source, member) => {
                self.extract_archive(source, destination, member, cx)
            }
        }
        if self
            .file_jobs
            .last_key_value()
            .is_some_and(|(_, job)| job.marker.is_some())
        {
            self.dismiss_interrupted(index, cx);
        }
    }
}

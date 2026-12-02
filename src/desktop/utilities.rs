use std::{
    collections::HashSet,
    ffi::OsString,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use file_engine::{Job, TransferMode};
use gpui::{Context, Window};
use gpuikit::elements::command::CommandItem;
use rustix::fs::{CWD, RenameFlags, renameat_with};

use super::browser::{Browser, Navigation};

struct UtilityOutcome {
    message: String,
    outputs: HashSet<OsString>,
    undo: Vec<RenameUndo>,
}

#[derive(Clone)]
pub(crate) struct RenameUndo {
    from: PathBuf,
    to: PathBuf,
    identity: (u64, u64, i64, i64),
}

fn identity(path: &Path) -> io::Result<(u64, u64, i64, i64)> {
    let meta = fs::symlink_metadata(path)?;
    Ok((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
}

impl Browser {
    pub(crate) fn supports_local_selection(&self) -> bool {
        let tab = self.tab();
        !tab.loading && tab.results.is_none() && tab.selected_count() > 0
    }

    pub(crate) fn collect_selection(&mut self, cx: &mut Context<Self>) {
        self.collection.extend(self.selected_paths());
        self.notice = Some(format!("{} items in collection", self.collection.len()));
        cx.notify();
    }

    pub(crate) fn open_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.weak_entity();
        let mut items = vec![
            CommandItem::new(format!(
                "Copy {} collected items here",
                self.collection.len()
            ))
            .subtitle(self.tab().path.display().to_string())
            .on_run({
                let target = target.clone();
                let folder = self.tab().path.clone();
                move |window, cx| {
                    let _ = target.update(cx, |browser, cx| {
                        browser.focus.focus(window, cx);
                        browser.transfer_files(
                            browser.collection.iter().cloned().collect(),
                            folder.clone(),
                            TransferMode::Copy,
                            cx,
                        );
                    });
                }
            }),
            CommandItem::new("Clear collection").on_run({
                let target = target.clone();
                move |window, cx| {
                    let _ = target.update(cx, |browser, cx| {
                        browser.collection.clear();
                        browser.focus.focus(window, cx);
                        cx.notify();
                    });
                }
            }),
        ];
        items.extend(self.collection.iter().map(|path| {
            let label = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            let target = target.clone();
            let entry = path.clone();
            CommandItem::new(format!("Remove {label} from collection"))
                .subtitle(path.display().to_string())
                .on_run(move |window, cx| {
                    let _ = target.update(cx, |browser, cx| {
                        browser.collection.remove(&entry);
                        browser.open_collection(window, cx);
                    });
                })
        }));
        self.show_palette(items, window, cx);
    }

    pub(crate) fn create_zip(&mut self, mut name: String, cx: &mut Context<Self>) {
        if !self.supports_local_selection() {
            return;
        }
        if !name.to_ascii_lowercase().ends_with(".zip") {
            name.push_str(".zip");
        }
        let folder = self.tab().path.clone();
        let names = self
            .selected_paths()
            .iter()
            .filter_map(|path| path.file_name().map(OsString::from))
            .collect();
        let job = self
            .engine
            .create_zip(folder.clone(), names, folder.join(&name));
        self.track_utility(
            format!("Create {name}"),
            folder,
            job,
            move |()| UtilityOutcome {
                message: format!("Created {name}"),
                outputs: HashSet::from([name.into()]),
                undo: Vec::new(),
            },
            cx,
        );
    }

    pub(crate) fn preview_batch_rename(
        &mut self,
        prefix: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.supports_local_selection() {
            return;
        }
        let paths = self.selected_paths();
        let width = paths.len().to_string().len().max(3);
        let mut plan = Vec::new();
        for (index, old) in paths.into_iter().enumerate() {
            let mut name = OsString::from(format!("{prefix}-{:0width$}", index + 1));
            if let Some(ext) = old.extension() {
                name.push(".");
                name.push(ext);
            }
            let new = old.with_file_name(name);
            if new != old {
                plan.push((old, new));
            }
        }
        if plan.is_empty() {
            self.notice = Some("The selection already has these names.".into());
            cx.notify();
            return;
        }
        let target = cx.weak_entity();
        let folder = self.tab().path.clone();
        let mut items = vec![
            CommandItem::new(format!("Apply {} renames", plan.len())).on_run({
                let plan = plan.clone();
                move |window, cx| {
                    let _ = target.update(cx, |browser, cx| {
                        browser.focus.focus(window, cx);
                        browser.run_batch_rename(folder.clone(), plan.clone(), cx);
                    });
                }
            }),
        ];
        items.extend(plan.iter().map(|(old, new)| {
            let label = |path: &Path| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            };
            CommandItem::new(format!("{} → {}", label(old), label(new))).disabled(true)
        }));
        self.show_palette(items, window, cx);
    }

    pub(crate) fn run_batch_rename(
        &mut self,
        folder: PathBuf,
        plan: Vec<(PathBuf, PathBuf)>,
        cx: &mut Context<Self>,
    ) {
        let job = self.engine.run_extension(move |cancel| {
            // Reject existing destinations before making changes. The kernel also checks each
            // rename so a file created by another process can never be overwritten.
            for (old, new) in &plan {
                cancel.check()?;
                fs::symlink_metadata(old)?;
                match fs::symlink_metadata(new) {
                    Ok(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            format!("{} already exists", new.display()),
                        ));
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            let mut outputs = HashSet::new();
            let mut problem = None;
            let mut undo = Vec::new();
            for (old, new) in plan {
                if let Err(error) = cancel.check().and_then(|()| {
                    renameat_with(CWD, &old, CWD, &new, RenameFlags::NOREPLACE)
                        .map_err(io::Error::from)
                }) {
                    problem = Some(format!("Stopped at {} ({error})", old.display()));
                    break;
                }
                if let Some(name) = new.file_name() {
                    outputs.insert(name.to_owned());
                }
                if let Ok(identity) = identity(&new) {
                    undo.push(RenameUndo {
                        from: new,
                        to: old,
                        identity,
                    });
                }
            }
            let done = format!("Renamed {} items", outputs.len());
            let message =
                problem.map_or_else(|| done.clone(), |problem| format!("{done}. {problem}"));
            Ok(UtilityOutcome {
                message,
                outputs,
                undo,
            })
        });
        self.track_utility("Batch rename".into(), folder, job, |result| result, cx);
    }

    pub(crate) fn undo_rename(&mut self, cx: &mut Context<Self>) {
        if self.rename_undo_busy {
            return;
        }
        let Some(change) = self.rename_undo.pop() else {
            return;
        };
        self.rename_undo_busy = true;
        let folder = change.to.parent().map(Path::to_path_buf);
        let undo = change.clone();
        let job = self.engine.run_extension(move |_| {
            if identity(&undo.from)? != undo.identity {
                return Err(io::Error::other(
                    "The renamed item has changed since the operation.",
                ));
            }
            renameat_with(CWD, &undo.from, CWD, &undo.to, RenameFlags::NOREPLACE)
                .map_err(io::Error::from)
        });
        let task = cx.background_executor().spawn(async move { job?.wait() });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |browser, cx| {
                browser.rename_undo_busy = false;
                match outcome {
                    Ok(()) => {
                        browser.notice = Some(format!("Restored {}", change.to.display()));
                        if let Some(folder) = folder {
                            for tab in &mut browser.tabs {
                                if tab.path == folder {
                                    tab.needs_refresh = true;
                                }
                            }
                            if browser.tab().path == folder
                                && !browser.tab().loading
                                && browser.tab().results.is_none()
                            {
                                browser.navigate(folder, Navigation::Refresh, cx);
                                browser.tab_mut().reveal =
                                    change.to.file_name().map(OsString::from);
                            }
                        }
                    }
                    Err(error) => browser.notice = Some(format!("Could not undo rename: {error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn track_utility<T: Send + 'static>(
        &mut self,
        label: String,
        folder: PathBuf,
        job: io::Result<Job<T>>,
        summarize: impl FnOnce(T) -> UtilityOutcome + 'static,
        cx: &mut Context<Self>,
    ) {
        let id = self.track_file_job(
            label,
            folder.clone(),
            None,
            job.as_ref().ok().map(Job::cancellation),
            None,
            cx,
        );
        let task = cx.background_executor().spawn(async move { job?.wait() });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await.map(summarize);
            let _ = this.update(cx, |browser, cx| {
                let (message, outputs, undo) = match result {
                    Ok(result) => (result.message, result.outputs, result.undo),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        ("Cancelled".into(), HashSet::new(), Vec::new())
                    }
                    Err(error) => (error.to_string(), HashSet::new(), Vec::new()),
                };
                let published = !outputs.is_empty();
                let renamed = !undo.is_empty();
                let selection = renamed.then(|| outputs.clone());
                browser.rename_undo.extend(undo);
                let extra = browser.rename_undo.len().saturating_sub(256);
                browser.rename_undo.drain(..extra);
                browser.complete_activity(
                    id,
                    message.clone(),
                    outputs,
                    Vec::new(),
                    TransferMode::Copy,
                );
                browser.notice = Some(message);
                if published {
                    for tab in &mut browser.tabs {
                        if tab.path == folder {
                            tab.needs_refresh = true;
                        }
                    }
                    if browser.tab().path == folder
                        && !browser.tab().loading
                        && browser.tab().results.is_none()
                    {
                        browser.navigate(folder, Navigation::Refresh, cx);
                        browser.tab_mut().reveal_many = selection;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Browser {
    pub(crate) fn image_presets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.weak_entity();
        let paths = self.selected_paths();
        let folder = self.tab().path.clone();
        let items = [
            ("Convert to JPEG", image::ImageFormat::Jpeg, false),
            ("Convert to lossless WebP", image::ImageFormat::WebP, false),
            (
                "Resize to fit 1600 × 1600 and export WebP",
                image::ImageFormat::WebP,
                true,
            ),
        ]
        .into_iter()
        .map(|(label, format, resize)| {
            let target = target.clone();
            let folder = folder.clone();
            let paths = paths.clone();
            CommandItem::new(label)
                .subtitle("Save new files beside the originals")
                .on_run(move |window, cx| {
                    let _ = target.update(cx, |browser, cx| {
                        browser.focus.focus(window, cx);
                        browser.convert_images(
                            label,
                            folder.clone(),
                            paths.clone(),
                            format,
                            resize,
                            cx,
                        );
                    });
                })
        })
        .collect();
        self.show_palette(items, window, cx);
    }

    fn convert_images(
        &mut self,
        label: &'static str,
        folder: PathBuf,
        paths: Vec<PathBuf>,
        format: image::ImageFormat,
        resize: bool,
        cx: &mut Context<Self>,
    ) {
        let job = self.engine.run_extension(move |cancel| {
            let mut outputs = HashSet::new();
            let mut failures = 0;
            let mut first_error = None;
            for path in &paths {
                if cancel.check().is_err() {
                    break;
                }
                match convert_image(path, format, resize, cancel) {
                    Ok(name) => {
                        outputs.insert(name);
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => break,
                    Err(error) => {
                        failures += 1;
                        first_error.get_or_insert_with(|| format!("{} ({error})", path.display()));
                    }
                }
            }
            let mut message = format!("Exported {} images", outputs.len());
            if let Some(error) = first_error {
                message.push_str(&format!(" · {failures} failed. {error}"));
            }
            if cancel.check().is_err() {
                message.push_str(" · Cancelled");
            }
            Ok(UtilityOutcome {
                message,
                outputs,
                undo: Vec::new(),
            })
        });
        self.track_utility(label.into(), folder, job, |result| result, cx);
    }
}

fn convert_image(
    path: &Path,
    format: image::ImageFormat,
    resize: bool,
    cancel: &file_engine::Cancellation,
) -> io::Result<OsString> {
    use std::{
        io::Write,
        os::unix::fs::OpenOptionsExt,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT_IMAGE: AtomicU64 = AtomicU64::new(0);

    let stem = path
        .file_stem()
        .ok_or_else(|| io::Error::other("Missing filename"))?;
    let mut name = stem.to_owned();
    name.push(if resize { "-1600." } else { "-converted." });
    name.push(format.extensions_str()[0]);
    let destination = path.with_file_name(&name);
    let (stage, mut file) = loop {
        cancel.check()?;
        let id = NEXT_IMAGE.fetch_add(1, Ordering::Relaxed);
        let stage = path.with_file_name(format!(".file-engine-image-{}-{id}", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&stage)
        {
            Ok(file) => break (stage, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        let decoded = super::browser::decode_image(path).map_err(io::Error::other)?;
        cancel.check()?;
        let image = if resize && (decoded.width() > 1600 || decoded.height() > 1600) {
            decoded.resize(1600, 1600, image::imageops::FilterType::Lanczos3)
        } else {
            decoded
        };
        let mut writer = io::BufWriter::new(&mut file);
        image
            .write_to(&mut writer, format)
            .map_err(io::Error::other)?;
        writer.flush()?;
        cancel.check()?;
        renameat_with(CWD, &stage, CWD, &destination, RenameFlags::NOREPLACE)
            .map_err(io::Error::from)?;
        Ok(name)
    })();
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
}

impl Browser {
    pub(crate) fn show_file_properties(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_path() else {
            return;
        };
        let tab_id = self.tab().id;
        let source = path.clone();
        let task = cx.background_executor().spawn(async move {
            let metadata = fs::symlink_metadata(&source)?;
            let kind = if metadata.is_symlink() {
                "Symbolic link"
            } else if metadata.is_dir() {
                "Directory"
            } else if metadata.is_file() {
                "Regular file"
            } else {
                "Special file"
            };
            let size = super::view::byte_size;
            let mut rows = vec![
                ("Path", source.display().to_string()),
                ("Type", kind.into()),
                ("Permissions", format!("{:04o}", metadata.mode() & 0o7777)),
                (
                    "Owner and group IDs",
                    format!("{} / {}", metadata.uid(), metadata.gid()),
                ),
                ("Size on disk", size(metadata.blocks().saturating_mul(512))),
            ];
            if !metadata.is_dir() {
                rows.push(("Size", size(metadata.len())));
            }
            if metadata.is_symlink() {
                rows.push(("Link target", fs::read_link(source)?.display().to_string()));
            }
            Ok::<_, io::Error>(rows)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |browser, window, cx| {
                if browser.tab().id != tab_id || browser.selected_path().as_ref() != Some(&path) {
                    return;
                }
                let rows = match result {
                    Ok(rows) => rows,
                    Err(error) => {
                        browser.notice = Some(error.to_string());
                        cx.notify();
                        return;
                    }
                };
                let target = cx.weak_entity();
                let content = rows
                    .iter()
                    .map(|(label, value)| format!("{label}: {value}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut items =
                    vec![
                        CommandItem::new("Copy properties").on_run(move |window, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(content.clone()));
                            let _ = target
                                .update(cx, |browser, cx| browser.focus_job_origin(window, cx));
                        }),
                    ];
                items.extend(
                    rows.into_iter().map(|(label, value)| {
                        CommandItem::new(label).subtitle(value).disabled(true)
                    }),
                );
                browser.show_palette(items, window, cx);
            });
        })
        .detach();
    }
}

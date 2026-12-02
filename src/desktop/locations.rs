use std::{
    collections::BTreeMap,
    io::{self, Read},
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
};

use gpui::{Context, Window};
use gpuikit::elements::command::CommandItem;

use super::browser::{Browser, Navigation};

impl Browser {
    pub(crate) fn browse_trash(&mut self, window: &Window, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async {
            let records = limited_listing(Command::new("gio").args(["trash", "--list"]))?;
            Ok::<_, io::Error>(parse_trash(&records))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |browser, window, cx| match result {
                Ok(entries) => {
                    let target = cx.weak_entity();
                    let mut items: Vec<_> = entries
                        .into_iter()
                        .map(|(uri, original)| {
                            let name = original.rsplit('/').next().unwrap_or(&original);
                            let label = if name.is_empty() { uri.as_str() } else { name };
                            let target = target.clone();
                            CommandItem::new(format!("Restore {label}"))
                                .subtitle(original)
                                .on_run(move |window, cx| {
                                    let _ = target.update(cx, |browser, cx| {
                                        browser.confirm_restore(uri.clone(), window, cx);
                                    });
                                })
                        })
                        .collect();
                    if items.is_empty() {
                        items.push(CommandItem::new("Trash is empty").disabled(true));
                    }
                    browser.show_palette(items, window, cx);
                }
                Err(error) => {
                    browser.notice = Some(format!("Could not list Trash. {error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn confirm_restore(&mut self, uri: String, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.weak_entity();
        let restore_target = target.clone();
        self.show_palette(
            vec![
                CommandItem::new("Keep in Trash").on_run(move |window, cx| {
                    let _ = target.update(cx, |browser, cx| browser.focus_job_origin(window, cx));
                }),
                CommandItem::new("Restore to original location")
                    .subtitle(uri.clone())
                    .on_run(move |window, cx| {
                        let _ = restore_target.update(cx, |browser, cx| {
                            browser.focus_job_origin(window, cx);
                            browser.restore_trash_item(uri.clone(), cx);
                        });
                    }),
            ],
            window,
            cx,
        );
    }

    fn restore_trash_item(&mut self, uri: String, cx: &mut Context<Self>) {
        let job = self.engine.run_extension(move |_| {
            let result = Command::new("gio")
                .args(["trash", "--restore", "--"])
                .arg(uri)
                .output()?;
            if result.status.success() {
                Ok(())
            } else {
                Err(io::Error::other(
                    String::from_utf8_lossy(&result.stderr).trim().to_owned(),
                ))
            }
        });
        let task = cx.background_executor().spawn(async move { job?.wait() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |browser, cx| {
                browser.notice = Some(match result {
                    Ok(()) => {
                        for tab in &mut browser.tabs {
                            tab.needs_refresh = true;
                        }
                        if !browser.tab().loading && browser.tab().results.is_none() {
                            browser.navigate(browser.tab().path.clone(), Navigation::Refresh, cx);
                        }
                        "Restored item from Trash".into()
                    }
                    Err(error) => format!("Could not restore item. {error}"),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn browse_archive(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((archive, _)) = self.selected_archive() else {
            return;
        };
        let source = archive.clone();
        let task = cx.background_executor().spawn(async move {
            let listing = limited_listing(Command::new("bsdtar").arg("-tf").arg(source))?;
            let entries = String::from_utf8_lossy(&listing)
                .lines()
                .map(str::to_owned)
                .take(20_001)
                .collect::<Vec<_>>();
            if entries.len() > 20_000 {
                return Err(io::Error::other(
                    "Archive browser supports up to 20,000 entries.",
                ));
            }
            Ok::<_, io::Error>(Arc::new(entries))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |browser, window, cx| match result {
                Ok(entries) => browser.archive_folder(archive, entries, String::new(), window, cx),
                Err(error) => {
                    browser.notice = Some(format!("Could not browse archive. {error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn archive_folder(
        &mut self,
        archive: PathBuf,
        entries: Arc<Vec<String>>,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = cx.weak_entity();
        let mut children = BTreeMap::new();
        for entry in entries.iter() {
            let name = entry.strip_prefix("./").unwrap_or(entry);
            if let Some(rest) = name.strip_prefix(&prefix) {
                let (name, folder) = rest
                    .split_once('/')
                    .map_or((rest, false), |(name, _)| (name, true));
                if !name.is_empty() {
                    children
                        .entry(name)
                        .and_modify(|flag| *flag |= folder)
                        .or_insert(folder);
                }
            }
        }
        let mut items = Vec::new();
        if !prefix.is_empty() {
            if file_engine::archive_member_supported(prefix.trim_end_matches('/')) {
                items.push(self.archive_extract_item(&archive, prefix.trim_end_matches('/'), cx));
            }
            let up = prefix
                .trim_end_matches('/')
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent);
            let up = if up.is_empty() {
                String::new()
            } else {
                format!("{up}/")
            };
            let (archive, entries, target) = (archive.clone(), entries.clone(), target.clone());
            items.push(
                CommandItem::new("Up to parent folder").on_run(move |window, cx| {
                    let _ = target.update(cx, |browser, cx| {
                        browser.archive_folder(
                            archive.clone(),
                            entries.clone(),
                            up.clone(),
                            window,
                            cx,
                        );
                    });
                }),
            );
        }
        if items.is_empty() && children.is_empty() {
            items.push(CommandItem::new("Archive is empty").disabled(true));
        }
        for (name, folder) in children {
            let mut item = CommandItem::new(name.to_owned()).subtitle(format!(
                "{} / {prefix}{name}",
                archive
                    .file_name()
                    .unwrap_or(archive.as_os_str())
                    .to_string_lossy()
            ));
            if folder {
                let next = format!("{prefix}{name}/");
                let (archive, entries, target) = (archive.clone(), entries.clone(), target.clone());
                item = item.on_run(move |window, cx| {
                    let _ = target.update(cx, |browser, cx| {
                        browser.archive_folder(
                            archive.clone(),
                            entries.clone(),
                            next.clone(),
                            window,
                            cx,
                        );
                    });
                });
            } else {
                let member = format!("{prefix}{name}");
                if file_engine::archive_member_supported(&member) {
                    item = self.archive_extract_item(&archive, &member, cx);
                } else {
                    item = item.disabled(true);
                }
            }
            items.push(item);
        }
        self.show_palette(items, window, cx);
    }
    fn archive_extract_item(
        &self,
        archive: &std::path::Path,
        member: &str,
        cx: &mut Context<Self>,
    ) -> CommandItem {
        let target = cx.weak_entity();
        let source = archive.to_owned();
        let mut directory = source.file_stem().unwrap_or(source.as_os_str()).to_owned();
        directory.push("-selection");
        let destination = source.with_file_name(directory);
        let member = member.to_owned();
        CommandItem::new(format!("Extract {member}"))
            .subtitle(format!("Extract beside {}", source.display()))
            .on_run(move |window, cx| {
                let _ = target.update(cx, |browser, cx| {
                    browser.focus_job_origin(window, cx);
                    match unused_destination(&destination) {
                        Ok(destination) => browser.extract_archive(
                            source.clone(),
                            destination,
                            Some(member.clone()),
                            cx,
                        ),
                        Err(error) => {
                            browser.notice = Some(error.to_string());
                            cx.notify();
                        }
                    }
                });
            })
    }
}

fn unused_destination(path: &std::path::Path) -> io::Result<PathBuf> {
    let base = path
        .file_name()
        .ok_or_else(|| io::Error::other("Invalid extraction destination"))?;
    for index in 0..1000 {
        let mut name = base.to_owned();
        if index > 0 {
            name.push(format!(" ({index})"));
        }
        let candidate = path.with_file_name(name);
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("Could not choose a new extraction folder"))
}

fn parse_trash(bytes: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|line| {
            let (uri, original) = line.split_once('\t')?;
            // GIO emits the actionable name as a URI with whitespace percent-encoded.
            let entry = uri.strip_prefix("trash:///")?;
            (!entry.is_empty() && !entry.contains('/') && !entry.chars().any(char::is_whitespace))
                .then(|| (uri.to_owned(), original.to_owned()))
        })
        .collect()
}

fn limited_listing(command: &mut Command) -> io::Result<Vec<u8>> {
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut bytes = Vec::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes);
    if result.is_err() || bytes.len() as u64 > MAX_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        result?;
        return Err(io::Error::other("Location listing exceeds 4 MiB."));
    }
    if child.wait()?.success() {
        Ok(bytes)
    } else {
        Err(io::Error::other(
            "The location helper could not list entries.",
        ))
    }
}

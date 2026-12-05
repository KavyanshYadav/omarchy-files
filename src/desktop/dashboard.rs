use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, Svg, Window, div, prelude::*, px, relative, rgb,
};
use gpuikit::{DefaultIcons as Icons, elements::button::button};

use super::{
    browser::{Browser, DashboardDismiss, KeyHelp, Navigation},
    preferences::Recent,
    theme::DesktopStyle,
};

pub struct Storage {
    volumes: Vec<Volume>,
    fallback: bool,
}

struct Volume {
    mount: PathBuf,
    filesystem: String,
    device: String,
    total: u64,
    used: u64,
    free: u64,
    inodes: u64,
    inodes_used: u64,
    read_only: bool,
}

impl Volume {
    fn usage(&self) -> f32 {
        (self.used as f32 / self.used.saturating_add(self.free).max(1) as f32).min(1.)
    }

    fn from_duf(entry: &serde_json::Value) -> Option<Self> {
        let mount = PathBuf::from(entry["mount_point"].as_str()?);
        let kind = entry["device_type"].as_str()?;
        let total = entry["total"].as_u64()?;
        if total == 0 || !mount.is_absolute() || kind == "special" || mount.starts_with("/tmp") {
            return None;
        }
        Some(Self {
            mount,
            filesystem: entry["type"].as_str()?.to_owned(),
            device: entry["device"].as_str()?.to_owned(),
            total,
            used: entry["used"].as_u64()?,
            free: entry["free"].as_u64()?,
            inodes: entry["inodes"].as_u64().unwrap_or(0),
            inodes_used: entry["inodes_used"].as_u64().unwrap_or(0),
            read_only: entry["opts"]
                .as_str()
                .is_some_and(|opts| opts.split(',').any(|opt| opt == "ro")),
        })
    }
}

fn storage_snapshot() -> Storage {
    let duf = Command::new("timeout")
        .args(["-k", "1s", "3s", "duf", "--json"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout).ok());
    let mut volumes: Vec<_> = duf
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter_map(Volume::from_duf)
        .collect();
    let fallback = volumes.is_empty();
    if fallback && let Ok(stats) = rustix::fs::statvfs("/") {
        volumes.push(Volume {
            mount: "/".into(),
            filesystem: "System filesystem".into(),
            device: String::new(),
            total: stats.f_blocks.saturating_mul(stats.f_frsize),
            used: stats
                .f_blocks
                .saturating_sub(stats.f_bfree)
                .saturating_mul(stats.f_frsize),
            free: stats.f_bavail.saturating_mul(stats.f_frsize),
            inodes: stats.f_files,
            inodes_used: stats.f_files.saturating_sub(stats.f_ffree),
            read_only: stats.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY),
        });
    }
    volumes.sort_by(|a, b| a.mount.cmp(&b.mount));
    volumes.dedup_by(|a, b| a.mount == b.mount);
    Storage { volumes, fallback }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn age(opened: u64) -> String {
    match now().saturating_sub(opened) {
        0..=59 => "Just now".into(),
        seconds @ 60..=3599 => format!("{} min ago", seconds / 60),
        seconds @ 3600..=86399 => format!("{} hr ago", seconds / 3600),
        seconds => format!("{} d ago", seconds / 86400),
    }
}

fn capacity(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
        if size < 1024. || unit == "PiB" {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.;
    }
    unreachable!()
}

impl Browser {
    pub fn record_recent(&mut self, path: PathBuf, directory: bool, cx: &mut Context<Self>) {
        self.prefs.recent.retain(|entry| entry.path != path);
        self.prefs.recent.insert(
            0,
            Recent {
                path,
                directory,
                opened: now(),
            },
        );
        self.prefs.recent.truncate(48);
        self.schedule_preferences_save(cx);
    }

    pub fn open_dashboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_lan_settings(cx);
        self.activity_open = false;
        self.dashboard_open = true;
        self.dashboard_focus.focus(window, cx);
        self.refresh_storage(cx);
        cx.notify();
    }

    pub fn close_dashboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dashboard_open = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn refresh_storage(&mut self, cx: &mut Context<Self>) {
        if self.storage_loading {
            return;
        }
        self.storage_loading = true;
        let task = cx.background_executor().spawn(async { storage_snapshot() });
        cx.spawn(async move |this, cx| {
            let storage = task.await;
            let _ = this.update(cx, |browser, cx| {
                browser.storage = Some(storage);
                browser.storage_loading = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn dashboard_go(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_lan_settings(cx);
        self.close_dashboard(window, cx);
        if self.tab().terminal_only || self.tab().media.is_some() {
            self.add_tab_at(path, window, cx);
        } else {
            self.navigate(path, Navigation::Push, cx);
        }
    }

    pub fn dashboard_page(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let style = cx.global::<DesktopStyle>().clone();
        let compact = width < 820.;
        let places = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading("Places"))
            .child(
                div().flex().flex_wrap().gap_2().children(
                    std::iter::once(("Home", &self.home))
                        .chain(self.places.iter().map(|(name, path)| (*name, path)))
                        .enumerate()
                        .map(|(index, (name, path))| {
                            let icon = match name {
                                "Home" => Icons::home(),
                                "Downloads" => Icons::download(),
                                "Pictures" => Icons::image(),
                                _ => Icons::archive(),
                            };
                            self.place_tile(
                                index,
                                name.into(),
                                None,
                                path.clone(),
                                icon,
                                &style,
                                cx,
                            )
                        }),
                ),
            );
        let saved = self
            .prefs
            .bookmarks
            .iter()
            .take(6)
            .enumerate()
            .map(|(index, saved)| {
                let name = saved
                    .path
                    .file_name()
                    .unwrap_or(saved.path.as_os_str())
                    .to_string_lossy()
                    .into_owned();
                self.place_tile(
                    index + 32,
                    name,
                    Some(saved.group.clone()),
                    saved.path.clone(),
                    Icons::star(),
                    &style,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let history = div()
            .flex()
            .flex_col()
            .gap_4()
            .min_w_0()
            .child(heading("Recent activity"))
            .child(self.recent_section(false, &style, cx))
            .child(self.recent_section(true, &style, cx));
        let mut visible_mounts = Vec::new();
        if let Some(data) = &self.storage {
            let home_mount = data
                .volumes
                .iter()
                .filter(|volume| self.home.starts_with(&volume.mount))
                .max_by_key(|volume| volume.mount.components().count());
            for volume in &data.volumes {
                if self.dashboard_all_mounts || volume.device.is_empty() {
                    visible_mounts.push(volume);
                } else if let Some(index) = visible_mounts.iter().position(|existing| {
                    existing.device == volume.device && existing.total == volume.total
                }) {
                    if home_mount.is_some_and(|home| home.mount == volume.mount) {
                        visible_mounts[index] = volume;
                    }
                } else {
                    visible_mounts.push(volume);
                }
            }
        }
        let storage = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(heading("Storage"))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button(
                                    "dashboard-mounts",
                                    if self.dashboard_all_mounts {
                                        "Group by device"
                                    } else {
                                        "All mounts"
                                    },
                                )
                                .on_click(cx.listener(
                                    |browser, _, _, cx| {
                                        browser.dashboard_all_mounts =
                                            !browser.dashboard_all_mounts;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                button(
                                    "dashboard-refresh",
                                    if self.storage_loading {
                                        "Refreshing…"
                                    } else {
                                        "Refresh"
                                    },
                                )
                                .on_click(
                                    cx.listener(|browser, _, _, cx| browser.refresh_storage(cx)),
                                ),
                            ),
                    ),
            )
            .child(match &self.storage {
                Some(data) if !data.volumes.is_empty() => div()
                    .flex()
                    .flex_col()
                    .when(data.fallback, |el| {
                        el.child(
                            div()
                                .text_color(rgb(style.muted))
                                .child("Full mount list unavailable. Showing system filesystem."),
                        )
                    })
                    .children(
                        visible_mounts
                            .into_iter()
                            .enumerate()
                            .map(|(index, volume)| self.volume_row(index, volume, &style, cx)),
                    )
                    .into_any_element(),
                _ => div()
                    .text_color(rgb(style.muted))
                    .child(if self.storage_loading {
                        "Checking mounted filesystems…"
                    } else {
                        "Storage information is unavailable."
                    })
                    .into_any_element(),
            });
        div()
            .id("dashboard-page")
            .track_focus(&self.dashboard_focus)
            .key_context("Dashboard")
            .on_action(cx.listener(|browser, _: &DashboardDismiss, window, cx| {
                browser.close_dashboard(window, cx)
            }))
            .on_action(cx.listener(|browser, _: &KeyHelp, window, cx| {
                browser.show_key_help(window, cx)
            }))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(if width < 760. { 20. } else { 40. }))
            .py_6()
            .child(
                div()
                    .w_full()
                    .max_w(px(1160.))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(self.dashboard_hero(compact, &style, cx))
                    .child(places)
                    .when(!self.prefs.bookmarks.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(heading("Saved folders"))
                                .child(div().flex().flex_wrap().gap_2().children(saved)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .gap_6()
                            .items_start()
                            .when(compact, |el| el.flex_col())
                            .child(
                                div()
                                    .min_w_0()
                                    .when(compact, |el| el.w_full())
                                    .when(!compact, |el| el.flex_1())
                                    .child(history),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .when(compact, |el| el.w_full())
                                    .when(!compact, |el| el.flex_1())
                                    .child(storage),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn dashboard_hero(
        &self,
        compact: bool,
        style: &DesktopStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let last = self
            .prefs
            .recent
            .iter()
            .find(|entry| entry.directory && entry.path != self.home);
        let target = last.map_or_else(|| self.home.clone(), |entry| entry.path.clone());
        let primary_label = if last.is_some() {
            "Resume folder"
        } else {
            "Open Home"
        };
        let primary = div()
            .flex()
            .flex_col()
            .items_start()
            .justify_center()
            .gap_3()
            .p_6()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(32.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if last.is_some() {
                        "Pick up where you left off"
                    } else {
                        "Make yourself at home"
                    }),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_color(rgb(style.muted))
                    .child(last.map_or_else(
                        || "Open a folder to start browsing.".into(),
                        |entry| entry.path.display().to_string(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        div()
                            .id("dashboard-resume")
                            .px_4()
                            .py_2()
                            .rounded(px(6.))
                            .bg(rgb(style.accent))
                            .text_color(rgb(style.surface))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(primary_label)
                            .child(
                                Icons::arrow_right()
                                    .size(px(15.))
                                    .text_color(rgb(style.surface)),
                            )
                            .on_click(cx.listener(move |browser, _, window, cx| {
                                browser.dashboard_go(target.clone(), window, cx)
                            })),
                    )
                    .child(button("dashboard-commands", "Commands  Ctrl+P").on_click(
                        cx.listener(|browser, _, window, cx| browser.open_palette(window, cx)),
                    )),
            );
        let home_disk = self.storage.as_ref().and_then(|data| {
            data.volumes
                .iter()
                .filter(|volume| self.home.starts_with(&volume.mount))
                .max_by_key(|volume| volume.mount.components().count())
        });
        let mut storage = div()
            .p_6()
            .flex()
            .flex_col()
            .justify_center()
            .gap_2()
            .min_w_0()
            .when(compact, |el| el.border_t_1())
            .when(!compact, |el| el.w(px(310.)).border_l_1())
            .border_color(rgb(style.line))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Home storage"),
            );
        storage = match home_disk {
            Some(volume) => {
                let used = volume.usage();
                let color = if used >= 0.9 {
                    style.error
                } else {
                    style.accent
                };
                storage
                    .child(
                        div()
                            .text_size(px(27.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{} free", capacity(volume.free))),
                    )
                    .child(div().text_sm().text_color(rgb(style.muted)).child(format!(
                        "{:.0}% used · {} total",
                        used * 100.,
                        capacity(volume.total)
                    )))
                    .child(
                        div()
                            .mt_2()
                            .w_full()
                            .h(px(7.))
                            .rounded(px(3.))
                            .bg(rgb(style.line))
                            .overflow_hidden()
                            .child(div().h_full().w(relative(used)).bg(rgb(color))),
                    )
            }
            None => storage.child(div().text_color(rgb(style.muted)).child(
                if self.storage_loading {
                    "Checking free space…"
                } else {
                    "Storage information unavailable"
                },
            )),
        };
        div()
            .flex()
            .when(compact, |el| el.flex_col())
            .rounded(px(10.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(style.line))
            .bg(rgb(style.rail))
            .child(primary)
            .child(storage)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn place_tile(
        &self,
        index: usize,
        name: String,
        group: Option<String>,
        path: PathBuf,
        icon: Svg,
        style: &DesktopStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(("dashboard-place", index))
            .w(px(152.))
            .h(px(80.))
            .px_3()
            .py_2()
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(style.line))
            .bg(rgb(style.rail))
            .cursor_pointer()
            .hover(|el| el.bg(rgb(style.hover)))
            .flex()
            .flex_col()
            .justify_center()
            .gap_1()
            .child(icon.size(px(19.)).text_color(rgb(style.accent)))
            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
            .when_some(group, |el, group| {
                el.child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(style.muted))
                        .child(group),
                )
            })
            .on_click(cx.listener(move |browser, _, window, cx| {
                browser.dashboard_go(path.clone(), window, cx)
            }))
            .into_any_element()
    }

    fn recent_section(
        &self,
        folders: bool,
        style: &DesktopStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows: Vec<_> = self
            .prefs
            .recent
            .iter()
            .filter(|entry| entry.directory == folders)
            .take(5)
            .collect();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(style.line))
            .bg(rgb(style.rail))
            .child(heading(if folders {
                "Recent folders"
            } else {
                "Recent files"
            }))
            .when(rows.is_empty(), |el| {
                el.child(div().py_3().text_color(rgb(style.muted)).child(if folders {
                    "Visit a place to add your first recent folder."
                } else {
                    "Open a file to add it to your history."
                }))
            })
            .children(rows.into_iter().enumerate().map(|(index, entry)| {
                let path = entry.path.clone();
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned();
                let location = path
                    .parent()
                    .unwrap_or(Path::new("/"))
                    .display()
                    .to_string();
                div()
                    .id((
                        if folders {
                            "recent-folder"
                        } else {
                            "recent-file"
                        },
                        index,
                    ))
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .px_2()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|el| el.bg(rgb(style.hover)))
                    .child(
                        if folders {
                            Icons::archive()
                        } else {
                            Icons::file_text()
                        }
                        .size(px(19.))
                        .text_color(rgb(style.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(name))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(rgb(style.muted))
                                    .child(location),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(style.muted))
                            .child(age(entry.opened)),
                    )
                    .on_click(cx.listener(move |browser, _, window, cx| {
                        if folders {
                            browser.dashboard_go(path.clone(), window, cx);
                        } else {
                            browser.close_dashboard(window, cx);
                            browser.open_external(path.clone(), cx);
                        }
                    }))
            }))
            .into_any_element()
    }

    fn volume_row(
        &self,
        index: usize,
        volume: &Volume,
        style: &DesktopStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = volume.mount.clone();
        let used = volume.usage();
        let inode_usage =
            (volume.inodes > 0).then(|| volume.inodes_used as f64 / volume.inodes as f64);
        let summary = if used >= 0.90 {
            style.error
        } else {
            style.accent
        };
        let metadata = [
            volume.device.as_str(),
            volume.filesystem.as_str(),
            if volume.read_only { "Read-only" } else { "" },
        ]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        div()
            .id(("dashboard-volume", index))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .cursor_pointer()
            .border_t_1()
            .border_color(rgb(style.line))
            .hover(|el| el.bg(rgb(style.hover)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(path.display().to_string()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(summary))
                            .child(format!("{} available", capacity(volume.free))),
                    ),
            )
            .child(
                div()
                    .h(px(5.))
                    .w_full()
                    .rounded(px(2.))
                    .bg(rgb(style.line))
                    .overflow_hidden()
                    .child(div().h_full().w(relative(used)).bg(rgb(summary))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(style.muted))
                    .child(div().child(metadata))
                    .child(div().child(format!(
                        "{} used / {} total · {:.0}%",
                        capacity(volume.used),
                        capacity(volume.total),
                        used * 100.
                    )))
                    .when_some(inode_usage, |el, fraction| {
                        el.child(
                            div()
                                .text_color(rgb(if fraction >= 0.90 {
                                    style.error
                                } else {
                                    style.muted
                                }))
                                .child(format!("Inodes {:.0}% used", 100. * fraction)),
                        )
                    }),
            )
            .on_click(cx.listener(move |browser, _, window, cx| {
                browser.dashboard_go(path.clone(), window, cx)
            }))
            .into_any_element()
    }
}

fn heading(title: &'static str) -> impl IntoElement {
    div()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_keeps_real_mounts_and_excludes_virtual_entries() {
        let mut entry = serde_json::json!({
            "mount_point": "/media/Drive", "device_type": "local", "device": "/dev/sda1",
            "type": "ext4", "total": 100, "used": 80, "free": 15, "opts": "ro,nosuid"
        });
        let volume = Volume::from_duf(&entry).unwrap();
        assert_eq!(volume.mount, Path::new("/media/Drive"));
        assert_eq!(volume.free, 15);
        assert!(volume.read_only);
        entry["device_type"] = "special".into();
        assert!(Volume::from_duf(&entry).is_none());
    }
}

pub(crate) mod backend;
pub(crate) mod capture;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, Render, WeakEntity, Window,
    div, prelude::*, px, rgb, uniform_list,
};
use gpuikit::{
    DefaultIcons as Icons,
    a11y::FocusNavigation,
    elements::{button::button, text_field::text_field, textarea::textarea},
    input::{InputState, InputStateEvent, SubmitOn},
};

pub(crate) use self::backend::run_worker;
use self::backend::{Control, Download, Job, Status};
use crate::{browser::Browser, media::TabMedia, theme::DesktopStyle};

pub(crate) struct Downloads {
    pub focus: FocusHandle,
    owner: WeakEntity<Browser>,
    destination: Entity<InputState>,
    links: Entity<InputState>,
    checksum: Entity<InputState>,
    jobs: Vec<Job>,
    queue_error: Option<String>,
    message: Option<(String, bool)>,
    polling: bool,
    checked: bool,
    busy: bool,
}

impl Downloads {
    pub fn new(owner: WeakEntity<Browser>, directory: &Path, cx: &mut Context<Self>) -> Self {
        let destination = cx.new(|cx| {
            let mut input = InputState::new_singleline(cx).submit_on(SubmitOn::CmdEnter);
            input.set_content_silent(directory.to_string_lossy().into_owned(), cx);
            input
        });
        let links = cx.new(|cx| InputState::new_multiline(cx).submit_on(SubmitOn::CmdEnter));
        let checksum = cx.new(|cx| InputState::new_singleline(cx).submit_on(SubmitOn::CmdEnter));
        for input in [&links, &destination, &checksum] {
            cx.subscribe(input, |view, _, event, cx| {
                if matches!(event, InputStateEvent::Submit) {
                    view.submit(cx);
                }
            })
            .detach();
        }
        let owner_for_poll = owner.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(650)).await;
                let Ok(visible) = owner_for_poll.read_with(cx, |browser, _| {
                    !browser.dashboard_open
                        && !browser.lan_open
                        && !browser.activity_open
                        && matches!(browser.tab().media, Some(TabMedia::Downloads(_)))
                }) else {
                    break;
                };
                if visible && this.update(cx, |view, cx| view.refresh(cx)).is_err() {
                    break;
                }
                if this.upgrade().is_none() {
                    break;
                }
            }
        })
        .detach();
        let mut view = Self {
            focus: cx.focus_handle(),
            owner,
            destination,
            links,
            checksum,
            jobs: Vec::new(),
            queue_error: None,
            message: None,
            polling: false,
            checked: false,
            busy: false,
        };
        view.refresh(cx);
        view
    }

    pub fn prepare(&mut self, directory: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.destination.update(cx, |input, cx| {
            input.set_content(directory.to_string_lossy().into_owned(), cx);
        });
        self.links.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.polling || self.busy {
            return;
        }
        self.polling = true;
        let task = cx
            .background_executor()
            .spawn(async move { backend::list() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.polling = false;
                view.checked = true;
                match result {
                    Ok(jobs) => {
                        view.jobs = jobs;
                        view.queue_error = None;
                    }
                    Err(error) => view.queue_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let source = self.links.read(cx).content().to_owned();
        let expected_checksum = self.checksum.read(cx).content().to_owned();
        let downloads = match validate_links(&source, &expected_checksum) {
            Ok(downloads) => downloads,
            Err(error) => {
                self.message = Some((error, true));
                cx.notify();
                return;
            }
        };
        let destination = PathBuf::from(self.destination.read(cx).content());
        if !destination.is_absolute() {
            self.message = Some(("Enter the absolute path of a folder.".into(), true));
            cx.notify();
            return;
        }
        let original: Vec<_> = downloads
            .iter()
            .map(|job| job.sources.join(" | "))
            .collect();
        let count = downloads.len();
        self.busy = true;
        self.message = None;
        let task = cx
            .background_executor()
            .spawn(async move { backend::submit(downloads, destination) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.message = Some(match result {
                    Ok(outcome) => {
                        let rejected = outcome.rejected.len();
                        if view.links.read(cx).content() == source {
                            let remaining = outcome
                                .rejected
                                .iter()
                                .filter_map(|(index, _)| original.get(*index).map(String::as_str))
                                .collect::<Vec<_>>()
                                .join("\n");
                            view.links
                                .update(cx, |input, cx| input.set_content(remaining, cx));
                            if rejected == 0
                                && view.checksum.read(cx).content() == expected_checksum
                            {
                                view.checksum
                                    .update(cx, |input, cx| input.set_content("", cx));
                            }
                        }
                        let status = if let Some((_, error)) = outcome.rejected.first() {
                            format!(
                                "Queued {} of {count}. {error}",
                                count.saturating_sub(rejected)
                            )
                        } else {
                            format!(
                                "Queued {count} {}.",
                                if count == 1 { "download" } else { "downloads" }
                            )
                        };
                        (status, rejected != 0)
                    }
                    Err(error) => (error, true),
                });
                view.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn command(
        &mut self,
        operation: impl FnOnce() -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.message = None;
        let task = cx.background_executor().spawn(async move { operation() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.message = result.err().map(|error| (error, true));
                view.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reveal(&mut self, job: Job, window: &Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let owner = self.owner.clone();
        let task = cx.background_executor().spawn(async move {
            if job.path.is_file() {
                Ok(job.path)
            } else {
                Err("The finished file has been moved or removed.".into())
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.busy = false;
                match result {
                    Ok(path) if path.parent().is_some() => {
                        let _ = owner.update(cx, |browser, cx| {
                            browser.add_tab_at(path.parent().unwrap().to_path_buf(), window, cx);
                            if let Some(name) = path.file_name() {
                                browser.tab_mut().reveal = Some(name.to_owned());
                            }
                        });
                    }
                    Ok(_) => {
                        view.message = Some(("The download has no containing folder.".into(), true))
                    }
                    Err(error) => view.message = Some((error, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn row(
        &self,
        index: usize,
        job: &Job,
        style: &DesktopStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let progress = job
            .total
            .filter(|total| *total > 0)
            .map(|total| (100. * job.done as f32 / total as f32).clamp(0., 100.));
        let size = job
            .total
            .map(|total| format!("{} / {}", units(job.done), units(total)))
            .unwrap_or_else(|| units(job.done));
        let mut description = format!("{}  ·  {size}", job.status.label());
        if self.queue_error.is_some() {
            description.push_str("  ·  Saved status");
        } else if let Some(speed) = job.speed {
            description.push_str(&format!(
                "  ·  {}/s  ·  {} connections",
                units(speed),
                job.connections
            ));
            if let Some(eta) = job.eta {
                description.push_str(&format!("  ·  {}:{:02} left", eta / 60, eta % 60));
            }
        }
        if let Some(issue) = &job.issue {
            description.push_str("  ·  ");
            description.push_str(issue);
        }
        let mut actions = Vec::new();
        match job.status {
            Status::Queued | Status::Resolving | Status::Downloading => {
                actions.push((Control::Pause, "Pause"))
            }
            Status::Paused => actions.push((Control::Resume, "Resume")),
            Status::Failed => actions.push((Control::Retry, "Retry")),
            Status::Unpublished => actions.push((Control::Publish, "Save file")),
            Status::Cancelled | Status::Complete => actions.push((Control::Forget, "Clear")),
            Status::Verifying => {}
        }
        if matches!(
            job.status,
            Status::Queued | Status::Resolving | Status::Downloading | Status::Paused
        ) {
            actions.push((Control::Cancel, "Cancel"));
        }
        let controls_disabled = self.queue_error.is_some() || self.busy;
        div()
            .id(("download-row", index))
            .h(px(69.))
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(rgb(style.line))
            .child(
                Icons::download()
                    .size(px(17.))
                    .text_color(rgb(style.accent)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(job.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(rgb(style.muted))
                            .child(description),
                    )
                    .when_some(progress, |row, progress| {
                        row.child(
                            div()
                                .h(px(3.))
                                .w_full()
                                .rounded_full()
                                .overflow_hidden()
                                .bg(rgb(style.line))
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(progress / 100.))
                                        .bg(rgb(style.accent)),
                                ),
                        )
                    }),
            )
            .children(
                actions
                    .into_iter()
                    .enumerate()
                    .map(|(slot, (action, label))| {
                        let id = job.id;
                        button(
                            (
                                if slot == 0 {
                                    "download-action"
                                } else {
                                    "download-cancel"
                                },
                                index,
                            ),
                            label,
                        )
                        .disabled(controls_disabled)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.command(move || backend::control(id, action), cx);
                        }))
                    }),
            )
            .when(
                job.status == Status::Complete && job.issue.is_none(),
                |row| {
                    let job = job.clone();
                    row.child(
                        button(("reveal-download", index), "Reveal in Files")
                            .disabled(self.busy)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.reveal(job.clone(), window, cx)
                            })),
                    )
                },
            )
            .into_any_element()
    }
}

impl Render for Downloads {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let entity = cx.entity();
        let status = self.queue_error.clone().unwrap_or_else(|| {
            if self.checked {
                "Hydra · Built in".into()
            } else {
                "Starting Hydra…".into()
            }
        });
        let count = self.jobs.len();
        let list_style = style.clone();
        div()
            .id("downloads-tab")
            .track_focus(&self.focus)
            .moves_focus_on_tab()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .max_w(px(1000.))
            .mx_auto()
            .flex()
            .flex_col()
            .px_5()
            .pt_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Downloads"),
                    )
                    .child(
                        div()
                            .text_color(rgb(style.muted))
                            .text_size(px(12.))
                            .child(status),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        textarea(&self.links, cx)
                            .rows(2)
                            .placeholder("Paste download links. Separate mirrors with |"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(
                                text_field(&self.destination, cx).placeholder("Destination folder"),
                            ))
                            .child(
                                button(
                                    "submit-download-links",
                                    if self.busy {
                                        "Working…"
                                    } else {
                                        "Add downloads"
                                    },
                                )
                                .disabled(self.busy)
                                .on_click(cx.listener(|view, _, _, cx| view.submit(cx))),
                            ),
                    )
                    .child(
                        text_field(&self.checksum, cx)
                            .placeholder("Expected SHA-256 (optional, one download)"),
                    ),
            )
            .when_some(self.message.clone(), |el, (message, error)| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(rgb(if error { style.error } else { style.accent }))
                        .child(message),
                )
            })
            .when(count == 0, |el| {
                el.child(
                    div()
                        .border_t_1()
                        .border_color(rgb(style.line))
                        .pt_4()
                        .text_color(rgb(style.muted))
                        .child("No downloads to show."),
                )
            })
            .when(count > 0, |el| {
                el.child(
                    uniform_list("download-queue", count, move |range, _, cx| {
                        entity.update(cx, |view, cx| {
                            range
                                .filter_map(|index| {
                                    view.jobs
                                        .get(index)
                                        .map(|job| view.row(index, job, &list_style, cx))
                                })
                                .collect()
                        })
                    })
                    .flex_1()
                    .w_full()
                    .min_h_0(),
                )
            })
    }
}

pub(crate) fn settings(cx: &mut Context<Browser>) -> AnyElement {
    let style = cx.global::<DesktopStyle>();
    div().flex().flex_col().gap_2()
        .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child("Hydra download engine"))
        .child(div().text_color(rgb(style.muted)).child("Downloads run in the background when Files closes. After a worker or system restart, use Resume to continue interrupted transfers."))
        .into_any_element()
}

fn validate_links(text: &str, checksum: &str) -> Result<Vec<Download>, String> {
    let mut downloads = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.contains('|') {
            let sources: Vec<_> = line.split('|').map(str::trim).map(str::to_owned).collect();
            if sources.len() > 8
                || sources
                    .iter()
                    .any(|source| backend::parse_url(source).is_err())
            {
                return Err("Use up to eight valid URLs separated by | for a mirror group.".into());
            }
            downloads.push(Download {
                sources,
                checksum: None,
                name: None,
                expected_bytes: None,
            });
        } else {
            for link in line.split_whitespace() {
                backend::parse_url(link)?;
                downloads.push(Download {
                    sources: vec![link.into()],
                    checksum: None,
                    name: None,
                    expected_bytes: None,
                });
            }
        }
        if downloads.len() > 50 {
            return Err("Add up to 50 downloads at a time.".into());
        }
    }
    if downloads.is_empty() {
        return Err("Paste a download link first.".into());
    }
    let checksum = checksum.trim();
    if !checksum.is_empty() {
        if downloads.len() != 1
            || checksum.len() != 64
            || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("A SHA-256 value needs 64 hexadecimal digits for one download.".into());
        }
        let mut digest = [0; 32];
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&checksum[i * 2..i * 2 + 2], 16).expect("hex was validated");
        }
        downloads[0].checksum = Some(digest);
    }
    Ok(downloads)
}

fn units(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024. || unit == "TiB" {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.;
    }
    unreachable!()
}

mod backend;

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

use self::backend::{Control, Job, Provider, Queue, installed};
use crate::{browser::Browser, media::TabMedia, theme::DesktopStyle};

pub(crate) struct Downloads {
    pub focus: FocusHandle,
    owner: WeakEntity<Browser>,
    destination: Entity<InputState>,
    links: Entity<InputState>,
    available: [bool; 3],
    provider: Provider,
    queue: Queue,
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
        for input in [&links, &destination] {
            cx.subscribe(input, |view, _, event, cx| {
                if matches!(event, InputStateEvent::Submit) {
                    view.submit(cx);
                }
            })
            .detach();
        }
        let available = Provider::ALL.map(|provider| installed(provider.binary()));
        let provider = Provider::ALL
            .into_iter()
            .zip(available)
            .find_map(|(provider, found)| found.then_some(provider))
            .unwrap_or(Provider::Surge);
        let owner_for_poll = owner.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_secs(2)).await;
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
            available,
            provider,
            queue: Queue::default(),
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
        if self.polling
            || self.busy
            || self.provider == Provider::Ab
            || !self.available[self.provider as usize]
        {
            return;
        }
        let provider = self.provider;
        self.polling = true;
        let task = cx
            .background_executor()
            .spawn(async move { provider.list() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.polling = false;
                if view.provider != provider {
                    view.refresh(cx);
                    return;
                }
                view.checked = true;
                match result {
                    Ok(queue) => {
                        view.queue = queue;
                        view.queue_error = None;
                    }
                    Err(error) => {
                        view.queue.stale = true;
                        view.queue_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_provider(&mut self, provider: Provider, cx: &mut Context<Self>) {
        if self.busy || self.provider == provider {
            return;
        }
        self.provider = provider;
        self.available[provider as usize] = installed(provider.binary());
        self.queue = Queue::default();
        self.checked = false;
        self.queue_error = None;
        self.message = None;
        self.refresh(cx);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.ready() {
            return;
        }
        let provider = self.provider;
        let source = self.links.read(cx).content().to_owned();
        let links = match validate_links(provider, &source) {
            Ok(links) => links,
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
        self.busy = true;
        self.message = None;
        let count = links.len();
        let task = cx.background_executor().spawn(async move {
            if !destination.is_dir() {
                return Err("The destination folder could not be opened.".to_string());
            }
            Ok(provider.submit(&links, &destination))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.message = Some(match result {
                    Ok(outcome) => {
                        let all_accepted = outcome.accepted == count && !outcome.uncertain;
                        if all_accepted && view.links.read(cx).content() == source {
                            view.links.update(cx, |input, cx| input.set_content("", cx));
                        }
                        let mut message = match outcome.error {
                            Some(error) => error,
                            None => format!(
                                "{} of {count} links accepted by {}.",
                                outcome.accepted,
                                provider.label()
                            ),
                        };
                        if outcome.uncertain {
                            message.push_str(" Check the engine’s queue before submitting again.");
                        } else if outcome.accepted > 0 && outcome.accepted < count {
                            message.push_str(" Keep only the unaccepted links before retrying.");
                        }
                        (message, !all_accepted)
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

    fn ready(&self) -> bool {
        self.available[self.provider as usize]
            && (self.provider == Provider::Ab
                || self.checked && !self.queue.stale && self.queue_error.is_none())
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
        let provider = self.provider;
        let owner = self.owner.clone();
        let task = cx
            .background_executor()
            .spawn(async move { provider.completed_path(job) });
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
        let provider = self.provider;
        let progress = job
            .total
            .filter(|total| *total > 0)
            .map(|total| (100. * job.done as f32 / total as f32).clamp(0., 100.));
        let size = job
            .total
            .map(|total| format!("{} / {}", units(job.done), units(total)))
            .unwrap_or_else(|| units(job.done));
        let status = if job.complete() {
            "Complete"
        } else {
            &job.status
        };
        let description = if self.queue.stale {
            format!("{status}  ·  {size}  ·  Saved status")
        } else if let Some(speed) = job.speed {
            format!("{status}  ·  {size}  ·  {}/s", units(speed))
        } else {
            format!("{status}  ·  {size}")
        };
        let control = if job.can_pause() {
            Some((Control::Pause, "Pause"))
        } else if job.can_resume() {
            Some((Control::Resume, "Resume"))
        } else {
            None
        };
        let controls_disabled = self.queue.stale || self.queue_error.is_some() || self.busy;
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
            .when_some(control, |row, (action, label)| {
                let id = job.id.clone();
                row.child(
                    button(("control-download", index), label)
                        .disabled(controls_disabled)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let id = id.clone();
                            view.command(move || provider.control(&id, action), cx);
                        })),
                )
            })
            .when(
                job.complete() && (provider == Provider::Surge || job.path.is_some()),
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
        let provider = self.provider;
        let installed = self.available[provider as usize];
        let status = match (provider, installed, self.queue_error.as_deref()) {
            (_, false, _) => format!("Install {} to use this provider.", provider.label()),
            (Provider::Ab, _, _) => "Manage handed-off downloads in AB Download Manager.".into(),
            (_, _, Some(error)) => error.into(),
            (Provider::Surge, _, _) if self.queue.stale => {
                "Surge is offline. Enabling its service opens an authenticated network listener."
                    .into()
            }
            (_, _, _) if !self.checked => "Connecting…".into(),
            _ => "Connected".into(),
        };
        let count = self.queue.jobs.len();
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
                    .child(div().flex().flex_wrap().gap_1().children(Provider::ALL.map(
                        |choice| {
                            let label = choice.label();
                            div()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(if provider == choice {
                                    style.accent
                                } else {
                                    style.surface
                                }))
                                .child(
                                    button(("download-provider", choice as usize), label)
                                        .disabled(self.busy)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.select_provider(choice, cx)
                                        })),
                                )
                        },
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_color(rgb(style.muted))
                            .text_size(px(12.))
                            .child(status),
                    )
                    .when(
                        provider == Provider::Surge
                            && installed
                            && (self.queue.stale || self.queue_error.is_some()),
                        |bar| {
                            bar.child(
                                button("enable-surge", "Enable Surge service")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.command(backend::enable_surge, cx)
                                    })),
                            )
                        },
                    )
                    .when(provider == Provider::Ab && installed, |bar| {
                        bar.child(
                            button("open-ab", "Open AB Download Manager")
                                .disabled(self.busy)
                                .on_click(
                                    cx.listener(|view, _, _, cx| {
                                        view.command(backend::open_ab, cx)
                                    }),
                                ),
                        )
                    }),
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
                            .placeholder("Paste one download link per line"),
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
                                .disabled(!self.ready() || self.busy)
                                .on_click(cx.listener(|view, _, _, cx| view.submit(cx))),
                            ),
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
            .when(provider != Provider::Ab && count == 0, |el| {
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
                                    view.queue
                                        .jobs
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
    div().flex().flex_col().gap_3()
        .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child("Download engines"))
        .children([
            (Provider::Surge, "Install surge. Use its existing queue and manage transfers in Files."),
            (Provider::Aria2, "Install aria2 and curl. Connect to a local JSON-RPC service on port 6800. Set FILES_ARIA2_RPC_SECRET in the Files environment. FILES_ARIA2_RPC_PORT overrides the port."),
            (Provider::Ab, "On Omarchy, install ab-download-manager-bin. Manage handed-off downloads in its own window."),
        ].map(|(provider, description)| {
            div().flex().flex_col().gap_1().py_2().border_b_1().border_color(rgb(style.line))
                .child(div().flex().justify_between().gap_3()
                    .child(provider.label())
                    .child(div().text_color(rgb(style.muted)).child(if installed(provider.binary()) { "Installed" } else { "Optional · not installed" })))
                .child(div().text_size(px(12.)).text_color(rgb(style.muted)).child(description))
        }))
        .into_any_element()
}

fn validate_links(provider: Provider, text: &str) -> Result<Vec<String>, String> {
    let mut links = Vec::new();
    for (index, link) in text.split_whitespace().enumerate() {
        if index >= 50 {
            return Err("Add up to 50 links at a time.".into());
        }
        let parsed = url::Url::parse(link)
            .ok()
            .filter(|url| provider.supports(url));
        if link.len() > 8192 || parsed.is_none() {
            return Err(format!(
                "Link {} is invalid or unsupported by {}.",
                index + 1,
                provider.label()
            ));
        }
        links.push(link.to_owned());
    }
    if links.is_empty() {
        return Err("Paste a download link first.".into());
    }
    Ok(links)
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

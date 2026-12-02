use std::{collections::HashSet, ffi::OsString, path::PathBuf};

use file_engine::TransferMode;
use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px, rgb};
use gpuikit::elements::button::button;

use super::{browser::Browser, theme::DesktopStyle};

#[derive(Clone)]
pub(crate) struct Activity {
    pub id: usize,
    pub label: String,
    pub destination: PathBuf,
    pub message: String,
    pub outputs: HashSet<OsString>,
    pub retry: Vec<PathBuf>,
    pub mode: TransferMode,
}

impl Browser {
    pub(crate) fn focus_job_origin(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.activity_open {
            self.activity_focus.focus(window, cx);
        } else if self.dashboard_open {
            self.dashboard_focus.focus(window, cx);
        } else if self.lan_open {
            self.lan_focus.focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
    }

    pub(crate) fn complete_activity(
        &mut self,
        id: usize,
        message: String,
        outputs: HashSet<OsString>,
        retry: Vec<PathBuf>,
        mode: TransferMode,
    ) {
        if let Some(job) = self.file_jobs.remove(&id) {
            if let Some(marker) = job.marker {
                marker.finish();
            }
            self.activity.insert(
                0,
                Activity {
                    id,
                    label: job.label,
                    destination: job.destination,
                    message,
                    outputs,
                    retry,
                    mode,
                },
            );
            self.activity.truncate(24);
        }
    }

    pub(crate) fn open_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_lan_settings(cx);
        self.dashboard_open = false;
        self.activity_open = true;
        self.field = None;
        self.menu = None;
        self.activity_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn show_outputs(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.activity.iter().find(|entry| entry.id == id) else {
            return;
        };
        let path = entry.destination.clone();
        let names = entry.outputs.clone();
        self.add_tab_at(path, window, cx);
        self.tab_mut().reveal_many = Some(names);
    }

    pub(crate) fn cancel_activity(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(job) = self.file_jobs.get_mut(&id)
            && let Some(cancel) = &job.cancel
        {
            cancel.request();
            job.cancelling = true;
            cx.notify();
        }
    }

    pub(crate) fn retry_activity(&mut self, id: usize, keep_both: bool, cx: &mut Context<Self>) {
        if let Some(entry) = self.activity.iter().find(|entry| entry.id == id) {
            self.transfer_files(
                entry.retry.clone(),
                entry.destination.clone(),
                if keep_both {
                    TransferMode::CopyKeepBoth
                } else {
                    entry.mode
                },
                cx,
            );
        }
    }

    pub(crate) fn activity_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let card = || {
            div()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(px(6.))
                .bg(rgb(style.rail))
        };
        div()
            .id("activity-panel")
            .track_focus(&self.activity_focus)
            .key_context("ActivityPanel")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_6()
            .child(
                div()
                    .w_full()
                    .max_w(px(760.))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(23.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Activity"),
                            )
                            .child(button("close-activity", "Back to files").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.activity_open = false;
                                    this.focus.focus(window, cx);
                                    cx.notify();
                                }),
                            )),
                    )
                    .when(
                        self.activity.is_empty() && self.file_jobs.is_empty() && self.interrupted.is_empty(),
                        |el| {
                            el.child(
                                div()
                                    .text_color(rgb(style.muted))
                                    .child("No file operations yet."),
                            )
                        },
                    )
                    .children(self.interrupted.iter().enumerate().map(|(index, job)| {
                        card()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Interrupted · {}", job.label)))
                            .child(div().text_color(rgb(style.muted)).child(job.destination.display().to_string()))
                            .child("Inspect the destination for files already written before restarting.")
                            .child(div().flex().flex_wrap().gap_2()
                                .child(button(("review-interrupted", index), "Review destination").on_click(
                                    cx.listener(move |this, _, window, cx| this.review_interrupted(index, window, cx))))
                                .when(job.restart.is_some(), |el| el.child(
                                    button(("restart-interrupted", index), "Restart without overwriting").on_click(
                                        cx.listener(move |this, _, _, cx| this.restart_interrupted(index, cx)))))
                                .child(button(("dismiss-interrupted", index), "Dismiss").on_click(
                                    cx.listener(move |this, _, _, cx| this.dismiss_interrupted(index, cx)))))
                    }))
                    .children(self.file_jobs.iter().rev().map(|(&id, job)| {
                        card()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(job.label.clone()),
                            )
                            .child(
                                div()
                                    .text_color(rgb(style.muted))
                                    .child(job.destination.display().to_string()),
                            )
                            .child(match job.total {
                                Some(total) => format!(
                                    "{}/{} items processed · {} transferred",
                                    job.completed,
                                    total,
                                    super::view::byte_size(job.bytes)
                                ),
                                None => "Processing…".into(),
                            })
                            .when(job.cancel.is_some() && !job.cancelling, |el| {
                                el.child(div().child(
                                    button(("cancel-job", id), "Cancel").on_click(cx.listener(
                                        move |this, _, _, cx| this.cancel_activity(id, cx),
                                    )),
                                ))
                            })
                            .when(job.cancelling, |el| el.child("Cancelling…"))
                    }))
                    .children(self.activity.iter().map(|entry| {
                        let index = entry.id;
                        card()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.label.clone()),
                            )
                            .child(
                                div()
                                    .text_color(rgb(style.muted))
                                    .child(entry.destination.display().to_string()),
                            )
                            .child(entry.message.clone())
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .when(!entry.outputs.is_empty(), |el| {
                                        el.child(
                                            button(("show-outputs", index), "Select outputs")
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.show_outputs(index, window, cx)
                                                    },
                                                )),
                                        )
                                    })
                                    .when(!entry.retry.is_empty(), |el| {
                                        el.child(
                                            button(
                                                ("retry-activity", index),
                                                format!("Retry {} failed", entry.retry.len()),
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.retry_activity(index, false, cx)
                                                }),
                                            ),
                                        )
                                    }),
                            )
                    })),
            )
    }
}

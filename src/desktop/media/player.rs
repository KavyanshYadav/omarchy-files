use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
};

use gpui::{
    Bounds, Context, FontWeight, MouseButton, ObjectFit, Pixels, Render, RenderImage, canvas, div,
    img, prelude::*, px, relative, rgb,
};
use gpuikit::elements::button::button;

use super::mpv;
use crate::theme::DesktopStyle;

pub(super) enum Command {
    Wake,
    Toggle,
    Mute,
    Seek(f64, bool),
    Limit(i32),
}

pub(super) struct Update {
    pub frame: Option<Arc<RenderImage>>,
    pub error: Option<String>,
    pub paused: bool,
    pub muted: bool,
    pub time: f64,
    pub duration: f64,
}

impl Default for Update {
    fn default() -> Self {
        Self {
            frame: None,
            error: None,
            paused: true,
            muted: false,
            time: 0.,
            duration: 0.,
        }
    }
}

pub(crate) struct Player {
    commands: SyncSender<Command>,
    stopped: Arc<AtomicBool>,
    state: Update,
    compact: bool,
}

impl Player {
    pub(crate) fn new(path: PathBuf, compact: bool, cx: &mut Context<Self>) -> Self {
        let (commands, queue) = mpsc::sync_channel(32);
        let (notify, changes) = async_channel::bounded(1);
        let output = Arc::new(Mutex::new(Update::default()));
        let stopped = Arc::new(AtomicBool::new(false));
        let (work_output, work_stopped, wake) = (output.clone(), stopped.clone(), commands.clone());
        thread::spawn(move || {
            if let Err(error) = mpv::run(&path, queue, wake, &work_stopped, &work_output, &notify) {
                if let Ok(mut state) = work_output.lock() {
                    state.error = Some(error);
                }
                let _ = notify.try_send(());
            }
        });
        cx.spawn(async move |this, cx| {
            while changes.recv().await.is_ok() {
                let next = output
                    .lock()
                    .map(|mut state| Update {
                        frame: state.frame.take(),
                        error: state.error.take(),
                        paused: state.paused,
                        muted: state.muted,
                        time: state.time,
                        duration: state.duration,
                    })
                    .unwrap_or_default();
                if this
                    .update(cx, |player, cx| {
                        if let Some(frame) = next.frame {
                            if let Some(previous) = player.state.frame.replace(frame) {
                                cx.drop_image(previous, None);
                            }
                        }
                        if next.error.is_some() {
                            player.state.error = next.error;
                        }
                        player.state.paused = next.paused;
                        player.state.muted = next.muted;
                        player.state.time = next.time;
                        player.state.duration = next.duration;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.on_release(|player, cx| {
            if let Some(frame) = player.take_frame() {
                cx.drop_image(frame, None);
            }
        })
        .detach();
        if !compact {
            let _ = commands.try_send(Command::Limit(1280));
        }
        Self {
            commands,
            stopped,
            state: Update::default(),
            compact,
        }
    }

    pub(crate) fn take_frame(&mut self) -> Option<Arc<RenderImage>> {
        self.state.frame.take()
    }

    pub(crate) fn set_compact(&mut self, compact: bool, cx: &mut Context<Self>) {
        if compact != self.compact {
            self.compact = compact;
            self.send(Command::Limit(if compact { 640 } else { 1280 }));
            cx.notify();
        }
    }

    pub(crate) fn is_compact(&self) -> bool {
        self.compact
    }

    pub(crate) fn toggle(&self) {
        self.send(Command::Toggle);
    }

    pub(crate) fn seek_by(&self, seconds: f64) {
        self.send(Command::Seek(seconds, false));
    }

    fn send(&self, command: Command) {
        let _ = self.commands.try_send(command);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.send(Command::Wake);
    }
}

impl Render for Player {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let track = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let measured = track.clone();
        let total = self.state.duration.max(0.);
        let fraction = if total > 0. {
            (self.state.time / total).clamp(0., 1.) as f32
        } else {
            0.
        };
        let ready = self.state.frame.is_some() && self.state.error.is_none();
        let stage = div()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(rgb(0x101114))
            .when(self.compact, |el| {
                el.h(px(152.)).flex_none().rounded(px(5.))
            })
            .when(!self.compact, |el| el.flex_1().min_h_0().min_w_0())
            .when_some(self.state.frame.clone(), |el, frame| {
                el.child(img(frame).size_full().object_fit(ObjectFit::Contain))
            })
            .when(!ready && self.state.frame.is_none(), |el| {
                el.child(
                    div().px_3().text_color(rgb(0xc5c9cf)).child(
                        self.state
                            .error
                            .clone()
                            .unwrap_or_else(|| "Loading video…".into()),
                    ),
                )
            });
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .when(!self.compact, |el| el.flex_1())
            .child(stage)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .bg(rgb(style.rail))
                    .when(total > 0., |el| {
                        el.child(
                            div()
                                .id("video-seek-track")
                                .h(px(15.))
                                .relative()
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        move |player, event: &gpui::MouseDownEvent, _, _| {
                                            if let Some(bounds) = track.get() {
                                                let relative =
                                                    f32::from(event.position.x - bounds.origin.x)
                                                        / f32::from(bounds.size.width).max(1.);
                                                player.send(Command::Seek(
                                                    f64::from(relative.clamp(0., 1.)) * total,
                                                    true,
                                                ));
                                            }
                                        },
                                    ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(4.))
                                        .rounded_full()
                                        .overflow_hidden()
                                        .bg(rgb(style.line))
                                        .child(
                                            div()
                                                .w(relative(fraction))
                                                .h_full()
                                                .bg(rgb(style.accent)),
                                        ),
                                )
                                .child(
                                    canvas(
                                        move |bounds, _, _| measured.set(Some(bounds)),
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .size_full(),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                button(
                                    "media-play-pause",
                                    if self.state.paused { "Play" } else { "Pause" },
                                )
                                .disabled(!ready)
                                .on_click(cx.listener(|player, _, _, _| player.toggle())),
                            )
                            .child(
                                button(
                                    "media-mute",
                                    if self.state.muted { "Unmute" } else { "Mute" },
                                )
                                .disabled(!ready)
                                .on_click(
                                    cx.listener(|player, _, _, _| player.send(Command::Mute)),
                                ),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .font_family(style.mono.clone())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_xs()
                                    .text_color(rgb(style.muted))
                                    .child(format!(
                                        "{} / {}",
                                        time_label(self.state.time),
                                        time_label(total)
                                    )),
                            ),
                    ),
            )
    }
}

fn time_label(seconds: f64) -> String {
    let total = seconds.max(0.) as u64;
    if total >= 3600 {
        format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
    } else {
        format!("{}:{:02}", total / 60, total % 60)
    }
}

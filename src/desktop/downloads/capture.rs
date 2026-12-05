use std::{
    env,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    process::{self, Command, Stdio},
    thread,
    time::Duration,
};

use gpui::{
    App, Application, Bounds, Context, Entity, Focusable, FontWeight, PathPromptOptions, Window,
    WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpuikit::{
    a11y::FocusNavigation,
    elements::{button::button, text_field::text_field},
    input::{InputState, InputStateEvent, SubmitOn},
    theme::ControlSize,
    traits::control_sized::ControlSized,
};
use serde::{Deserialize, Serialize};

use crate::{
    preferences::Preferences,
    theme::{self, DesktopStyle},
};

#[derive(Serialize, Deserialize)]
pub(crate) struct Prompt {
    pub source: String,
    pub bytes: u64,
    pub name: String,
    pub directory: PathBuf,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Destination {
    pub name: String,
    pub directory: PathBuf,
}

const WIDTH: u32 = 490;
const HEIGHT: u32 = 300;

pub(crate) fn run() -> io::Result<()> {
    let mut request = String::new();
    io::stdin().lock().take(32 * 1024).read_line(&mut request)?;
    let prompt: Prompt = serde_json::from_str(&request)?;
    let prefs = Preferences::load();
    let (disconnect, disconnected) = async_channel::bounded(1);
    thread::spawn(move || {
        // Only the native host holds the writing end after sending the prompt.
        let _ = io::stdin().read(&mut [0]);
        let _ = disconnect.try_send(());
    });

    Application::with_platform(gpui_platform::current_platform(false))
        .with_assets(gpuikit::assets())
        .run(move |cx: &mut App| {
            gpuikit::init(cx);
            cx.intercept_keystrokes(|event, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.quit();
                }
            })
            .detach();
            theme::start(cx, prefs.theme_mode, prefs.system_icons);
            let bounds = Bounds::centered(None, size(px(WIDTH as f32), px(HEIGHT as f32)), cx);
            if cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        window_min_size: Some(size(px(390.), px(280.))),
                        kind: WindowKind::Dialog,
                        is_minimizable: false,
                        app_id: Some("dev.filemanager.Files".into()),
                        ..Default::default()
                    },
                    |window, cx| {
                        window.set_window_title("Download with Files");
                        cx.new(|cx| CaptureDialog::new(prompt, window, cx))
                    },
                )
                .is_err()
            {
                cx.quit();
                return;
            }
            cx.activate(true);
            float_on_hyprland();
            cx.spawn(async move |cx| {
                let mut timer =
                    std::pin::pin!(cx.background_executor().timer(Duration::from_secs(90)));
                let mut disconnected = std::pin::pin!(disconnected.recv());
                std::future::poll_fn(|cx| {
                    use std::{future::Future, task::Poll};
                    if timer.as_mut().poll(cx).is_ready()
                        || disconnected.as_mut().poll(cx).is_ready()
                    {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}

fn float_on_hyprland() {
    if env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return;
    }
    // A standalone xdg-dialog is still tiled on Hyprland. Float only this
    // process's window, once it maps, without installing a window rule.
    let pid = process::id();
    let script = format!(
        r#"for _, window in ipairs(hl.get_windows()) do
            if window.pid == {pid} then
                hl.dispatch(hl.dsp.window.float({{action = "on", window = window}}))
                hl.dispatch(hl.dsp.window.resize({{x = {WIDTH}, y = {HEIGHT}, window = window}}))
                hl.dispatch(hl.dsp.window.center({{window = window}}))
                return
            end
        end
        error("Download dialog has not mapped")"#
    );
    thread::spawn(move || {
        for _ in 0..12 {
            let result = Command::new("hyprctl")
                .args(["eval", &script])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if result.is_err() || result.is_ok_and(|status| status.success()) {
                break;
            }
            thread::sleep(Duration::from_millis(40));
        }
    });
}

struct CaptureDialog {
    summary: String,
    name: Entity<InputState>,
    directory: Entity<InputState>,
    error: Option<String>,
}

impl CaptureDialog {
    fn new(prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = field(prompt.name, cx);
        let directory = field(prompt.directory.to_string_lossy().into_owned(), cx);
        for field in [&name, &directory] {
            cx.subscribe(field, |dialog, _, event, cx| {
                if matches!(event, InputStateEvent::Submit) {
                    dialog.submit(cx);
                }
            })
            .detach();
        }
        name.read(cx).focus_handle(cx).focus(window, cx);
        Self {
            summary: format!("{} · {}", super::units(prompt.bytes), prompt.source),
            name,
            directory,
            error: None,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).content().trim().to_owned();
        let directory = PathBuf::from(self.directory.read(cx).content());
        if name.is_empty() || super::backend::sanitize_name(&name) != name {
            self.error = Some("Enter a valid file name of up to 200 bytes.".into());
            cx.notify();
            return;
        }
        if !directory.is_absolute() || !directory.is_dir() {
            self.error = Some("Choose an existing destination folder.".into());
            cx.notify();
            return;
        }
        let mut output = io::stdout().lock();
        let _ = serde_json::to_writer(&mut output, &Destination { name, directory });
        let _ = output.flush();
        cx.quit();
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose download folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |dialog, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            dialog.directory.update(cx, |field, cx| {
                                field.set_content(path.to_string_lossy().into_owned(), cx);
                            });
                            dialog.error = None;
                        }
                    }
                    Ok(Ok(None)) => return,
                    _ => {
                        dialog.error =
                            Some("Folder picker unavailable. Enter a folder path.".into())
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn field(value: String, cx: &mut Context<CaptureDialog>) -> Entity<InputState> {
    cx.new(|cx| {
        let mut field = InputState::new_singleline(cx).submit_on(SubmitOn::Enter);
        field.set_content_silent(value, cx);
        field
    })
}

impl Render for CaptureDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        div()
            .id("browser-download-dialog")
            .size_full()
            .occlude()
            .bg(rgb(style.surface))
            .text_color(rgb(style.ink))
            .font_family(style.font)
            .px_5()
            .py_4()
            .flex()
            .flex_col()
            .gap_3()
            .moves_focus_on_tab()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Save download"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(style.muted))
                            .truncate()
                            .child(self.summary.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("File name")
                    .child(text_field(&self.name, cx).control_size(ControlSize::Large)),
            )
            .child(
                div().flex().flex_col().gap_1().child("Save to").child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().min_w_0().flex_1().child(
                            text_field(&self.directory, cx).control_size(ControlSize::Large),
                        ))
                        .child(
                            button("browse", "Browse…")
                                .control_size(ControlSize::Large)
                                .on_click(cx.listener(|view, _, _, cx| view.browse(cx))),
                        ),
                ),
            )
            .child(
                div()
                    .min_h(px(17.))
                    .text_xs()
                    .text_color(rgb(style.error))
                    .when_some(self.error.clone(), |row, error| row.child(error)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("use-browser", "Use browser")
                            .control_size(ControlSize::Large)
                            .on_click(|_, _, cx| cx.quit()),
                    )
                    .child(
                        button("start-download", "Start download")
                            .control_size(ControlSize::Large)
                            .on_click(cx.listener(|view, _, _, cx| view.submit(cx))),
                    ),
            )
    }
}

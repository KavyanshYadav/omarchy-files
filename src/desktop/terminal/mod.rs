mod replies;
mod screen;
mod sync;

use std::{
    env,
    io::{Read, Write},
    num::NonZeroU16,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender},
    },
    thread,
    time::Duration,
};

use gpui::{ClipboardItem, Context, FocusHandle, Focusable, KeyDownEvent, Window};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use sync::Sync as DirectorySync;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    Bottom,
    Right,
}

pub(crate) struct Terminal {
    pub focus: FocusHandle,
    screen: Arc<Mutex<vt100::Parser<replies::Replies>>>,
    writes: SyncSender<Vec<u8>>,
    master: Option<Box<dyn MasterPty + Send>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    dimensions: (u16, u16),
    sync: Option<DirectorySync>,
    linked: bool,
    pub cwd: PathBuf,
    pub ended: bool,
    pub error: Option<String>,
    drop_notice: Option<&'static str>,
}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Terminal {
    pub fn new(
        directory: PathBuf,
        linked: bool,
        tab: usize,
        browser: gpui::WeakEntity<super::browser::Browser>,
        cx: &mut Context<Self>,
    ) -> Result<Self, String> {
        let shell = env::var_os("SHELL")
            .filter(|shell| !shell.is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        let bash = Path::new(&shell)
            .file_name()
            .is_some_and(|name| name == "bash");
        let mut command = CommandBuilder::new(shell);
        command.cwd(&directory);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        let sync = if linked && bash {
            Some(
                DirectorySync::configure(&mut command, &directory)
                    .map_err(|error| error.to_string())?,
            )
        } else {
            command.arg("-i");
            None
        };
        Self::spawn(directory, command, sync, linked.then_some(tab), browser, cx)
    }

    pub(crate) fn editor(
        directory: PathBuf,
        mut command: CommandBuilder,
        browser: gpui::WeakEntity<super::browser::Browser>,
        cx: &mut Context<Self>,
    ) -> Result<Self, String> {
        command.cwd(&directory);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        Self::spawn(directory, command, None, None, browser, cx)
    }

    fn spawn(
        directory: PathBuf,
        command: CommandBuilder,
        sync: Option<DirectorySync>,
        synced_tab: Option<usize>,
        browser: gpui::WeakEntity<super::browser::Browser>,
        cx: &mut Context<Self>,
    ) -> Result<Self, String> {
        let dimensions = (24, 80);
        let pty = native_pty_system()
            .openpty(PtySize {
                rows: dimensions.0,
                cols: dimensions.1,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| error.to_string())?;
        let mut reader = pty
            .master
            .try_clone_reader()
            .map_err(|error| error.to_string())?;
        let mut writer = pty
            .master
            .take_writer()
            .map_err(|error| error.to_string())?;
        let child = pty
            .slave
            .spawn_command(command)
            .map_err(|error| error.to_string())?;
        drop(pty.slave);
        let (writes, write_jobs) = mpsc::sync_channel::<Vec<u8>>(128);
        let theme = cx.global::<crate::theme::DesktopStyle>();
        let screen = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(
            NonZeroU16::new(dimensions.0).unwrap(),
            NonZeroU16::new(dimensions.1).unwrap(),
            3000,
            replies::Replies::new(writes.clone(), theme.ink, theme.surface),
        )));
        thread::spawn(move || {
            for data in write_jobs {
                if writer.write_all(&data).is_err() {
                    break;
                }
            }
        });
        let (signal, changes) = async_channel::bounded(1);
        let buffer_screen = screen.clone();
        thread::spawn(move || {
            let mut buffer = [0; 16 * 1024];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        if let Ok(mut screen) = buffer_screen.lock() {
                            screen.process(&buffer[..count]);
                        }
                        let _ = signal.try_send(());
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        });
        let owner = browser.clone();
        cx.spawn(async move |this, cx| {
            while changes.recv().await.is_ok() {
                // Coalesce bursts of output into one repaint per frame.
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                while changes.try_recv().is_ok() {}
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |terminal, cx| {
                terminal.ended = true;
                if let Some(child) = &mut terminal.child {
                    let _ = child.try_wait();
                }
                cx.notify();
            });
            let _ = owner.update(cx, |_, cx| cx.notify());
        })
        .detach();
        if let Some(tab) = synced_tab {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let Ok((ended, directory)) =
                        this.update(cx, |terminal, cx| (terminal.ended, terminal.poll_sync(cx)))
                    else {
                        break;
                    };
                    if let Some(path) = directory {
                        let _ = browser
                            .update(cx, |browser, cx| browser.follow_terminal(tab, path, cx));
                    }
                    if ended {
                        break;
                    }
                }
            })
            .detach();
        }
        Ok(Self {
            focus: cx.focus_handle(),
            screen,
            writes,
            master: Some(pty.master),
            child: Some(child),
            dimensions,
            sync,
            linked: synced_tab.is_some(),
            cwd: directory,
            ended: false,
            error: None,
            drop_notice: None,
        })
    }

    pub fn failed(cwd: PathBuf, error: String, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            screen: Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(
                NonZeroU16::new(24).unwrap(),
                NonZeroU16::new(80).unwrap(),
                0,
                replies::Replies::default(),
            ))),
            writes: mpsc::sync_channel(1).0,
            master: None,
            child: None,
            dimensions: (24, 80),
            sync: None,
            linked: false,
            cwd,
            ended: true,
            error: Some(error),
            drop_notice: None,
        }
    }

    pub fn status(&self) -> Option<&str> {
        if let Some(error) = &self.error {
            return Some(error);
        }
        if self.ended {
            return Some("Shell exited");
        }
        if let Some(message) = self.drop_notice {
            return Some(message);
        }
        if self.linked && self.sync.is_none() {
            return Some("This shell reports its directory. Two-way sync requires Bash.");
        }
        if self.sync.as_ref().is_some_and(DirectorySync::pending) {
            return Some("Waiting for the shell prompt to change directory");
        }
        None
    }

    fn poll_sync(&mut self, cx: &mut Context<Self>) -> Option<PathBuf> {
        let shell = self.child.as_ref()?.process_id()?;
        if let Some(sync) = &mut self.sync {
            let pending = sync.pending();
            let directory = sync.poll();
            if directory.is_some() || pending != sync.pending() {
                cx.notify();
            }
            if sync.pending()
                && sync.clean
                && !sync.wake_sent
                && self
                    .master
                    .as_ref()
                    .and_then(|pty| pty.process_group_leader())
                    == Some(shell as i32)
                && self.writes.try_send(sync::WAKE.to_vec()).is_ok()
            {
                sync.wake_sent = true;
            }
            if let Some(path) = directory.clone() {
                self.cwd = path;
            }
            return directory.and_then(|_| std::fs::read_link(format!("/proc/{shell}/cwd")).ok());
        }
        let path = std::fs::read_link(format!("/proc/{shell}/cwd")).ok()?;
        if path != self.cwd && path.is_dir() {
            self.cwd = path.clone();
            cx.notify();
            return Some(path);
        }
        None
    }

    pub fn request_directory(&mut self, directory: PathBuf, cx: &mut Context<Self>) {
        if let Some(sync) = &mut self.sync {
            if let Err(error) = sync.request(directory) {
                self.error = Some(error.to_string());
            }
            cx.notify();
        }
    }

    fn resize(&mut self, rows: u16, cols: u16, cx: &mut Context<Self>) {
        if self.dimensions == (rows, cols) {
            return;
        }
        if let Ok(mut parser) = self.screen.lock() {
            parser.set_size(
                NonZeroU16::new(rows).unwrap(),
                NonZeroU16::new(cols).unwrap(),
            );
        }
        if let Some(master) = &self.master {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
        self.dimensions = (rows, cols);
        cx.notify();
    }

    pub(crate) fn paste_paths(
        &mut self,
        paths: &[PathBuf],
        absolute: bool,
        cx: &mut Context<Self>,
    ) {
        if self.ended {
            return;
        }
        let cwd = self
            .child
            .as_ref()
            .and_then(|child| child.process_id())
            .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok());
        let Some(text) =
            crate::selection::shell_paths(cwd.as_deref().unwrap_or(&self.cwd), paths, absolute)
        else {
            self.drop_notice = Some("A dropped path contains a terminal control character.");
            cx.notify();
            return;
        };
        self.drop_notice = None;
        let bracketed = self
            .screen
            .lock()
            .is_ok_and(|parser| parser.screen().bracketed_paste());
        let text = if bracketed {
            [b"\x1b[200~".as_slice(), &text, b"\x1b[201~"].concat()
        } else {
            text
        };
        self.send(text, cx);
    }

    fn send(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(sync) = &mut self.sync {
            sync.note_input();
        }
        if self.writes.try_send(bytes).is_ok() {
            if let Ok(mut screen) = self.screen.lock() {
                screen.screen_mut().set_scrollback(0);
            }
            cx.notify();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if mods.control && !mods.alt && !mods.platform && key.key == "tab" {
            return;
        }
        let (application_cursor, bracketed) = self
            .screen
            .lock()
            .ok()
            .map(|screen| {
                (
                    screen.screen().application_cursor(),
                    screen.screen().bracketed_paste(),
                )
            })
            .unwrap_or_default();
        if mods.control && mods.shift && key.key == "v" {
            if let Some(text) = cx
                .read_from_clipboard()
                .and_then(|contents| contents.text())
            {
                let text = text.replace('\x1b', "");
                let data = if bracketed {
                    format!("\x1b[200~{text}\x1b[201~")
                } else {
                    text
                };
                self.send(data.into_bytes(), cx);
            }
            cx.stop_propagation();
            return;
        }
        if mods.control && mods.shift && key.key == "c" {
            if let Ok(screen) = self.screen.lock() {
                cx.write_to_clipboard(ClipboardItem::new_string(screen.screen().contents()));
            }
            cx.stop_propagation();
            return;
        }
        let cursor = if application_cursor { "\x1bO" } else { "\x1b[" };
        let data = match key.key.as_str() {
            "enter" => "\r".into(),
            "backspace" => "\x7f".into(),
            "escape" => "\x1b".into(),
            "tab" if mods.shift => "\x1b[Z".into(),
            "tab" => "\t".into(),
            "up" if mods.alt => "\x1b[1;3A".into(),
            "left" if mods.alt => "\x1b[1;3D".into(),
            "right" if mods.alt => "\x1b[1;3C".into(),
            "up" => format!("{cursor}A"),
            "down" => format!("{cursor}B"),
            "right" => format!("{cursor}C"),
            "left" => format!("{cursor}D"),
            "home" => format!("{cursor}H"),
            "end" => format!("{cursor}F"),
            "insert" => "\x1b[2~".into(),
            "delete" => "\x1b[3~".into(),
            "pageup" => "\x1b[5~".into(),
            "pagedown" => "\x1b[6~".into(),
            "f2" => "\x1bOQ".into(),
            "f3" => "\x1bOR".into(),
            "f4" => "\x1bOS".into(),
            "f5" => "\x1b[15~".into(),
            "f6" => "\x1b[17~".into(),
            "f7" => "\x1b[18~".into(),
            "f8" => "\x1b[19~".into(),
            "f9" => "\x1b[20~".into(),
            "f10" => "\x1b[21~".into(),
            "f11" => "\x1b[23~".into(),
            "f12" => "\x1b[24~".into(),
            "2" if mods.control => "\0".into(),
            "6" if mods.control => "\x1e".into(),
            "-" if mods.control => "\x1f".into(),
            key if mods.control && key.len() == 1 => match key.as_bytes()[0] {
                value @ b'a'..=b'z' => String::from(char::from(value - b'a' + 1)),
                b' ' | b'@' => "\0".into(),
                b'[' => "\x1b".into(),
                b'\\' => "\x1c".into(),
                b']' => "\x1d".into(),
                _ => return,
            },
            _ if !mods.platform => {
                let Some(text) = key
                    .key_char
                    .clone()
                    .or_else(|| (key.key.chars().count() == 1).then(|| key.key.clone()))
                else {
                    return;
                };
                text
            }
            _ => return,
        };
        let mut bytes = data.into_bytes();
        if mods.alt && !bytes.starts_with(&[0x1b]) {
            bytes.insert(0, 0x1b);
        }
        self.send(bytes, cx);
        cx.stop_propagation();
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            thread::spawn(move || {
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }
}

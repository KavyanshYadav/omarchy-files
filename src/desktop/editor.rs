use std::{
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use gpui::{AppContext, Context, Entity, Focusable, Window};
use portable_pty::CommandBuilder;

use crate::{
    browser::{Browser, Navigation, Tab},
    media::TabMedia,
    terminal::Terminal,
};

pub(crate) struct Editor {
    pub(crate) file: PathBuf,
    pub(crate) terminal: Entity<Terminal>,
    pub(crate) warning: Option<&'static str>,
    pub(crate) closing: bool,
    pub(crate) ratio: f32,
    close_tab_after: bool,
    socket_dir: tempfile::TempDir,
}

impl Editor {
    fn socket(&self) -> PathBuf {
        self.socket_dir.path().join("nvim.sock")
    }

    pub(crate) fn title(&self) -> String {
        self.file
            .file_name()
            .unwrap_or(self.file.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

impl Browser {
    pub(crate) fn open_editor(&mut self, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.selected_path().filter(|path| path.is_file()) else {
            return;
        };
        let Some(directory) = file.parent().map(Path::to_owned) else {
            return;
        };
        let line = self.tab().selection.and_then(|index| {
            self.tab()
                .results
                .as_ref()?
                .rows
                .get(index)?
                .hit
                .text
                .as_ref()
                .map(|text| text.line)
        });

        if let Some(index) = self.tabs.iter().position(|tab| {
            tab.editor
                .as_ref()
                .is_some_and(|editor| editor.file == file && !editor.terminal.read(cx).ended)
        }) {
            if full && self.tabs[index].media.is_none() {
                self.promote_editor(index, window, cx);
            } else {
                self.activate_tab(index, window, cx);
                self.focus_editor(window, cx);
            }
            return;
        }
        if !full && self.tab().editor.is_some() {
            // Keep the running pane and open the other file in its own session.
            self.open_editor_session(file, directory, line, true, window, cx);
            return;
        }
        self.open_editor_session(file, directory, line, full, window, cx);
    }

    fn open_editor_session(
        &mut self,
        file: PathBuf,
        directory: PathBuf,
        line: Option<u64>,
        full: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let socket_dir = match tempfile::Builder::new()
            .prefix("files-nvim-")
            .tempdir_in("/tmp")
        {
            Ok(directory) => directory,
            Err(_) => {
                self.notice = Some("Could not create the Neovim control socket.".into());
                cx.notify();
                return;
            }
        };
        let mut command = CommandBuilder::new("nvim");
        command.arg("--listen");
        command.arg(socket_dir.path().join("nvim.sock"));
        if let Some(line) = line {
            command.arg(format!("+{line}"));
        }
        command.arg("--");
        command.arg(&file);
        let owner = cx.weak_entity();
        let terminal = cx.new(|cx| {
            let terminal = Terminal::editor(directory.clone(), command, owner.clone(), cx)
                .unwrap_or_else(|error| {
                    Terminal::failed(
                        directory.clone(),
                        format!("Could not start Neovim. Check that nvim is on PATH. {error}"),
                        cx,
                    )
                });
            let refresh = move |_: &mut Terminal, _: &mut Window, cx: &mut Context<Terminal>| {
                let _ = owner.update(cx, |_, cx| cx.notify());
                cx.notify();
            };
            cx.on_focus(&terminal.focus, window, refresh.clone())
                .detach();
            cx.on_blur(&terminal.focus, window, refresh).detach();
            terminal
        });
        let editor = Editor {
            file,
            terminal: terminal.clone(),
            warning: None,
            closing: false,
            ratio: 0.50,
            close_tab_after: false,
            socket_dir,
        };
        cx.observe_in(&terminal, window, |browser, terminal, window, cx| {
            let state = terminal.read(cx);
            if state.ended && state.error.is_none() {
                let identity = terminal.entity_id();
                if let Some(index) = browser.tabs.iter().position(|tab| {
                    tab.editor
                        .as_ref()
                        .is_some_and(|editor| editor.terminal.entity_id() == identity)
                }) {
                    browser.finish_editor(index, window, cx);
                }
            }
        })
        .detach();
        self.menu = None;
        self.field = None;
        if full {
            self.push_editor_tab(editor, directory, window, cx);
        } else {
            self.tab_mut().editor = Some(editor);
            terminal.read(cx).focus_handle(cx).focus(window, cx);
            cx.notify();
        }
    }

    fn push_editor_tab(
        &mut self,
        editor: Editor,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut tab = Tab::new(self.next_tab, directory);
        self.next_tab += 1;
        tab.media = Some(TabMedia::Editor);
        tab.editor = Some(editor);
        self.tabs.push(tab);
        self.activate_tab(self.tabs.len() - 1, window, cx);
    }

    pub(crate) fn promote_editor(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.tabs[index].editor.take() {
            let directory = editor
                .file
                .parent()
                .unwrap_or(self.tabs[index].path.as_path())
                .to_path_buf();
            self.push_editor_tab(editor, directory, window, cx);
        }
    }

    pub(crate) fn focus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.tab().editor {
            let editor_focus = editor.terminal.read(cx).focus_handle(cx);
            if editor_focus.is_focused(window) && self.tab().media.is_none() {
                self.focus.focus(window, cx);
            } else {
                if self.dashboard_open || self.lan_open || self.activity_open {
                    self.activate_tab(self.active, window, cx);
                }
                editor_focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn request_editor_close(
        &mut self,
        index: usize,
        close_tab_after: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = &mut self.tabs[index].editor else {
            return;
        };
        editor.close_tab_after |= close_tab_after;
        if editor.terminal.read(cx).ended {
            self.finish_editor(index, window, cx);
            return;
        }
        if editor.closing {
            return;
        }
        editor.closing = true;
        editor.warning = None;
        let socket = editor.socket();
        let identity = editor.terminal.entity_id();
        let task = cx.background_executor().spawn(async move {
            let _ = Command::new("timeout")
                .args(["--kill-after=1s", "3s", "nvim", "--server"])
                .arg(socket)
                .args(["--remote-expr", "execute('qall')"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        });
        cx.spawn_in(window, async move |this, cx| {
            task.await;
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let _ = this.update_in(cx, |browser, window, cx| {
                if let Some((index, editor)) = browser.tabs.iter_mut().enumerate()
                    .filter_map(|(index, tab)| Some((index, tab.editor.as_mut()?)))
                    .find(|(_, editor)| editor.terminal.entity_id() == identity)
                    && !editor.terminal.read(cx).ended
                {
                    editor.closing = false;
                    editor.close_tab_after = false;
                    editor.warning = Some("Neovim is still open. Use :wqa to save and quit or :qa! to discard changes.");
                    if browser.active == index {
                        editor.terminal.read(cx).focus_handle(cx).focus(window, cx);
                    }
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    pub(crate) fn allow_editor_window_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(index) = self.tabs.iter().position(|tab| {
            tab.editor
                .as_ref()
                .is_some_and(|editor| !editor.terminal.read(cx).ended)
        }) {
            self.activate_tab(index, window, cx);
            if let Some(editor) = &mut self.tabs[index].editor {
                editor.warning = Some(
                    "Quit Neovim before closing Files. Use :wqa to save and quit or :qa! to discard changes.",
                );
                editor.terminal.read(cx).focus_handle(cx).focus(window, cx);
            }
            cx.notify();
            return false;
        }
        self.save_session();
        true
    }

    pub(crate) fn drop_into_editor(
        &mut self,
        id: usize,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let Some(editor) = &self.tabs[index].editor else {
            return;
        };
        if editor.closing || editor.terminal.read(cx).ended {
            return;
        }
        let socket = editor.socket();
        let terminal = editor.terminal.clone();
        let identity = terminal.entity_id();
        if index != self.active || self.dashboard_open || self.lan_open || self.activity_open {
            self.activate_tab(index, window, cx);
        }
        terminal.read(cx).focus_handle(cx).focus(window, cx);
        let task = cx
            .background_executor()
            .spawn(async move { open_dropped_buffers(&socket, &paths) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |browser, cx| {
                if let Some(editor) = browser
                    .tabs
                    .iter_mut()
                    .filter_map(|tab| tab.editor.as_mut())
                    .find(|editor| editor.terminal.entity_id() == identity)
                {
                    editor.warning = result.err();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_editor(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.tabs[index].editor.take() else {
            return;
        };
        let full =
            matches!(self.tabs[index].media, Some(TabMedia::Editor)) || editor.close_tab_after;
        let refresh = editor.file.parent().map(Path::to_owned);
        for tab in &mut self.tabs {
            if tab.media.is_none()
                && tab.results.is_none()
                && refresh.as_deref() == Some(tab.path.as_path())
            {
                tab.needs_refresh = true;
            }
        }
        if full {
            self.remove_tab(index, window, cx);
        } else if self.active == index {
            self.focus.focus(window, cx);
            if self.tab().needs_refresh {
                self.navigate(self.tab().path.clone(), Navigation::Refresh, cx);
            }
        }
        cx.notify();
    }
}

fn open_dropped_buffers(socket: &Path, paths: &[PathBuf]) -> Result<(), &'static str> {
    let mut input =
        tempfile::NamedTempFile::new_in(socket.parent().ok_or("Neovim is unavailable.")?)
            .map_err(|_| "Could not stage the dropped files.")?;
    let mut count = 0;
    for path in paths.iter().filter(|path| path.is_file()) {
        input
            .write_all(path.as_os_str().as_bytes())
            .and_then(|_| input.write_all(&[0]))
            .map_err(|_| "Could not stage the dropped files.")?;
        count += 1;
    }
    if count == 0 {
        return Err("Drop a file to open it in Neovim.");
    }
    input
        .flush()
        .map_err(|_| "Could not stage the dropped files.")?;
    let path = serde_json::to_string(&input.path().to_string_lossy())
        .map_err(|_| "Could not address the dropped files.")?;
    // Treat each path as data. Only the numeric buffer ID is passed to an Ex command.
    let expression = format!(
        r#"luaeval('(function() local f = assert(io.open({path}, "rb")); local paths = f:read("*a"); f:close(); local first; for p in paths:gmatch("[^%z]+") do local b = vim.fn.bufadd(p); if b > 0 then vim.bo[b].buflisted = true; first = first or b end end; if not first then return 0 end; if not pcall(vim.api.nvim_set_current_buf, first) then vim.cmd("sbuffer " .. first) end; return first end)()')"#
    );
    let output = Command::new("timeout")
        .args(["--kill-after=1s", "4s", "nvim", "--server"])
        .arg(socket)
        .args(["--remote-expr", &expression])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| "Could not connect to Neovim.")?;
    if output.status.success()
        && std::str::from_utf8(&output.stdout)
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .is_some_and(|buffer| buffer > 0)
    {
        Ok(())
    } else {
        Err("Neovim could not open the dropped files.")
    }
}

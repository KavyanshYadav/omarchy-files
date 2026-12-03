use std::{
    fs, io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use portable_pty::CommandBuilder;

/// The shell reads directory names as data through a private file. The PTY only
/// receives a private Readline macro at an idle foreground shell prompt.
pub(super) const WAKE: &[u8] = b"\x1b[29;91~";

const BASH_RC: &str = r#"
if [[ -r ~/.bashrc ]]; then
    source ~/.bashrc
fi
__omarchy_files_request_seen=0
__omarchy_files_prompt_number=0
__omarchy_files_report() {
    local previous_status=$?
    ((__omarchy_files_prompt_number += 1))
    printf '%s\0%s\0%s\0' "$__omarchy_files_prompt_number" "$__omarchy_files_request_seen" "$PWD" > "$OMARCHY_FILES_TERMINAL/status"
    return "$previous_status"
}
__omarchy_files_apply() {
    local request directory
    {
        IFS= read -r -d '' request &&
        IFS= read -r -d '' directory &&
        [[ $request != "$__omarchy_files_request_seen" ]] &&
        {
            __omarchy_files_request_seen=$request
            builtin cd -- "$directory"
        }
    } 2>/dev/null < "$OMARCHY_FILES_TERMINAL/request"
}
__omarchy_files_refresh_key() {
    local map
    for map in emacs-standard vi-insert vi-command; do
        bind -m "$map" '"\e[29;93~":'"$1"
    done
}
__omarchy_files_prompt() {
    local previous_status=$?
    __omarchy_files_refresh_key redraw-current-line
    __omarchy_files_apply || :
    return "$previous_status"
}
__omarchy_files_widget() {
    __omarchy_files_refresh_key redraw-current-line
    # The second half of the macro can submit only an empty line. This asks
    # Bash to rebuild its prompt, including any prompt hooks in the user's rc.
    if [[ -z $READLINE_LINE ]] && __omarchy_files_apply; then
        __omarchy_files_refresh_key accept-line
    fi
}
# Preserve both scalar and array forms of the user's prompt hooks.
if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == 'declare -a '* ]]; then
    PROMPT_COMMAND=(__omarchy_files_prompt "${PROMPT_COMMAND[@]}" __omarchy_files_report)
else
    PROMPT_COMMAND=(__omarchy_files_prompt "${PROMPT_COMMAND:-:}" __omarchy_files_report)
fi
for __omarchy_files_map in emacs-standard vi-insert vi-command; do
    bind -m "$__omarchy_files_map" '"\e[29;91~":"\e[29;92~\e[29;93~"'
    bind -m "$__omarchy_files_map" -x '"\e[29;92~":__omarchy_files_widget'
done
unset __omarchy_files_map
__omarchy_files_refresh_key redraw-current-line
"#;

pub(super) struct Sync {
    storage: tempfile::TempDir,
    request: u64,
    waiting: Option<(u64, PathBuf)>,
    last_prompt: u64,
    prompt_at_input: u64,
    pub cwd: PathBuf,
    pub clean: bool,
    pub wake_sent: bool,
}

impl Sync {
    pub fn configure(command: &mut CommandBuilder, cwd: &Path) -> io::Result<Self> {
        let storage = tempfile::tempdir()?;
        let startup = storage.path().join("bashrc");
        fs::write(&startup, BASH_RC)?;
        fs::write(storage.path().join("request"), [])?;
        command.args(["--rcfile"]);
        command.arg(startup);
        command.arg("-i");
        command.env("OMARCHY_FILES_TERMINAL", storage.path());
        Ok(Self {
            storage,
            request: 0,
            waiting: None,
            last_prompt: 0,
            prompt_at_input: 0,
            cwd: cwd.to_owned(),
            clean: false,
            wake_sent: false,
        })
    }

    pub fn request(&mut self, path: PathBuf) -> io::Result<()> {
        if self
            .waiting
            .as_ref()
            .is_some_and(|(_, target)| *target == path)
            || (self.waiting.is_none() && self.cwd == path)
        {
            return Ok(());
        }
        self.request += 1;
        let mut data = self.request.to_string().into_bytes();
        data.push(0);
        data.extend_from_slice(path.as_os_str().as_bytes());
        data.push(0);
        let staged = self.storage.path().join("request.new");
        fs::write(&staged, data)?;
        fs::rename(staged, self.storage.path().join("request"))?;
        self.waiting = Some((self.request, path));
        self.wake_sent = false;
        Ok(())
    }

    pub fn pending(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn note_input(&mut self) {
        self.clean = false;
        self.prompt_at_input = self
            .read_report()
            .map_or(self.last_prompt, |(prompt, _, _)| prompt);
    }

    fn read_report(&self) -> Option<(u64, u64, PathBuf)> {
        let report = fs::read(self.storage.path().join("status")).ok()?;
        if !report.ends_with(&[0]) {
            return None;
        }
        let mut parts = report.split(|byte| *byte == 0);
        let prompt = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
        let ack = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
        let cwd = PathBuf::from(std::ffi::OsString::from_vec(parts.next()?.to_vec()));
        Some((prompt, ack, cwd))
    }

    pub fn poll(&mut self) -> Option<PathBuf> {
        let (prompt, ack, cwd) = self.read_report()?;
        if prompt == self.last_prompt || !cwd.is_absolute() {
            return None;
        }
        self.last_prompt = prompt;
        self.clean = prompt != self.prompt_at_input;
        self.wake_sent = false;
        if let Some((expected, _)) = self.waiting.as_ref() {
            if ack < *expected {
                return None;
            }
            self.waiting.take();
        }
        if cwd == self.cwd {
            return None;
        }
        self.cwd = cwd.clone();
        Some(cwd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_after_an_unread_prompt_still_requires_a_new_prompt() -> io::Result<()> {
        let mut command = CommandBuilder::new("bash");
        let mut sync = Sync::configure(&mut command, Path::new("/tmp/original"))?;
        let status = sync.storage.path().join("status");
        fs::write(&status, b"1\x000\x00/tmp/original\x00")?;

        sync.note_input();
        sync.poll();
        assert!(!sync.clean);

        fs::write(&status, b"2\x000\x00/tmp/original\x00")?;
        sync.poll();
        assert!(sync.clean);
        Ok(())
    }

    #[test]
    fn a_queued_directory_is_lossless_and_waits_for_the_matching_prompt() -> io::Result<()> {
        let mut launch = CommandBuilder::new("bash");
        let initial = Path::new("/tmp/original");
        let mut sync = Sync::configure(&mut launch, initial)?;
        let next = PathBuf::from(std::ffi::OsString::from_vec(
            b"/tmp/quoted ' directory \xff".to_vec(),
        ));
        sync.request(next.clone())?;
        let request = fs::read(sync.storage.path().join("request"))?;
        let mut expected = b"1\0".to_vec();
        expected.extend_from_slice(next.as_os_str().as_bytes());
        expected.push(0);
        assert_eq!(request, expected);

        let status = sync.storage.path().join("status");
        fs::write(&status, b"1\x000\x00/tmp/old\x00")?;
        assert_eq!(sync.poll(), None);
        assert!(sync.pending());

        let mut response = b"2\x001\x00".to_vec();
        response.extend_from_slice(next.as_os_str().as_bytes());
        response.push(0);
        fs::write(&status, response)?;
        assert_eq!(sync.poll(), Some(next));
        assert!(!sync.pending());
        assert_eq!(sync.poll(), None);
        Ok(())
    }
}

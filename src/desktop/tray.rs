use std::{
    env, fs, io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
        net::UnixDatagram,
    },
    path::PathBuf,
    thread,
    time::Duration,
};

use ksni::{Tray, blocking::TrayMethods, menu::StandardItem};
use rustix::fs::{FlockOperation, flock};

pub(crate) enum Action {
    Open(Option<PathBuf>),
    Downloads,
    Hidden,
    Quit,
}

struct FilesTray(async_channel::Sender<Action>);

impl Tray for FilesTray {
    fn id(&self) -> String {
        "dev.filemanager.Files".into()
    }

    fn title(&self) -> String {
        "Omarchy Files".into()
    }

    fn icon_name(&self) -> String {
        "system-file-manager".into()
    }

    fn activate(&mut self, _: i32, _: i32) {
        let _ = self.0.try_send(Action::Open(None));
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Open Files".into(),
                activate: Box::new(|tray: &mut FilesTray| {
                    let _ = tray.0.try_send(Action::Open(None));
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Downloads".into(),
                activate: Box::new(|tray: &mut FilesTray| {
                    let _ = tray.0.try_send(Action::Downloads);
                }),
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
            StandardItem {
                label: "Quit Files".into(),
                activate: Box::new(|tray: &mut FilesTray| {
                    let _ = tray.0.try_send(Action::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub(crate) fn start(sender: async_channel::Sender<Action>) -> Option<impl Sized> {
    FilesTray(sender).spawn().ok()
}

pub(crate) struct Instance {
    _lock: fs::File,
    path: PathBuf,
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Returns None when an existing instance accepted the launch.
pub(crate) fn single_instance(
    initial: &Action,
    sender: async_channel::Sender<Action>,
) -> io::Result<Option<Instance>> {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/state"));
    let root = base.join("omarchy-files/desktop");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)?;
    let metadata = fs::symlink_metadata(&root)?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "The Files desktop state directory must be private",
        ));
    }
    let socket = root.join("open.sock");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(root.join("instance.lock"))?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(error) if error == rustix::io::Errno::WOULDBLOCK => {
            let message = match initial {
                Action::Downloads => vec![b'd'],
                Action::Hidden => return Ok(None),
                Action::Open(path) => {
                    let mut bytes = vec![b'o'];
                    if let Some(path) = path {
                        bytes.extend_from_slice(path.as_os_str().as_bytes());
                    }
                    bytes
                }
                Action::Quit => return Ok(None),
            };
            let client = UnixDatagram::unbound()?;
            for _ in 0..30 {
                if client.send_to(&message, &socket).is_ok() {
                    return Ok(None);
                }
                thread::sleep(Duration::from_millis(30));
            }
            return Err(io::Error::other("Could not reach the running Files window"));
        }
        Err(error) => return Err(error.into()),
    }
    match fs::remove_file(&socket) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixDatagram::bind(&socket)?;
    thread::spawn(move || {
        let mut bytes = [0; 8192];
        while let Ok(size) = listener.recv(&mut bytes) {
            let action = match &bytes[..size] {
                [b'd'] => Action::Downloads,
                [b'o'] => Action::Open(None),
                [b'o', path @ ..] if size < bytes.len() && !path.contains(&0) => Action::Open(
                    Some(PathBuf::from(std::ffi::OsString::from_vec(path.to_vec()))),
                ),
                _ => continue,
            };
            let _ = sender.try_send(action);
        }
    });
    Ok(Some(Instance {
        _lock: lock,
        path: socket,
    }))
}

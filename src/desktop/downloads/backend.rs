mod engine;

pub(crate) use engine::{file_name, sanitize_name};

use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

type Failure = String;
const MAX_REQUEST: u64 = 512 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Download {
    pub sources: Vec<String>,
    pub checksum: Option<[u8; 32]>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub expected_bytes: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Submission {
    pub rejected: Vec<(usize, String)>,
    pub queued: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) enum Control {
    Pause,
    Resume,
    Retry,
    Cancel,
    Publish,
    Forget,
    AcceptCapture,
    RejectCapture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Status {
    Queued,
    Resolving,
    Downloading,
    Paused,
    Verifying,
    Complete,
    Failed,
    Cancelled,
    Unpublished,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Job {
    pub id: u64,
    pub name: String,
    pub status: Status,
    pub done: u64,
    pub total: Option<u64>,
    pub speed: Option<u64>,
    pub connections: u32,
    pub eta: Option<u64>,
    pub path: PathBuf,
    pub issue: Option<String>,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Resolving => "Connecting",
            Self::Downloading => "Downloading",
            Self::Paused => "Paused",
            Self::Verifying => "Verifying",
            Self::Complete => "Complete",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Unpublished => "Ready to save",
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Request {
    List,
    Submit {
        downloads: Vec<Download>,
        destination: PathBuf,
    },
    Control {
        id: u64,
        action: Control,
    },
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Jobs(Vec<Job>),
    Submitted(Submission),
    Done,
    Error(String),
}

pub(crate) fn list() -> Result<Vec<Job>, Failure> {
    match request(Request::List)? {
        Reply::Jobs(jobs) => Ok(jobs),
        _ => Err("Unexpected download worker reply.".into()),
    }
}

pub(crate) fn submit(
    downloads: Vec<Download>,
    destination: PathBuf,
) -> Result<Submission, Failure> {
    match request(Request::Submit {
        downloads,
        destination,
    })? {
        Reply::Submitted(result) => Ok(result),
        _ => Err("Unexpected download worker reply.".into()),
    }
}

pub(crate) fn control(id: u64, action: Control) -> Result<(), Failure> {
    match request(Request::Control { id, action })? {
        Reply::Done => Ok(()),
        _ => Err("Unexpected download worker reply.".into()),
    }
}

fn state_dir() -> io::Result<PathBuf> {
    let root = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .filter(|root| root.is_absolute())
        .ok_or_else(|| io::Error::other("No download state directory"))?;
    let dir = root.join("omarchy-files/hydra");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let metadata = fs::symlink_metadata(&dir)?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "The download state directory must be private.",
        ));
    }
    Ok(dir)
}

fn request(request: Request) -> Result<Reply, Failure> {
    let dir = state_dir().map_err(|error| error.to_string())?;
    let socket = dir.join("worker.sock");
    let mut connection = match UnixStream::connect(&socket) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            let mut child = Command::new(env::current_exe().map_err(|error| error.to_string())?)
                .arg("--downloads-worker")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
                .map_err(|_| "Could not start the Hydra download worker.")?;
            thread::spawn(move || {
                let _ = child.wait();
            });
            let deadline = Instant::now() + Duration::from_secs(4);
            loop {
                match UnixStream::connect(&socket) {
                    Ok(stream) => break stream,
                    Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(30)),
                    Err(error) => {
                        return Err(format!(
                            "Could not connect to the Hydra download worker. {error}"
                        ));
                    }
                }
            }
        }
        Err(error) => return Err(error.to_string()),
    };
    let timeout = Some(Duration::from_secs(10));
    connection
        .set_write_timeout(timeout)
        .map_err(|error| error.to_string())?;
    connection
        .set_read_timeout(timeout)
        .map_err(|error| error.to_string())?;
    send(&mut connection, &request).map_err(|_| "Could not send the download request.")?;
    match receive(&mut connection, 12 * 1024 * 1024) {
        Ok(Reply::Error(error)) => Err(error),
        Ok(reply) => Ok(reply),
        Err(_) => Err("The download worker did not reply. Check the queue before retrying.".into()),
    }
}

fn send(stream: &mut UnixStream, value: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)
}

fn receive<T: serde::de::DeserializeOwned>(stream: &mut UnixStream, limit: u64) -> io::Result<T> {
    let mut bytes = Vec::new();
    BufReader::new(stream)
        .take(limit)
        .read_until(b'\n', &mut bytes)?;
    if bytes.last() != Some(&b'\n') {
        return Err(io::Error::other("Incomplete download message"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) fn run_worker() -> io::Result<()> {
    let dir = state_dir()?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(dir.join("worker.lock"))?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(error) if error == rustix::io::Errno::WOULDBLOCK => return Ok(()),
        Err(error) => return Err(error.into()),
    }

    let socket = dir.join("worker.sock");
    match fs::remove_file(&socket) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(&socket)?;
    let result = serve(&dir, listener);
    let _ = fs::remove_file(socket);
    result
}

fn serve(dir: &Path, listener: UnixListener) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let engine = engine::Engine::open(dir);
    let mut last_client = Instant::now();
    let mut last_snapshot = Instant::now();
    loop {
        if let Ok(engine) = &engine {
            engine.drain();
            if last_snapshot.elapsed() >= Duration::from_secs(2) {
                engine.checkpoint_active();
                last_snapshot = Instant::now();
            }
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_read_timeout(Some(Duration::from_secs(1)))?;
                stream.set_write_timeout(Some(Duration::from_secs(2)))?;
                last_client = Instant::now();
                let result = match (&engine, receive(&mut stream, MAX_REQUEST)) {
                    (Ok(engine), Ok(request)) => engine.handle(request),
                    (Err(error), _) => Err(error.clone()),
                    (_, Err(_)) => Err("Invalid download worker request.".into()),
                };
                let _ = send(&mut stream, &result.unwrap_or_else(Reply::Error));
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if last_client.elapsed() > Duration::from_secs(20)
                    && engine.as_ref().map_or(true, |engine| !engine.running())
                {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(80));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn parse_url(source: &str) -> Result<url::Url, Failure> {
    let url = url::Url::parse(source).map_err(|_| "Enter a valid HTTP, HTTPS, or FTP link.")?;
    if source.len() > 8192
        || !matches!(url.scheme(), "http" | "https" | "ftp")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || source.chars().any(char::is_whitespace)
    {
        return Err("Use an HTTP, HTTPS, or FTP link without embedded login credentials.".into());
    }
    Ok(url)
}

use std::{
    env,
    io::{self, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::downloads::{
    backend::{self, Control, Download, Status},
    capture::{Destination, Prompt},
};

const MAX_INPUT: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum Request {
    Snapshot,
    Enqueue {
        url: String,
        name: Option<String>,
        expected_bytes: Option<u64>,
    },
    PromptCapture {
        url: String,
        name: Option<String>,
        expected_bytes: u64,
    },
    StageCapture {
        url: String,
        destination: Destination,
        expected_bytes: u64,
    },
    OpenDownloads,
    AcceptCapture {
        id: String,
    },
    RejectCapture {
        id: String,
    },
    Control {
        id: String,
        command: Control,
    },
}

pub(crate) fn run() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut length = [0; 4];
        if input.read(&mut length[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut length[1..])?;
        let length = u32::from_ne_bytes(length) as usize;
        if length == 0 || length > MAX_INPUT {
            return Err(io::Error::other("Invalid browser message length"));
        }
        let mut bytes = vec![0; length];
        input.read_exact(&mut bytes)?;
        let request = serde_json::from_slice::<Request>(&bytes)
            .map_err(|_| "Invalid browser request.".to_owned());
        if matches!(request, Ok(Request::PromptCapture { .. })) {
            // The prompt uses a dedicated native port. Losing that port closes
            // the pipe to the dialog process even while it waits for input.
            drop(input);
            thread::spawn(|| {
                let _ = io::stdin().read(&mut [0]);
                std::process::exit(0);
            });
            return reply(request.and_then(handle), &mut output);
        }
        reply(request.and_then(handle), &mut output)?;
    }
}

fn reply(result: Result<Value, String>, output: &mut impl Write) -> io::Result<()> {
    let response = match result {
        Ok(data) => json!({"ok": true, "data": data}),
        Err(message) => json!({"ok": false, "error": message}),
    };
    let bytes = serde_json::to_vec(&response)?;
    output.write_all(&(bytes.len() as u32).to_ne_bytes())?;
    output.write_all(&bytes)?;
    output.flush()
}

fn handle(request: Request) -> Result<Value, String> {
    match request {
        Request::Snapshot => {
            let (jobs, queue_error) = match backend::list() {
                Ok(jobs) => (jobs.into_iter().take(24).map(|job| json!({
                    "id": job.id.to_string(), "name": job.name, "status": job.status,
                    "done": job.done, "total": job.total, "speed": job.speed, "issue": job.issue,
                })).collect(), None),
                Err(error) => (Vec::<Value>::new(), Some(error)),
            };
            Ok(
                json!({"theme": crate::theme::browser_palette(), "jobs": jobs, "queueError": queue_error}),
            )
        }
        Request::OpenDownloads => {
            let binary = env::current_exe().map_err(|_| "Could not locate Files.")?;
            let mut child = Command::new(binary)
                .arg("--open-downloads")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| "Could not open Files.")?;
            thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(Value::Null)
        }
        action @ (Request::AcceptCapture { .. } | Request::RejectCapture { .. }) => {
            let (id, command) = match action {
                Request::AcceptCapture { id } => (id, Control::AcceptCapture),
                Request::RejectCapture { id } => (id, Control::RejectCapture),
                _ => unreachable!(),
            };
            backend::control(id.parse().map_err(|_| "Invalid download ID.")?, command)?;
            Ok(Value::Null)
        }
        Request::Control { id, command } => {
            if !matches!(command, Control::Pause | Control::Resume | Control::Retry) {
                return Err("This control is unavailable from the extension.".into());
            }
            let id = id.parse().map_err(|_| "Invalid download ID.")?;
            backend::control(id, command)?;
            Ok(Value::Null)
        }
        Request::Enqueue {
            url,
            name,
            expected_bytes,
        } => {
            if expected_bytes.is_some() {
                return Err("Reload the Files extension to use the native download prompt.".into());
            }
            let url = download_url(&url, None)?;
            let id = submit(url, name, None, downloads_folder()?)?;
            Ok(json!({"id": id.to_string()}))
        }
        Request::PromptCapture {
            url,
            name,
            expected_bytes,
        } => {
            let url = download_url(&url, Some(expected_bytes))?;
            let prompt = Prompt {
                source: url.origin().ascii_serialization(),
                bytes: expected_bytes,
                name: name
                    .as_deref()
                    .map(backend::sanitize_name)
                    .unwrap_or_else(|| backend::file_name(&url)),
                directory: downloads_folder()?,
            };
            Ok(json!(show_prompt(prompt)?))
        }
        Request::StageCapture {
            url,
            destination,
            expected_bytes,
        } => {
            let url = download_url(&url, Some(expected_bytes))?;
            let id = submit(
                url,
                Some(destination.name),
                Some(expected_bytes),
                destination.directory,
            )?;
            confirm_capture(id, expected_bytes)?;
            Ok(json!({"id": id.to_string()}))
        }
    }
}

fn download_url(source: &str, capture_size: Option<u64>) -> Result<url::Url, String> {
    let url = backend::parse_url(source)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Send an HTTP or HTTPS download link.".into());
    }
    if capture_size.is_some_and(|size| size == 0 || url.query().is_some()) {
        return Err("Leave this download in the browser.".into());
    }
    Ok(url)
}

fn submit(
    url: url::Url,
    name: Option<String>,
    expected_bytes: Option<u64>,
    directory: PathBuf,
) -> Result<u64, String> {
    let receipt = backend::submit(
        vec![Download {
            sources: vec![url.to_string()],
            checksum: None,
            name,
            expected_bytes,
        }],
        directory,
    )?;
    if let Some((_, error)) = receipt.rejected.into_iter().next() {
        return Err(error);
    }
    receipt
        .queued
        .first()
        .copied()
        .ok_or_else(|| "Hydra did not accept the download.".into())
}

fn show_prompt(prompt: Prompt) -> Result<Option<Destination>, String> {
    let binary = env::current_exe().map_err(|_| "Could not locate Files.")?;
    let mut request = serde_json::to_vec(&prompt).map_err(|_| "Invalid download prompt.")?;
    request.push(b'\n');
    let mut child = Command::new(binary)
        .arg("--browser-download-prompt")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not open the Files download prompt.")?;
    let mut input = child.stdin.take().expect("prompt stdin is piped");
    if input.write_all(&request).is_err() {
        drop(input);
        let _ = child.wait();
        return Err("Could not send the download prompt to Files.".into());
    }
    let output = child
        .wait_with_output()
        .map_err(|_| "The Files prompt did not reply.")?;
    drop(input);
    if !output.status.success() {
        return Err("Could not open the Files download prompt.".into());
    }
    if output.stdout.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice(&output.stdout)
        .map(Some)
        .map_err(|_| "Invalid download destination from Files.".into())
}

fn downloads_folder() -> Result<PathBuf, String> {
    let configured = Command::new("xdg-user-dir")
        .arg("DOWNLOAD")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|output| PathBuf::from(output.trim_end()))
        .filter(|path| path.is_absolute());
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("Could not find the Downloads folder.")?;
    let folder = configured
        .filter(|path| *path != home)
        .unwrap_or_else(|| home.join("Downloads"));
    std::fs::create_dir_all(&folder).map_err(|_| "Could not open the Downloads folder.")?;
    Ok(folder)
}

fn confirm_capture(id: u64, expected: u64) -> Result<(), String> {
    let end = Instant::now() + Duration::from_secs(4);
    loop {
        if let Ok(jobs) = backend::list()
            && let Some(job) = jobs.iter().find(|job| job.id == id)
        {
            if job.total == Some(expected)
                && job.done > 0
                && matches!(
                    job.status,
                    Status::Downloading | Status::Verifying | Status::Unpublished
                )
            {
                return Ok(());
            }
            if matches!(job.status, Status::Failed | Status::Cancelled)
                || job.total.is_some_and(|total| total != expected)
            {
                break;
            }
        }
        if Instant::now() >= end {
            break;
        }
        thread::sleep(Duration::from_millis(120));
    }
    let _ = backend::control(id, Control::RejectCapture);
    Err("Hydra could not match the browser download. The browser can continue it.".into())
}

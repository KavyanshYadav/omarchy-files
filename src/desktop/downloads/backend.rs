use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Provider {
    Surge,
    Aria2,
    Ab,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Surge, Self::Aria2, Self::Ab];

    pub fn label(self) -> &'static str {
        match self {
            Self::Surge => "Surge",
            Self::Aria2 => "aria2",
            Self::Ab => "AB Download Manager",
        }
    }

    pub fn binary(self) -> &'static str {
        match self {
            Self::Surge => "surge",
            Self::Aria2 => "aria2c",
            Self::Ab => "ABDownloadManagerCli",
        }
    }

    pub fn supports(self, url: &url::Url) -> bool {
        match url.scheme() {
            "http" | "https" => url.host().is_some(),
            "ftp" | "sftp" => self == Self::Aria2 && url.host().is_some(),
            "magnet" => self == Self::Aria2 && url.query_pairs().any(|(key, _)| key == "xt"),
            _ => false,
        }
    }

    pub fn list(self) -> Result<Queue, String> {
        match self {
            Self::Surge => {
                let value = surge_json(&["ls", "--output-version", "1"])?;
                let value = checked_surge(&value)?;
                let rows = value["items"]
                    .as_array()
                    .ok_or("Surge did not return a download list.")?;
                Ok(Queue {
                    stale: value["stale"] == true || value["source"] == "history",
                    jobs: rows.iter().filter_map(Job::surge).collect(),
                })
            }
            Self::Aria2 => {
                let keys = json!([
                    "gid",
                    "status",
                    "totalLength",
                    "completedLength",
                    "downloadSpeed",
                    "files",
                    "bittorrent"
                ]);
                let args = json!([
                    {"methodName":"aria2.tellActive", "params":[keys]},
                    {"methodName":"aria2.tellWaiting", "params":[0, 200, keys]},
                    {"methodName":"aria2.tellStopped", "params":[0, 100, keys]}
                ]);
                let result = aria_multicall(args)?;
                let groups = result
                    .as_array()
                    .filter(|groups| groups.len() == 3)
                    .ok_or("aria2 did not return all queue groups.")?;
                let mut jobs = Vec::new();
                for group in groups {
                    let items = group
                        .get(0)
                        .and_then(Value::as_array)
                        .ok_or("aria2 did not return a download list.")?;
                    jobs.extend(items.iter().filter_map(Job::aria));
                }
                Ok(Queue { stale: false, jobs })
            }
            Self::Ab => Ok(Queue::default()),
        }
    }

    pub fn submit(self, links: &[String], destination: &Path) -> Submission {
        match self {
            Self::Surge => {
                let result = (|| {
                    let mut batch = tempfile::NamedTempFile::new()
                        .map_err(|_| "Could not stage the link list.")?;
                    for link in links {
                        writeln!(batch, "{link}").map_err(|_| "Could not write the link list.")?;
                    }
                    let mut command = helper("surge", 20);
                    command
                        .args(["add", "--output-version", "1", "--batch"])
                        .arg(batch.path())
                        .arg("--output")
                        .arg(destination);
                    parse_surge(run(command)?.stdout)
                })();
                match result {
                    Ok(value) => {
                        let mut submission = Submission::default();
                        if let Some(items) = value["items"].as_array() {
                            for item in items {
                                match item["status"].as_str() {
                                    Some("queued") | Some("pending_approval") => {
                                        submission.accepted += 1
                                    }
                                    Some("failed" | "not_submitted") => {}
                                    _ => submission.uncertain = true,
                                }
                            }
                            submission.uncertain |= items.len() != links.len();
                        } else {
                            submission.uncertain = true;
                        }
                        submission
                    }
                    Err(error) => Submission {
                        error: Some(error),
                        uncertain: true,
                        ..Submission::default()
                    },
                }
            }
            Self::Aria2 => {
                let args = Value::Array(links.iter().map(|link| json!({
                    "methodName": "aria2.addUri",
                    "params": [[link], {"dir":destination,"allow-overwrite":"false","auto-file-renaming":"true"}]
                })).collect());
                match aria_multicall(args) {
                    Ok(value) => match value.as_array() {
                        Some(items) => Submission {
                            accepted: items
                                .iter()
                                .filter(|item| item.get(0).is_some_and(Value::is_string))
                                .count(),
                            uncertain: items.len() != links.len(),
                            error: None,
                        },
                        None => Submission {
                            uncertain: true,
                            ..Submission::default()
                        },
                    },
                    Err(error) => Submission {
                        error: Some(error),
                        uncertain: true,
                        ..Submission::default()
                    },
                }
            }
            Self::Ab => {
                let mut submission = Submission::default();
                let mut start = helper(self.binary(), 18);
                start.args(["gui", "start-if-not-started"]);
                if !run(start).is_ok_and(|output| output.status.success()) {
                    submission.error = Some("Could not start AB Download Manager.".into());
                    return submission;
                }
                for link in links {
                    let mut command = helper(self.binary(), 15);
                    let kind = if url::Url::parse(link)
                        .is_ok_and(|url| url.path().to_ascii_lowercase().ends_with(".m3u8"))
                    {
                        "hls"
                    } else {
                        "http"
                    };
                    command
                        .args(["download", "add", kind, "--start"])
                        .arg(format!("--link={link}"))
                        .arg("--folder")
                        .arg(destination);
                    match run(command) {
                        Ok(output) if output.status.success() => submission.accepted += 1,
                        _ => {
                            submission.uncertain = true;
                            break;
                        }
                    }
                }
                submission
            }
        }
    }

    pub fn control(self, id: &str, action: Control) -> Result<(), String> {
        match self {
            Self::Surge => {
                let value = surge_json(&[action.surge(), "--output-version", "1", "--", id])?;
                checked_surge(&value)?;
            }
            Self::Aria2 => {
                aria_rpc(action.aria(), json!([aria_token()?, id]))?;
            }
            Self::Ab => return Err("Control handed-off downloads in AB Download Manager.".into()),
        }
        Ok(())
    }

    pub fn completed_path(self, job: Job) -> Result<PathBuf, String> {
        let path = match self {
            Self::Surge => {
                let mut command = helper("surge", 6);
                command.args(["ls", "--json", "--", &job.id]);
                let output = run(command)?;
                let details: Value = serde_json::from_slice(&output.stdout)
                    .map_err(|_| "Could not locate this Surge download.")?;
                if !output.status.success()
                    || details["id"].as_str() != Some(job.id.as_str())
                    || !is_complete(details["status"].as_str().unwrap_or_default())
                    || details["file_missing"] == true
                {
                    return Err("The completed Surge file is unavailable.".into());
                }
                let path = details["dest_path"]
                    .as_str()
                    .filter(|path| !path.is_empty())
                    .ok_or("Surge did not report the completed file path.")?;
                PathBuf::from(path)
            }
            Self::Aria2 => job
                .path
                .ok_or("aria2 did not report a completed file path.")?,
            Self::Ab => return Err("Open handed-off files in AB Download Manager.".into()),
        };
        if !path.is_absolute() || !path.exists() {
            return Err("The completed output is no longer at its reported location.".into());
        }
        Ok(path)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Control {
    Pause,
    Resume,
}

impl Control {
    fn surge(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
        }
    }
    fn aria(self) -> &'static str {
        match self {
            Self::Pause => "aria2.pause",
            Self::Resume => "aria2.unpause",
        }
    }
}

#[derive(Default)]
pub(super) struct Queue {
    pub jobs: Vec<Job>,
    pub stale: bool,
}

#[derive(Default)]
pub(super) struct Submission {
    pub accepted: usize,
    pub uncertain: bool,
    pub error: Option<String>,
}

#[derive(Clone)]
pub(super) struct Job {
    pub id: String,
    pub name: String,
    pub status: String,
    pub done: u64,
    pub total: Option<u64>,
    pub speed: Option<u64>,
    pub path: Option<PathBuf>,
}

impl Job {
    fn surge(item: &Value) -> Option<Self> {
        Some(Self {
            id: item["id"].as_str()?.to_owned(),
            name: item["filename"].as_str()?.to_owned(),
            status: item["status"].as_str()?.to_owned(),
            done: bytes(&item["downloaded_bytes"]).unwrap_or_default(),
            total: bytes(&item["total_bytes"]),
            speed: item["speed_bytes_per_second"]
                .as_f64()
                .map(|rate| rate as u64),
            path: None,
        })
    }

    fn aria(item: &Value) -> Option<Self> {
        let files = item["files"].as_array()?;
        let path = if files.len() == 1 {
            files[0]["path"]
                .as_str()
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        } else {
            None
        };
        let status = item["status"].as_str()?;
        Some(Self {
            id: item["gid"].as_str()?.to_owned(),
            name: item["bittorrent"]["info"]["name"]
                .as_str()
                .or_else(|| path.as_ref()?.file_name()?.to_str())
                .unwrap_or("Download")
                .to_owned(),
            status: status.to_owned(),
            done: bytes(&item["completedLength"]).unwrap_or_default(),
            total: bytes(&item["totalLength"]),
            speed: (status == "active")
                .then(|| bytes(&item["downloadSpeed"]))
                .flatten(),
            path,
        })
    }

    pub fn complete(&self) -> bool {
        is_complete(&self.status)
    }
    pub fn can_pause(&self) -> bool {
        matches!(
            self.status.as_str(),
            "downloading" | "active" | "queued" | "waiting"
        )
    }
    pub fn can_resume(&self) -> bool {
        self.status == "paused"
    }
}

fn is_complete(status: &str) -> bool {
    matches!(status, "complete" | "completed")
}

fn bytes(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn installed(tool: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    env::var_os("PATH").is_some_and(|path| {
        env::split_paths(&path).any(|directory| {
            fs::metadata(directory.join(tool))
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
    })
}

fn helper(tool: &str, seconds: u8) -> Command {
    let mut command = Command::new("timeout");
    command
        .arg("--kill-after=2s")
        .arg(format!("{seconds}s"))
        .arg(tool)
        .env_remove("FILES_ARIA2_RPC_SECRET")
        .stdin(Stdio::null());
    command
}

fn run(mut command: Command) -> Result<Output, String> {
    command
        .output()
        .map_err(|_| "Could not launch the download helper.".into())
}

fn surge_json(args: &[&str]) -> Result<Value, String> {
    let mut command = helper("surge", 7);
    command.args(args);
    parse_surge(run(command)?.stdout)
}

fn parse_surge(stdout: Vec<u8>) -> Result<Value, String> {
    let value: Value = serde_json::from_slice(&stdout)
        .map_err(|_| "Surge did not reply with versioned JSON. Check that Surge 0.12.4 or newer is available.")?;
    if value["schema_version"] != 1 {
        return Err("This Surge JSON version is unsupported.".into());
    }
    Ok(value)
}

fn checked_surge(value: &Value) -> Result<&Value, String> {
    if value["ok"] == true {
        return Ok(value);
    }
    let message = match value["error"]["code"].as_str() {
        Some("unauthorized") => "Surge rejected the connection credentials.",
        Some("unavailable" | "timeout") => "The Surge service is unavailable.",
        Some("not_found") => "Surge could not find this download.",
        Some("conflict") => "The download has changed and this operation is unavailable.",
        _ => "Surge could not complete the request.",
    };
    Err(message.into())
}

pub(super) fn enable_surge() -> Result<(), String> {
    let mut start = helper("surge", 14);
    start.args(["service", "start"]);
    if run(start)?.status.success() {
        return Ok(());
    }
    let mut install = helper("surge", 20);
    install.args(["service", "install"]);
    if run(install)?.status.success() {
        Ok(())
    } else {
        Err("Could not enable the Surge user service. Check Surge's service status.".into())
    }
}

fn aria_token() -> Result<String, String> {
    env::var("FILES_ARIA2_RPC_SECRET")
        .ok()
        .filter(|token| !token.is_empty())
        .map(|token| format!("token:{token}"))
        .ok_or_else(|| {
            "Set FILES_ARIA2_RPC_SECRET for your local aria2 RPC service, then reopen Files.".into()
        })
}

fn aria_multicall(mut calls: Value) -> Result<Value, String> {
    let token = aria_token()?;
    for call in calls
        .as_array_mut()
        .expect("internal aria2 request is an array")
    {
        call["params"]
            .as_array_mut()
            .expect("internal aria2 params are an array")
            .insert(0, json!(token));
    }
    aria_rpc("system.multicall", json!([calls]))
}

fn aria_rpc(method: &str, params: Value) -> Result<Value, String> {
    let port = env::var("FILES_ARIA2_RPC_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .unwrap_or(6800);
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--noproxy",
            "*",
            "--max-time",
            "5",
            "--max-filesize",
            "8388608",
            "--header",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
        ])
        .arg(format!("http://127.0.0.1:{port}/jsonrpc"))
        .env_remove("FILES_ARIA2_RPC_SECRET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Install curl to use the aria2 adapter.")?;
    let request =
        json!({"jsonrpc":"2.0", "id":"files-downloads", "method":method, "params":params});
    let mut stdin = child.stdin.take().expect("aria2 request has a pipe");
    let written = stdin.write_all(request.to_string().as_bytes());
    drop(stdin);
    let output = child
        .wait_with_output()
        .map_err(|_| "Could not read the aria2 response.")?;
    if written.is_err() || !output.status.success() {
        return Err("Could not connect to the local aria2 JSON-RPC service.".into());
    }
    let mut reply: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "aria2 returned an invalid response.")?;
    if reply["id"] != "files-downloads" || reply.get("result").is_none() {
        return Err(
            "aria2 rejected the request. Check the RPC secret and service settings.".into(),
        );
    }
    Ok(reply["result"].take())
}

pub(super) fn open_ab() -> Result<(), String> {
    let mut process = Command::new("ABDownloadManager")
        .env_remove("FILES_ARIA2_RPC_SECRET")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not open AB Download Manager.".to_string())?;
    std::thread::spawn(move || {
        let _ = process.wait();
    });
    Ok(())
}

use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    ffi::OsString,
    fs,
    io::{self, BufRead, BufReader},
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{AtomKind, CaseMatching, Normalization, Pattern},
};
use serde_json::Value;

use crate::{Cancellation, Engine, Job, Snapshot, jobs::submit};

/// Hidden entries are opt-in. Ignore files are only applied when requested.
#[derive(Clone, Copy, Debug, Default)]
pub struct SearchOptions {
    pub include_hidden: bool,
    pub respect_ignore: bool,
}

pub enum SearchQuery {
    Folder {
        snapshot: Arc<Snapshot>,
        query: OsString,
    },
    Fuzzy {
        snapshot: Arc<Snapshot>,
        query: String,
        limit: usize,
    },
    Names {
        root: PathBuf,
        query: OsString,
        options: SearchOptions,
    },
    Text {
        root: PathBuf,
        query: OsString,
        regex: bool,
        options: SearchOptions,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub path: PathBuf,
    pub score: Option<u32>,
    pub text: Option<TextMatch>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TextMatch {
    pub line: u64,
    pub bytes: Vec<u8>,
}

type Process = Arc<Mutex<Option<Child>>>;

pub struct SearchStream {
    job: Option<Job<()>>,
    hits: Option<Receiver<SearchHit>>,
    process: Process,
}

#[derive(Clone)]
pub struct SearchCancellation {
    cancel: Cancellation,
    process: Process,
}

impl SearchCancellation {
    pub fn cancel(&self) {
        self.cancel.request();
        if let Some(child) = self.process.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }
}

impl SearchStream {
    pub fn cancellation(&self) -> Option<SearchCancellation> {
        Some(SearchCancellation {
            cancel: self.job.as_ref()?.cancellation(),
            process: self.process.clone(),
        })
    }

    /// Discards buffered results and stops any live backend for this query.
    pub fn cancel(&mut self) {
        self.hits.take();
        if let Some(job) = self.job.take() {
            job.cancel();
        }
        if let Some(child) = self.process.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }
}

impl Drop for SearchStream {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Iterator for SearchStream {
    type Item = io::Result<SearchHit>;

    fn next(&mut self) -> Option<Self::Item> {
        self.job.as_ref()?;
        match self.hits.as_ref()?.recv() {
            Ok(hit) => Some(Ok(hit)),
            Err(_) => self.job.take()?.wait().err().map(Err),
        }
    }
}

impl Engine {
    /// Each query owns its result stream. Cancel or drop the previous one when replacing it.
    pub fn search(&self, query: SearchQuery) -> io::Result<SearchStream> {
        let process = Arc::new(Mutex::new(None));
        let running = process.clone();
        let (sender, hits) = mpsc::sync_channel(256);
        let queue = match &query {
            SearchQuery::Folder { .. } | SearchQuery::Fuzzy { .. } => &self.local_searches,
            SearchQuery::Names { .. } | SearchQuery::Text { .. } => &self.live_searches,
        };
        let job = submit(queue, move |cancel| {
            let mut emit = |hit| send(&sender, cancel, hit);
            match query {
                SearchQuery::Folder { snapshot, query } => {
                    for entry in snapshot.filter(&query) {
                        emit(path_hit(snapshot.directory().join(&entry.name)))?;
                    }
                    Ok(())
                }
                SearchQuery::Fuzzy {
                    snapshot,
                    query,
                    limit,
                } => fuzzy(&snapshot, &query, limit, cancel, &mut emit),
                SearchQuery::Names {
                    root,
                    query,
                    options,
                } => {
                    let mut command = Command::new("fd");
                    command.args([
                        "--absolute-path",
                        "--print0",
                        "--color=never",
                        "--threads",
                        "4",
                        "--fixed-strings",
                        "--ignore-case",
                    ]);
                    configure(&mut command, options);
                    command
                        .arg("--search-path")
                        .arg(fs::canonicalize(root)?)
                        .arg("--")
                        .arg(query);
                    external(command, &running, cancel, 0, |reader| {
                        let mut bytes = Vec::new();
                        while reader.read_until(0, &mut bytes)? != 0 {
                            cancel.check()?;
                            if bytes.pop() != Some(0) {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "unterminated fd record",
                                ));
                            }
                            let path = OsString::from_vec(std::mem::take(&mut bytes));
                            emit(path_hit(path.into()))?;
                        }
                        Ok(())
                    })
                }
                SearchQuery::Text {
                    root,
                    query,
                    regex,
                    options,
                } => {
                    if query.is_empty() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "text query is empty",
                        ));
                    }
                    let mut command = Command::new("rg");
                    command.args(["--no-config", "--json", "--threads", "4"]);
                    if !regex {
                        command.arg("--fixed-strings");
                    }
                    configure(&mut command, options);
                    command
                        .arg("-e")
                        .arg(query)
                        .arg("--")
                        .arg(fs::canonicalize(root)?);
                    external(command, &running, cancel, 1, |reader| {
                        let mut line = Vec::new();
                        while reader.read_until(b'\n', &mut line)? != 0 {
                            cancel.check()?;
                            if let Some(hit) = parse_match(&line)? {
                                emit(hit)?;
                            }
                            line.clear();
                        }
                        Ok(())
                    })
                }
            }
        })?;
        Ok(SearchStream {
            job: Some(job),
            hits: Some(hits),
            process,
        })
    }
}

fn configure(command: &mut Command, options: SearchOptions) {
    if options.include_hidden {
        command.arg("--hidden");
    }
    if !options.respect_ignore {
        command.arg("--no-ignore");
    }
}

fn send(sender: &SyncSender<SearchHit>, cancel: &Cancellation, hit: SearchHit) -> io::Result<()> {
    cancel.check()?;
    sender
        .send(hit)
        .map_err(|_| io::Error::new(io::ErrorKind::Interrupted, "search consumer disconnected"))
}

fn path_hit(path: PathBuf) -> SearchHit {
    SearchHit {
        path,
        score: None,
        text: None,
    }
}

fn fuzzy(
    snapshot: &Snapshot,
    query: &str,
    limit: usize,
    cancel: &Cancellation,
    emit: &mut impl FnMut(SearchHit) -> io::Result<()>,
) -> io::Result<()> {
    let limit = limit.min(snapshot.entries().len());
    if limit == 0 {
        return Ok(());
    }
    let pattern = Pattern::new(
        query,
        CaseMatching::Smart,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut chars = Vec::new();
    let mut top = BinaryHeap::with_capacity(limit.min(256));
    for (index, entry) in snapshot.entries().iter().enumerate() {
        if index.is_multiple_of(128) {
            cancel.check()?;
        }
        let name = entry.name.to_string_lossy();
        let Some(score) = pattern.score(Utf32Str::new(&name, &mut chars), &mut matcher) else {
            continue;
        };
        let rank = Reverse((score, Reverse(index)));
        if top.len() < limit {
            top.push(rank);
        } else if rank < *top.peek().unwrap() {
            *top.peek_mut().unwrap() = rank;
        }
    }
    for Reverse((score, Reverse(index))) in top.into_sorted_vec() {
        let entry = &snapshot.entries()[index];
        emit(SearchHit {
            path: snapshot.directory().join(&entry.name),
            score: Some(score),
            text: None,
        })?;
    }
    Ok(())
}

struct Running<'a>(&'a Process);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn external(
    mut command: Command,
    process: &Process,
    cancel: &Cancellation,
    no_matches_status: i32,
    read: impl FnOnce(&mut BufReader<ChildStdout>) -> io::Result<()>,
) -> io::Result<()> {
    let program = command.get_program().to_string_lossy().into_owned();
    let running = Running(process);
    let stdout = {
        let mut slot = process.lock().unwrap();
        cancel.check()?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| {
                io::Error::new(error.kind(), format!("could not start {program}: {error}"))
            })?;
        let stdout = child.stdout.take().expect("stdout was piped");
        *slot = Some(child);
        stdout
    };
    read(&mut BufReader::new(stdout))?;
    let status: ExitStatus = loop {
        cancel.check()?;
        let status = process.lock().unwrap().as_mut().unwrap().try_wait()?;
        if let Some(status) = status {
            break status;
        }
        thread::sleep(Duration::from_millis(1));
    };
    process.lock().unwrap().take();
    drop(running);
    if status.success() || status.code() == Some(no_matches_status) {
        Ok(())
    } else {
        Err(io::Error::other(format!("{program} exited with {status}")))
    }
}

fn parse_match(line: &[u8]) -> io::Result<Option<SearchHit>> {
    let event: Value = serde_json::from_slice(line)?;
    if event["type"] != "match" {
        return Ok(None);
    }
    let data = &event["data"];
    let path = PathBuf::from(OsString::from_vec(json_bytes(&data["path"])?));
    let line = data["line_number"].as_u64().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "rg match lacks a line number")
    })?;
    Ok(Some(SearchHit {
        path,
        score: None,
        text: Some(TextMatch {
            line,
            bytes: json_bytes(&data["lines"])?,
        }),
    }))
}

fn json_bytes(value: &Value) -> io::Result<Vec<u8>> {
    if let Some(text) = value["text"].as_str() {
        return Ok(text.as_bytes().to_vec());
    }
    value["bytes"]
        .as_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "rg record lacks text or bytes"))
        .and_then(|bytes| {
            STANDARD
                .decode(bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        })
}

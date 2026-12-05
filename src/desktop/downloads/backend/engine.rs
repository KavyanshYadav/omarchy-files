use std::io::Write;
use std::{
    collections::HashSet,
    ffi::CString,
    fs, io,
    mem::{MaybeUninit, size_of},
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    slice,
};

use hydra::{
    hydra_error_code_t as Error, hydra_event_type_t as Event, hydra_job_state_t as State, *,
};
use rustix::fs::{CWD, RenameFlags, renameat_with};

use super::{Control, Download, Failure, Job, Reply, Request, Status, Submission};

const STAGE_PREFIX: &str = ".files-download-";

// This handle is confined to the worker's service thread. Hydra owns the actual
// transfer threads, and no Hydra pointer or file data crosses the UI socket.
pub(super) struct Engine(NonNull<hydra_engine_t>);

impl Engine {
    pub(super) fn open(state_dir: &Path) -> Result<Self, Failure> {
        let state_path = state_dir.join("jobs.json");
        let state = path_string(&state_path)?;
        let mut config = MaybeUninit::<hydra_engine_config_t>::uninit();
        // SAFETY: config is writable and its size matches the linked Hydra type.
        check(unsafe {
            hydra_engine_config_init(
                config.as_mut_ptr(),
                size_of::<hydra_engine_config_t>() as u32,
            )
        })?;
        // SAFETY: the successful call above initialized config.
        let mut config = unsafe { config.assume_init() };
        config.state_path = state.as_ptr();
        config.max_jobs = 3;
        config.max_connections = 8;
        config.progress_interval_ms = 250;
        // SAFETY: config and its string remain alive through the call.
        let engine = unsafe { hydra_engine_create(&config) };
        let engine = Self(NonNull::new(engine).ok_or("Could not initialize Hydra.")?);
        if state_path.exists() {
            // SAFETY: engine owns a live handle, and the count is optional.
            check(unsafe { hydra_engine_restore(engine.raw(), ptr::null_mut()) })?;
            for item in engine.snapshots()? {
                if item.state == State::HYDRA_JOB_COMPLETED && item.staged.is_file() {
                    let _ = publish(&item.staged);
                }
            }
        }
        Ok(engine)
    }

    fn raw(&self) -> *mut hydra_engine_t {
        self.0.as_ptr()
    }

    pub(super) fn handle(&self, request: Request) -> Result<Reply, Failure> {
        match request {
            Request::List => Ok(Reply::Jobs(self.jobs()?)),
            Request::Submit {
                downloads,
                destination,
            } => Ok(Reply::Submitted(self.submit(downloads, &destination)?)),
            Request::Control { id, action } => {
                self.control(id, action)?;
                Ok(Reply::Done)
            }
        }
    }

    fn submit(&self, downloads: Vec<Download>, folder: &Path) -> Result<Submission, Failure> {
        if !folder.is_absolute() || downloads.is_empty() || downloads.len() > 50 {
            return Err("Choose an absolute destination and add up to 50 downloads.".into());
        }
        let folder = folder
            .canonicalize()
            .map_err(|_| "Could not open the destination folder.")?;
        if !folder.is_dir() {
            return Err("Choose an existing destination folder.".into());
        }
        let mut used: HashSet<_> = self
            .jobs()?
            .into_iter()
            .filter(|job| job.status != Status::Cancelled)
            .map(|job| job.path)
            .collect();
        let mut rejected = Vec::new();
        let mut queued = Vec::new();
        for (index, download) in downloads.into_iter().enumerate() {
            match self.submit_one(download, &folder, &mut used) {
                Ok(id) => queued.push(id),
                Err(error) => rejected.push((index, error)),
            }
        }
        Ok(Submission { rejected, queued })
    }

    fn submit_one(
        &self,
        download: Download,
        folder: &Path,
        used: &mut HashSet<PathBuf>,
    ) -> Result<u64, Failure> {
        if download.sources.is_empty() || download.sources.len() > 8 {
            return Err("A download needs one to eight sources.".into());
        }
        let urls = download
            .sources
            .iter()
            .map(|source| super::parse_url(source))
            .collect::<Result<Vec<_>, _>>()?;
        let name = download
            .name
            .as_deref()
            .map(sanitize_name)
            .unwrap_or_else(|| file_name(&urls[0]));
        let path = choose_destination(folder, &name, used)?;
        let stage = tempfile::Builder::new()
            .prefix(STAGE_PREFIX)
            .tempdir_in(folder)
            .map_err(|_| "Could not create the download's temporary folder.")?;
        if let Some(size) = download.expected_bytes {
            write_capture(
                stage.path(),
                &Capture {
                    size,
                    approved: false,
                },
            )?;
        }
        let staged = path_string(
            &stage
                .path()
                .join(path.file_name().expect("destination has a name")),
        )?;
        let urls: Vec<_> = urls
            .iter()
            .map(|url| CString::new(url.as_str()))
            .collect::<Result<_, _>>()
            .map_err(|_| "Invalid download URL.")?;
        let sources: Vec<_> = urls.iter().map(|url| url.as_ptr()).collect();
        let mut config = MaybeUninit::<hydra_job_config_t>::uninit();
        // SAFETY: config is writable and has the expected size.
        check(unsafe {
            hydra_job_config_init(config.as_mut_ptr(), size_of::<hydra_job_config_t>() as u32)
        })?;
        // SAFETY: the successful initializer wrote config.
        let mut config = unsafe { config.assume_init() };
        config.urls = sources.as_ptr();
        config.url_count = sources.len();
        config.output_path = staged.as_ptr();
        if let Some(digest) = &download.checksum {
            config.checksum.algorithm = hydra_checksum_algorithm_t::HYDRA_CHECKSUM_SHA256 as u32;
            config.checksum.digest = digest.as_ptr();
            config.checksum.digest_len = digest.len();
        }
        let mut id = 0;
        // SAFETY: sources, staged path, and optional digest are borrowed only for this call.
        check(unsafe { hydra_job_create(self.raw(), &config, &mut id) })?;
        // Persist the job-to-staging-path mapping before network I/O begins.
        if let Err(error) = self.snapshot() {
            // SAFETY: the unstarted job belongs to this live handle.
            let _ = unsafe { hydra_job_remove(self.raw(), id) };
            return Err(error);
        }
        // SAFETY: this is a newly created job on the live worker engine.
        if let Err(error) = check(unsafe { hydra_job_start(self.raw(), id) }) {
            // SAFETY: this job failed to start on the same engine.
            let _ = unsafe { hydra_job_remove(self.raw(), id) };
            return Err(error);
        }
        let _ = stage.keep();
        used.insert(path);
        Ok(id)
    }

    fn control(&self, id: u64, action: Control) -> Result<(), Failure> {
        let item = self.one(id)?;
        if matches!(action, Control::AcceptCapture | Control::RejectCapture) {
            return self.finish_capture(&item, matches!(action, Control::AcceptCapture));
        }
        if matches!(action, Control::Publish) && item.state == State::HYDRA_JOB_COMPLETED {
            if capture(&item.staged)?.is_some() {
                return self.finish_capture(&item, true);
            }
            return publish(&item.staged);
        }
        // SAFETY: all calls use the live worker-owned handle and a valid job ID.
        check(unsafe {
            match action {
                Control::Pause => hydra_job_pause(self.raw(), id),
                Control::Resume if item.state == State::HYDRA_JOB_CREATED => {
                    hydra_job_start(self.raw(), id)
                }
                Control::Resume => hydra_job_resume(self.raw(), id),
                Control::Retry => hydra_job_start(self.raw(), id),
                Control::Cancel => hydra_job_cancel(
                    self.raw(),
                    id,
                    hydra_cancel_mode_t::HYDRA_CANCEL_REMOVE_PARTIAL as u32,
                ),
                Control::Forget
                    if matches!(
                        item.state,
                        State::HYDRA_JOB_CANCELLED | State::HYDRA_JOB_COMPLETED
                    ) && !item.staged.exists() =>
                {
                    hydra_job_remove(self.raw(), id)
                }
                Control::Forget => {
                    return Err("An unfinished file is still attached to this download.".into());
                }
                Control::Publish => return Err("The file is still downloading.".into()),
                Control::AcceptCapture | Control::RejectCapture => unreachable!(),
            }
        })?;
        self.snapshot()
    }

    fn finish_capture(&self, job: &Snapshot, approve: bool) -> Result<(), Failure> {
        let (stage, _) = output_location(&job.staged)?;
        let Some(mut capture) = capture(&job.staged)? else {
            return Err("This download is no longer waiting for a browser handoff.".into());
        };
        if approve {
            if job.progress.total_bytes != capture.size
                || job.progress.bytes_downloaded == 0
                || !matches!(
                    job.state,
                    State::HYDRA_JOB_DOWNLOADING
                        | State::HYDRA_JOB_VERIFYING
                        | State::HYDRA_JOB_COMPLETED
                )
            {
                return Err("The browser and Hydra reported different download sizes.".into());
            }
            capture.approved = true;
            write_capture(stage, &capture)?;
            if job.state == State::HYDRA_JOB_COMPLETED {
                publish(&job.staged)?;
            }
            return Ok(());
        }
        if capture.approved {
            return Err("This browser download was already accepted.".into());
        }
        // SAFETY: the snapshot identifies a live worker-owned job. Only a capture's
        // private staged file can be discarded here, never the published destination.
        unsafe {
            if matches!(
                job.state,
                State::HYDRA_JOB_COMPLETED | State::HYDRA_JOB_FAILED | State::HYDRA_JOB_CANCELLED
            ) {
                match fs::remove_file(&job.staged) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => return Err("Could not discard the staged browser download.".into()),
                }
                check(hydra_job_remove(self.raw(), job.id))?;
                cleanup_stage(stage);
            } else {
                check(hydra_job_cancel(
                    self.raw(),
                    job.id,
                    hydra_cancel_mode_t::HYDRA_CANCEL_REMOVE_PARTIAL as u32,
                ))?;
            }
        }
        self.snapshot()
    }

    fn ids(&self) -> Result<Vec<u64>, Failure> {
        let mut ids = MaybeUninit::<hydra_job_id_array_t>::uninit();
        // SAFETY: this is a live handle and ids is writable.
        check(unsafe { hydra_engine_list_jobs(self.raw(), ids.as_mut_ptr()) })?;
        // SAFETY: the successful call initialized the struct. Copy before freeing.
        let mut ids = unsafe { ids.assume_init() };
        let values = if ids.len == 0 {
            Vec::new()
        } else {
            // SAFETY: Hydra guarantees a live allocation of len IDs.
            unsafe { slice::from_raw_parts(ids.items, ids.len) }.to_vec()
        };
        // SAFETY: matching free for this live library allocation.
        unsafe { hydra_job_id_array_free(&mut ids) };
        Ok(values)
    }

    fn one(&self, id: u64) -> Result<Snapshot, Failure> {
        let mut output = MaybeUninit::<hydra_job_snapshot_t>::uninit();
        // SAFETY: this is a live handle and output is writable.
        check(unsafe { hydra_job_get_snapshot(self.raw(), id, output.as_mut_ptr()) })?;
        // SAFETY: the successful call initialized output.
        let mut output = unsafe { output.assume_init() };
        let path: Result<PathBuf, Failure> = if output.output_path.len == 0 {
            Err("Hydra did not report a staging path.".into())
        } else {
            // SAFETY: this string belongs to the snapshot until it is freed.
            let bytes = unsafe {
                slice::from_raw_parts(output.output_path.data.cast::<u8>(), output.output_path.len)
            };
            std::str::from_utf8(bytes)
                .map(PathBuf::from)
                .map_err(|_| "Hydra returned an invalid staging path.".into())
        };
        let state = output.state;
        let progress = output.progress;
        let error = output.error_code;
        // SAFETY: matching free for this live library snapshot.
        unsafe { hydra_job_snapshot_free(&mut output) };
        Ok(Snapshot {
            id,
            staged: path?,
            state,
            progress,
            error,
        })
    }

    fn snapshots(&self) -> Result<Vec<Snapshot>, Failure> {
        self.ids()?.into_iter().map(|id| self.one(id)).collect()
    }

    fn jobs(&self) -> Result<Vec<Job>, Failure> {
        let mut jobs = self
            .snapshots()?
            .into_iter()
            .map(Snapshot::job)
            .collect::<Result<Vec<_>, _>>()?;
        jobs.sort_unstable_by_key(|job| std::cmp::Reverse(job.id));
        Ok(jobs)
    }

    pub(super) fn drain(&self) {
        for _ in 0..256 {
            let mut event = hydra_event_t::default();
            // SAFETY: this worker is the only event consumer.
            if unsafe { hydra_event_next(self.raw(), &mut event) } != Error::HYDRA_OK {
                break;
            }
            match event.kind {
                Event::HYDRA_EVENT_COMPLETED => {
                    if let Ok(item) = self.one(event.job_id) {
                        if self.snapshot().is_ok() {
                            let _ = publish(&item.staged);
                        }
                    }
                }
                Event::HYDRA_EVENT_CANCELLED => {
                    if let Ok(item) = self.one(event.job_id)
                        && let Ok((stage, _)) = output_location(&item.staged)
                    {
                        cleanup_stage(stage);
                    }
                }
                _ => {}
            }
        }
    }

    fn snapshot(&self) -> Result<(), Failure> {
        // SAFETY: this handle owns a configured state path.
        check(unsafe { hydra_engine_snapshot(self.raw()) })
    }

    pub(super) fn running(&self) -> bool {
        self.ids().is_ok_and(|ids| {
            ids.into_iter().any(|id| {
                let mut state = State::HYDRA_JOB_CREATED;
                // SAFETY: the state output is writable and the handle is live.
                (unsafe { hydra_job_get_state(self.raw(), id, &mut state) }) == Error::HYDRA_OK
                    && matches!(
                        state,
                        State::HYDRA_JOB_QUEUED
                            | State::HYDRA_JOB_RESOLVING
                            | State::HYDRA_JOB_DOWNLOADING
                            | State::HYDRA_JOB_VERIFYING
                    )
            })
        })
    }

    pub(super) fn checkpoint_active(&self) {
        if self.running() {
            let _ = self.snapshot();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: exclusive ownership, no other thread makes ABI calls on this handle.
        unsafe {
            let _ = hydra_engine_shutdown(self.raw(), 4000);
            hydra_engine_destroy(self.raw());
        }
    }
}

struct Snapshot {
    id: u64,
    staged: PathBuf,
    state: State,
    progress: hydra_progress_t,
    error: Error,
}

impl Snapshot {
    fn job(self) -> Result<Job, Failure> {
        let (_, path) = output_location(&self.staged)?;
        let status = match self.state {
            State::HYDRA_JOB_CREATED | State::HYDRA_JOB_PAUSED => Status::Paused,
            State::HYDRA_JOB_QUEUED => Status::Queued,
            State::HYDRA_JOB_RESOLVING => Status::Resolving,
            State::HYDRA_JOB_DOWNLOADING => Status::Downloading,
            State::HYDRA_JOB_VERIFYING => Status::Verifying,
            State::HYDRA_JOB_COMPLETED if self.staged.exists() => Status::Unpublished,
            State::HYDRA_JOB_COMPLETED => Status::Complete,
            State::HYDRA_JOB_FAILED => Status::Failed,
            State::HYDRA_JOB_CANCELLED => Status::Cancelled,
        };
        let issue = match status {
            Status::Failed => Some(error_message(self.error).into()),
            Status::Unpublished if path.exists() => Some("The destination name is in use.".into()),
            Status::Unpublished
                if capture(&self.staged)?.is_some_and(|handoff| !handoff.approved) =>
            {
                Some("Waiting for browser handoff.".into())
            }
            Status::Unpublished => {
                Some("The finished file is still in its temporary folder.".into())
            }
            Status::Complete if !path.is_file() => {
                Some("The finished file has been moved or removed.".into())
            }
            _ => None,
        };
        let p = self.progress;
        Ok(Job {
            id: self.id,
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            status,
            done: p.bytes_downloaded,
            total: (p.total_bytes != 0).then_some(p.total_bytes),
            speed: (status == Status::Downloading).then_some(p.bytes_per_second),
            eta: (status == Status::Downloading && p.eta_seconds != 0).then_some(p.eta_seconds),
            connections: p.active_connections,
            path,
            issue,
        })
    }
}

fn path_string(path: &Path) -> Result<CString, Failure> {
    let text = path
        .to_str()
        .ok_or("Choose a destination whose path is valid UTF-8.")?;
    CString::new(text).map_err(|_| "The destination path is invalid.".into())
}

fn output_location(staged: &Path) -> Result<(&Path, PathBuf), Failure> {
    let stage = staged
        .parent()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(STAGE_PREFIX))
        })
        .ok_or("The download staging path is invalid.")?;
    let destination = stage
        .parent()
        .ok_or("The download destination is invalid.")?;
    Ok((
        stage,
        destination.join(staged.file_name().ok_or("The file name is invalid.")?),
    ))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Capture {
    size: u64,
    approved: bool,
}

fn capture(staged: &Path) -> Result<Option<Capture>, Failure> {
    let (stage, _) = output_location(staged)?;
    match fs::read(stage.join("browser-handoff.json")) {
        Ok(data) => serde_json::from_slice(&data)
            .map(Some)
            .map_err(|_| "Invalid browser handoff state.".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Could not read browser handoff state.".into()),
    }
}

fn write_capture(stage: &Path, capture: &Capture) -> Result<(), Failure> {
    let mut temporary = tempfile::NamedTempFile::new_in(stage)
        .map_err(|_| "Could not stage the browser handoff.")?;
    let bytes = serde_json::to_vec(capture).map_err(|_| "Could not record the browser handoff.")?;
    temporary
        .write_all(&bytes)
        .map_err(|_| "Could not save the browser handoff.")?;
    temporary
        .persist(stage.join("browser-handoff.json"))
        .map_err(|_| "Could not save the browser handoff.")?;
    Ok(())
}

fn cleanup_stage(stage: &Path) {
    let _ = fs::remove_file(stage.join("browser-handoff.json"));
    let _ = fs::remove_dir(stage);
}

fn publish(staged: &Path) -> Result<(), Failure> {
    let (stage, path) = output_location(staged)?;
    let file = fs::File::open(staged).map_err(|_| "The completed temporary file is missing.")?;
    if let Some(capture) = capture(staged)? {
        if !capture.approved {
            return Err("Waiting for the browser to confirm the handoff.".into());
        }
        if file
            .metadata()
            .map_err(|_| "Could not check the completed file size.")?
            .len()
            != capture.size
        {
            return Err("The finished download does not match the browser's reported size.".into());
        }
    }
    file.sync_all()
        .map_err(|_| "Could not sync the completed download.")?;
    renameat_with(CWD, staged, CWD, path, RenameFlags::NOREPLACE).map_err(|error| {
        if error == rustix::io::Errno::EXIST {
            "The destination name is already in use."
        } else {
            "Could not move the completed download into its destination."
        }
    })?;
    cleanup_stage(stage);
    Ok(())
}

pub(crate) fn file_name(url: &url::Url) -> String {
    let encoded = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .unwrap_or_default();
    let decoded = percent_encoding::percent_decode_str(encoded).decode_utf8_lossy();
    sanitize_name(&decoded)
}

pub(crate) fn sanitize_name(decoded: &str) -> String {
    let mut name = String::new();
    for c in decoded.chars() {
        let c = if c.is_control() || matches!(c, '/' | '\\') {
            '_'
        } else {
            c
        };
        if name.len() + c.len_utf8() > 200 {
            break;
        }
        name.push(c);
    }
    let name = name.trim().trim_start_matches('.');
    if name.is_empty() {
        "download".into()
    } else {
        name.into()
    }
}

fn choose_destination(
    folder: &Path,
    name: &str,
    used: &HashSet<PathBuf>,
) -> Result<PathBuf, Failure> {
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name);
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    for suffix in 0..1000 {
        let path = if suffix == 0 {
            folder.join(name)
        } else {
            folder.join(format!("{stem} ({suffix}){ext}"))
        };
        if !used.contains(&path) {
            match fs::symlink_metadata(&path) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(path),
                Err(_) => {
                    return Err("Could not check whether the destination already exists.".into());
                }
            }
        }
    }
    Err("Could not choose a free destination name.".into())
}

fn check(code: Error) -> Result<(), Failure> {
    if code == Error::HYDRA_OK {
        Ok(())
    } else {
        Err(error_message(code).into())
    }
}

fn error_message(code: Error) -> &'static str {
    match code {
        Error::HYDRA_ERR_INVALID_URL | Error::HYDRA_ERR_UNSUPPORTED => {
            "Hydra does not support this link."
        }
        Error::HYDRA_ERR_INVALID_STATE => {
            "The download has changed. Refresh the queue and try again."
        }
        Error::HYDRA_ERR_CONNECTION | Error::HYDRA_ERR_NETWORK | Error::HYDRA_ERR_TIMEOUT => {
            "Could not reach the download server."
        }
        Error::HYDRA_ERR_PROTOCOL => {
            "The server rejected the download or returned an unexpected reply."
        }
        Error::HYDRA_ERR_NO_SPACE => "There is not enough room on the destination disk.",
        Error::HYDRA_ERR_CHECKSUM | Error::HYDRA_ERR_VERIFICATION => {
            "The file did not pass verification."
        }
        Error::HYDRA_ERR_PERMISSION | Error::HYDRA_ERR_IO => {
            "Hydra could not access the download or its state."
        }
        Error::HYDRA_ERR_NOT_FOUND => "The download queue entry is unavailable.",
        _ => "Hydra could not complete the request.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_capture_can_only_publish_after_matching_handoff() {
        let destination = tempfile::tempdir().unwrap();
        let stage = tempfile::Builder::new()
            .prefix(STAGE_PREFIX)
            .tempdir_in(destination.path())
            .unwrap();
        let staged = stage.path().join("browser.zip");
        let output = destination.path().join("browser.zip");
        fs::write(&staged, b"original").unwrap();

        write_capture(
            stage.path(),
            &Capture {
                size: 8,
                approved: false,
            },
        )
        .unwrap();
        assert!(publish(&staged).is_err());
        assert!(!output.exists());

        write_capture(
            stage.path(),
            &Capture {
                size: 7,
                approved: true,
            },
        )
        .unwrap();
        assert!(publish(&staged).is_err());
        assert!(!output.exists());

        write_capture(
            stage.path(),
            &Capture {
                size: 8,
                approved: true,
            },
        )
        .unwrap();
        publish(&staged).unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"original");
    }

    #[test]
    fn publishing_preserves_a_file_created_after_submission() {
        let destination = tempfile::tempdir().unwrap();
        let stage = tempfile::Builder::new()
            .prefix(STAGE_PREFIX)
            .tempdir_in(destination.path())
            .unwrap();
        let staged = stage.path().join("archive.zip");
        let output = destination.path().join("archive.zip");
        fs::write(&staged, b"downloaded").unwrap();
        fs::write(&output, b"existing").unwrap();
        assert!(publish(&staged).is_err());
        assert_eq!(fs::read(&staged).unwrap(), b"downloaded");
        assert_eq!(fs::read(&output).unwrap(), b"existing");
        fs::remove_file(&output).unwrap();
        publish(&staged).unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"downloaded");
    }

    #[test]
    fn url_filename_stays_within_the_destination() {
        let url = url::Url::parse("https://example.org/..%2F..%2Fmy%20archive.zip?token=example")
            .unwrap();
        assert_eq!(file_name(&url), "_.._my archive.zip");
    }
}

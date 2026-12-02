use std::{
    io,
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
};

use crate::{Entry, Snapshot, archive, copy::copy_file};

pub(crate) type Work = Box<dyn FnOnce() + Send>;

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn request(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn check(&self) -> io::Result<()> {
        if self.0.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "job cancelled"));
        }
        Ok(())
    }
}

pub struct Job<T> {
    result: Receiver<io::Result<T>>,
    cancel: Cancellation,
}

impl<T> Job<T> {
    pub fn cancel(&self) {
        self.cancel.request();
    }

    pub fn cancellation(&self) -> Cancellation {
        self.cancel.clone()
    }

    pub fn wait(self) -> io::Result<T> {
        self.result
            .recv()
            .map_err(|_| io::Error::other("worker disconnected"))?
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub struct Engine {
    navigation: SyncSender<Work>,
    transfers: SyncSender<Work>,
    extensions: SyncSender<Work>,
    pub(crate) local_searches: SyncSender<Work>,
    pub(crate) live_searches: SyncSender<Work>,
}

impl Engine {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            navigation: worker("file-navigation")?,
            transfers: worker("file-transfers")?,
            extensions: worker("file-extensions")?,
            local_searches: worker("file-search-local")?,
            live_searches: worker("file-search-live")?,
        })
    }

    pub fn browse(&self, path: PathBuf) -> io::Result<Job<Snapshot>> {
        submit(&self.navigation, move |cancel| Snapshot::scan(path, cancel))
    }

    /// Delivers a preliminary batch before the sorted snapshot. Keep the callback lightweight.
    pub fn browse_with_preview(
        &self,
        path: PathBuf,
        preview: impl FnOnce(&[Entry]) + Send + 'static,
    ) -> io::Result<Job<Snapshot>> {
        submit(&self.navigation, move |cancel| {
            Snapshot::scan_with_preview(path, cancel, preview)
        })
    }

    /// Copies one regular file. Progress is the number of bytes written so far.
    pub fn copy(
        &self,
        source: PathBuf,
        destination: PathBuf,
        progress: impl FnMut(u64) + Send + 'static,
    ) -> io::Result<Job<u64>> {
        submit(&self.transfers, move |cancel| {
            copy_file(&source, &destination, cancel, progress)
        })
    }

    /// Extracts a supported archive into a new folder without replacing an existing destination.
    pub fn extract(&self, source: PathBuf, destination: PathBuf) -> io::Result<Job<usize>> {
        submit(&self.transfers, move |cancel| {
            archive::extract(&source, &destination, None, cancel)
        })
    }

    pub fn extract_member(
        &self,
        source: PathBuf,
        destination: PathBuf,
        member: String,
    ) -> io::Result<Job<usize>> {
        submit(&self.transfers, move |cancel| {
            archive::extract(&source, &destination, Some(&member), cancel)
        })
    }

    pub fn create_zip(
        &self,
        folder: PathBuf,
        names: Vec<std::ffi::OsString>,
        destination: PathBuf,
    ) -> io::Result<Job<()>> {
        submit(&self.transfers, move |cancel| {
            archive::create_zip(&folder, &names, &destination, cancel)
        })
    }

    /// Transfers selected filesystem items and reports individual conflicts.
    pub fn transfer(
        &self,
        paths: Vec<PathBuf>,
        folder: PathBuf,
        mode: crate::TransferMode,
    ) -> io::Result<Job<crate::TransferReport>> {
        submit(&self.transfers, move |cancel| {
            crate::transfer::transfer(paths, &folder, mode, cancel, |_, _| {})
        })
    }

    /// Transfers files and reports cumulative bytes and completed items.
    pub fn transfer_with_progress(
        &self,
        paths: Vec<PathBuf>,
        folder: PathBuf,
        mode: crate::TransferMode,
        progress: impl FnMut(u64, usize) + Send + 'static,
    ) -> io::Result<Job<crate::TransferReport>> {
        submit(&self.transfers, move |cancel| {
            crate::transfer::transfer(paths, &folder, mode, cancel, progress)
        })
    }

    /// Runs trusted extension work. The callback must cooperate with cancellation.
    pub fn run_extension<T: Send + 'static>(
        &self,
        task: impl FnOnce(&Cancellation) -> io::Result<T> + Send + 'static,
    ) -> io::Result<Job<T>> {
        submit(&self.extensions, task)
    }
}

fn worker(name: &str) -> io::Result<SyncSender<Work>> {
    let (sender, receiver) = mpsc::sync_channel::<Work>(8);
    thread::Builder::new().name(name.into()).spawn(move || {
        for work in receiver {
            work();
        }
    })?;
    Ok(sender)
}

pub(crate) fn submit<T: Send + 'static>(
    queue: &SyncSender<Work>,
    task: impl FnOnce(&Cancellation) -> io::Result<T> + Send + 'static,
) -> io::Result<Job<T>> {
    let (sender, result) = mpsc::sync_channel(1);
    let cancel = Cancellation::default();
    let token = cancel.clone();
    let work = Box::new(move || {
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            token.check()?;
            task(&token)
        }))
        .unwrap_or_else(|_| Err(io::Error::other("job panicked")));
        let _ = sender.send(outcome);
    });
    queue.try_send(work).map_err(|error| match error {
        TrySendError::Full(_) => io::Error::new(io::ErrorKind::WouldBlock, "job queue is full"),
        TrySendError::Disconnected(_) => io::Error::other("worker disconnected"),
    })?;
    Ok(Job { result, cancel })
}

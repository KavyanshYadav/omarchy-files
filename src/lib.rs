//! Headless Linux file browsing and background jobs.
mod archive;
mod browse;
mod copy;
mod jobs;
mod search;

pub use archive::archive_member_supported;
pub use browse::{Entry, EntryKind, Snapshot};
pub use jobs::{Cancellation, Engine, Job};

pub use search::{
    SearchCancellation, SearchHit, SearchOptions, SearchQuery, SearchStream, TextMatch,
};

mod transfer;
pub use transfer::{TransferMode, TransferReport};

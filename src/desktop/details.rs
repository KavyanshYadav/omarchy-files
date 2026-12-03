use std::{cmp::Ordering, path::Path, time::SystemTime};

use chrono::{DateTime, Local};
use file_engine::{Cancellation, Entry, EntryKind, Snapshot};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SortColumn {
    #[default]
    Name,
    Kind,
    Size,
    Modified,
}

impl SortColumn {
    pub(crate) const EXTRA: [Self; 3] = [Self::Kind, Self::Size, Self::Modified];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Kind => "Type",
            Self::Size => "Size",
            Self::Modified => "Modified",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Kind => "type",
            Self::Size => "size",
            Self::Modified => "modified",
        }
    }

    pub(crate) fn from_key(key: &str) -> Self {
        Self::EXTRA
            .into_iter()
            .find(|column| column.key() == key)
            .unwrap_or_default()
    }

    pub(crate) fn minimum(self) -> f32 {
        match self {
            Self::Name => 108.,
            Self::Kind => 64.,
            Self::Size => 66.,
            Self::Modified => 99.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sort {
    pub(crate) column: SortColumn,
    pub(crate) descending: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Metadata {
    pub(crate) size: Option<u64>,
    pub(crate) modified: Option<SystemTime>,
}

impl Metadata {
    pub(crate) fn read(snapshot: &Snapshot, index: usize) -> Option<Self> {
        let entry = snapshot.entries().get(index)?;
        let metadata = snapshot.metadata(index).ok()?;
        Some(Self {
            size: (entry.kind != EntryKind::Directory).then_some(metadata.len()),
            modified: metadata.modified().ok(),
        })
    }

    pub(crate) fn cell(self, column: SortColumn) -> Option<String> {
        match column {
            SortColumn::Size => self.size.map(display_size),
            SortColumn::Modified => self.modified.map(|time| {
                DateTime::<Local>::from(time)
                    .format("%Y-%m-%d  %H:%M")
                    .to_string()
            }),
            _ => None,
        }
    }
}

fn display_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.;
    for unit in ["KiB", "MiB", "GiB", "TiB"] {
        if value < 1024. || unit == "TiB" {
            return format!("{value:.1} {unit}");
        }
        value /= 1024.;
    }
    unreachable!()
}

pub(crate) fn kind(entry: &Entry) -> &str {
    match entry.kind {
        EntryKind::Directory => "Folder",
        EntryKind::Symlink => "Link",
        EntryKind::Other => "Other",
        EntryKind::File => Path::new(&entry.name)
            .extension()
            .and_then(|ext| ext.to_str())
            .filter(|ext| !ext.is_empty())
            .unwrap_or("File"),
    }
}

pub(crate) fn order(
    snapshot: &Snapshot,
    query: &str,
    sort: Sort,
    cancel: &Cancellation,
) -> std::io::Result<Option<Vec<usize>>> {
    if query.is_empty() && sort == Sort::default() {
        return Ok(None);
    }
    let entries = snapshot.entries();
    let mut visible = Vec::new();
    for (position, index) in snapshot.filter_indices(query.as_ref()).enumerate() {
        if position.is_multiple_of(64) {
            cancel.check()?;
        }
        visible.push(index);
    }
    let metadata = matches!(sort.column, SortColumn::Size | SortColumn::Modified);
    if metadata {
        let mut rows = Vec::with_capacity(visible.len());
        for index in visible {
            if rows.len().is_multiple_of(64) {
                cancel.check()?;
            }
            rows.push((index, Metadata::read(snapshot, index)));
        }
        rows.sort_unstable_by(|(a, first), (b, second)| {
            let (first_entry, second_entry) = (&entries[*a], &entries[*b]);
            folders_first(first_entry, second_entry)
                .then_with(|| match sort.column {
                    SortColumn::Size => compare(
                        first.and_then(|row| row.size),
                        second.and_then(|row| row.size),
                        sort.descending,
                    ),
                    _ => compare(
                        first.and_then(|row| row.modified),
                        second.and_then(|row| row.modified),
                        sort.descending,
                    ),
                })
                .then(a.cmp(b))
        });
        visible = rows.into_iter().map(|(index, _)| index).collect();
    } else if sort != Sort::default() {
        visible.sort_unstable_by(|a, b| {
            folders_first(&entries[*a], &entries[*b])
                .then_with(|| match sort.column {
                    SortColumn::Kind => {
                        let first = kind(&entries[*a]);
                        let second = kind(&entries[*b]);
                        direction(
                            first
                                .bytes()
                                .map(|c| c.to_ascii_lowercase())
                                .cmp(second.bytes().map(|c| c.to_ascii_lowercase())),
                            sort.descending,
                        )
                    }
                    _ => direction(a.cmp(b), sort.descending),
                })
                .then(a.cmp(b))
        });
    }
    cancel.check()?;
    Ok(Some(visible))
}

fn folders_first(first: &Entry, second: &Entry) -> Ordering {
    (second.kind == EntryKind::Directory).cmp(&(first.kind == EntryKind::Directory))
}

fn compare<T: Ord>(first: Option<T>, second: Option<T>, descending: bool) -> Ordering {
    match (first, second) {
        (Some(first), Some(second)) => direction(first.cmp(&second), descending),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn direction(order: Ordering, descending: bool) -> Ordering {
    if descending { order.reverse() } else { order }
}

#[derive(Clone, Copy)]
pub(crate) struct ColumnSettings {
    pub(crate) width: [f32; 3],
    pub(crate) shown: [bool; 3],
}

impl Default for ColumnSettings {
    fn default() -> Self {
        Self {
            width: [102., 89., 156.],
            shown: [true; 3],
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Columns {
    pub(crate) name: f32,
    pub(crate) extra: [Option<f32>; 3],
}

impl ColumnSettings {
    pub(crate) fn layout(&self, width: f32) -> Columns {
        let mut extra = std::array::from_fn(|index| self.shown[index].then_some(self.width[index]));
        let available = (width - 28.).max(0.);
        let mut name = available - extra.iter().flatten().sum::<f32>();
        for index in [0, 2, 1] {
            if name < SortColumn::Name.minimum()
                && let Some(width) = extra[index].take()
            {
                name += width;
            }
        }
        Columns {
            name: name.max(0.),
            extra,
        }
    }
}

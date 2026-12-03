use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
    },
    path::PathBuf,
};

pub struct SavedTab {
    pub path: PathBuf,
    pub selection: Option<OsString>,
    pub top_item: usize,
    pub details: bool,
    pub sort: super::details::Sort,
}

#[derive(Default)]
pub struct Session {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    pub split: Option<[usize; 2]>,
    pub closed: Vec<SavedTab>,
    pub activity: Vec<super::activity::Activity>,
    pub collection: std::collections::BTreeSet<PathBuf>,
}

pub(super) fn location() -> Option<PathBuf> {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .map(|base| base.join("omarchy-files/session.json"))
}

pub(super) fn encode(value: &OsStr) -> String {
    STANDARD.encode(value.as_bytes())
}

pub(super) fn decode(value: &Value) -> Option<OsString> {
    Some(OsString::from_vec(STANDARD.decode(value.as_str()?).ok()?))
}

impl SavedTab {
    fn read(value: &Value) -> Option<Self> {
        let path = PathBuf::from(decode(&value["path"])?);
        path.is_absolute().then(|| Self {
            path,
            selection: decode(&value["selection"]),
            top_item: value["top_item"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0),
            details: value["details"].as_bool().unwrap_or(false),
            sort: super::details::Sort {
                column: super::details::SortColumn::from_key(
                    value["sort"]["column"].as_str().unwrap_or_default(),
                ),
                descending: value["sort"]["descending"].as_bool().unwrap_or(false),
            },
        })
    }

    fn write(&self) -> Value {
        json!({
            "path": encode(self.path.as_os_str()),
            "selection": self.selection.as_deref().map(encode),
            "top_item": self.top_item,
            "details": self.details,
            "sort": {"column": self.sort.column.key(), "descending": self.sort.descending},
        })
    }
}

impl Session {
    pub fn load() -> Self {
        let Some(value) = location()
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            return Self::default();
        };
        let read = |key: &str| {
            value[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(SavedTab::read)
                .take(128)
                .collect()
        };
        Self {
            tabs: read("tabs"),
            closed: read("closed"),
            split: value["split"].as_array().and_then(|pair| {
                Some([
                    usize::try_from(pair.first()?.as_u64()?).ok()?,
                    usize::try_from(pair.get(1)?.as_u64()?).ok()?,
                ])
            }),
            collection: value["collection"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(decode)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .collect(),
            activity: value["activity"]
                .as_array()
                .into_iter()
                .flatten()
                .take(24)
                .enumerate()
                .filter_map(|(id, item)| {
                    let destination = PathBuf::from(decode(&item["destination"])?);
                    if !destination.is_absolute() {
                        return None;
                    }
                    Some(super::activity::Activity {
                        id,
                        label: item["label"].as_str()?.to_owned(),
                        destination,
                        message: item["message"].as_str()?.to_owned(),
                        outputs: item["outputs"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(decode)
                            .collect(),
                        retry: Vec::new(),
                        mode: file_engine::TransferMode::Copy,
                    })
                })
                .collect(),
            active: value["active"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        use io::Write;
        let path = location().ok_or_else(|| io::Error::other("No session state directory"))?;
        fs::create_dir_all(path.parent().unwrap())?;
        let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)?;
        serde_json::to_writer(
            &mut file,
            &json!({
                "tabs": self.tabs.iter().map(SavedTab::write).collect::<Vec<_>>(),
                "closed": self.closed.iter().map(SavedTab::write).collect::<Vec<_>>(),
                "active": self.active,
                "split": self.split,
                "collection": self.collection.iter().map(|path| encode(path.as_os_str())).collect::<Vec<_>>(),
                "activity": self.activity.iter().map(|item| json!({
                    "label": item.label,
                    "destination": encode(item.destination.as_os_str()),
                    "message": item.message,
                    "outputs": item.outputs.iter().map(|name| encode(name)).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            }),
        )?;
        file.flush()?;
        fs::rename(temporary, path)
    }
}

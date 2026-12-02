use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    env, fs, io,
    io::Write,
    os::unix::ffi::{OsStrExt, OsStringExt},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};

#[derive(Clone)]
pub struct Bookmark {
    pub group: String,
    pub path: PathBuf,
}

#[derive(Clone)]
pub struct Recent {
    pub path: PathBuf,
    pub directory: bool,
    pub opened: u64,
}

pub struct Preferences {
    pub left: f32,
    pub right: f32,
    pub grid_size: f32,
    pub bookmarks: Vec<Bookmark>,
    pub groups: Vec<String>,
    pub collapsed: Vec<String>,
    pub recent: Vec<Recent>,
    pub recent_commands: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            left: 186.,
            right: 304.,
            grid_size: 144.,
            bookmarks: Vec::new(),
            groups: vec!["Favorites".into()],
            collapsed: Vec::new(),
            recent: Vec::new(),
            recent_commands: Vec::new(),
        }
    }
}

fn location() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("omarchy-files/preferences.json"))
}

impl Preferences {
    pub fn load() -> Self {
        let Some(path) = location() else {
            return Self::default();
        };
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            return Self::default();
        };
        let mut prefs = Self::default();
        if let Some(left) = value["left"].as_f64() {
            prefs.left = (left as f32).clamp(150., 420.);
        }
        if let Some(right) = value["right"].as_f64() {
            prefs.right = (right as f32).clamp(200., 620.);
        }
        if let Some(size) = value["grid_size"].as_f64() {
            prefs.grid_size = (size as f32).clamp(100., 240.);
        }
        if let Some(bookmarks) = value["bookmarks"].as_array() {
            prefs.bookmarks = bookmarks
                .iter()
                .filter_map(|item| {
                    let group = item["group"].as_str()?.to_owned();
                    let bytes = STANDARD.decode(item["path"].as_str()?).ok()?;
                    let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
                    (!group.trim().is_empty() && path.is_absolute())
                        .then_some(Bookmark { group, path })
                })
                .collect();
        }
        if let Some(groups) = value["groups"].as_array() {
            prefs.groups = groups
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .map(str::to_owned)
                .collect();
        }
        if let Some(collapsed) = value["collapsed"].as_array() {
            prefs.collapsed = collapsed
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
        if let Some(recent) = value["recent"].as_array() {
            prefs.recent = recent
                .iter()
                .filter_map(|entry| {
                    let bytes = STANDARD.decode(entry["path"].as_str()?).ok()?;
                    let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
                    if !path.is_absolute() {
                        return None;
                    }
                    Some(Recent {
                        path,
                        directory: entry["directory"].as_bool()?,
                        opened: entry["opened"].as_u64()?,
                    })
                })
                .take(48)
                .collect();
        }
        prefs.recent_commands = value["recent_commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(8)
            .map(str::to_owned)
            .collect();
        for bookmark in &prefs.bookmarks {
            if !prefs.groups.contains(&bookmark.group) {
                prefs.groups.push(bookmark.group.clone());
            }
        }
        if prefs.groups.is_empty() {
            prefs.groups.push("Favorites".into());
        }
        prefs
    }

    pub fn save(&self) -> io::Result<()> {
        let path = location().ok_or_else(|| io::Error::other("No user configuration directory"))?;
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        let bookmarks: Vec<_> = self
            .bookmarks
            .iter()
            .map(|bookmark| {
                json!({
                    "group": bookmark.group,
                    "path": STANDARD.encode(bookmark.path.as_os_str().as_bytes())
                })
            })
            .collect();
        let recent: Vec<_> = self
            .recent
            .iter()
            .map(|entry| {
                json!({
                    "path": STANDARD.encode(entry.path.as_os_str().as_bytes()),
                    "directory": entry.directory,
                    "opened": entry.opened,
                })
            })
            .collect();
        let bytes = serde_json::to_vec_pretty(&json!({
            "left": self.left, "right": self.right, "grid_size": self.grid_size, "bookmarks": bookmarks,
            "groups": self.groups, "collapsed": self.collapsed, "recent": recent, "recent_commands": self.recent_commands
        }))?;
        let temporary = parent.join(format!(".preferences-{}", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(&bytes)?;
        fs::rename(&temporary, path)
    }
}

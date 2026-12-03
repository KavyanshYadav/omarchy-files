use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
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
    pub detail_columns: super::details::ColumnSettings,
    pub bookmarks: Vec<Bookmark>,
    pub groups: Vec<String>,
    pub collapsed: Vec<String>,
    pub recent: Vec<Recent>,
    pub recent_commands: Vec<String>,
    pub start_dashboard: bool,
    pub restore_tabs: bool,
    pub details_by_default: bool,
    pub preview_at_start: bool,
    pub animations: bool,
    pub theme_mode: super::theme::ThemeMode,
    pub system_icons: bool,
    pub remember_commands: bool,
    pub share_minutes: u64,
    pub shortcuts: BTreeMap<String, String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            left: 186.,
            right: 304.,
            grid_size: 144.,
            detail_columns: super::details::ColumnSettings::default(),
            bookmarks: Vec::new(),
            groups: vec!["Favorites".into()],
            collapsed: Vec::new(),
            recent: Vec::new(),
            recent_commands: Vec::new(),
            start_dashboard: true,
            restore_tabs: true,
            details_by_default: false,
            preview_at_start: false,
            animations: true,
            theme_mode: super::theme::ThemeMode::System,
            system_icons: true,
            remember_commands: true,
            share_minutes: 120,
            shortcuts: BTreeMap::new(),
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
        for (index, column) in super::details::SortColumn::EXTRA.into_iter().enumerate() {
            let settings = &value["detail_columns"][column.key()];
            if let Some(width) = settings["width"].as_f64() {
                prefs.detail_columns.width[index] = (width as f32).clamp(column.minimum(), 420.);
            }
            if let Some(shown) = settings["shown"].as_bool() {
                prefs.detail_columns.shown[index] = shown;
            }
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
        prefs.start_dashboard = value["start_dashboard"]
            .as_bool()
            .unwrap_or(prefs.start_dashboard);
        prefs.restore_tabs = value["restore_tabs"]
            .as_bool()
            .unwrap_or(prefs.restore_tabs);
        prefs.details_by_default = value["details_by_default"]
            .as_bool()
            .unwrap_or(prefs.details_by_default);
        prefs.preview_at_start = value["preview_at_start"]
            .as_bool()
            .unwrap_or(prefs.preview_at_start);
        prefs.animations = value["animations"].as_bool().unwrap_or(prefs.animations);
        prefs.theme_mode =
            super::theme::ThemeMode::parse(value["theme_mode"].as_str().unwrap_or_default());
        prefs.system_icons = value["system_icons"]
            .as_bool()
            .unwrap_or(prefs.system_icons);
        prefs.remember_commands = value["remember_commands"]
            .as_bool()
            .unwrap_or(prefs.remember_commands);
        if !prefs.remember_commands {
            prefs.recent_commands.clear();
        }
        prefs.share_minutes = value["share_minutes"]
            .as_u64()
            .filter(|minutes| [15, 120, 240].contains(minutes))
            .unwrap_or(prefs.share_minutes);
        if let Some(shortcuts) = value["shortcuts"].as_object() {
            prefs.shortcuts = shortcuts
                .iter()
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
                .collect();
        }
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
        let detail_columns = super::details::SortColumn::EXTRA.into_iter().enumerate().map(|(index, column)| {
            (column.key(), json!({"width": self.detail_columns.width[index], "shown": self.detail_columns.shown[index]}))
        }).collect::<BTreeMap<_, _>>();
        let bytes = serde_json::to_vec_pretty(&json!({
            "left": self.left, "right": self.right, "grid_size": self.grid_size, "bookmarks": bookmarks,
            "groups": self.groups, "collapsed": self.collapsed, "recent": recent, "recent_commands": self.recent_commands,
            "detail_columns": detail_columns,
            "start_dashboard": self.start_dashboard, "restore_tabs": self.restore_tabs,
            "details_by_default": self.details_by_default, "preview_at_start": self.preview_at_start,
            "animations": self.animations, "remember_commands": self.remember_commands,
            "theme_mode": self.theme_mode.key(), "system_icons": self.system_icons,
            "share_minutes": self.share_minutes, "shortcuts": self.shortcuts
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

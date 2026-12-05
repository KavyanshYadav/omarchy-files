use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use file_engine::{
    Cancellation, Engine, Entry, EntryKind, SearchCancellation, SearchHit, SearchOptions,
    SearchQuery, Snapshot, TransferMode,
};
use gpui::{
    App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, KeyBinding, Modifiers,
    MouseButton, MouseMoveEvent, Pixels, Point, ScrollStrategy, Subscription,
    UniformListScrollHandle, Window, actions, point, px,
};
use gpuikit::input::{InputState, InputStateEvent, SubmitOn};

use super::{
    details::{self, Sort, SortColumn},
    palette::{Palette, PaletteEvent},
    selection::{FileGrid, Marquee},
};
use rustix::fs::{Mode, OFlags, open};

actions!(
    files,
    [
        NewTab,
        CloseTab,
        FocusEditor,
        CloseEditor,
        NextTab,
        TabSwitcher,
        LocationSwitcher,
        PreviousTab,
        Back,
        Forward,
        Parent,
        Refresh,
        Address,
        Filter,
        SearchNames,
        SearchText,
        Escape,
        FocusOtherPane,
        UndoRename,
        Left,
        Right,
        Up,
        Down,
        PageUp,
        PageDown,
        First,
        Last,
        Open,
        QuickLook,
        CopyFile,
        SelectAllFiles,
        ExtendUp,
        ExtendDown,
        ExtendLeft,
        ExtendRight,
        ExtractArchive,
        PasteFile,
        ToggleLayout,
        OpenPalette,
        OpenSelectionCommands,
        OpenSettings,
        ToggleTerminal,
        NewTerminalTab,
        FocusTerminal,
        ToggleVideo,
        SeekVideoBack,
        SeekVideoForward,
        FuzzyFiles,
        OpenDefaultApp,
        ReopenTab,
        GoHome,
        GoDownloads,
        RenameFile,
        NewFolder,
        TrashFile,
        CopyPath,
        MenuDismiss,
        MenuNext,
        MenuPrevious,
        MenuSelect,
        LanDismiss,
        NextSettingsSection,
        PreviousSettingsSection,
        DashboardDismiss,
        KeyHelp
    ]
);

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = files, no_json)]
pub(crate) struct TabNumber(pub usize);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Grid,
    Details,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Address,
    BookmarkGroup,
    BookmarkSelection,
    NewGroup,
    RenameGroup,
    Rename,
    BatchRename,
    CreateZip,
    NewFolder,
    NewFile,
    Filter,
    SearchNames,
    SearchText,
    FuzzyFiles,
}

pub(crate) struct SearchRow {
    pub entry: Entry,
    pub hit: SearchHit,
}

pub(crate) struct SearchResults {
    pub field: Field,
    pub query: String,
    pub rows: Vec<SearchRow>,
    pub loading: bool,
    pub capped: bool,
    previous_selection: Option<usize>,
    stop: Option<SearchCancellation>,
}

impl Drop for SearchResults {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.cancel();
        }
    }
}

enum SearchUpdate {
    Batch(Vec<SearchRow>),
    Finished { capped: bool, error: Option<String> },
}

const SEARCH_LIMIT: usize = 1000;

#[derive(Clone, Copy)]
pub(crate) enum Navigation {
    Push,
    Terminal,
    Back,
    Forward,
    Refresh,
}

#[derive(Clone)]
struct Visit {
    path: PathBuf,
    selection: Option<OsString>,
}

pub(crate) struct Tab {
    pub id: usize,
    pub terminal: Option<Entity<super::terminal::Terminal>>,
    pub media: Option<super::media::TabMedia>,
    pub(crate) editor: Option<super::editor::Editor>,
    pub terminal_only: bool,
    pub terminal_placement: super::terminal::Placement,
    pub terminal_ratio: f32,
    pub path: PathBuf,
    snapshot: Option<Arc<Snapshot>>,
    filter: Option<Vec<usize>>,
    pub(crate) sort: Sort,
    order_cancel: Option<Cancellation>,
    detail_rows: HashMap<usize, Option<details::Metadata>>,
    detail_pending: bool,
    pub query: String,
    pub results: Option<SearchResults>,
    search_revision: u64,
    pub selection: Option<usize>,
    pub marked: BTreeSet<usize>,
    anchor: Option<usize>,
    pub needs_refresh: bool,
    pub layout: Layout,
    pub scroll: UniformListScrollHandle,
    pub scroll_columns: usize,
    pub scroll_row_height: f32,
    pub restore_top: Option<usize>,
    restored_selection: Option<OsString>,
    back: Vec<Visit>,
    forward: Vec<Visit>,
    navigation: u64,
    pub reveal: Option<OsString>,
    pub reveal_many: Option<HashSet<OsString>>,
    load: Option<Cancellation>,
    filter_revision: u64,
    pub loading: bool,
    pub error: Option<String>,
}

impl Drop for Tab {
    fn drop(&mut self) {
        if let Some(cancel) = &self.order_cancel {
            cancel.request();
        }
        if let Some(load) = &self.load {
            load.request();
        }
    }
}

impl Tab {
    pub(crate) fn new(id: usize, path: PathBuf) -> Self {
        Self {
            id,
            terminal: None,
            media: None,
            editor: None,
            terminal_only: false,
            terminal_placement: super::terminal::Placement::Bottom,
            terminal_ratio: 0.40,
            path,
            snapshot: None,
            filter: None,
            sort: Sort::default(),
            order_cancel: None,
            detail_rows: HashMap::new(),
            detail_pending: false,
            query: String::new(),
            results: None,
            search_revision: 0,
            selection: None,
            marked: BTreeSet::new(),
            anchor: None,
            needs_refresh: false,
            layout: Layout::Grid,
            scroll: UniformListScrollHandle::new(),
            scroll_columns: 1,
            scroll_row_height: 38.,
            restore_top: None,
            restored_selection: None,
            back: Vec::new(),
            forward: Vec::new(),
            navigation: 0,
            reveal: None,
            reveal_many: None,
            load: None,
            filter_revision: 0,
            loading: false,
            error: None,
        }
    }

    fn from_saved(id: usize, saved: super::session::SavedTab) -> Self {
        let mut tab = Self::new(id, saved.path);
        tab.layout = if saved.details {
            Layout::Details
        } else {
            Layout::Grid
        };
        tab.sort = saved.sort;
        tab.restore_top = Some(saved.top_item);
        tab.restored_selection = saved.selection;
        tab.needs_refresh = true;
        tab
    }

    fn save(&self) -> super::session::SavedTab {
        let resting = self.results.is_none() && self.query.is_empty();
        super::session::SavedTab {
            path: self.path.clone(),
            selection: self.restored_selection.clone().or_else(|| {
                if resting {
                    self.visit().selection
                } else {
                    None
                }
            }),
            details: self.layout == Layout::Details,
            sort: self.sort,
            top_item: self.restore_top.unwrap_or_else(|| {
                if resting {
                    let scroll = self.scroll.0.borrow();
                    let row = scroll
                        .deferred_scroll_to_item
                        .as_ref()
                        .map(|deferred| deferred.item_index)
                        .unwrap_or_else(|| {
                            (-f32::from(scroll.base_handle.offset().y) / self.scroll_row_height)
                                .max(0.) as usize
                        });
                    row.saturating_mul(self.scroll_columns)
                } else {
                    0
                }
            }),
        }
    }

    pub fn is_selected(&self, index: usize) -> bool {
        if self.marked.is_empty() {
            self.selection == Some(index)
        } else {
            self.marked.contains(&index)
        }
    }

    pub fn selected_count(&self) -> usize {
        if self.marked.is_empty() {
            usize::from(self.selection.is_some())
        } else {
            self.marked.len()
        }
    }

    pub fn selected_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.marked
            .iter()
            .copied()
            .chain(self.selection.filter(|_| self.marked.is_empty()))
    }

    fn primary(&mut self, index: Option<usize>) {
        self.selection = index;
        self.anchor = index;
        self.marked.clear();
    }

    pub fn can_back(&self) -> bool {
        self.results.is_some() || !self.back.is_empty()
    }
    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn count(&self) -> usize {
        if let Some(results) = &self.results {
            return results.rows.len();
        }
        if let Some(filter) = &self.filter {
            return filter.len();
        }
        self.snapshot
            .as_ref()
            .map_or(0, |snapshot| snapshot.entries().len())
    }

    pub(crate) fn total_ready(&self) -> bool {
        self.snapshot.is_some()
    }

    pub fn total(&self) -> usize {
        self.snapshot
            .as_ref()
            .map_or(0, |snapshot| snapshot.entries().len())
    }

    pub fn entry(&self, index: usize) -> Option<&Entry> {
        if let Some(results) = &self.results {
            return results.rows.get(index).map(|row| &row.entry);
        }
        self.snapshot
            .as_ref()?
            .entries()
            .get(self.snapshot_index(index)?)
    }

    fn snapshot_index(&self, index: usize) -> Option<usize> {
        match &self.filter {
            Some(filter) => filter.get(index).copied(),
            None => Some(index),
        }
    }

    pub(crate) fn detail_metadata(&self, index: usize) -> Option<details::Metadata> {
        self.detail_rows
            .get(&self.snapshot_index(index)?)
            .copied()
            .flatten()
    }

    pub(crate) fn is_ordering(&self) -> bool {
        self.order_cancel.is_some()
    }

    pub(crate) fn path_for(&self, index: usize) -> Option<PathBuf> {
        if let Some(results) = &self.results {
            return results.rows.get(index).map(|row| row.hit.path.clone());
        }
        self.entry(index).map(|entry| self.path.join(&entry.name))
    }

    fn clear_search(&mut self) {
        if let Some(results) = self.results.take() {
            self.primary(results.previous_selection);
            self.scroll = UniformListScrollHandle::new();
            self.search_revision += 1;
        }
    }

    fn visit(&self) -> Visit {
        Visit {
            path: self.path.clone(),
            selection: self
                .selection
                .and_then(|index| self.entry(index))
                .map(|entry| entry.name.clone()),
        }
    }
}

pub(crate) enum PreviewBody {
    Text(String),
    Image,
    Video,
    Unavailable,
}

pub(crate) struct Preview {
    pub path: PathBuf,
    pub size: u64,
    pub mode: u32,
    pub body: PreviewBody,
}

pub(crate) struct FileJob {
    pub label: String,
    pub visible: bool,
    pub completed: usize,
    pub total: Option<usize>,
    pub bytes: u64,
    pub destination: PathBuf,
    pub cancel: Option<file_engine::Cancellation>,
    pub cancelling: bool,
    pub marker: Option<super::recovery::Marker>,
}

pub(crate) struct Browser {
    pub(crate) engine: Engine,
    pub home: PathBuf,
    pub prefs: super::preferences::Preferences,
    pub places: Vec<(&'static str, PathBuf)>,
    pub focus: FocusHandle,
    pub input: Entity<InputState>,
    pub field: Option<Field>,
    pub tabs: Vec<Tab>,
    pub split: Option<[usize; 2]>,
    pub active: usize,
    pub(crate) next_tab: usize,
    pub preview_open: bool,
    pub preview: Option<Result<Preview, String>>,
    pub video: Option<(PathBuf, Entity<super::media::Player>)>,
    preview_revision: u64,
    pub columns: usize,
    pub thumbnails: HashMap<PathBuf, Option<Arc<gpui::RenderImage>>>,
    thumbnail_jobs: usize,
    thumbnail_revision: u64,
    pub copied_files: Vec<PathBuf>,
    pub collection: std::collections::BTreeSet<PathBuf>,
    pub marquee: Option<Marquee>,
    pub notice: Option<String>,
    pub dashboard_open: bool,
    pub dashboard_focus: FocusHandle,
    pub storage: Option<super::dashboard::Storage>,
    pub storage_loading: bool,
    pub dashboard_all_mounts: bool,
    pub lan_open: bool,
    pub settings_section: super::settings::Section,
    pub settings_input: Entity<InputState>,
    pub settings_edit: Option<super::keymap::Shortcut>,
    pub settings_error: Option<String>,
    _settings_subscription: Subscription,
    pub lan_focus: FocusHandle,
    pub lan_password_input: Entity<InputState>,
    pub lan_password_saved: bool,
    pub lan_reveal_password: bool,
    pub lan_minutes: u64,
    pub lan_starting: bool,
    pub lan_error: Option<String>,
    pub lan_share: Option<super::lan::Share>,
    pub lan_selection: Option<Vec<PathBuf>>,
    pub lan_receive: bool,
    lan_revision: u64,
    transfer_revision: u64,
    next_job: usize,
    pub file_jobs: BTreeMap<usize, FileJob>,
    pub activity_open: bool,
    pub rename_undo: Vec<super::utilities::RenameUndo>,
    pub rename_undo_busy: bool,
    pub activity_focus: FocusHandle,
    pub activity: Vec<super::activity::Activity>,
    pub interrupted: Vec<super::recovery::Interrupted>,
    save_workspace: bool,
    preferences_revision: u64,
    preferences_pending: bool,
    pub palette: Entity<Palette>,
    pub palette_from_terminal: bool,
    pub closed_tabs: Vec<super::session::SavedTab>,
    pub menu: Option<super::commands::FileMenu>,
    pub menu_focus: FocusHandle,
    edit_target: Option<PathBuf>,
    pub editing_group: Option<String>,
    _palette_subscription: Subscription,
    _input_subscription: Subscription,
}

impl Browser {
    pub fn request_thumbnail(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.thumbnail_jobs >= 4 || self.thumbnails.contains_key(&path) {
            return;
        }
        if self.thumbnails.len() >= 256 {
            if let Some(old) = self.thumbnails.keys().next().cloned() {
                self.thumbnails.remove(&old);
            }
        }
        self.thumbnail_jobs += 1;
        self.thumbnails.insert(path.clone(), None);
        let source = path.clone();
        let revision = self.thumbnail_revision;
        let task = cx
            .background_executor()
            .spawn(async move { make_thumbnail(&source) });
        cx.spawn(async move |this, cx| {
            let image = task.await;
            let _ = this.update(cx, |browser, cx| {
                browser.thumbnail_jobs = browser.thumbnail_jobs.saturating_sub(1);
                if browser.thumbnail_revision == revision {
                    browser.thumbnails.insert(path, image);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn new(
        engine: Engine,
        home: PathBuf,
        path: PathBuf,
        restore_session: bool,
        prefs: super::preferences::Preferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let input = cx.new(|cx| InputState::new_singleline(cx).submit_on(SubmitOn::Enter));
        let input_subscription = cx.subscribe_in(&input, window, Self::input_event);
        let palette = cx.new(|cx| {
            let mut palette = Palette::new(window, cx);
            palette.set_animations(prefs.animations, cx);
            palette
        });
        let settings_input = cx.new(|cx| InputState::new_singleline(cx).submit_on(SubmitOn::Enter));
        let settings_subscription =
            cx.subscribe_in(&settings_input, window, |browser, _, event, window, cx| {
                if matches!(event, InputStateEvent::Submit) {
                    browser.save_shortcut(window, cx);
                }
            });
        let palette_subscription =
            cx.subscribe_in(&palette, window, |browser, _, event, window, cx| {
                if matches!(event, PaletteEvent::Dismissed) {
                    if browser.dashboard_open {
                        browser.dashboard_focus.focus(window, cx);
                    } else if browser.activity_open {
                        browser.activity_focus.focus(window, cx);
                    } else if browser.lan_open {
                        browser.lan_focus.focus(window, cx);
                    } else {
                        browser.focus_after_palette(window, cx);
                    }
                    cx.notify();
                }
            });
        let places = [
            "Desktop",
            "Documents",
            "Downloads",
            "Pictures",
            "Music",
            "Videos",
        ]
        .into_iter()
        .map(|name| (name, home.join(name)))
        .filter(|(_, path)| path.is_dir())
        .collect();
        let session = if restore_session {
            super::session::Session::load()
        } else {
            super::session::Session::default()
        };
        let mut tabs: Vec<_> = session
            .tabs
            .into_iter()
            .filter(|_| prefs.restore_tabs)
            .enumerate()
            .map(|(id, tab)| Tab::from_saved(id, tab))
            .collect();
        if tabs.is_empty() {
            let mut initial = Tab::new(0, path);
            if prefs.details_by_default {
                initial.layout = Layout::Details;
            }
            tabs.push(initial);
        }
        let active = session.active.min(tabs.len() - 1);
        let next_tab = tabs.len();
        let mut browser = Self {
            engine,
            home,
            preview_open: prefs.preview_at_start,
            lan_minutes: prefs.share_minutes,
            places,
            focus,
            input,
            field: None,
            active,
            next_tab,
            split: session
                .split
                .filter(|[left, right]| left != right && *left < tabs.len() && *right < tabs.len()),
            tabs,
            preview: None,
            video: None,
            preview_revision: 0,
            columns: 1,
            thumbnails: HashMap::new(),
            thumbnail_jobs: 0,
            thumbnail_revision: 0,
            copied_files: Vec::new(),
            collection: session.collection,
            marquee: None,
            notice: None,
            dashboard_open: false,
            dashboard_focus: cx.focus_handle(),
            storage: None,
            storage_loading: false,
            dashboard_all_mounts: false,
            lan_open: false,
            settings_section: super::settings::Section::General,
            settings_input,
            settings_edit: None,
            settings_error: None,
            _settings_subscription: settings_subscription,
            lan_focus: cx.focus_handle(),
            lan_password_input: cx.new(InputState::new_singleline),
            lan_password_saved: false,
            lan_reveal_password: false,
            lan_starting: false,
            lan_error: None,
            lan_share: None,
            lan_selection: None,
            lan_receive: false,
            lan_revision: 0,
            transfer_revision: 0,
            next_job: session
                .activity
                .iter()
                .map(|entry| entry.id + 1)
                .max()
                .unwrap_or_default(),
            file_jobs: BTreeMap::new(),
            activity_open: false,
            rename_undo: Vec::new(),
            rename_undo_busy: false,
            activity_focus: cx.focus_handle(),
            activity: session.activity,
            interrupted: if restore_session {
                super::recovery::interrupted()
            } else {
                Vec::new()
            },
            save_workspace: restore_session,
            preferences_revision: 0,
            preferences_pending: false,
            palette,
            palette_from_terminal: false,
            closed_tabs: if prefs.restore_tabs {
                session.closed
            } else {
                Vec::new()
            },
            menu: None,
            menu_focus: cx.focus_handle(),
            edit_target: None,
            editing_group: None,
            prefs,
            _palette_subscription: palette_subscription,
            _input_subscription: input_subscription,
        };
        browser.navigate(browser.tab().path.clone(), Navigation::Refresh, cx);
        browser.warm_other_pane(cx);
        browser
    }

    pub(crate) fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    pub(crate) fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn bind_keys(cx: &mut App) {
        Palette::bind(cx);
        super::media::Gallery::bind(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-t", NewTab, Some("Files")),
            KeyBinding::new("ctrl-w", CloseTab, Some("Files")),
            KeyBinding::new("ctrl-shift-w", CloseTab, Some("Files")),
            KeyBinding::new("ctrl-tab", NextTab, Some("Files")),
            KeyBinding::new("ctrl-tab", FocusTerminal, Some("SyncedTerminal")),
            KeyBinding::new("ctrl-tab", FocusEditor, Some("EditorSplit")),
            KeyBinding::new("ctrl-tab", NextTab, Some("EditorFull")),
            KeyBinding::new("ctrl-shift-tab", PreviousTab, Some("NvimHost")),
            KeyBinding::new("ctrl-shift-w", CloseEditor, Some("NvimHost")),
            KeyBinding::new("ctrl-shift-f7", FocusEditor, Some("NvimHost || Files")),
            KeyBinding::new("ctrl-shift-tab", PreviousTab, Some("Files")),
            KeyBinding::new("alt-left", Back, Some("Files")),
            KeyBinding::new("alt-right", Forward, Some("Files")),
            KeyBinding::new("alt-up", Parent, Some("Files")),
            KeyBinding::new("ctrl-r", Refresh, Some("Files")),
            KeyBinding::new("ctrl-h", PreviousTab, Some("Files")),
            KeyBinding::new("ctrl-l", NextTab, Some("Files")),
            KeyBinding::new("ctrl-f", SearchNames, Some("Files")),
            KeyBinding::new("ctrl-shift-f", SearchText, Some("Files")),
            KeyBinding::new("ctrl-alt-f", Filter, Some("Files")),
            KeyBinding::new("escape", Escape, Some("FileContents")),
            KeyBinding::new("tab", FocusOtherPane, Some("FileContents")),
            KeyBinding::new("ctrl-z", UndoRename, Some("FileContents")),
            KeyBinding::new("escape", Escape, Some("ActivityPanel")),
            KeyBinding::new("escape", MenuDismiss, Some("FileMenu")),
            KeyBinding::new("escape", LanDismiss, Some("LanPanel")),
            KeyBinding::new("escape", LanDismiss, Some("LanPanel > Input")),
            KeyBinding::new("ctrl-,", OpenSettings, Some("Files")),
            KeyBinding::new("ctrl-`", ToggleTerminal, Some("Files")),
            KeyBinding::new("ctrl-shift-`", NewTerminalTab, Some("Files")),
            KeyBinding::new("ctrl-shift-f6", FocusTerminal, Some("Files")),
            KeyBinding::new("t", TabSwitcher, Some("FileContents")),
            KeyBinding::new("g", LocationSwitcher, Some("FileContents")),
            KeyBinding::new("x", ToggleTerminal, Some("FileContents")),
            KeyBinding::new("shift-x", NewTerminalTab, Some("FileContents")),
            KeyBinding::new("t", TabSwitcher, Some("Dashboard")),
            KeyBinding::new("g", LocationSwitcher, Some("Dashboard")),
            KeyBinding::new("x", ToggleTerminal, Some("Dashboard")),
            KeyBinding::new("shift-x", NewTerminalTab, Some("Dashboard")),
            KeyBinding::new("s", Filter, Some("Dashboard")),
            KeyBinding::new("/", Filter, Some("Dashboard")),
            KeyBinding::new("f", SearchNames, Some("Dashboard")),
            KeyBinding::new("shift-/", KeyHelp, Some("Dashboard")),
            KeyBinding::new("?", KeyHelp, Some("Dashboard")),
            KeyBinding::new("space", ToggleVideo, Some("VideoPanel")),
            KeyBinding::new("left", SeekVideoBack, Some("VideoPanel")),
            KeyBinding::new("right", SeekVideoForward, Some("VideoPanel")),
            KeyBinding::new("ctrl-pagedown", NextSettingsSection, Some("LanPanel")),
            KeyBinding::new("ctrl-pageup", PreviousSettingsSection, Some("LanPanel")),
            KeyBinding::new("escape", DashboardDismiss, Some("Dashboard")),
            KeyBinding::new("up", MenuPrevious, Some("FileMenu")),
            KeyBinding::new("down", MenuNext, Some("FileMenu")),
            KeyBinding::new("k", MenuPrevious, Some("FileMenu")),
            KeyBinding::new("j", MenuNext, Some("FileMenu")),
            KeyBinding::new("shift-k", MenuPrevious, Some("FileMenu")),
            KeyBinding::new("shift-j", MenuNext, Some("FileMenu")),
            KeyBinding::new("enter", MenuSelect, Some("FileMenu")),
            KeyBinding::new("space", MenuSelect, Some("FileMenu")),
            KeyBinding::new("escape", Escape, Some("FileEditor > Input")),
            KeyBinding::new("left", Left, Some("FileContents")),
            KeyBinding::new("right", Right, Some("FileContents")),
            KeyBinding::new("up", Up, Some("FileContents")),
            KeyBinding::new("down", Down, Some("FileContents")),
            KeyBinding::new("home", First, Some("FileContents")),
            KeyBinding::new("pageup", PageUp, Some("FileContents")),
            KeyBinding::new("pagedown", PageDown, Some("FileContents")),
            KeyBinding::new("ctrl-u", PageUp, Some("FileContents")),
            KeyBinding::new("ctrl-d", PageDown, Some("FileContents")),
            KeyBinding::new("shift-h", Back, Some("FileContents")),
            KeyBinding::new("shift-l", Forward, Some("FileContents")),
            KeyBinding::new("end", Last, Some("FileContents")),
            KeyBinding::new("enter", Open, Some("FileContents")),
            KeyBinding::new("space", QuickLook, Some("FileContents")),
            KeyBinding::new("ctrl-alt-1", ToggleLayout, Some("Files")),
            KeyBinding::new("ctrl-shift-p", FuzzyFiles, Some("Files")),
            KeyBinding::new("f1", OpenPalette, Some("Files")),
            KeyBinding::new("shift-f10", OpenSelectionCommands, Some("FileContents")),
            KeyBinding::new("e", OpenSelectionCommands, Some("FileContents")),
            KeyBinding::new("shift-e", OpenSelectionCommands, Some("FileContents")),
            KeyBinding::new("ctrl-p", OpenPalette, Some("Files")),
            KeyBinding::new("ctrl-enter", OpenDefaultApp, Some("FileContents")),
            KeyBinding::new("ctrl-shift-t", ReopenTab, Some("Files")),
            KeyBinding::new("alt-tab", NextTab, Some("Files")),
            KeyBinding::new("alt-shift-tab", PreviousTab, Some("Files")),
            KeyBinding::new("h", Left, Some("FileContents")),
            KeyBinding::new("j", Down, Some("FileContents")),
            KeyBinding::new("k", Up, Some("FileContents")),
            KeyBinding::new("l", Right, Some("FileContents")),
            KeyBinding::new("o", Open, Some("FileContents")),
            KeyBinding::new("shift-g", Last, Some("FileContents")),
            KeyBinding::new("/", Filter, Some("FileContents")),
            KeyBinding::new("s", Filter, Some("FileContents")),
            KeyBinding::new("shift-/", KeyHelp, Some("FileContents")),
            KeyBinding::new("?", KeyHelp, Some("FileContents")),
            KeyBinding::new("f", SearchNames, Some("FileContents")),
            KeyBinding::new("i", Parent, Some("FileContents")),
            KeyBinding::new("y y", CopyFile, Some("FileContents")),
            KeyBinding::new("p", PasteFile, Some("FileContents")),
            KeyBinding::new("r", RenameFile, Some("FileContents")),
            KeyBinding::new("f2", RenameFile, Some("FileContents")),
            KeyBinding::new("d d", TrashFile, Some("FileContents")),
            KeyBinding::new("delete", TrashFile, Some("FileContents")),
            KeyBinding::new("ctrl-shift-n", NewFolder, Some("Files")),
            KeyBinding::new("ctrl-shift-c", CopyPath, Some("FileContents")),
            KeyBinding::new("ctrl-c", CopyFile, Some("FileContents")),
            KeyBinding::new("ctrl-a", SelectAllFiles, Some("FileContents")),
            KeyBinding::new("shift-up", ExtendUp, Some("FileContents")),
            KeyBinding::new("shift-down", ExtendDown, Some("FileContents")),
            KeyBinding::new("shift-left", ExtendLeft, Some("FileContents")),
            KeyBinding::new("shift-right", ExtendRight, Some("FileContents")),
            KeyBinding::new("shift-j", ExtendDown, Some("FileContents")),
            KeyBinding::new("shift-k", ExtendUp, Some("FileContents")),
            KeyBinding::new("ctrl-e", ExtractArchive, Some("FileContents")),
            KeyBinding::new("ctrl-v", PasteFile, Some("FileContents")),
        ]);
        // These editor keys belong to readline and terminal programs while the PTY has focus.
        cx.bind_keys(
            [
                "ctrl-l",
                "ctrl-f",
                "ctrl-shift-f",
                "ctrl-r",
                "ctrl-w",
                "alt-left",
                "alt-right",
                "alt-up",
            ]
            .map(|key| KeyBinding::new(key, gpui::NoAction {}, Some("EmbeddedTerminal"))),
        );
        cx.bind_keys((1..=9).map(|number| {
            KeyBinding::new(
                &format!("ctrl-{number}"),
                TabNumber(number - 1),
                Some("Files"),
            )
        }));
    }

    pub fn save_preferences(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.prefs.save() {
            self.notice = Some(format!("Could not save preferences. {error}"));
        } else {
            self.preferences_pending = false;
        }
        cx.notify();
    }

    pub fn schedule_preferences_save(&mut self, cx: &mut Context<Self>) {
        self.preferences_revision += 1;
        self.preferences_pending = true;
        let revision = self.preferences_revision;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |browser, cx| {
                if browser.preferences_revision == revision {
                    browser.save_preferences(cx);
                }
            });
        })
        .detach();
    }

    pub fn open_lan_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(super::settings::Section::Sharing, window, cx);
    }

    pub fn open_selection_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lan_receive = false;
        self.lan_selection = Some(self.selected_paths());
        self.open_lan_settings(window, cx);
    }

    pub fn open_receive_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lan_receive = true;
        self.lan_selection = None;
        self.open_lan_settings(window, cx);
    }

    pub fn close_lan_settings(&mut self, cx: &mut Context<Self>) {
        if self.lan_open {
            self.lan_open = false;
            self.lan_selection = None;
            self.lan_receive = false;
            self.lan_reveal_password = false;
            self.lan_password_input
                .update(cx, |input, cx| input.set_content_silent("", cx));
            cx.notify();
        }
    }

    pub fn update_lan_password(&mut self, remember: bool, cx: &mut Context<Self>) {
        if self.lan_starting || self.lan_share.is_some() {
            return;
        }
        let value = self.lan_password_input.read(cx).content().to_owned();
        match super::lan::save_password(&self.home, remember.then_some(value.as_str())) {
            Ok(()) => {
                self.lan_password_saved = remember;
                self.lan_error = None;
                self.lan_password_input
                    .update(cx, |input, cx| input.set_content_silent("", cx));
            }
            Err(error) => self.lan_error = Some(error.to_string()),
        }
        cx.notify();
    }

    pub fn start_lan_share(&mut self, protocol: super::lan::Protocol, cx: &mut Context<Self>) {
        if self.lan_starting || self.lan_share.is_some() {
            return;
        }
        self.lan_revision += 1;
        let revision = self.lan_revision;
        self.lan_starting = true;
        self.lan_error = None;
        let home = self.home.clone();
        let root = self.tab().path.clone();
        let minutes = self.lan_minutes;
        let selection = self.lan_selection.clone();
        let receive = self.lan_receive;
        let task = cx.background_executor().spawn(async move {
            use super::lan::Scope;
            let scope = if receive {
                Scope::Receive
            } else {
                selection.as_deref().map_or(Scope::Folder, Scope::Selection)
            };
            super::lan::start(&home, &root, protocol, scope)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let started = this
                .update(cx, |browser, cx| {
                    if browser.lan_revision != revision {
                        return false;
                    }
                    browser.lan_starting = false;
                    match result {
                        Ok(share) => browser.lan_share = Some(share),
                        Err(error) => browser.lan_error = Some(error.to_string()),
                    }
                    cx.notify();
                    browser.lan_share.is_some()
                })
                .unwrap_or(false);
            if started {
                let deadline = std::time::Instant::now() + Duration::from_secs(minutes * 60);
                loop {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let done = this
                        .update(cx, |browser, cx| {
                            if browser.lan_revision != revision {
                                return true;
                            }
                            let expired = std::time::Instant::now() >= deadline;
                            let stopped = !browser
                                .lan_share
                                .as_mut()
                                .is_some_and(|share| share.running());
                            if expired || stopped {
                                browser.stop_lan_share(cx);
                                browser.lan_error = Some(if expired {
                                    format!("Sharing stopped after {minutes} minutes.")
                                } else {
                                    "The sharing server stopped unexpectedly.".into()
                                });
                                cx.notify();
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(true);
                    if done {
                        break;
                    }
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub fn stop_lan_share(&mut self, cx: &mut Context<Self>) {
        self.lan_revision += 1;
        self.lan_starting = false;
        self.lan_share = None;
        self.lan_reveal_password = false;
        cx.notify();
    }

    pub fn toggle_bookmark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.tab().path.clone();
        if let Some(index) = self
            .prefs
            .bookmarks
            .iter()
            .position(|bookmark| bookmark.path == path)
        {
            self.prefs.bookmarks.remove(index);
            self.notice = Some("Folder removed from saved places".into());
            self.save_preferences(cx);
        } else {
            self.edit(Field::BookmarkGroup, window, cx);
        }
    }

    pub fn add_bookmarks_to_group(
        &mut self,
        paths: Vec<PathBuf>,
        group: &str,
        cx: &mut Context<Self>,
    ) {
        for path in paths.into_iter().filter(|path| path.is_dir()) {
            if let Some(existing) = self
                .prefs
                .bookmarks
                .iter_mut()
                .find(|bookmark| bookmark.path == path)
            {
                existing.group = group.to_owned();
            } else {
                self.prefs.bookmarks.push(super::preferences::Bookmark {
                    group: group.to_owned(),
                    path,
                });
            }
        }
        self.prefs.collapsed.retain(|name| name != group);
        self.save_preferences(cx);
    }

    pub fn navigate(&mut self, path: PathBuf, navigation: Navigation, cx: &mut Context<Self>) {
        if self.tab().terminal_only || self.tab().media.is_some() {
            return;
        }
        self.navigate_at(self.active, path, navigation, cx);
    }

    fn navigate_at(
        &mut self,
        index: usize,
        path: PathBuf,
        navigation: Navigation,
        cx: &mut Context<Self>,
    ) {
        if index == self.active {
            if !matches!(navigation, Navigation::Refresh | Navigation::Terminal) {
                self.dashboard_open = false;
                self.activity_open = false;
            }
            self.thumbnail_revision += 1;
            self.thumbnails.clear();
            self.marquee = None;
        }
        let tab = &mut self.tabs[index];
        if !matches!(navigation, Navigation::Refresh) {
            tab.restore_top = None;
            tab.restored_selection = None;
        }
        if matches!(navigation, Navigation::Refresh)
            && tab.snapshot.is_some()
            && tab.results.is_none()
            && tab.query.is_empty()
        {
            tab.restore_top = Some(tab.save().top_item);
        }
        tab.clear_search();
        tab.needs_refresh = false;
        tab.reveal = None;
        tab.reveal_many = None;
        if let Some(load) = tab.load.take() {
            load.request();
        }
        tab.navigation += 1;
        tab.loading = true;
        tab.error = None;
        let (id, revision) = (tab.id, tab.navigation);
        let job = self.engine.browse(path);
        self.tabs[index].load = job.as_ref().ok().map(|job| job.cancellation());
        let task = cx.background_executor().spawn(async move { job?.wait() });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |browser, cx| {
                browser.finish_navigation(id, revision, navigation, outcome, cx)
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn warm_other_pane(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.other_pane() else {
            return;
        };
        let tab = &mut self.tabs[index];
        if !tab.needs_refresh || tab.loading || tab.results.is_some() {
            return;
        }
        tab.needs_refresh = false;
        tab.loading = true;
        tab.navigation += 1;
        let (id, revision) = (tab.id, tab.navigation);
        let job = self.engine.browse(tab.path.clone());
        tab.load = job.as_ref().ok().map(|job| job.cancellation());
        let task = cx.background_executor().spawn(async move { job?.wait() });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |browser, cx| {
                browser.finish_navigation(id, revision, Navigation::Refresh, outcome, cx)
            });
        })
        .detach();
    }

    fn finish_navigation(
        &mut self,
        id: usize,
        revision: u64,
        navigation: Navigation,
        outcome: io::Result<Snapshot>,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.id == id && tab.navigation == revision)
        else {
            return;
        };
        let tab = &mut self.tabs[index];
        tab.loading = false;
        tab.load = None;
        match outcome {
            Err(error) => tab.error = Some(format!("Could not open folder. {error}")),
            Ok(snapshot) => {
                let record_visit =
                    tab.snapshot.is_none() || !matches!(navigation, Navigation::Refresh);
                let old = tab.visit();
                let selected = match navigation {
                    Navigation::Push | Navigation::Terminal => {
                        if old.path != snapshot.directory() {
                            tab.back.push(old);
                            tab.forward.clear();
                        }
                        None
                    }
                    Navigation::Back => {
                        let selected = tab.back.pop().and_then(|visit| visit.selection);
                        tab.forward.push(old);
                        selected
                    }
                    Navigation::Forward => {
                        let selected = tab.forward.pop().and_then(|visit| visit.selection);
                        tab.back.push(old);
                        selected
                    }
                    Navigation::Refresh => old.selection,
                };
                if tab.reveal.is_some() {
                    tab.restore_top = None;
                }
                let selected = tab
                    .reveal
                    .take()
                    .or_else(|| tab.restored_selection.take())
                    .or(selected);
                tab.path = snapshot.directory().to_path_buf();
                let selection = selected
                    .and_then(|name| {
                        snapshot
                            .entries()
                            .iter()
                            .position(|entry| entry.name == name)
                    })
                    .or_else(|| (!snapshot.entries().is_empty()).then_some(0));
                let revealed = tab.reveal_many.take().map(|names| {
                    snapshot
                        .entries()
                        .iter()
                        .enumerate()
                        .filter_map(|(index, entry)| names.contains(&entry.name).then_some(index))
                        .collect::<Vec<_>>()
                });
                tab.primary(selection);
                if let Some(revealed) = revealed {
                    tab.restore_top = None;
                    tab.primary(revealed.first().copied());
                    tab.marked.extend(revealed);
                }
                tab.snapshot = Some(Arc::new(snapshot));
                tab.filter = None;
                tab.query.clear();
                tab.filter_revision += 1;
                if let Some(cancel) = tab.order_cancel.take() {
                    cancel.request();
                }
                tab.detail_rows.clear();
                tab.detail_pending = false;
                tab.scroll = UniformListScrollHandle::new();
                let visited = tab.path.clone();
                let sort_needed = tab.sort != Sort::default();
                if !matches!(navigation, Navigation::Refresh | Navigation::Terminal)
                    && let Some(terminal) = &tab.terminal
                {
                    terminal.update(cx, |terminal, cx| {
                        terminal.request_directory(visited.clone(), cx)
                    });
                }
                if record_visit
                    && !(self.dashboard_open && matches!(navigation, Navigation::Refresh))
                {
                    self.record_recent(visited, true, cx);
                }
                if index == self.active {
                    self.field = None;
                    if self.tab().restore_top.is_none() {
                        self.keep_selection_visible();
                    }
                    self.refresh_preview(cx);
                }
                if sort_needed {
                    self.update_folder_order(index, true, cx);
                }
            }
        }
        cx.notify();
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.tab().results.is_some() {
            self.tab_mut().clear_search();
            self.refresh_preview(cx);
            cx.notify();
            return;
        }
        if let Some(visit) = self.tab().back.last() {
            self.navigate(visit.path.clone(), Navigation::Back, cx);
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(visit) = self.tab().forward.last() {
            self.navigate(visit.path.clone(), Navigation::Forward, cx);
        }
    }

    pub fn parent(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = self.tab().path.parent() {
            self.navigate(parent.to_path_buf(), Navigation::Push, cx);
        }
    }

    pub fn add_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_tab_at(self.tab().path.clone(), window, cx);
    }

    pub(crate) fn add_tab_at(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_tab;
        self.next_tab += 1;
        let mut tab = Tab::new(id, path.clone());
        if self.prefs.details_by_default {
            tab.layout = Layout::Details;
        }
        self.tabs.push(tab);
        self.activate_tab(self.tabs.len() - 1, window, cx);
        self.navigate(path, Navigation::Refresh, cx);
    }

    pub(crate) fn open_selected_folders_in_tabs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for path in self.selected_paths() {
            let mut tab = Tab::new(self.next_tab, path);
            if self.prefs.details_by_default {
                tab.layout = Layout::Details;
            }
            tab.needs_refresh = true;
            self.next_tab += 1;
            self.tabs.push(tab);
        }
        self.activate_tab(self.tabs.len() - 1, window, cx);
    }

    pub fn activate_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.marquee = None;
        self.close_lan_settings(cx);
        self.dashboard_open = false;
        self.activity_open = false;
        self.active = index;
        self.field = None;
        if self.tab().terminal_only {
            if let Some(terminal) = &self.tab().terminal {
                terminal.read(cx).focus.clone().focus(window, cx);
            }
        } else if matches!(self.tab().media, Some(super::media::TabMedia::Editor)) {
            if let Some(editor) = &self.tab().editor {
                editor.terminal.read(cx).focus.clone().focus(window, cx);
            }
        } else if let Some(super::media::TabMedia::Images(gallery)) = &self.tab().media {
            gallery.read(cx).focus.clone().focus(window, cx);
        } else if let Some(super::media::TabMedia::Downloads(downloads)) = &self.tab().media {
            downloads.read(cx).focus.clone().focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        if self.tab().needs_refresh && !self.tab().loading {
            self.navigate(self.tab().path.clone(), Navigation::Refresh, cx);
        }
        self.refresh_preview(cx);
        cx.notify();
    }

    pub(crate) fn focus_after_palette(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dashboard_open {
            self.dashboard_focus.focus(window, cx);
        } else if matches!(self.tab().media, Some(super::media::TabMedia::Editor))
            && let Some(editor) = &self.tab().editor
        {
            editor.terminal.read(cx).focus.clone().focus(window, cx);
        } else if let Some(super::media::TabMedia::Images(gallery)) = &self.tab().media {
            gallery.read(cx).focus.clone().focus(window, cx);
        } else if let Some(super::media::TabMedia::Downloads(downloads)) = &self.tab().media {
            downloads.read(cx).focus.clone().focus(window, cx);
        } else if (self.tab().terminal_only || self.palette_from_terminal)
            && let Some(terminal) = &self.tab().terminal
        {
            terminal.read(cx).focus.clone().focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
    }

    pub fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[index].editor.is_some() {
            self.request_editor_close(index, true, window, cx);
            return;
        }
        self.remove_tab(index, window, cx);
    }

    pub(crate) fn remove_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            self.save_session();
            window.remove_window();
            return;
        }
        if self.closed_tabs.len() >= 32 {
            self.closed_tabs.remove(0);
        }
        let tab = self.tabs.remove(index);
        if let Some(super::media::TabMedia::Images(gallery)) = &tab.media {
            for image in gallery.update(cx, |gallery, _| gallery.take_images()) {
                cx.drop_image(image, Some(window));
            }
        }
        if self.split.is_some_and(|pair| pair.contains(&tab.id)) {
            self.split = None;
        }
        if !tab.terminal_only && tab.media.is_none() {
            self.closed_tabs.push(tab.save());
        }
        if index == self.active {
            self.activate_tab(index.min(self.tabs.len() - 1), window, cx);
        } else {
            self.active -= usize::from(index < self.active);
            cx.notify();
        }
    }

    pub(crate) fn open_downloads(
        &mut self,
        to_current_folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use super::media::TabMedia;
        let directory = if self.tab().media.is_none() {
            self.tab().path.clone()
        } else {
            self.places
                .iter()
                .find(|(name, _)| *name == "Downloads")
                .map(|(_, path)| path.clone())
                .unwrap_or_else(|| self.home.clone())
        };
        let index = self
            .tabs
            .iter()
            .position(|tab| matches!(tab.media, Some(TabMedia::Downloads(_))));
        let index = index.unwrap_or_else(|| {
            let owner = cx.weak_entity();
            let downloads = cx.new(|cx| super::downloads::Downloads::new(owner, &directory, cx));
            let mut tab = Tab::new(self.next_tab, directory.clone());
            tab.media = Some(TabMedia::Downloads(downloads));
            self.next_tab += 1;
            self.tabs.push(tab);
            self.tabs.len() - 1
        });
        self.activate_tab(index, window, cx);
        if to_current_folder && let Some(TabMedia::Downloads(downloads)) = &self.tab().media {
            downloads.update(cx, |downloads, cx| {
                downloads.prepare(&directory, window, cx)
            });
        }
    }

    pub(crate) fn open_video_tab(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = path.parent() else {
            return;
        };
        let mut tab = Tab::new(self.next_tab, directory.to_owned());
        tab.media = Some(super::media::TabMedia::Video(path));
        self.next_tab += 1;
        self.tabs.push(tab);
        self.activate_tab(self.tabs.len() - 1, window, cx);
    }

    pub(crate) fn open_gallery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_path() else {
            return;
        };
        let directory_selected = self
            .tab()
            .selection
            .and_then(|index| self.tab().entry(index))
            .is_some_and(|entry| entry.kind == EntryKind::Directory);
        let (directory, start) = if directory_selected {
            (path, None)
        } else if let Some(parent) = path.parent() {
            (parent.to_owned(), Some(path))
        } else {
            return;
        };
        let owner = cx.weak_entity();
        let gallery = cx.new(|cx| super::media::Gallery::new(directory.clone(), start, owner, cx));
        let mut tab = Tab::new(self.next_tab, directory);
        tab.media = Some(super::media::TabMedia::Images(gallery));
        self.next_tab += 1;
        self.tabs.push(tab);
        self.activate_tab(self.tabs.len() - 1, window, cx);
    }

    pub(crate) fn update_video(
        &mut self,
        desired: Option<(PathBuf, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((path, compact)) = &desired
            && let Some((current, player)) = &self.video
            && current == path
        {
            if player.read(cx).is_compact() != *compact {
                player.update(cx, |player, cx| player.set_compact(*compact, cx));
            }
            return;
        }
        if let Some((_, player)) = self.video.take()
            && let Some(frame) = player.update(cx, |player, _| player.take_frame())
        {
            cx.drop_image(frame, Some(window));
        }
        if let Some((path, compact)) = desired {
            let player = cx.new(|cx| super::media::Player::new(path.clone(), compact, cx));
            self.video = Some((path, player));
        }
    }

    pub(crate) fn launch_terminal_window(&mut self, cx: &mut Context<Self>) {
        let path = self.tab().path.clone();
        let (finished, task) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = (|| {
                let mut directory = OsString::from("--dir=");
                directory.push(&path);
                let status = Command::new("xdg-terminal-exec")
                    .arg(directory)
                    .current_dir(path)
                    .status()?;
                if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other(format!(
                        "Terminal launcher exited with {status}"
                    )))
                }
            })();
            let _ = finished.try_send(result);
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Err(error)) = task.recv().await {
                let _ = this.update(cx, |browser, cx| {
                    browser.notice = Some(format!("Could not open the default terminal. {error}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn start_terminal_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.tab().path.clone();
        let mut tab = Tab::new(self.next_tab, path.clone());
        tab.terminal_only = true;
        tab.terminal = Some(self.make_terminal(path, false, self.next_tab, window, cx));
        self.next_tab += 1;
        self.tabs.push(tab);
        self.activate_tab(self.tabs.len() - 1, window, cx);
    }

    pub(crate) fn show_synced_terminal(
        &mut self,
        placement: super::terminal::Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab().terminal_only || self.tab().media.is_some() {
            return;
        }
        if self.dashboard_open || self.lan_open || self.activity_open {
            self.activate_tab(self.active, window, cx);
        }
        self.tab_mut().terminal_placement = placement;
        if self
            .tab()
            .terminal
            .as_ref()
            .is_none_or(|terminal| terminal.read(cx).ended)
        {
            let terminal =
                self.make_terminal(self.tab().path.clone(), true, self.tab().id, window, cx);
            self.tab_mut().terminal = Some(terminal);
        }
        if let Some(terminal) = &self.tab().terminal {
            terminal.read(cx).focus.clone().focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn focus_terminal_or_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.tab().terminal {
            let focus = terminal.read(cx).focus.clone();
            if focus.is_focused(window) && !self.tab().terminal_only {
                self.focus.focus(window, cx);
            } else {
                if self.dashboard_open || self.lan_open || self.activity_open {
                    self.activate_tab(self.active, window, cx);
                }
                focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().terminal_only || self.tab().media.is_some() {
            return;
        }
        if self.dashboard_open {
            self.show_synced_terminal(self.tab().terminal_placement, window, cx);
            return;
        }
        if self.tab().terminal.is_some() {
            self.close_terminal_pane(window, cx);
        } else {
            self.show_synced_terminal(self.tab().terminal_placement, window, cx);
        }
    }

    pub(crate) fn close_terminal_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().terminal_only {
            self.close_tab(self.active, window, cx);
        } else {
            self.tab_mut().terminal = None;
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    fn make_terminal(
        &self,
        directory: PathBuf,
        linked: bool,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<super::terminal::Terminal> {
        let browser = cx.weak_entity();
        cx.new(|cx| {
            let terminal =
                super::terminal::Terminal::new(directory.clone(), linked, tab, browser.clone(), cx)
                    .unwrap_or_else(|error| {
                        super::terminal::Terminal::failed(directory, error, cx)
                    });
            let redraw =
                move |_: &mut super::terminal::Terminal,
                      _: &mut Window,
                      cx: &mut Context<super::terminal::Terminal>| {
                    let _ = browser.update(cx, |_, cx| cx.notify());
                    cx.notify();
                };
            cx.on_focus(&terminal.focus, window, redraw.clone())
                .detach();
            cx.on_blur(&terminal.focus, window, redraw).detach();
            terminal
        })
    }

    pub(crate) fn follow_terminal(&mut self, id: usize, path: PathBuf, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let tab = &self.tabs[index];
        if tab.terminal_only || tab.terminal.is_none() || tab.path == path || tab.loading {
            return;
        }
        self.navigate_at(index, path, Navigation::Terminal, cx);
    }

    pub fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.closed_tabs.pop() {
            self.tabs.push(Tab::from_saved(self.next_tab, tab));
            self.next_tab += 1;
            self.activate_tab(self.tabs.len() - 1, window, cx);
        }
    }

    pub fn save_session(&self) {
        if self.preferences_pending
            && let Err(error) = self.prefs.save()
        {
            eprintln!("Could not save Files preferences: {error}");
        }
        if !self.save_workspace {
            return;
        }
        let file_tabs: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| !tab.terminal_only && tab.media.is_none())
            .collect();
        let active = file_tabs
            .iter()
            .position(|tab| tab.id == self.tab().id)
            .unwrap_or_else(|| {
                self.tabs[..self.active]
                    .iter()
                    .filter(|tab| !tab.terminal_only && tab.media.is_none())
                    .count()
                    .saturating_sub(1)
            });
        let session = super::session::Session {
            tabs: file_tabs.iter().map(|tab| tab.save()).collect(),
            active,
            split: self.split.and_then(|[left, right]| Some([
                file_tabs.iter().position(|tab| tab.id == left)?,
                file_tabs.iter().position(|tab| tab.id == right)?,
            ])),
            collection: self.collection.clone(),
            activity: self.file_jobs.values().rev().filter(|job| job.marker.is_none()).map(|job| super::activity::Activity {
                    id: 0,
                label: job.label.clone(),
                destination: job.destination.clone(),
                message: "Interrupted when Files closed. Inspect the destination for completed items.".into(),
                outputs: HashSet::new(),
                retry: Vec::new(),
                mode: TransferMode::Copy,
            }).chain(self.activity.iter().cloned()).take(24).collect(),
            closed: self
                .closed_tabs
                .iter()
                .map(|tab| super::session::SavedTab {
                    path: tab.path.clone(),
                    selection: tab.selection.clone(),
                    top_item: tab.top_item,
                    details: tab.details,
                    sort: tab.sort,
                })
                .collect(),
        };
        if let Err(error) = session.save() {
            eprintln!("Could not save Files session: {error}");
        }
    }

    pub fn step_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let index = (self.active as isize + delta).rem_euclid(self.tabs.len() as isize) as usize;
        self.activate_tab(index, window, cx);
    }

    pub fn edit(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        self.dashboard_open = false;
        self.activity_open = false;
        self.close_lan_settings(cx);
        let value = match field {
            Field::Address => self.tab().path.to_string_lossy().into_owned(),
            Field::BookmarkGroup => "Favorites".into(),
            Field::BookmarkSelection => {
                self.edit_target = self.selected_path();
                "Favorites".into()
            }
            Field::NewGroup | Field::BatchRename => String::new(),
            Field::CreateZip => "Archive.zip".into(),
            Field::RenameGroup => self.editing_group.clone().unwrap_or_default(),
            Field::Rename => {
                let Some(path) = self.selected_path() else {
                    return;
                };
                let Some(name) = path.file_name().and_then(OsStr::to_str) else {
                    self.notice = Some("This filename cannot be edited as text.".into());
                    cx.notify();
                    return;
                };
                let name = name.to_owned();
                self.edit_target = Some(path);
                name
            }
            Field::NewFolder | Field::NewFile => {
                self.edit_target = Some(self.tab().path.clone());
                String::new()
            }
            Field::Filter => {
                self.tab_mut().clear_search();
                self.tab().query.clone()
            }
            Field::SearchNames | Field::SearchText | Field::FuzzyFiles => self
                .tab()
                .results
                .as_ref()
                .map_or_else(String::new, |results| results.query.clone()),
        };
        if !matches!(
            field,
            Field::Rename | Field::NewFolder | Field::NewFile | Field::BookmarkSelection
        ) {
            self.edit_target = None;
        }
        self.menu = None;
        self.field = Some(field);
        self.input.update(cx, |input, cx| {
            input.set_content_silent(value, cx);
            let focus = input.focus_handle(cx);
            focus.focus(window, cx);
            if field != Field::Filter {
                input.select_all(&Default::default(), window, cx);
            }
        });
        cx.notify();
    }

    fn input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputStateEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (self.field, event) {
            (Some(field @ (Field::BatchRename | Field::CreateZip)), InputStateEvent::Submit) => {
                let name = input.read(cx).content().to_owned();
                if let Err(error) = validate_filename(&name) {
                    self.notice = Some(error.to_string());
                    cx.notify();
                    return;
                }
                self.field = None;
                self.focus.focus(window, cx);
                if field == Field::BatchRename {
                    self.preview_batch_rename(&name, window, cx);
                } else {
                    self.create_zip(name, cx);
                }
            }
            (
                Some(field @ (Field::Rename | Field::NewFolder | Field::NewFile)),
                InputStateEvent::Submit,
            ) => {
                let name = input.read(cx).content().to_owned();
                if let Err(error) = validate_filename(&name) {
                    self.notice = Some(error.to_string());
                    cx.notify();
                    return;
                }
                self.field = None;
                self.focus.focus(window, cx);
                if let Some(target) = self.edit_target.take() {
                    self.submit_file_edit(field, target, name, cx);
                }
            }
            (Some(field @ (Field::NewGroup | Field::RenameGroup)), InputStateEvent::Submit) => {
                let name = input.read(cx).content().trim().to_owned();
                if name.is_empty()
                    || (self.prefs.groups.contains(&name)
                        && self.editing_group.as_deref() != Some(name.as_str()))
                {
                    self.notice = Some("Enter a unique group name.".into());
                    cx.notify();
                    return;
                }
                if field == Field::NewGroup {
                    self.prefs.groups.push(name);
                } else if let Some(old) = self.editing_group.take() {
                    for group in &mut self.prefs.groups {
                        if *group == old {
                            *group = name.clone();
                        }
                    }
                    for bookmark in &mut self.prefs.bookmarks {
                        if bookmark.group == old {
                            bookmark.group = name.clone();
                        }
                    }
                    for group in &mut self.prefs.collapsed {
                        if *group == old {
                            *group = name.clone();
                        }
                    }
                }
                self.field = None;
                self.focus.focus(window, cx);
                self.save_preferences(cx);
            }
            (
                Some(field @ (Field::BookmarkGroup | Field::BookmarkSelection)),
                InputStateEvent::Submit,
            ) => {
                let group = input.read(cx).content().trim().to_owned();
                if group.is_empty() {
                    self.notice = Some("Enter a group name.".into());
                    cx.notify();
                    return;
                }
                let path = if field == Field::BookmarkSelection {
                    let Some(path) = self.edit_target.take() else {
                        return;
                    };
                    path
                } else {
                    self.tab().path.clone()
                };
                if !self.prefs.groups.contains(&group) {
                    self.prefs.groups.push(group.clone());
                }
                self.prefs.collapsed.retain(|name| name != &group);
                if let Some(existing) = self
                    .prefs
                    .bookmarks
                    .iter_mut()
                    .find(|bookmark| bookmark.path == path)
                {
                    existing.group = group;
                } else {
                    self.prefs
                        .bookmarks
                        .push(super::preferences::Bookmark { group, path });
                }
                self.field = None;
                self.focus.focus(window, cx);
                self.save_preferences(cx);
            }
            (Some(Field::Address), InputStateEvent::Submit) => {
                let value = input.read(cx).content();
                let path = match value {
                    "~" => self.home.clone(),
                    value => value.strip_prefix("~/").map_or_else(
                        || self.tab().path.join(value),
                        |relative| self.home.join(relative),
                    ),
                };
                self.field = None;
                self.focus.focus(window, cx);
                self.navigate(path, Navigation::Push, cx);
            }
            (
                Some(field @ (Field::SearchNames | Field::SearchText | Field::FuzzyFiles)),
                InputStateEvent::Submit,
            ) => {
                let query = input.read(cx).content().trim().to_owned();
                if !query.is_empty() {
                    self.field = None;
                    self.focus.focus(window, cx);
                    self.search(field, query, cx);
                }
            }
            (Some(Field::Filter), InputStateEvent::TextChanged) => {
                self.filter(input.read(cx).content().to_owned(), cx);
            }
            (Some(Field::Filter), InputStateEvent::Submit) => {
                self.field = None;
                self.focus.focus(window, cx);
                cx.notify();
            }
            _ => {}
        }
    }

    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.activity_open {
            self.activity_open = false;
            self.focus.focus(window, cx);
        } else if let Some(field) = self.field.take() {
            self.edit_target = None;
            if field == Field::Filter {
                self.filter(String::new(), cx);
            }
            self.focus.focus(window, cx);
        } else if self.preview_open {
            self.toggle_preview(cx);
        } else if self.tab().results.is_some() {
            self.tab_mut().clear_search();
            self.refresh_preview(cx);
        } else if !self.tab().query.is_empty() {
            self.filter(String::new(), cx);
        }
        cx.notify();
    }

    fn search(&mut self, field: Field, query: String, cx: &mut Context<Self>) {
        let tab = self.tab_mut();
        tab.clear_search();
        tab.search_revision += 1;
        tab.filter_revision += 1;
        let (id, revision) = (tab.id, tab.search_revision);
        let root = tab.path.clone();
        let request = match field {
            Field::SearchText => SearchQuery::Text {
                root,
                query: query.clone().into(),
                regex: false,
                options: SearchOptions::default(),
            },
            Field::FuzzyFiles => {
                let Some(snapshot) = tab.snapshot.clone() else {
                    return;
                };
                SearchQuery::Fuzzy {
                    snapshot,
                    query: query.clone(),
                    limit: 100,
                }
            }
            _ => SearchQuery::Names {
                root,
                query: query.clone().into(),
                options: SearchOptions::default(),
            },
        };
        let stream = match self.engine.search(request) {
            Ok(stream) => stream,
            Err(error) => {
                self.set_error(error.to_string(), cx);
                return;
            }
        };
        let tab = self.tab_mut();
        tab.results = Some(SearchResults {
            field,
            query,
            rows: Vec::new(),
            loading: true,
            capped: false,
            previous_selection: tab.selection,
            stop: stream.cancellation(),
        });
        tab.primary(None);
        tab.error = None;
        tab.scroll = UniformListScrollHandle::new();
        self.refresh_preview(cx);
        let (sender, receiver) = async_channel::bounded(8);
        cx.background_executor()
            .spawn(async move {
                let mut stream = stream;
                let mut batch = Vec::new();
                let mut count = 0;
                let mut error = None;
                let mut capped = false;
                for item in &mut stream {
                    let hit = match item {
                        Ok(hit) => hit,
                        Err(failure) => {
                            error = Some(failure.to_string());
                            break;
                        }
                    };
                    if count == SEARCH_LIMIT {
                        capped = true;
                        break;
                    }
                    let name = hit
                        .path
                        .file_name()
                        .unwrap_or(hit.path.as_os_str())
                        .to_owned();
                    let kind =
                        fs::symlink_metadata(&hit.path)
                            .ok()
                            .map_or(EntryKind::Other, |metadata| {
                                if metadata.is_dir() {
                                    EntryKind::Directory
                                } else if metadata.is_file() {
                                    EntryKind::File
                                } else if metadata.is_symlink() {
                                    EntryKind::Symlink
                                } else {
                                    EntryKind::Other
                                }
                            });
                    batch.push(SearchRow {
                        entry: Entry { name, kind },
                        hit,
                    });
                    count += 1;
                    if (count == 1 || batch.len() >= 48)
                        && sender
                            .send_blocking(SearchUpdate::Batch(std::mem::take(&mut batch)))
                            .is_err()
                    {
                        return;
                    }
                }
                drop(stream);
                if !batch.is_empty() {
                    let _ = sender.send_blocking(SearchUpdate::Batch(batch));
                }
                let _ = sender.send_blocking(SearchUpdate::Finished { capped, error });
            })
            .detach();
        cx.spawn(async move |this, cx| {
            while let Ok(update) = receiver.recv().await {
                let applied = this.update(cx, |browser, cx| {
                    let Some(index) = browser
                        .tabs
                        .iter()
                        .position(|tab| tab.id == id && tab.search_revision == revision)
                    else {
                        return false;
                    };
                    let tab = &mut browser.tabs[index];
                    let Some(results) = &mut tab.results else {
                        return false;
                    };
                    let mut selected = false;
                    match update {
                        SearchUpdate::Batch(rows) => {
                            results.rows.extend(rows);
                            if tab.selection.is_none() {
                                tab.primary(Some(0));
                                selected = true;
                            }
                        }
                        SearchUpdate::Finished { capped, error } => {
                            results.loading = false;
                            results.capped = capped;
                            results.stop = None;
                            tab.error = error;
                        }
                    }
                    if selected && index == browser.active {
                        browser.refresh_preview(cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(applied, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn filter(&mut self, query: String, cx: &mut Context<Self>) {
        self.tab_mut().query = query;
        self.update_folder_order(self.active, false, cx);
    }

    pub(crate) fn sort_folder(&mut self, sort: Sort, cx: &mut Context<Self>) {
        if self.tab().results.is_some() || self.tab().sort == sort {
            return;
        }
        self.tab_mut().sort = sort;
        self.marquee = None;
        self.update_folder_order(self.active, true, cx);
    }

    pub(crate) fn sort_column(&mut self, column: SortColumn, cx: &mut Context<Self>) {
        let sort = self.tab().sort;
        let descending = if column == sort.column {
            !sort.descending
        } else {
            matches!(column, SortColumn::Modified | SortColumn::Size)
        };
        self.sort_folder(Sort { column, descending }, cx);
    }

    fn update_folder_order(&mut self, index: usize, preserve: bool, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[index];
        let Some(snapshot) = tab.snapshot.clone() else {
            cx.notify();
            return;
        };
        if let Some(cancel) = tab.order_cancel.take() {
            cancel.request();
        }
        let cancel = Cancellation::default();
        tab.order_cancel = Some(cancel.clone());
        tab.filter_revision += 1;
        let (id, revision, sort, query) =
            (tab.id, tab.filter_revision, tab.sort, tab.query.clone());
        let task = cx
            .background_executor()
            .spawn(async move { details::order(&snapshot, &query, sort, &cancel) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |browser, cx| {
                let Some(index) = browser
                    .tabs
                    .iter()
                    .position(|tab| tab.id == id && tab.filter_revision == revision)
                else {
                    return;
                };
                let tab = &mut browser.tabs[index];
                tab.order_cancel = None;
                if let Ok(order) = result {
                    if preserve && tab.results.is_none() {
                        let selection = tab.selection.and_then(|index| tab.snapshot_index(index));
                        let anchor = tab.anchor.and_then(|index| tab.snapshot_index(index));
                        let marked = tab
                            .marked
                            .iter()
                            .filter_map(|index| tab.snapshot_index(*index))
                            .collect::<BTreeSet<_>>();
                        tab.filter = order;
                        if let Some(order) = &tab.filter {
                            tab.selection = selection.and_then(|physical| {
                                order.iter().position(|index| *index == physical)
                            });
                            tab.anchor = anchor.and_then(|physical| {
                                order.iter().position(|index| *index == physical)
                            });
                            tab.marked = if marked.is_empty() {
                                marked
                            } else {
                                order
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(position, physical)| {
                                        marked.contains(physical).then_some(position)
                                    })
                                    .collect()
                            };
                        } else {
                            tab.selection = selection;
                            tab.anchor = anchor;
                            tab.marked = marked;
                        }
                    } else {
                        tab.filter = order;
                        if tab.results.is_none() {
                            tab.primary((tab.count() > 0).then_some(0));
                        }
                    }
                    if tab.results.is_none() {
                        tab.scroll = UniformListScrollHandle::new();
                    }
                }
                if index == browser.active {
                    if browser.tab().restore_top.is_none() {
                        browser.keep_selection_visible();
                    }
                    if !preserve {
                        browser.refresh_preview(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn request_details(
        &mut self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tab_mut();
        if tab.detail_pending || tab.results.is_some() {
            return;
        }
        let Some(snapshot) = tab.snapshot.clone() else {
            return;
        };
        let indices: Vec<_> = range
            .filter_map(|index| tab.snapshot_index(index))
            .filter(|index| !tab.detail_rows.contains_key(index))
            .take(96)
            .collect();
        if indices.is_empty() {
            return;
        }
        if tab.detail_rows.len() > 2048 {
            tab.detail_rows.clear();
        }
        tab.detail_pending = true;
        let id = tab.id;
        let source = snapshot.clone();
        let task = cx.background_executor().spawn(async move {
            indices
                .into_iter()
                .map(|index| (index, details::Metadata::read(&source, index)))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let rows = task.await;
            let _ = this.update(cx, |browser, cx| {
                let Some(tab) = browser.tabs.iter_mut().find(|tab| {
                    tab.id == id
                        && tab
                            .snapshot
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &snapshot))
                }) else {
                    return;
                };
                tab.detail_pending = false;
                tab.detail_rows.extend(rows);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        if self.tab().layout != layout {
            let tab = self.tab_mut();
            tab.layout = layout;
            tab.scroll = UniformListScrollHandle::new();
            cx.notify();
        }
    }

    pub fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(last) = self.tab().count().checked_sub(1) else {
            return;
        };
        let index = self
            .tab()
            .selection
            .unwrap_or(0)
            .saturating_add_signed(delta)
            .min(last);
        self.select(index, cx);
    }

    pub fn move_page(&mut self, direction: isize, window: &Window, cx: &mut Context<Self>) {
        let height = f32::from(window.viewport_size().height);
        let row = if self.tab().layout == Layout::Grid && self.tab().results.is_none() {
            self.prefs.grid_size + 22.
        } else {
            38.
        };
        let half_page = ((height - 217.).max(row) / row / 2.).floor().max(1.) as isize;
        self.move_selection(direction * half_page * self.columns as isize, cx);
    }

    pub fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tab().count() {
            self.tab_mut().primary(Some(index));
            self.keep_selection_visible();
            self.refresh_preview(cx);
            cx.notify();
        }
    }

    pub fn click_file(&mut self, index: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.notice = None;
        let tab = self.tab_mut();
        if index >= tab.count() {
            return;
        }
        if modifiers.shift {
            let anchor = tab.anchor.or(tab.selection).unwrap_or(index);
            tab.anchor = Some(anchor);
            if !modifiers.control {
                tab.marked.clear();
            }
            tab.marked.extend(anchor.min(index)..=anchor.max(index));
            tab.selection = Some(index);
        } else if modifiers.control {
            if tab.marked.is_empty() {
                tab.marked.extend(tab.selection);
            }
            if !tab.marked.remove(&index) {
                tab.marked.insert(index);
                tab.selection = Some(index);
            } else if tab.selection == Some(index) {
                tab.selection = tab.marked.iter().next_back().copied();
            }
            tab.anchor = tab.selection;
        } else {
            tab.primary(Some(index));
        }
        self.keep_selection_visible();
        self.refresh_preview(cx);
        cx.notify();
    }

    pub fn extend_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(last) = self.tab().count().checked_sub(1) else {
            return;
        };
        let index = self
            .tab()
            .selection
            .unwrap_or(0)
            .saturating_add_signed(delta)
            .min(last);
        self.click_file(
            index,
            Modifiers {
                shift: true,
                ..Default::default()
            },
            cx,
        );
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        let tab = self.tab_mut();
        let count = tab.count();
        if count == 0 {
            return;
        }
        tab.selection.get_or_insert(0);
        tab.anchor = tab.selection;
        tab.marked = (0..count).collect();
        self.refresh_preview(cx);
        cx.notify();
    }

    pub fn start_marquee(
        &mut self,
        position: Point<Pixels>,
        additive: bool,
        grid: FileGrid,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tab();
        let scroll = tab.scroll.0.borrow().base_handle.clone();
        let viewport = scroll.bounds();
        if !viewport.contains(&position) {
            return;
        }
        let origin = position - viewport.origin - scroll.offset();
        if grid.item_at(origin, tab.count()).is_some() {
            return;
        }
        let base = if additive {
            tab.selected_indices().collect()
        } else {
            BTreeSet::new()
        };
        self.marquee = Some(Marquee {
            tab: tab.id,
            start: origin,
            end: origin,
            pressed_at: position,
            base,
            active: false,
        });
        self.notice = None;
        if !additive {
            self.tab_mut().primary(None);
            self.refresh_preview(cx);
        }
        cx.notify();
    }

    pub fn update_marquee(
        &mut self,
        mouse: &MouseMoveEvent,
        grid: FileGrid,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.marquee.as_ref() else {
            return;
        };
        let tab = self.tab();
        if mouse.pressed_button != Some(MouseButton::Left) || state.tab != tab.id {
            self.finish_marquee(cx);
            return;
        }
        let (count, id) = (tab.count(), tab.id);
        let scroll = tab.scroll.0.borrow().base_handle.clone();
        let viewport = scroll.bounds();
        let state = self.marquee.as_mut().unwrap();
        let delta = mouse.position - state.pressed_at;
        state.active |= delta.x.abs().max(delta.y.abs()) >= px(4.);
        if !state.active {
            return;
        }
        let offset = scroll.offset();
        let edge = px(22.);
        let dy = if mouse.position.y < viewport.top() + edge {
            px(10.)
        } else if mouse.position.y > viewport.bottom() - edge {
            px(-10.)
        } else {
            px(0.)
        };
        scroll.set_offset(point(
            offset.x,
            (offset.y + dy).clamp(-scroll.max_offset().y, px(0.)),
        ));
        let clamped = point(
            mouse.position.x.clamp(viewport.left(), viewport.right()),
            mouse.position.y.clamp(viewport.top(), viewport.bottom()),
        );
        state.end = clamped - viewport.origin - scroll.offset();
        let mut next = state.base.clone();
        next.extend(grid.intersects(state.bounds(), count));
        let tab = self.tab_mut();
        if tab.id == id {
            tab.selection = next.iter().next().copied();
            tab.anchor = tab.selection;
            tab.marked = next;
        }
        cx.notify();
    }

    pub fn finish_marquee(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.marquee.take() {
            if state.active {
                self.refresh_preview(cx);
            }
            cx.notify();
        }
    }

    pub fn marquee_bounds(&self) -> Option<Bounds<Pixels>> {
        let state = self
            .marquee
            .as_ref()
            .filter(|state| state.tab == self.tab().id && state.active)?;
        let scroll = self.tab().scroll.0.borrow().base_handle.clone();
        let area = state.bounds();
        let offset = scroll.offset();
        let limit = scroll.bounds().size;
        let top_left = area.origin + offset;
        let bottom_right = area.bottom_right() + offset;
        Some(Bounds::from_corners(
            point(
                top_left.x.clamp(px(0.), limit.width),
                top_left.y.clamp(px(0.), limit.height),
            ),
            point(
                bottom_right.x.clamp(px(0.), limit.width),
                bottom_right.y.clamp(px(0.), limit.height),
            ),
        ))
    }

    fn keep_selection_visible(&self) {
        if let Some(index) = self.tab().selection {
            self.tab()
                .scroll
                .scroll_to_item(index / self.columns.max(1), ScrollStrategy::Nearest);
        }
    }

    pub fn open_selection(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self
            .tab()
            .selection
            .and_then(|index| self.tab().entry(index))
        else {
            return;
        };
        let path = self
            .tab()
            .selection
            .and_then(|index| self.tab().path_for(index))
            .unwrap();
        if entry.kind == EntryKind::Directory {
            self.navigate(path, Navigation::Push, cx);
        } else if entry.kind == EntryKind::Symlink {
            let task = cx.background_executor().spawn(async move {
                fs::metadata(&path).map(|metadata| (path, metadata.is_dir()))
            });
            let id = self.tab().id;
            let revision = self.tab().navigation;
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |browser, cx| {
                    if browser.tab().id != id || browser.tab().navigation != revision {
                        return;
                    }
                    match result {
                        Ok((path, true)) => browser.navigate(path, Navigation::Push, cx),
                        Ok((path, false)) => browser.open_external(path, cx),
                        Err(error) => browser.set_error(error.to_string(), cx),
                    }
                });
            })
            .detach();
        } else {
            self.open_external(path, cx);
        }
    }

    pub(crate) fn open_external(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let id = self.tab().id;
        let target = path.clone();
        let task = cx.background_executor().spawn(async move {
            let mut default = Command::new("xdg-open");
            default.arg(&target);
            let app = image_path(&target)
                .then(|| default_image_handler(&target))
                .flatten();
            open_with_image_playlist(&target, app.as_deref(), default)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |browser, cx| match result {
                Ok(()) => browser.record_recent(path, false, cx),
                Err(error) => {
                    if let Some(tab) = browser.tabs.iter_mut().find(|tab| tab.id == id) {
                        tab.error = Some(error.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn selected_path(&self) -> Option<PathBuf> {
        let tab = self.tab();
        tab.selection.and_then(|index| tab.path_for(index))
    }

    pub(crate) fn copy_selection_text(&mut self, name_only: bool, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let names = paths
            .iter()
            .map(|path| {
                let value = if name_only {
                    path.file_name()?
                } else {
                    path.as_os_str()
                };
                value.to_str()
            })
            .collect::<Option<Vec<_>>>();
        self.notice = Some(if let Some(names) = names {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(names.join("\n")));
            let label = if name_only { "filename" } else { "path" };
            format!(
                "Copied {} {label}{}",
                names.len(),
                if names.len() == 1 { "" } else { "s" }
            )
        } else {
            "The selection contains a filename that cannot be copied as text.".into()
        });
        cx.notify();
    }

    pub(crate) fn launch_handler(&mut self, app: String, path: PathBuf, cx: &mut Context<Self>) {
        let job = cx.background_executor().spawn(async move {
            let mut default = Command::new("gtk-launch");
            default.arg(&app).arg(&path);
            open_with_image_playlist(&path, Some(&app), default)
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = job.await {
                let _ = this.update(cx, |browser, cx| browser.set_error(error.to_string(), cx));
            }
        })
        .detach();
    }

    pub(crate) fn copy_checksum(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected_path() else {
            return;
        };
        self.notice = Some("Calculating SHA-256…".into());
        cx.notify();
        let job = self.engine.run_extension(move |_| {
            let output = Command::new("sha256sum")
                .arg("--zero")
                .arg("--")
                .arg(path)
                .output()?;
            if !output.status.success() {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                ));
            }
            let digest = output
                .stdout
                .get(..64)
                .filter(|bytes| bytes.iter().all(u8::is_ascii_hexdigit))
                .ok_or_else(|| io::Error::other("Could not read the SHA-256 digest."))?;
            String::from_utf8(digest.to_vec()).map_err(io::Error::other)
        });
        let task = cx.background_executor().spawn(async move { job?.wait() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |browser, cx| {
                browser.notice = Some(match result {
                    Ok(digest) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(digest));
                        "SHA-256 copied".into()
                    }
                    Err(error) => error.to_string(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn trash_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let folder = self.tab().path.clone();
        self.file_operation(
            folder,
            "Moved selection to Trash",
            move || {
                for batch in paths.chunks(128) {
                    let result = Command::new("gio")
                        .arg("trash")
                        .arg("--")
                        .args(batch)
                        .output()?;
                    if !result.status.success() {
                        return Err(io::Error::other(
                            String::from_utf8_lossy(&result.stderr).trim().to_owned(),
                        ));
                    }
                }
                Ok(None)
            },
            cx,
        );
    }

    fn submit_file_edit(
        &mut self,
        field: Field,
        target: PathBuf,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let parent = match field {
            Field::Rename => match target.parent() {
                Some(parent) => parent.to_owned(),
                None => return,
            },
            Field::NewFolder | Field::NewFile => target.clone(),
            _ => return,
        };
        let destination = parent.join(&name);
        if field == Field::Rename {
            if target != destination {
                self.run_batch_rename(parent, vec![(target, destination)], cx);
            }
            return;
        }
        self.file_operation(
            parent,
            "File operation completed",
            move || {
                match field {
                    Field::NewFolder => fs::create_dir(&destination)?,
                    Field::NewFile => {
                        fs::OpenOptions::new()
                            .create_new(true)
                            .write(true)
                            .open(&destination)?;
                    }
                    _ => {}
                }
                Ok(Some(name.into()))
            },
            cx,
        );
    }

    fn file_operation(
        &mut self,
        folder: PathBuf,
        success: &'static str,
        operation: impl FnOnce() -> io::Result<Option<OsString>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.engine.run_extension(move |cancel| {
            cancel.check()?;
            operation()
        });
        let task = cx.background_executor().spawn(async move { job?.wait() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |browser, cx| {
                match result {
                    Ok(reveal) => {
                        browser.notice = Some(success.into());
                        if !browser.tab().loading {
                            let active = browser.tab();
                            if let Some((field, query)) = active
                                .results
                                .as_ref()
                                .filter(|_| folder.starts_with(&active.path))
                                .map(|results| (results.field, results.query.clone()))
                            {
                                browser.search(field, query, cx);
                            } else if active.path == folder {
                                browser.navigate(folder, Navigation::Refresh, cx);
                                browser.tab_mut().reveal = reveal;
                            }
                        }
                    }
                    Err(error) => browser.notice = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.tab_mut().error = Some(message);
        cx.notify();
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        let tab = self.tab();
        tab.selected_indices()
            .filter_map(|index| tab.path_for(index))
            .collect()
    }

    pub fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        self.notice = Some(format!("Ready to paste {} items", paths.len()));
        self.copied_files = paths;
        cx.notify();
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        self.transfer_files(
            self.copied_files.clone(),
            self.tab().path.clone(),
            TransferMode::Copy,
            cx,
        );
    }

    pub(crate) fn track_file_job(
        &mut self,
        label: String,
        destination: PathBuf,
        total: Option<usize>,
        cancel: Option<file_engine::Cancellation>,
        restart: Option<super::recovery::Restart>,
        cx: &mut Context<Self>,
    ) -> usize {
        let id = self.next_job;
        self.next_job += 1;
        let marker = cancel.as_ref().and_then(|_| {
            match super::recovery::Marker::write(id, &label, &destination, restart.as_ref()) {
                Ok(marker) => Some(marker),
                Err(error) => {
                    eprintln!("Could not write job recovery record: {error}");
                    None
                }
            }
        });
        self.file_jobs.insert(
            id,
            FileJob {
                label,
                visible: false,
                completed: 0,
                total,
                bytes: 0,
                destination,
                cancel,
                cancelling: false,
                marker,
            },
        );
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            let _ = this.update(cx, |browser, cx| {
                if let Some(job) = browser.file_jobs.get_mut(&id) {
                    job.visible = true;
                    cx.notify();
                }
            });
        })
        .detach();
        id
    }

    pub fn transfer_files(
        &mut self,
        paths: Vec<PathBuf>,
        folder: PathBuf,
        mode: TransferMode,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let parents: HashSet<_> = paths
            .iter()
            .filter_map(|path| path.parent().map(Path::to_path_buf))
            .collect();
        let total = paths.len();
        let label = match mode {
            TransferMode::Copy => "Copying",
            TransferMode::Auto => "Transferring",
            TransferMode::Move => "Moving",
            TransferMode::CopyKeepBoth => "Copying · Keep both",
        };
        self.transfer_revision += 1;
        let revision = self.transfer_revision;
        self.notice = Some(format!("Transferring {total} items…"));
        let bytes = Arc::new(AtomicU64::new(0));
        let completed = Arc::new(AtomicUsize::new(0));
        let finished = Arc::new(AtomicBool::new(false));
        let (worker_bytes, worker_completed) = (bytes.clone(), completed.clone());
        let restart = (mode == TransferMode::Copy && paths.len() <= 4096)
            .then(|| super::recovery::Restart::Copy(paths.clone()));
        let job =
            self.engine
                .transfer_with_progress(paths, folder.clone(), mode, move |count, items| {
                    worker_bytes.store(count, Ordering::Relaxed);
                    worker_completed.store(items, Ordering::Relaxed);
                });
        let job_id = self.track_file_job(
            label.to_owned(),
            folder.clone(),
            Some(total),
            job.as_ref().ok().map(|job| job.cancellation()),
            restart,
            cx,
        );
        let task = cx.background_executor().spawn(async move { job?.wait() });
        let done = finished.clone();
        cx.spawn(async move |this, cx| {
            let mut last = (u64::MAX, usize::MAX);
            while !done.load(Ordering::Relaxed) {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                if done.load(Ordering::Relaxed) {
                    break;
                }
                let current = (
                    bytes.load(Ordering::Relaxed),
                    completed.load(Ordering::Relaxed),
                );
                if current != last {
                    last = current;
                    if this
                        .update(cx, |browser, cx| {
                            if let Some(job) = browser.file_jobs.get_mut(&job_id) {
                                job.bytes = current.0;
                                job.completed = current.1;
                                if job.visible {
                                    cx.notify();
                                }
                            }
                            if browser.transfer_revision == revision {
                                browser.notice = Some(format!(
                                    "Transferring {}/{} · {:.1} MiB",
                                    current.1,
                                    total,
                                    current.0 as f64 / (1024. * 1024.)
                                ));
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        })
        .detach();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            finished.store(true, Ordering::Relaxed);
            let _ = this.update(cx, |browser, cx| {
                let mut output_names = HashSet::new();
                let mut retry = Vec::new();
                let message = match result {
                    Ok(report) => {
                        let mut parts = Vec::new();
                        if report.cancelled {
                            parts.push("Cancelled".into());
                        }
                        output_names.extend(
                            report
                                .outputs
                                .iter()
                                .filter_map(|path| path.file_name().map(OsStr::to_owned)),
                        );
                        retry.extend(report.failures.iter().map(|(path, _)| path.clone()));
                        if report.moved > 0 {
                            parts.push(format!("{} moved", report.moved));
                        }
                        if report.copied > 0 {
                            parts.push(format!("{} copied", report.copied));
                        }
                        if let Some((path, error)) = report.failures.first() {
                            parts.push(format!(
                                "{} skipped. {}: {error}",
                                report.failures.len(),
                                path.file_name()
                                    .unwrap_or(path.as_os_str())
                                    .to_string_lossy()
                            ));
                        }
                        if parts.is_empty() {
                            "No items transferred.".into()
                        } else {
                            parts.join(" · ")
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => "Cancelled".into(),
                    Err(error) => format!("Transfer failed. {error}"),
                };
                browser.complete_activity(job_id, message.clone(), output_names, retry, mode);
                if browser.transfer_revision == revision {
                    browser.notice = Some(message);
                }
                for tab in &mut browser.tabs {
                    if tab.path == folder
                        || (matches!(mode, TransferMode::Auto | TransferMode::Move)
                            && parents.contains(&tab.path))
                    {
                        tab.needs_refresh = true;
                    }
                }
                browser.warm_other_pane(cx);
                if browser.tab().needs_refresh && !browser.tab().loading {
                    if let Some(results) = &browser.tab().results {
                        let (field, query) = (results.field, results.query.clone());
                        browser.tab_mut().needs_refresh = false;
                        browser.search(field, query, cx);
                    } else {
                        browser.navigate(browser.tab().path.clone(), Navigation::Refresh, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn selected_archive(&self) -> Option<(PathBuf, PathBuf)> {
        let tab = self.tab();
        let index = tab.selection?;
        if tab.entry(index)?.kind != EntryKind::File {
            return None;
        }
        let source = tab.path_for(index)?;
        let name = source.file_name()?.as_bytes();
        let extension = [
            ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lz4", ".tgz", ".tbz2", ".txz",
            ".tzst", ".tar", ".zip", ".7z", ".rar", ".cbz", ".cbr", ".cpio",
        ]
        .into_iter()
        .find(|extension| {
            name.len() > extension.len()
                && name[name.len() - extension.len()..].eq_ignore_ascii_case(extension.as_bytes())
        })?;
        let stem = &name[..name.len() - extension.len()];
        if matches!(stem, b"." | b"..") {
            return None;
        }
        let destination = source.with_file_name(OsString::from_vec(stem.to_vec()));
        Some((source, destination))
    }

    pub fn can_extract(&self) -> bool {
        self.selected_archive().is_some()
    }

    pub fn extract_selection(&mut self, cx: &mut Context<Self>) {
        let Some((source, destination)) = self.selected_archive() else {
            return;
        };
        self.extract_archive(source, destination, None, cx);
    }

    pub(crate) fn extract_archive(
        &mut self,
        source: PathBuf,
        destination: PathBuf,
        member: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let folder = source.parent().map(Path::to_path_buf);
        let name = source
            .file_name()
            .unwrap_or(source.as_os_str())
            .to_string_lossy()
            .into_owned();
        let output = destination
            .file_name()
            .unwrap_or(destination.as_os_str())
            .to_string_lossy()
            .into_owned();
        let restart = super::recovery::Restart::Extract(source.clone(), member.clone());
        let job = match member {
            Some(member) => self
                .engine
                .extract_member(source, destination.clone(), member),
            None => self.engine.extract(source, destination.clone()),
        };
        let job_id = self.track_file_job(
            format!("Extracting {name}"),
            destination.clone(),
            None,
            job.as_ref().ok().map(|job| job.cancellation()),
            Some(restart),
            cx,
        );
        let task = cx.background_executor().spawn(async move {
            let outcome = job.and_then(|job| job.wait());
            let names = if outcome.is_ok() {
                fs::read_dir(destination)
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .map(|entry| entry.file_name())
                    .collect()
            } else {
                HashSet::new()
            };
            (outcome, names)
        });
        self.notice = Some(format!("Extracting {name}…"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |browser, cx| {
                let (outcome, names) = outcome;
                let message = match &outcome {
                    Ok(count) => format!("Extracted {count} files to {output}"),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => "Cancelled".into(),
                    Err(error) => format!("Extraction failed. {error}"),
                };
                browser.complete_activity(
                    job_id,
                    message.clone(),
                    names,
                    Vec::new(),
                    TransferMode::Copy,
                );
                browser.notice = Some(message);
                if let Some(folder) = folder.filter(|folder| {
                    outcome.is_ok()
                        && browser.tab().path == *folder
                        && browser.tab().results.is_none()
                        && !browser.tab().loading
                }) {
                    browser.navigate(folder, Navigation::Refresh, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_open = !self.preview_open;
        self.refresh_preview(cx);
        cx.notify();
    }

    fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_revision += 1;
        self.preview = None;
        if !self.preview_open || self.tab().media.is_some() {
            return;
        }
        let Some(path) = self
            .tab()
            .selection
            .and_then(|index| self.tab().path_for(index))
        else {
            return;
        };
        let revision = self.preview_revision;
        let task = cx
            .background_executor()
            .spawn(async move { preview(path).map_err(|error| error.to_string()) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |browser, cx| {
                if browser.preview_revision == revision {
                    browser.preview = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

pub(crate) fn decode_image(path: &Path) -> image::ImageResult<image::DynamicImage> {
    use image::ImageDecoder;
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().ok();
    let mut image = image::DynamicImage::from_decoder(decoder)?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    Ok(image)
}

pub(crate) fn make_thumbnail(path: &Path) -> Option<Arc<gpui::RenderImage>> {
    let image = decode_image(path).ok()?;
    let mut pixels = image.thumbnail(256, 256).into_rgba8();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(Arc::new(gpui::RenderImage::new([image::Frame::new(
        pixels,
    )])))
}

fn validate_filename(name: &str) -> io::Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter a filename without a path.",
        ));
    }
    Ok(())
}

fn preview(path: PathBuf) -> io::Result<Preview> {
    let metadata = fs::symlink_metadata(&path)?;
    let body = if metadata.is_file() {
        preview_file(&path, &metadata)?
    } else {
        PreviewBody::Unavailable
    };
    Ok(Preview {
        path,
        size: metadata.len(),
        mode: metadata.mode() & 0o777,
        body,
    })
}

fn preview_file(path: &Path, metadata: &Metadata) -> io::Result<PreviewBody> {
    if super::media::video_path(path) {
        return Ok(PreviewBody::Video);
    }
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if metadata.len() <= 12 * 1024 * 1024
        && matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif")
    {
        return Ok(PreviewBody::Image);
    }
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let file = File::from(fd);
    if !file.metadata()?.is_file() {
        return Ok(PreviewBody::Unavailable);
    }
    let mut bytes = Vec::new();
    file.take(12 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Ok(PreviewBody::Unavailable);
    }
    let text = String::from_utf8_lossy(&bytes);
    if text.contains('\u{fffd}')
        && text
            .chars()
            .take(300)
            .filter(|ch| *ch == '\u{fffd}')
            .count()
            > 3
    {
        return Ok(PreviewBody::Unavailable);
    }
    let mut truncated = metadata.len() > 12 * 1024;
    let mut lines = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if index == 80 {
            truncated = true;
            break;
        }
        let mut chars = line.chars().filter(|ch| !ch.is_control() || *ch == '\t');
        let visible: String = chars.by_ref().take(240).collect();
        if chars.next().is_some() {
            truncated = true;
        }
        lines.push(visible);
    }
    let mut text = lines.join("\n");
    if truncated {
        text.push_str("\n… preview truncated");
    }
    Ok(PreviewBody::Text(text))
}

pub(crate) fn convertible_image(path: &Path) -> bool {
    // The presets export a single still image. Keep animated formats out of this action.
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
        ["jpg", "jpeg", "png", "bmp"]
            .iter()
            .any(|kind| ext.eq_ignore_ascii_case(kind))
    })
}

pub(crate) fn image_path(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png"
                    | "jpg"
                    | "jpeg"
                    | "jpe"
                    | "webp"
                    | "gif"
                    | "bmp"
                    | "tif"
                    | "tiff"
                    | "ico"
                    | "avif"
                    | "heic"
                    | "heif"
                    | "jxl"
                    | "jp2"
                    | "apng"
                    | "tga"
                    | "ppm"
                    | "pgm"
                    | "pbm"
            )
        })
}

fn default_image_handler(path: &Path) -> Option<String> {
    fn query(query: &str, value: &OsStr) -> Option<String> {
        let output = Command::new("xdg-mime")
            .args(["query", query])
            .arg(value)
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
    let mime = query("filetype", path.as_os_str())?;
    mime.starts_with("image/")
        .then(|| query("default", OsStr::new(&mime)))
        .flatten()
}

fn image_playlist(selected: &Path) -> io::Result<(Vec<PathBuf>, usize)> {
    let parent = selected
        .parent()
        .ok_or_else(|| io::Error::other("Image has no containing folder"))?;
    let mut paths: Vec<_> = fs::read_dir(parent)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            (image_path(&path) && path.is_file()).then_some(path)
        })
        .collect();
    paths.sort_unstable();
    let index = paths
        .binary_search(&selected.to_owned())
        .map_err(|_| io::Error::other("Selected image was not found in its folder"))?;
    Ok((paths, index))
}

fn open_with_image_playlist(
    path: &Path,
    app: Option<&str>,
    mut default: Command,
) -> io::Result<()> {
    let mut status = None;
    if image_path(path)
        && app.is_some_and(|app| {
            matches!(
                app.to_ascii_lowercase().as_str(),
                "mpv" | "mpv.desktop" | "io.mpv.mpv.desktop"
            )
        })
        && let Ok((paths, index)) = image_playlist(path)
    {
        match Command::new("mpv")
            .arg(format!("--playlist-start={index}"))
            .args(["--image-display-duration=inf", "--"])
            .args(paths)
            .status()
        {
            Ok(result) => status = Some(result),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ArgumentListTooLong
                ) => {}
            Err(error) => return Err(error),
        }
    }
    let status = match status {
        Some(status) => status,
        None => default.status()?,
    };
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("Open failed ({status})")))
    }
}

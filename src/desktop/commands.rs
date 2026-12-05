use std::{
    collections::HashSet,
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use gpui::{Context, Pixels, Point, Svg, Window};
use gpuikit::{DefaultIcons as Icons, elements::command::CommandItem};
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{AtomKind, CaseMatching, Normalization, Pattern},
};

use super::{
    browser::{Browser, Field, Layout, Navigation},
    palette::Category,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileCommand {
    Open,
    DefaultApp,
    OpenWith,
    OpenInTab,
    Reveal,
    QuickLook,
    Copy,
    Paste,
    PasteIntoSelection,
    CopyPath,
    CopyName,
    Checksum,
    Rename,
    NewFolder,
    NewFile,
    Trash,
    Extract,
    SearchNames,
    SearchText,
    FuzzyFiles,
    Filter,
    Address,
    Parent,
    Back,
    Forward,
    Home,
    Downloads,
    DownloadManager,
    DownloadHere,
    Refresh,
    Grid,
    Details,
    ListColumns,
    SortFolder,
    NewTab,
    CloseTab,
    ReopenTab,
    NextTab,
    PreviousTab,
    KeyHelp,
    Bookmark,
    BookmarkSelected,
    NewSavedGroup,
    LanShare,
    Dashboard,
    Activity,
    ActivityActions,
    BatchRename,
    CreateZip,
    Collect,
    Collection,
    ConvertImages,
    UndoRename,
    Properties,
    BrowseTrash,
    BrowseArchive,
    Split,
    OtherPane,
    CopyToPane,
    MoveToPane,
    ShareSelection,
    ReceiveFiles,
    Settings,
    AppearanceSettings,
    KeyboardSettings,
    ExternalTerminal,
    EditInPane,
    EditInTab,
    TerminalTab,
    TerminalBottom,
    TerminalRight,
    PlayVideo,
    ImageGallery,
}

impl FileCommand {
    fn category(self) -> Category {
        match self {
            Open | DefaultApp | OpenWith | OpenInTab | Reveal | QuickLook | Properties
            | PlayVideo | ImageGallery | EditInPane | EditInTab => Category::Open,
            Rename | BatchRename | UndoRename | NewFolder | NewFile | CopyToPane | MoveToPane => {
                Category::Files
            }
            Copy | Paste | CopyPath | CopyName | PasteIntoSelection => Category::Clipboard,
            CreateZip | Extract | BrowseArchive => Category::Archives,
            Checksum | ConvertImages | Collection | Collect => Category::Utilities,
            LanShare | ReceiveFiles | ShareSelection => Category::Sharing,
            SearchNames | SearchText | FuzzyFiles | Filter => Category::Search,
            Address | Parent | Back | Forward | Home | Downloads | Refresh => Category::Navigation,
            Grid | Details | ListColumns | SortFolder | Split | OtherPane => Category::View,
            NewTab | CloseTab | ReopenTab | NextTab | PreviousTab | Dashboard | Activity
            | ActivityActions | DownloadManager | DownloadHere | KeyHelp | Settings
            | AppearanceSettings | KeyboardSettings | ExternalTerminal | TerminalTab
            | TerminalBottom | TerminalRight => Category::Workspace,
            Trash | BrowseTrash => Category::Trash,
            Bookmark | BookmarkSelected | NewSavedGroup => Category::Saved,
        }
    }
    fn shortcut_id(self) -> Option<&'static str> {
        match self {
            Filter => Some("filter"),
            SearchNames => Some("search"),
            SearchText => Some("search_contents"),
            Parent => Some("parent"),
            QuickLook => Some("preview"),
            NewTab => Some("new_tab"),
            NextTab => Some("next_tab"),
            PreviousTab => Some("previous_tab"),
            Rename => Some("rename"),
            Extract => Some("extract"),
            _ => None,
        }
    }

    fn icon(self) -> Option<fn() -> Svg> {
        Some(match self {
            Open => Icons::arrow_right,
            OpenInTab => Icons::layers,
            OpenWith => Icons::external_link,
            Reveal => Icons::move_,
            QuickLook => Icons::eye_open,
            Properties => Icons::file_text,
            Paste | PasteIntoSelection => Icons::clipboard,
            CopyPath => Icons::link_2,
            CopyName => Icons::file_text,
            NewFolder => Icons::plus,
            NewFile => Icons::file_plus,
            UndoRename => Icons::reset,
            BrowseArchive => Icons::reader,
            Extract | ReceiveFiles => Icons::download,
            ConvertImages => Icons::image,
            Collect | Collection => Icons::layers,
            Grid => Icons::grid,
            Details => Icons::list_bullet,
            Split => Icons::columns,
            OtherPane => Icons::switch,
            Activity | ActivityActions => Icons::activity_log,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Spec {
    pub command: FileCommand,
    pub label: &'static str,
    keywords: &'static str,
    pub shortcut: &'static str,
    pub menu: u8,
}

use FileCommand::*;

const COMMANDS: &[Spec] = &[
    spec(
        EditInPane,
        "Edit in Neovim on the right",
        "nvim vim text code editor split pane",
        "",
        1,
    ),
    spec(
        EditInTab,
        "Edit in a Neovim tab",
        "nvim vim text code editor new full tab",
        "",
        1,
    ),
    spec(
        SortFolder,
        "Sort folder",
        "sorting sort by name type size modified date largest newest",
        "",
        2,
    ),
    spec(
        ListColumns,
        "Configure list columns",
        "show hide reset type size date details",
        "",
        2,
    ),
    spec(
        DownloadManager,
        "Open download manager",
        "downloads transfers hydra queue",
        "",
        0,
    ),
    spec(
        DownloadHere,
        "Download link here",
        "paste URL batch download transfer current folder",
        "",
        2,
    ),
    spec(
        PlayVideo,
        "Play in video tab",
        "native mpv video player media",
        "",
        1,
    ),
    spec(
        ImageGallery,
        "Open image viewer",
        "gallery photos pictures view images containing folder filmstrip",
        "",
        1,
    ),
    spec(
        ExternalTerminal,
        "Open default terminal here",
        "shell independent external terminal foot",
        "",
        0,
    ),
    spec(
        TerminalTab,
        "New terminal tab",
        "shell independent embedded",
        "",
        0,
    ),
    spec(
        TerminalBottom,
        "Open synced terminal below",
        "shell panel horizontal bottom directory",
        "",
        0,
    ),
    spec(
        TerminalRight,
        "Open synced terminal on right",
        "shell panel vertical side by side directory",
        "",
        0,
    ),
    spec(
        Settings,
        "Open settings",
        "preferences options general",
        "Ctrl+,",
        0,
    ),
    spec(
        AppearanceSettings,
        "Appearance settings",
        "theme fonts layout grid animation preferences",
        "",
        0,
    ),
    spec(
        KeyboardSettings,
        "Keyboard settings",
        "customize remap keybindings vim shortcuts",
        "",
        0,
    ),
    spec(
        ReceiveFiles,
        "Receive files from phone…",
        "iphone android upload qr network inbox",
        "",
        0,
    ),
    spec(
        ShareSelection,
        "Share selected files on local network…",
        "iphone phone wifi web server lan qr scope",
        "",
        1,
    ),
    spec(
        Split,
        "Toggle split view",
        "two folders panels panes dual side by side",
        "",
        0,
    ),
    spec(OtherPane, "Focus other pane", "switch split view", "Tab", 0),
    spec(
        CopyToPane,
        "Copy selection to other pane",
        "split transfer",
        "",
        1,
    ),
    spec(
        MoveToPane,
        "Move selection to other pane on the same filesystem",
        "split transfer",
        "",
        1,
    ),
    spec(
        BrowseTrash,
        "Browse and restore from Trash…",
        "recover deleted items trash recycle bin",
        "",
        0,
    ),
    spec(
        BrowseArchive,
        "Browse archive…",
        "archive inspect list zip tar contents",
        "",
        1,
    ),
    spec(
        Properties,
        "File properties…",
        "size permissions owner symlink disk information",
        "",
        1,
    ),
    spec(
        UndoRename,
        "Undo last rename",
        "revert filename batch operation",
        "Ctrl+Z",
        0,
    ),
    spec(
        ConvertImages,
        "Convert or resize images…",
        "jpeg jpg webp 1600 photo image",
        "",
        1,
    ),
    spec(
        BatchRename,
        "Number selected items…",
        "batch bulk rename prefix numbering",
        "",
        1,
    ),
    spec(
        CreateZip,
        "Create ZIP archive…",
        "compress pack selection",
        "",
        1,
    ),
    spec(
        Collect,
        "Add selection to collection",
        "tray gather collect basket",
        "",
        1,
    ),
    spec(
        Collection,
        "Open collection tray…",
        "gather basket paste collected files",
        "",
        0,
    ),
    spec(
        Activity,
        "Open activity",
        "jobs transfers queue progress results",
        "",
        0,
    ),
    spec(
        ActivityActions,
        "File operation actions…",
        "cancel job retry failed select outputs",
        "",
        0,
    ),
    spec(
        Dashboard,
        "Open dashboard",
        "recent files folders storage disks duf free space",
        "",
        0,
    ),
    spec(
        LanShare,
        "Share folder on local network…",
        "iphone phone wifi web server lan qr",
        "",
        0,
    ),
    spec(
        NewSavedGroup,
        "Create sidebar group…",
        "favorite bookmark folders sidebar",
        "",
        0,
    ),
    spec(
        BookmarkSelected,
        "Save folder to sidebar…",
        "favorite bookmark star group",
        "",
        1,
    ),
    spec(
        Bookmark,
        "Save or remove current folder",
        "bookmark star favorites group sidebar",
        "",
        0,
    ),
    spec(
        KeyHelp,
        "Keyboard shortcuts",
        "keys keybindings vim help cheatsheet",
        "?",
        0,
    ),
    spec(Open, "Open", "enter activate launch", "Enter", 1),
    spec(
        DefaultApp,
        "Open with default app",
        "system preferred launch external",
        "",
        1,
    ),
    spec(
        OpenWith,
        "Open with…",
        "choose application external viewer editor",
        "",
        1,
    ),
    spec(
        OpenInTab,
        "Open selected folders in new tabs",
        "browse duplicate open folder in new tab",
        "",
        1,
    ),
    spec(
        Reveal,
        "Show in containing folder",
        "reveal location parent",
        "",
        1,
    ),
    spec(
        QuickLook,
        "Toggle Quick Look",
        "preview inspect information",
        "Space",
        1,
    ),
    spec(
        Copy,
        "Copy selection",
        "yank clipboard file folder",
        "Ctrl+C",
        2,
    ),
    spec(
        PasteIntoSelection,
        "Paste into selected folder",
        "clipboard copy destination directory",
        "",
        2,
    ),
    spec(Paste, "Paste file here", "clipboard duplicate", "Ctrl+V", 2),
    spec(
        CopyPath,
        "Copy absolute path",
        "clipboard location full pathname",
        "Ctrl+Shift+C",
        2,
    ),
    spec(CopyName, "Copy filename", "clipboard basename", "", 2),
    spec(
        Checksum,
        "Calculate and copy SHA-256",
        "checksum hash integrity digest",
        "",
        2,
    ),
    spec(Rename, "Rename", "change name", "F2", 3),
    spec(
        NewFolder,
        "New folder",
        "create directory mkdir",
        "Ctrl+Shift+N",
        0,
    ),
    spec(NewFile, "New empty file", "create touch document", "", 0),
    spec(
        Extract,
        "Extract archive here",
        "unzip unpack decompress tar 7z",
        "Ctrl+E",
        3,
    ),
    spec(
        Trash,
        "Move to Trash…",
        "delete remove recycle",
        "Delete",
        4,
    ),
    spec(
        SearchNames,
        "Search filenames recursively",
        "find names subfolders fd",
        "Ctrl+F",
        0,
    ),
    spec(
        SearchText,
        "Search file contents",
        "grep text recursively subfolders",
        "Ctrl+Shift+F",
        0,
    ),
    spec(
        FuzzyFiles,
        "Fuzzy search in this folder",
        "quick open fuzzy filename acronym jump",
        "Ctrl+Shift+P",
        0,
    ),
    spec(
        Filter,
        "Filter this folder",
        "find visible local current list",
        "s / /",
        0,
    ),
    spec(
        Address,
        "Go to path…",
        "location address directory",
        "",
        0,
    ),
    spec(Parent, "Go to parent folder", "up cd ..", "Alt+Up", 0),
    spec(Back, "Go back", "history previous location", "Alt+Left", 0),
    spec(
        Forward,
        "Go forward",
        "history next location",
        "Alt+Right",
        0,
    ),
    spec(Home, "Go to Home", "place bookmark", "", 0),
    spec(Downloads, "Go to Downloads", "place bookmark", "", 0),
    spec(Refresh, "Refresh folder", "reload rescan", "Ctrl+R", 0),
    spec(Grid, "Show grid view", "icons layout view", "", 0),
    spec(Details, "Show details view", "list layout view", "", 0),
    spec(NewTab, "New tab", "duplicate tab", "Ctrl+T", 0),
    spec(CloseTab, "Close tab", "window", "Ctrl+W", 0),
    spec(
        ReopenTab,
        "Reopen closed tab",
        "restore undo",
        "Ctrl+Shift+T",
        0,
    ),
    spec(NextTab, "Switch to next tab", "cycle right", "Ctrl+L", 0),
    spec(
        PreviousTab,
        "Switch to previous tab",
        "cycle left",
        "Ctrl+H",
        0,
    ),
];

const fn spec(
    command: FileCommand,
    label: &'static str,
    keywords: &'static str,
    shortcut: &'static str,
    menu: u8,
) -> Spec {
    Spec {
        command,
        label,
        keywords,
        shortcut,
        menu,
    }
}

impl Browser {
    pub(crate) fn open_locations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = Vec::new();
        let mut categories = Vec::new();
        let target = cx.weak_entity();
        for (name, path) in std::iter::once(("Home", &self.home))
            .chain(self.places.iter().map(|(name, path)| (*name, path)))
        {
            let path = path.clone();
            let target = target.clone();
            categories.push(Category::Places);
            items.push(CommandItem::new(name)
                .subtitle(path.to_string_lossy().into_owned())
                .keywords([path.to_string_lossy().into_owned()])
                .on_run(move |window, cx| {
                    let _ = target.update(cx, |browser, cx| browser.dashboard_go(path.clone(), window, cx));
                }));
        }
        for bookmark in &self.prefs.bookmarks {
            let path = bookmark.path.clone();
            let target = target.clone();
            let label = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
            categories.push(Category::Saved);
            items.push(CommandItem::new(label)
                .subtitle(format!("{}  ·  {}", bookmark.group, path.display()))
                .keywords([bookmark.group.clone(), path.to_string_lossy().into_owned()])
                .on_run(move |window, cx| {
                    let _ = target.update(cx, |browser, cx| browser.dashboard_go(path.clone(), window, cx));
                }));
        }
        for entry in self.prefs.recent.iter().filter(|entry| entry.directory) {
            let path = entry.path.clone();
            let target = target.clone();
            let label = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
            categories.push(Category::RecentFolders);
            items.push(CommandItem::new(label)
                .subtitle(path.to_string_lossy().into_owned())
                .keywords([path.to_string_lossy().into_owned()])
                .on_run(move |window, cx| {
                    let _ = target.update(cx, |browser, cx| browser.dashboard_go(path.clone(), window, cx));
                }));
        }
        self.palette_from_terminal = false;
        self.field = None;
        self.menu = None;
        self.palette.update(cx, |palette, cx| {
            palette.set_catalog(items, categories, Vec::new(), None);
            palette.open(window, cx);
        });
        cx.notify();
    }
    fn command_available(&self, command: FileCommand) -> bool {
        if (self.tab().terminal_only || self.tab().media.is_some())
            && !matches!(
                command,
                ExternalTerminal
                    | TerminalTab
                    | NewTab
                    | CloseTab
                    | ReopenTab
                    | NextTab
                    | PreviousTab
                    | Home
                    | Downloads
                    | DownloadManager
                    | KeyHelp
                    | Dashboard
                    | Activity
                    | ActivityActions
                    | BrowseTrash
                    | Settings
                    | AppearanceSettings
                    | KeyboardSettings
                    | Collection
            )
        {
            return false;
        }
        let tab = self.tab();
        let entry = tab.selection.and_then(|index| tab.entry(index));
        match command {
            ListColumns => tab.layout == Layout::Details && tab.results.is_none(),
            SortFolder => tab.results.is_none(),
            DownloadHere => self.tab().media.is_none() && !self.tab().terminal_only,
            EditInPane | EditInTab => {
                tab.selected_count() == 1
                    && entry.is_some_and(|entry| {
                        matches!(
                            entry.kind,
                            file_engine::EntryKind::File | file_engine::EntryKind::Symlink
                        )
                    })
            }
            PlayVideo => {
                tab.selected_count() == 1
                    && entry.is_some_and(|entry| {
                        entry.kind == file_engine::EntryKind::File
                            && super::media::video_path(Path::new(&entry.name))
                    })
            }
            ImageGallery => {
                tab.selected_count() == 1
                    && entry.is_some_and(|entry| {
                        entry.kind == file_engine::EntryKind::Directory
                            || entry.kind == file_engine::EntryKind::File
                                && super::media::gallery_image(Path::new(&entry.name))
                    })
            }
            TerminalBottom | TerminalRight | Split => !tab.terminal_only,
            OtherPane => self.other_pane().is_some(),
            CopyToPane | MoveToPane => tab.selected_count() > 0 && self.other_pane().is_some(),
            ActivityActions => {
                !self.file_jobs.is_empty()
                    || !self.activity.is_empty()
                    || !self.interrupted.is_empty()
            }
            BatchRename => self.supports_local_selection() && tab.selected_count() > 1,
            CreateZip => self.supports_local_selection(),
            Collection => !self.collection.is_empty(),
            UndoRename => !self.rename_undo_busy && !self.rename_undo.is_empty(),
            ConvertImages => {
                self.supports_local_selection()
                    && tab.selected_indices().all(|index| {
                        tab.entry(index).is_some_and(|entry| {
                            entry.kind == file_engine::EntryKind::File
                                && super::browser::convertible_image(Path::new(&entry.name))
                        })
                    })
            }
            ReceiveFiles => !self.lan_starting && self.lan_share.is_none(),
            ShareSelection => {
                !self.lan_starting
                    && self.lan_share.is_none()
                    && tab.selected_count() > 0
                    && tab.selected_indices().all(|index| {
                        tab.entry(index)
                            .is_some_and(|entry| entry.kind == file_engine::EntryKind::File)
                    })
            }
            Copy | Trash | Collect | CopyPath | CopyName => tab.selected_count() > 0,
            Open | QuickLook | Rename | Reveal | Properties => tab.selected_count() == 1,
            DefaultApp | OpenWith => {
                tab.selected_count() == 1
                    && entry.is_some_and(|entry| entry.kind != file_engine::EntryKind::Directory)
            }
            OpenInTab => {
                tab.selected_count() > 0
                    && tab.selected_indices().all(|index| {
                        tab.entry(index)
                            .is_some_and(|entry| entry.kind == file_engine::EntryKind::Directory)
                    })
            }
            BookmarkSelected => {
                tab.selected_count() == 1
                    && entry.is_some_and(|entry| entry.kind == file_engine::EntryKind::Directory)
            }
            Checksum => {
                tab.selected_count() == 1
                    && entry.is_some_and(|entry| entry.kind == file_engine::EntryKind::File)
            }
            Paste => !self.copied_files.is_empty(),
            PasteIntoSelection => {
                !self.copied_files.is_empty()
                    && tab.selected_count() == 1
                    && entry.is_some_and(|entry| entry.kind == file_engine::EntryKind::Directory)
            }
            Extract | BrowseArchive => tab.selected_count() == 1 && self.can_extract(),
            NewFolder | NewFile => !tab.loading && tab.total_ready(),
            Parent => tab.path.parent().is_some(),
            Back => tab.can_back(),
            Forward => tab.can_forward(),
            Downloads => self.places.iter().any(|(name, _)| *name == "Downloads"),
            NextTab | PreviousTab => self.tabs.len() > 1,
            ReopenTab => !self.closed_tabs.is_empty(),
            _ => true,
        }
    }

    pub(crate) fn run_command(
        &mut self,
        command: FileCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.command_available(command) {
            return;
        }
        match command {
            Open => self.open_selection(cx),
            DefaultApp => {
                if let Some(path) = self.selected_path() {
                    self.open_external(path, cx);
                }
            }
            OpenWith => self.choose_app(window, cx),
            OpenInTab => self.open_selected_folders_in_tabs(window, cx),
            Reveal => {
                let Some(path) = self.selected_path() else {
                    return;
                };
                let Some(parent) = path.parent() else {
                    return;
                };
                self.navigate(parent.to_owned(), Navigation::Push, cx);
                self.tab_mut().reveal = path.file_name().map(std::ffi::OsStr::to_owned);
            }
            QuickLook => self.toggle_preview(cx),
            Copy => self.copy_selection(cx),
            Paste => self.paste(cx),
            PasteIntoSelection => {
                if let Some(path) = self.selected_path() {
                    self.transfer_files(
                        self.copied_files.clone(),
                        path,
                        file_engine::TransferMode::Copy,
                        cx,
                    );
                }
            }
            CopyPath | CopyName => self.copy_selection_text(matches!(command, CopyName), cx),
            Checksum => self.copy_checksum(cx),
            Rename => self.edit(Field::Rename, window, cx),
            NewFolder => self.edit(Field::NewFolder, window, cx),
            NewFile => self.edit(Field::NewFile, window, cx),
            Trash => self.confirm_trash(window, cx),
            Extract => self.extract_selection(cx),
            SearchNames => self.edit(Field::SearchNames, window, cx),
            SearchText => self.edit(Field::SearchText, window, cx),
            Filter => self.edit(Field::Filter, window, cx),
            FuzzyFiles => self.edit(Field::FuzzyFiles, window, cx),
            Address => self.edit(Field::Address, window, cx),
            Parent => self.parent(cx),
            Back => self.go_back(cx),
            Forward => self.go_forward(cx),
            Home => self.dashboard_go(self.home.clone(), window, cx),
            DownloadManager => self.open_downloads(false, window, cx),
            DownloadHere => self.open_downloads(true, window, cx),
            Downloads => {
                if let Some((_, path)) = self.places.iter().find(|(name, _)| *name == "Downloads") {
                    self.dashboard_go(path.clone(), window, cx);
                }
            }
            Refresh => self.navigate(self.tab().path.clone(), Navigation::Refresh, cx),
            Grid => self.set_layout(Layout::Grid, cx),
            Details => self.set_layout(Layout::Details, cx),
            ListColumns => self.list_columns(window, cx),
            SortFolder => self.folder_sort_options(window, cx),
            NewTab => self.add_tab(window, cx),
            CloseTab => self.close_tab(self.active, window, cx),
            ReopenTab => self.reopen_tab(window, cx),
            NextTab => self.step_tab(1, window, cx),
            PreviousTab => self.step_tab(-1, window, cx),
            KeyHelp => self.show_key_help(window, cx),
            Bookmark => self.toggle_bookmark(window, cx),
            BookmarkSelected => self.edit(Field::BookmarkSelection, window, cx),
            NewSavedGroup => {
                self.editing_group = None;
                self.edit(Field::NewGroup, window, cx);
            }
            LanShare => {
                self.lan_selection = None;
                self.lan_receive = false;
                self.open_lan_settings(window, cx);
            }
            ShareSelection => self.open_selection_share(window, cx),
            ReceiveFiles => self.open_receive_share(window, cx),
            Settings => self.open_settings(super::settings::Section::General, window, cx),
            AppearanceSettings => {
                self.open_settings(super::settings::Section::Appearance, window, cx)
            }
            KeyboardSettings => self.open_settings(super::settings::Section::Keyboard, window, cx),
            Dashboard => self.open_dashboard(window, cx),
            Activity => self.open_activity(window, cx),
            BatchRename => self.edit(Field::BatchRename, window, cx),
            CreateZip => self.edit(Field::CreateZip, window, cx),
            Collect => self.collect_selection(cx),
            Collection => self.open_collection(window, cx),
            ConvertImages => self.image_presets(window, cx),
            UndoRename => self.undo_rename(cx),
            Properties => self.show_file_properties(window, cx),
            BrowseTrash => self.browse_trash(window, cx),
            BrowseArchive => self.browse_archive(window, cx),
            Split => self.toggle_split(window, cx),
            OtherPane => self.focus_other_pane(window, cx),
            CopyToPane => self.transfer_to_pane(file_engine::TransferMode::Copy, cx),
            MoveToPane => self.transfer_to_pane(file_engine::TransferMode::Move, cx),
            ActivityActions => self.activity_actions(window, cx),
            PlayVideo => {
                if let Some(path) = self.selected_path() {
                    self.open_video_tab(path, window, cx);
                }
            }
            ImageGallery => self.open_gallery(window, cx),
            EditInPane => self.open_editor(false, window, cx),
            EditInTab => self.open_editor(true, window, cx),
            ExternalTerminal => self.launch_terminal_window(cx),
            TerminalTab => self.start_terminal_tab(window, cx),
            TerminalBottom => {
                self.show_synced_terminal(super::terminal::Placement::Bottom, window, cx)
            }
            TerminalRight => {
                self.show_synced_terminal(super::terminal::Placement::Right, window, cx)
            }
        }
    }

    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_actions(false, window, cx);
    }

    pub(crate) fn open_actions(
        &mut self,
        selection_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette_from_terminal = self
            .tab()
            .terminal
            .as_ref()
            .is_some_and(|terminal| terminal.read(cx).focus.is_focused(window));
        let entity = cx.weak_entity();
        let selection = if selection_only {
            let count = self.tab().selected_count();
            if count == 0 {
                return;
            }
            Some(
                if count == 1 {
                    self.selected_path()
                        .and_then(|path| {
                            path.file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                        })
                        .unwrap_or_else(|| "1 selected item".into())
                } else {
                    format!("{count} selected items")
                }
                .into(),
            )
        } else {
            None
        };
        let mut specs: Vec<_> = COMMANDS
            .iter()
            .filter(|spec| {
                !selection_only
                    || (spec.menu > 0
                        && spec.command != Paste
                        && self.command_available(spec.command))
            })
            .collect();
        specs.sort_by_key(|spec| spec.command.category());
        let mut categories = Vec::new();
        let mut items: Vec<CommandItem> = specs
            .iter()
            .map(|spec| {
                let command = spec.command;
                let category = command.category();
                categories.push(category);
                let target = entity.clone();
                let label = match command {
                    CopyPath if self.tab().selected_count() > 1 => "Copy absolute paths",
                    CopyName if self.tab().selected_count() > 1 => "Copy filenames",
                    _ => spec.label,
                };
                let mut item = CommandItem::new(label)
                    .keywords([spec.keywords, category.label()])
                    .disabled(!self.command_available(command))
                    .on_run(move |window, cx| {
                        let _ = target.update(cx, |browser, cx| {
                            browser.focus_after_palette(window, cx);
                            if browser.command_available(command) {
                                if browser.prefs.remember_commands {
                                    let id = format!("{command:?}");
                                    browser.prefs.recent_commands.retain(|entry| *entry != id);
                                    browser.prefs.recent_commands.insert(0, id);
                                    browser.prefs.recent_commands.truncate(8);
                                    browser.schedule_preferences_save(cx);
                                }
                                browser.run_command(command, window, cx);
                            }
                        });
                    });
                if let Some(key) = command
                    .shortcut_id()
                    .and_then(|id| self.prefs.shortcuts.get(id))
                {
                    item = item.shortcut(key.clone());
                } else if !spec.shortcut.is_empty() {
                    item = item.shortcut(spec.shortcut);
                }
                if let Some(icon) = command.icon() {
                    item = item.icon(icon);
                }
                item
            })
            .collect();
        let recent = if selection_only {
            Vec::new()
        } else {
            self.prefs
                .recent_commands
                .iter()
                .filter_map(|id| {
                    specs
                        .iter()
                        .position(|spec| format!("{:?}", spec.command) == *id)
                })
                .collect()
        };
        let commands_end = items.len();
        let mut scopes = None;
        if !selection_only {
            for (name, path) in std::iter::once(("Home", &self.home))
                .chain(self.places.iter().map(|(name, path)| (*name, path)))
            {
                let path = path.clone();
                let target = entity.clone();
                categories.push(Category::Places);
                items.push(
                    CommandItem::new(name)
                        .subtitle(path.to_string_lossy().into_owned())
                        .keywords([path.to_string_lossy().into_owned()])
                        .on_run(move |window, cx| {
                            let _ = target.update(cx, |browser, cx| {
                                browser.dashboard_go(path.clone(), window, cx);
                            });
                        }),
                );
            }
            for bookmark in &self.prefs.bookmarks {
                let path = bookmark.path.clone();
                let target = entity.clone();
                let label = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                categories.push(Category::Saved);
                items.push(
                    CommandItem::new(label.into_owned())
                        .subtitle(format!("{}  ·  {}", bookmark.group, path.display()))
                        .keywords([bookmark.group.clone(), path.to_string_lossy().into_owned()])
                        .on_run(move |window, cx| {
                            let _ = target.update(cx, |browser, cx| {
                                browser.dashboard_go(path.clone(), window, cx);
                            });
                        }),
                );
            }
            let folders_end = items.len();
            for (index, tab) in self.tabs.iter().enumerate() {
                let target = entity.clone();
                let name = tab
                    .path
                    .file_name()
                    .unwrap_or(tab.path.as_os_str())
                    .to_string_lossy();
                categories.push(Category::Tabs);
                items.push(
                    CommandItem::new(format!(
                        "Tab {}  ·  {}",
                        index + 1,
                        if tab.terminal_only {
                            "Terminal"
                        } else if let Some(media) = &tab.media {
                            media.title()
                        } else {
                            &name
                        }
                    ))
                    .subtitle(tab.path.to_string_lossy().into_owned())
                    .keywords([tab.path.to_string_lossy().into_owned()])
                    .on_run(move |window, cx| {
                        let _ = target
                            .update(cx, |browser, cx| browser.activate_tab(index, window, cx));
                    }),
                );
            }
            scopes = Some((commands_end, folders_end));
        }
        self.field = None;
        self.menu = None;
        self.palette.update(cx, |palette, cx| {
            palette.set_catalog(items, categories, recent, selection);
            if let Some((commands_end, folders_end)) = scopes {
                palette.set_scopes(commands_end, folders_end);
            }
            palette.open(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn show_key_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.weak_entity();
        let key = |id, default| self.shortcut_hint(id, default);
        let entries = [
            (
                "Move selection",
                format!(
                    "{} / {} / {} / {} or arrows",
                    key("left", "h"),
                    key("down", "j"),
                    key("up", "k"),
                    key("right", "l")
                ),
                None,
            ),
            ("Move by half a page", "Ctrl+U / Ctrl+D".into(), None),
            ("First / last item", "gg / G".into(), None),
            (
                "Go to parent folder",
                format!("{} / Alt+Up", key("parent", "i")),
                Some(Parent),
            ),
            ("Open selected item", "o / Enter".into(), Some(Open)),
            ("Go back / forward", "H / L".into(), None),
            ("Go to Home", "gh".into(), Some(Home)),
            ("Go to Downloads", "gd".into(), Some(Downloads)),
            (
                "Filter this folder",
                format!("{} / /", key("filter", "s")),
                Some(Filter),
            ),
            (
                "Search names recursively",
                format!("{} / Ctrl+F", key("search", "f")),
                Some(SearchNames),
            ),
            ("Fuzzy search", "Ctrl+Shift+P".into(), Some(FuzzyFiles)),
            ("Quick Look", key("preview", "Space"), Some(QuickLook)),
            ("Copy file", "yy".into(), Some(Copy)),
            ("Paste file", "p".into(), Some(Paste)),
            (
                "Rename",
                format!("r / {}", key("rename", "F2")),
                Some(Rename),
            ),
            ("Move to Trash", "dd / Delete".into(), Some(Trash)),
            ("Jump to numbered tab", "Ctrl+1–9".into(), None),
            (
                "Cycle tabs",
                format!(
                    "{} / {}",
                    key("next_tab", "Ctrl+Tab"),
                    key("previous_tab", "Ctrl+Shift+Tab")
                ),
                None,
            ),
            (
                "Focus Files or synced terminal",
                "Ctrl+Tab / Ctrl+Shift+F6".into(),
                None,
            ),
            (
                "Open commands",
                format!("{} / F1", key("palette", "Ctrl+P")),
                None,
            ),
            (
                "Open selection actions",
                format!("{} / Shift+F10", key("selection", "E")),
                None,
            ),
            (
                "Move up or down in palettes and menus",
                "Shift+J down / Shift+K up".into(),
                None,
            ),
        ];
        let items = entries
            .into_iter()
            .map(|(label, shortcut, action)| {
                let target = target.clone();
                CommandItem::new(label)
                    .keywords([shortcut.clone()])
                    .shortcut(shortcut)
                    .on_run(move |window, cx| {
                        let _ = target.update(cx, |browser, cx| {
                            browser.focus.focus(window, cx);
                            if let Some(action) = action {
                                browser.run_command(action, window, cx);
                            }
                        });
                    })
            })
            .collect();
        self.show_palette(items, window, cx);
    }

    pub(crate) fn show_palette(
        &mut self,
        items: Vec<CommandItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.field = None;
        self.menu = None;
        self.palette.update(cx, |palette, cx| {
            palette.set_items(items, cx);
            palette.open(window, cx);
        });
        cx.notify();
    }

    fn activity_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.weak_entity();
        let mut items = Vec::new();
        for (index, job) in self.interrupted.iter().enumerate() {
            let target_review = target.clone();
            items.push(
                CommandItem::new(format!("Review interrupted · {}", job.label)).on_run(
                    move |window, cx| {
                        let _ = target_review.update(cx, |browser, cx| {
                            browser.review_interrupted(index, window, cx)
                        });
                    },
                ),
            );
            if job.restart.is_some() {
                let target = target.clone();
                items.push(
                    CommandItem::new(format!("Restart interrupted · {}", job.label))
                        .subtitle("Keep files already present in the destination")
                        .on_run(move |window, cx| {
                            let _ = target.update(cx, |browser, cx| {
                                browser.restart_interrupted(index, cx);
                                browser.focus_job_origin(window, cx);
                            });
                        }),
                );
            }
        }
        for (&id, job) in self.file_jobs.iter().rev() {
            if job.cancel.is_some() && !job.cancelling {
                let target = target.clone();
                items.push(CommandItem::new(format!("Cancel · {}", job.label)).on_run(
                    move |window, cx| {
                        let _ = target.update(cx, |browser, cx| {
                            browser.cancel_activity(id, cx);
                            browser.focus_job_origin(window, cx);
                        });
                    },
                ));
            }
        }
        for entry in &self.activity {
            let index = entry.id;
            if !entry.outputs.is_empty() {
                let target = target.clone();
                items.push(
                    CommandItem::new(format!("Select outputs · {}", entry.label)).on_run(
                        move |window, cx| {
                            let _ = target
                                .update(cx, |browser, cx| browser.show_outputs(index, window, cx));
                        },
                    ),
                );
            }
            if !entry.retry.is_empty() {
                for (label, keep_both) in
                    [("Retry failed", false), ("Copy failed and keep both", true)]
                {
                    let target = target.clone();
                    items.push(
                        CommandItem::new(format!("{label} · {}", entry.label)).on_run(
                            move |window, cx| {
                                let _ = target.update(cx, |browser, cx| {
                                    browser.retry_activity(index, keep_both, cx);
                                    browser.focus_job_origin(window, cx);
                                });
                            },
                        ),
                    );
                }
            }
        }
        if !items.is_empty() {
            self.show_palette(items, window, cx);
        }
    }

    fn confirm_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        let name = match paths.as_slice() {
            [] => return,
            [path] => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            _ => format!("{} items", paths.len()),
        };
        let target = cx.weak_entity();
        let cancel = CommandItem::new("Cancel").on_run({
            let target = target.clone();
            move |window, cx| {
                let _ = target.update(cx, |browser, cx| browser.focus.focus(window, cx));
            }
        });
        let trash = CommandItem::new(format!("Move {name} to Trash")).on_run(move |window, cx| {
            let _ = target.update(cx, |browser, cx| {
                browser.focus.focus(window, cx);
                browser.trash_paths(paths.clone(), cx);
            });
        });
        self.show_palette(vec![cancel, trash], window, cx);
    }

    fn choose_app(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_path() else {
            return;
        };
        let item_path = path.clone();
        let tab_id = self.tab().id;
        let job = cx.background_executor().spawn(async move {
            let apps = desktop_handlers(&item_path);
            let mpv_available = super::browser::image_path(&item_path)
                && std::env::var_os("PATH").is_some_and(|path| {
                    std::env::split_paths(&path).any(|dir| {
                        rustix::fs::access(dir.join("mpv"), rustix::fs::Access::EXEC_OK).is_ok()
                    })
                });
            (apps, mpv_available)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (apps, mpv_available) = job.await;
            let _ = this.update_in(cx, |browser, window, cx| {
                if browser.tab().id != tab_id || browser.selected_path().as_ref() != Some(&path) {
                    return;
                }
                let target = cx.weak_entity();
                let default_path = path.clone();
                let default =
                    CommandItem::new("Open with default app").on_run(move |window, cx| {
                        let _ = target.update(cx, |browser, cx| {
                            browser.focus.focus(window, cx);
                            browser.open_external(default_path.clone(), cx);
                        });
                    });
                let mut items = vec![default];
                if mpv_available
                    && !apps
                        .as_ref()
                        .is_ok_and(|apps| apps.iter().any(|(id, _)| id == "mpv.desktop"))
                {
                    let target = cx.weak_entity();
                    let path = path.clone();
                    items.push(CommandItem::new("mpv · Browse folder images").on_run(
                        move |window, cx| {
                            let _ = target.update(cx, |browser, cx| {
                                browser.focus.focus(window, cx);
                                browser.launch_handler("mpv.desktop".into(), path.clone(), cx);
                            });
                        },
                    ));
                }
                match apps {
                    Ok(apps) => {
                        for (id, name) in apps {
                            let target = cx.weak_entity();
                            let path = path.clone();
                            items.push(CommandItem::new(name).keywords([id.clone()]).on_run(
                                move |window, cx| {
                                    let _ = target.update(cx, |browser, cx| {
                                        browser.focus.focus(window, cx);
                                        browser.launch_handler(id.clone(), path.clone(), cx);
                                    });
                                },
                            ));
                        }
                    }
                    Err(error) => items.push(CommandItem::new(error.to_string()).disabled(true)),
                }
                browser.show_palette(items, window, cx);
            });
        })
        .detach();
    }
}

pub(crate) fn command_matches(query: &str, items: &[CommandItem]) -> Vec<usize> {
    if query.trim().is_empty() {
        return (0..items.len()).collect();
    }
    let lowered = query.trim().to_lowercase();
    let pattern = Pattern::new(
        query,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut chars = Vec::new();
    let mut hits: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let text = item.haystack();
            let label = item.label.trim_end_matches(['…', '.']).to_lowercase();
            let label_match = if label == lowered {
                0
            } else if label.starts_with(&lowered) {
                1
            } else if label.contains(&lowered) {
                2
            } else {
                3
            };
            let primary = pattern.score(Utf32Str::new(&item.label, &mut chars), &mut matcher);
            let score = primary
                .or_else(|| pattern.score(Utf32Str::new(&text, &mut chars), &mut matcher))?;
            Some((
                item.disabled,
                label_match,
                primary.is_none(),
                std::cmp::Reverse(score),
                index,
            ))
        })
        .collect();
    hits.sort_unstable();
    hits.into_iter().map(|(_, _, _, _, index)| index).collect()
}

pub(crate) struct FileMenu {
    pub origin: Point<Pixels>,
    pub items: Vec<Spec>,
    pub selected: usize,
}

impl Browser {
    pub(crate) fn open_menu(
        &mut self,
        origin: Point<Pixels>,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = if let Some(index) = index {
            if !self.tab().is_selected(index) {
                self.select(index, cx);
            } else {
                self.tab_mut().selection = Some(index);
            }
            COMMANDS
                .iter()
                .copied()
                .filter(|spec| spec.menu > 0 && self.command_available(spec.command))
                .collect::<Vec<_>>()
        } else {
            [NewFolder, NewFile, Paste, Refresh, SearchNames, SearchText]
                .into_iter()
                .filter(|command| self.command_available(*command))
                .filter_map(|command| {
                    COMMANDS
                        .iter()
                        .find(|spec| spec.command == command)
                        .copied()
                })
                .collect()
        };
        if items.is_empty() {
            return;
        }
        self.menu = Some(FileMenu {
            origin,
            items,
            selected: 0,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn dismiss_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(crate) fn step_menu(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            menu.selected =
                (menu.selected as isize + delta).rem_euclid(menu.items.len() as isize) as usize;
            cx.notify();
        }
    }

    pub(crate) fn choose_menu(
        &mut self,
        choice: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let command = self.menu.as_ref().and_then(|menu| {
            menu.items
                .get(choice.unwrap_or(menu.selected))
                .map(|spec| spec.command)
        });
        self.dismiss_menu(window, cx);
        if let Some(command) = command {
            self.run_command(command, window, cx);
        }
    }
}

fn desktop_handlers(path: &Path) -> io::Result<Vec<(String, String)>> {
    fn gio(args: &[&std::ffi::OsStr]) -> io::Result<String> {
        let result = Command::new("gio").env("LC_ALL", "C").args(args).output()?;
        if !result.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&result.stderr).trim().to_owned(),
            ));
        }
        String::from_utf8(result.stdout).map_err(io::Error::other)
    }
    use std::ffi::OsStr;
    let info = gio(&[
        OsStr::new("info"),
        OsStr::new("-a"),
        OsStr::new("standard::content-type"),
        path.as_os_str(),
    ])?;
    let mime = info
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("standard::content-type: "))
        .ok_or_else(|| io::Error::other("Could not detect the file type."))?;
    let handlers = gio(&[OsStr::new("mime"), OsStr::new(mime)])?;
    let mut seen = HashSet::new();
    Ok(handlers
        .lines()
        .filter_map(|line| {
            let id = line.strip_prefix('\t')?.trim();
            if !id.ends_with(".desktop") || id.contains('/') || !seen.insert(id) {
                return None;
            }
            Some((id.to_owned(), desktop_name(id)))
        })
        .collect())
}

fn desktop_name(id: &str) -> String {
    let home = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let dirs = env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home.into_iter()
        .chain(env::split_paths(&dirs))
        .find_map(|dir| {
            let body = fs::read_to_string(dir.join("applications").join(id)).ok()?;
            body.lines()
                .skip_while(|line| *line != "[Desktop Entry]")
                .skip(1)
                .take_while(|line| !line.starts_with('['))
                .find_map(|line| line.strip_prefix("Name=").map(str::to_owned))
        })
        .unwrap_or_else(|| id.trim_end_matches(".desktop").to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_palette_labels_outrank_fuzzy_matches() {
        let items = [
            CommandItem::new("Open folder in new tab"),
            CommandItem::new("New folder"),
            CommandItem::new("New folder preset"),
            CommandItem::new("New folder").disabled(true),
        ];
        assert_eq!(command_matches("new folder", &items), [1, 2, 0, 3]);
    }

    #[test]
    fn palette_matches_aliases_and_abbreviations() {
        let items = [
            CommandItem::new("Extract archive here").keywords(["unzip"]),
            CommandItem::new("Copy absolute path"),
        ];
        assert_eq!(command_matches("unzip", &items), [0]);
        assert_eq!(command_matches("cap", &items).first(), Some(&1));
    }
}

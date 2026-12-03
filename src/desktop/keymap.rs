use std::collections::BTreeMap;

use gpui::{App, Global, KeyBinding, Keystroke};

use super::browser::*;

#[derive(Clone, Copy)]
pub(crate) struct Shortcut {
    pub id: &'static str,
    pub title: &'static str,
    pub default: &'static str,
    context: &'static str,
    bind: fn(&str) -> KeyBinding,
}

macro_rules! shortcut {
    ($id:literal, $title:literal, $default:literal, $action:ident, $context:literal) => {
        Shortcut {
            id: $id,
            title: $title,
            default: $default,
            context: $context,
            bind: |key| KeyBinding::new(key, $action, Some($context)),
        }
    };
}

pub(crate) const SHORTCUTS: &[Shortcut] = &[
    shortcut!("palette", "Command palette", "ctrl-p", OpenPalette, "Files"),
    shortcut!(
        "selection",
        "Selection actions",
        "e",
        OpenSelectionCommands,
        "FileContents"
    ),
    shortcut!(
        "filter",
        "Filter current folder",
        "s",
        Filter,
        "FileContents"
    ),
    shortcut!(
        "search",
        "Search filenames",
        "f",
        SearchNames,
        "FileContents"
    ),
    shortcut!(
        "search_contents",
        "Search file contents",
        "ctrl-shift-f",
        SearchText,
        "Files"
    ),
    shortcut!("parent", "Go to parent folder", "i", Parent, "FileContents"),
    shortcut!("left", "Move left", "h", Left, "FileContents"),
    shortcut!("down", "Move down", "j", Down, "FileContents"),
    shortcut!("up", "Move up", "k", Up, "FileContents"),
    shortcut!("right", "Move right", "l", Right, "FileContents"),
    shortcut!("preview", "Quick Look", "space", QuickLook, "FileContents"),
    shortcut!("new_tab", "New tab", "ctrl-t", NewTab, "Files"),
    shortcut!("next_tab", "Next tab", "ctrl-tab", NextTab, "Files"),
    shortcut!(
        "previous_tab",
        "Previous tab",
        "ctrl-shift-tab",
        PreviousTab,
        "Files"
    ),
    shortcut!("rename", "Rename", "f2", RenameFile, "FileContents"),
    shortcut!(
        "extract",
        "Extract archive",
        "ctrl-e",
        ExtractArchive,
        "FileContents"
    ),
];

struct Builtins(Vec<KeyBinding>);
impl Global for Builtins {}

pub(crate) fn remember_defaults(cx: &mut App) {
    let keys = cx.key_bindings().borrow().bindings().cloned().collect();
    cx.set_global(Builtins(keys));
}

impl Shortcut {
    pub fn context_in_file_view(self) -> bool {
        self.context == "FileContents"
    }

    pub fn value<'a>(self, shortcuts: &'a BTreeMap<String, String>) -> &'a str {
        shortcuts.get(self.id).map_or(self.default, String::as_str)
    }

    fn replaces(self, binding: &KeyBinding) -> bool {
        let default = (self.bind)(self.default);
        default.action().name() == binding.action().name()
            && default.keystrokes().len() == binding.keystrokes().len()
            && binding.match_keystrokes(default.keystrokes()) == Some(false)
            && binding.predicate() == default.predicate()
    }
}

fn parse(shortcut: Shortcut, value: &str) -> Result<KeyBinding, &'static str> {
    let parts: Vec<_> = value.split_whitespace().collect();
    if !(1..=2).contains(&parts.len()) {
        return Err("Enter one key or a two-key sequence.");
    }
    for (index, part) in parts.iter().enumerate() {
        let key = Keystroke::parse(part).map_err(|_| "Use a shortcut like ctrl-p or g g.")?;
        let function_key = key
            .key
            .strip_prefix('f')
            .and_then(|key| key.parse::<u8>().ok())
            .is_some_and(|key| (1..=24).contains(&key));
        let special_key = matches!(
            key.key.as_str(),
            "space"
                | "tab"
                | "enter"
                | "backspace"
                | "delete"
                | "left"
                | "right"
                | "up"
                | "down"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
                | "insert"
        );
        if key.key == "escape"
            || key.key_char.is_some()
            || !(function_key
                || special_key
                || key.key.chars().count() == 1 && !key.key.chars().any(char::is_control))
        {
            return Err("Use letters, numbers, function keys, or named keys like space.");
        }
        if index == 0
            && shortcut.context == "Files"
            && !function_key
            && !(key.modifiers.control || key.modifiers.alt || key.modifiers.platform)
        {
            return Err("App-wide shortcuts need Ctrl, Alt, Super, or a function key.");
        }
    }
    Ok((shortcut.bind)(value))
}

fn conflicts(a: &KeyBinding, b: &KeyBinding) -> bool {
    a.match_keystrokes(b.keystrokes()).is_some() || b.match_keystrokes(a.keystrokes()).is_some()
}

pub(crate) fn validate(
    shortcut: Shortcut,
    value: &str,
    current: &BTreeMap<String, String>,
    cx: &App,
) -> Result<(), String> {
    let candidate = parse(shortcut, value).map_err(str::to_owned)?;
    for other in SHORTCUTS
        .iter()
        .copied()
        .filter(|other| other.id != shortcut.id)
    {
        if parse(other, other.value(current)).is_ok_and(|binding| conflicts(&binding, &candidate)) {
            return Err(format!("This shortcut is already used by {}.", other.title));
        }
    }
    if cx.global::<Builtins>().0.iter().any(|binding| {
        let app_context = binding
            .predicate()
            .is_some_and(|ctx| matches!(ctx.to_string().as_str(), "Files" | "FileContents"));
        app_context
            && !shortcut.replaces(binding)
            && !SHORTCUTS
                .iter()
                .any(|other| current.contains_key(other.id) && other.replaces(binding))
            && conflicts(binding, &candidate)
    }) {
        return Err("This shortcut conflicts with a built-in shortcut or sequence.".into());
    }
    Ok(())
}

pub(crate) fn apply(shortcuts: &BTreeMap<String, String>, cx: &mut App) {
    let mut overrides = Vec::new();
    for shortcut in SHORTCUTS.iter().copied() {
        if let Some(value) = shortcuts.get(shortcut.id)
            && validate(shortcut, value, shortcuts, cx).is_ok()
            && let Ok(binding) = parse(shortcut, value)
        {
            overrides.push((shortcut, binding));
        }
    }
    let mut bindings: Vec<_> = cx
        .global::<Builtins>()
        .0
        .iter()
        .filter(|binding| {
            !overrides
                .iter()
                .any(|(shortcut, _)| shortcut.replaces(binding))
        })
        .cloned()
        .collect();
    bindings.extend(overrides.into_iter().map(|(_, binding)| binding));
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
}

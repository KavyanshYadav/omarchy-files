use std::{
    collections::{HashMap, HashSet, VecDeque},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use gpui::{AnyElement, App, Global, ObjectFit, Svg, img, prelude::*, px, rgb};
use gpuikit::theme::{GlobalTheme, Theme, ThemeVariant};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Inputs {
    colors: String,
    icon_theme: String,
    light_marker: bool,
}

#[derive(Clone)]
pub(crate) struct DesktopStyle {
    pub ink: u32,
    pub muted: u32,
    pub surface: u32,
    pub rail: u32,
    pub line: u32,
    pub accent: u32,
    pub selected: u32,
    pub hover: u32,
    pub error: u32,
    pub font: String,
    pub mono: String,
    icons: Arc<HashMap<(&'static str, u16), PathBuf>>,
    dark: bool,
}

impl Global for DesktopStyle {}

const ICONS: &[&str] = &[
    "view-grid",
    "view-list",
    "document-open",
    "go-previous",
    "go-next",
    "go-up",
    "go-home",
    "list-add",
    "window-close",
    "edit-find",
    "document-edit",
    "view-preview",
    "user-home",
    "user-desktop",
    "folder-documents",
    "folder-download",
    "folder-pictures",
    "folder-music",
    "folder-videos",
    "drive-harddisk",
    "folder",
    "text-x-generic",
    "image-x-generic",
    "video-x-generic",
    "audio-x-generic",
    "package-x-generic",
    "application-pdf",
    "text-x-script",
    "emblem-symbolic-link",
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub(crate) fn parse(value: &str) -> Self {
        match value {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }
}

struct Appearance {
    system: DesktopStyle,
    mode: ThemeMode,
    system_icons: bool,
}
impl Global for Appearance {}

impl Appearance {
    fn resolved(&self) -> DesktopStyle {
        let mut style = self.system.clone();
        if self.mode != ThemeMode::System {
            let (surface, ink, accent, error) = match self.mode {
                ThemeMode::Dark => (0x191c20, 0xedeff2, 0xe8a28e, 0xf28888),
                _ => (0xf8fafb, 0x242a30, 0xa53d26, 0xa32424),
            };
            style.dark = self.mode == ThemeMode::Dark;
            style.surface = surface;
            style.ink = ink;
            style.accent = accent;
            style.error = error;
            style.muted = mix(surface, ink, 72);
            style.rail = mix(surface, ink, 5);
            style.line = mix(surface, ink, 23);
            style.selected = mix(surface, accent, 18);
            style.hover = mix(surface, ink, 10);
        }
        if !self.system_icons {
            style.icons = Arc::new(HashMap::new());
        }
        style
    }
}

pub(crate) fn set_appearance(cx: &mut App, mode: ThemeMode, system_icons: bool) {
    let appearance = cx.global_mut::<Appearance>();
    appearance.mode = mode;
    appearance.system_icons = system_icons;
    let style = appearance.resolved();
    install(cx, style);
}

pub(crate) fn start(cx: &mut App, mode: ThemeMode, system_icons: bool) {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let state = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/state"));
    let roots = [
        state.join("omarchy/current/theme"),
        home.join(".config/omarchy/current/theme"),
    ];
    let icon_fallback = setting("icon-theme").unwrap_or_else(|| "hicolor".into());
    let font = desktop_font("font-name", "sans-serif");
    let mono =
        fontconfig_mono().unwrap_or_else(|| desktop_font("monospace-font-name", "monospace"));
    let mut current = read_inputs(&roots, &icon_fallback);
    cx.set_global(Appearance {
        system: style(&current, &font, &mono, &home, true),
        mode,
        system_icons,
    });
    set_appearance(cx, mode, system_icons);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let paths = roots.clone();
            let fallback = icon_fallback.clone();
            let last = current.clone();
            let (font, mono, home) = (font.clone(), mono.clone(), home.clone());
            let next = cx
                .background_executor()
                .spawn(async move {
                    let next = read_inputs(&paths, &fallback);
                    (next != last).then(|| {
                        let style = style(&next, &font, &mono, &home, true);
                        (next, style)
                    })
                })
                .await;
            if let Some((next, style)) = next {
                current = next;
                let _ = cx.update(|cx| {
                    let appearance = cx.global_mut::<Appearance>();
                    appearance.system = style;
                    let style = appearance.resolved();
                    install(cx, style);
                });
            }
        }
    })
    .detach();
}

pub(crate) fn browser_palette() -> serde_json::Value {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let state = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/state"));
    let roots = [
        state.join("omarchy/current/theme"),
        home.join(".config/omarchy/current/theme"),
    ];
    let prefs = crate::preferences::Preferences::load();
    let style = Appearance {
        system: style(&read_inputs(&roots, ""), "", "", &home, false),
        mode: prefs.theme_mode,
        system_icons: false,
    }
    .resolved();
    let hex = |color| format!("#{color:06x}");
    serde_json::json!({
        "dark": style.dark, "surface": hex(style.surface), "rail": hex(style.rail),
        "ink": hex(style.ink), "muted": hex(style.muted), "line": hex(style.line),
        "accent": hex(style.accent), "selected": hex(style.selected),
        "hover": hex(style.hover), "error": hex(style.error),
    })
}

fn install(cx: &mut App, style: DesktopStyle) {
    let mut theme = Theme::new(
        "System",
        if style.dark {
            ThemeVariant::Dark
        } else {
            ThemeVariant::Light
        },
        rgb(style.ink).into(),
        rgb(style.surface).into(),
        rgb(style.rail).into(),
        rgb(style.line).into(),
        rgb(style.accent).into(),
    );
    theme.fg_muted_color = Some(rgb(style.muted).into());
    theme.selection_color = Some(rgb(style.selected).into());
    theme.button_bg_hover_color = Some(rgb(style.hover).into());
    theme.input_bg_color = Some(rgb(style.surface).into());
    theme.input_border_color = Some(rgb(style.line).into());
    theme.input_border_hover_color = Some(rgb(style.muted).into());
    theme.input_border_focused_color = Some(rgb(style.accent).into());
    cx.set_global(GlobalTheme(Arc::new(theme)));
    cx.set_global(style);
    cx.refresh_windows();
}

fn setting(key: &str) -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", key])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| {
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .trim_matches('\'')
                .to_owned()
        })
        .filter(|value| !value.is_empty())
}

fn fontconfig_mono() -> Option<String> {
    let out = Command::new("fc-match")
        .args(["monospace", "-f", "%{family}"])
        .output()
        .ok()?;
    let family = String::from_utf8_lossy(&out.stdout)
        .split(',')
        .next()?
        .trim()
        .to_owned();
    (out.status.success() && !family.is_empty()).then_some(family)
}

fn desktop_font(key: &str, fallback: &str) -> String {
    let Some(name) = setting(key) else {
        return fallback.into();
    };
    match name.rsplit_once(' ') {
        Some((family, size)) if size.parse::<f32>().is_ok() => family.to_owned(),
        _ => name,
    }
}

fn read_inputs(roots: &[PathBuf], fallback: &str) -> Inputs {
    let root = roots.iter().find(|path| path.join("colors.toml").is_file());
    Inputs {
        colors: root
            .and_then(|root| fs::read_to_string(root.join("colors.toml")).ok())
            .unwrap_or_default(),
        icon_theme: root
            .and_then(|root| fs::read_to_string(root.join("icons.theme")).ok())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| fallback.to_owned()),
        light_marker: root.is_some_and(|root| root.join("light.mode").exists()),
    }
}

fn style(inputs: &Inputs, font: &str, mono: &str, home: &Path, with_icons: bool) -> DesktopStyle {
    let colors = inputs.colors.parse::<toml::Table>().unwrap_or_default();
    let color = |name: &str| {
        let hex = colors.get(name)?.as_str()?.trim_start_matches('#');
        (hex.len() == 6)
            .then(|| u32::from_str_radix(hex, 16).ok())
            .flatten()
    };
    let surface = color("background").unwrap_or(0xf8fafb);
    let ink = color("foreground").unwrap_or(0x242a30);
    let accent = color("accent").unwrap_or(0xa53d26);
    let dark = !inputs.light_marker
        && match colors.get("mode").and_then(toml::Value::as_str) {
            Some("dark") => true,
            Some("light") => false,
            _ => ((surface >> 16) + ((surface >> 8) & 255) + (surface & 255)) < 384,
        };
    DesktopStyle {
        ink,
        accent,
        surface,
        dark,
        muted: mix(surface, ink, 72),
        rail: color("dark_background").unwrap_or_else(|| mix(surface, ink, 5)),
        line: mix(surface, ink, 23),
        selected: mix(surface, accent, 18),
        hover: mix(surface, ink, 10),
        error: color("red").unwrap_or(accent),
        font: font.into(),
        mono: mono.into(),
        icons: Arc::new(if with_icons {
            load_icons(home, &inputs.icon_theme)
        } else {
            HashMap::new()
        }),
    }
}

fn mix(a: u32, b: u32, b_percent: u32) -> u32 {
    [0, 8, 16].into_iter().fold(0, |result, shift| {
        let (a, b) = ((a >> shift) & 255, (b >> shift) & 255);
        result | (((a * (100 - b_percent) + b * b_percent) / 100) << shift)
    })
}

impl DesktopStyle {
    pub fn paint_icon(&self, name: &str, size: u16, color: u32, fallback: Svg) -> AnyElement {
        let symbolic = size <= 18;
        match self.icons.get(&(name, size)) {
            Some(path)
                if symbolic
                    && path
                        .file_stem()
                        .is_some_and(|stem| stem.to_string_lossy().ends_with("-symbolic"))
                    && path.extension().is_some_and(|ext| ext == "svg") =>
            {
                gpui::svg()
                    .external_path(path.to_string_lossy().into_owned())
                    .size(px(size.into()))
                    .text_color(rgb(color))
                    .into_any_element()
            }
            Some(path) => img(path.clone())
                .size(px(size.into()))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => fallback
                .size(px(size.into()))
                .text_color(rgb(color))
                .into_any_element(),
        }
    }
}

fn load_icons(home: &Path, theme: &str) -> HashMap<(&'static str, u16), PathBuf> {
    let local = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let shared =
        env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let roots: Vec<_> = [local.join("icons"), home.join(".icons")]
        .into_iter()
        .chain(env::split_paths(&shared).map(|path| path.join("icons")))
        .collect();
    let mut queue = VecDeque::from([theme.to_owned()]);
    let mut visited = HashSet::new();
    let mut found = HashMap::new();
    loop {
        let Some(theme) = queue
            .pop_front()
            .or_else(|| (!visited.contains("hicolor")).then(|| "hicolor".into()))
        else {
            break;
        };
        if theme.is_empty()
            || Path::new(&theme).file_name().and_then(|name| name.to_str()) != Some(&theme)
            || !visited.insert(theme.clone())
        {
            continue;
        }
        for root in &roots {
            let base = root.join(&theme);
            let Ok(index) = fs::read_to_string(base.join("index.theme")) else {
                continue;
            };
            let header: HashMap<_, _> = index
                .lines()
                .skip_while(|line| line.trim() != "[Icon Theme]")
                .skip(1)
                .take_while(|line| !line.starts_with('['))
                .filter_map(|line| line.split_once('='))
                .collect();
            if let Some(inherits) = header.get("Inherits") {
                queue.extend(inherits.split(',').map(|name| name.trim().to_owned()));
            }
            let dirs: Vec<_> = header
                .get("Directories")
                .into_iter()
                .chain(header.get("ScaledDirectories"))
                .flat_map(|value| value.split(','))
                .map(str::trim)
                .collect();
            for size in [14_u16, 16, 17, 24, 25, 28, 48, 64, 96, 128] {
                let mut dirs = dirs.clone();
                dirs.sort_by_key(|dir| icon_directory_score(dir, size));
                for &name in ICONS {
                    if found.contains_key(&(name, size)) {
                        continue;
                    }
                    let variants = if size <= 18 {
                        [format!("{name}-symbolic"), name.into()]
                    } else {
                        [name.into(), format!("{name}-symbolic")]
                    };
                    if let Some(path) = variants.iter().find_map(|name| {
                        dirs.iter().find_map(|dir| {
                            ["svg", "png"].into_iter().find_map(|ext| {
                                let path = base.join(dir).join(format!("{name}.{ext}"));
                                path.is_file().then_some(path)
                            })
                        })
                    }) {
                        found.insert((name, size), path);
                    }
                }
            }
        }
    }
    found
}

// Prefer assets with enough pixels for high-density displays. Scaling a smaller
// bitmap up makes the large grid icons visibly blurry.
fn icon_directory_score(dir: &str, size: u16) -> (u8, u32) {
    let name = dir.split('/').next().unwrap_or(dir);
    let Some((dimensions, scale)) = name.split_once('@').map_or_else(
        || Some((name, 1_u32)),
        |(dimensions, scale)| Some((dimensions, scale.strip_suffix('x')?.parse().ok()?)),
    ) else {
        return (2, u32::MAX);
    };
    let Some(pixels) = dimensions
        .split('x')
        .next()
        .and_then(|n| n.parse::<u32>().ok())
    else {
        return (2, u32::MAX);
    };
    let pixels = pixels.saturating_mul(scale);
    let target = u32::from(size) * 2;
    (u8::from(pixels < target), pixels.abs_diff(target))
}

#[cfg(test)]
mod icon_tests {
    use super::icon_directory_score;

    #[test]
    fn chooses_high_resolution_icons_before_upscaling() {
        assert!(
            icon_directory_score("48x48@2x/places", 48) < icon_directory_score("48x48/places", 48)
        );
        assert!(
            icon_directory_score("256x256/places", 128)
                < icon_directory_score("48x48@2x/places", 128)
        );
        assert!(
            icon_directory_score("256x256/places", 96)
                < icon_directory_score("48x48@2x/places", 96)
        );
    }
}

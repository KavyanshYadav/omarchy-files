mod gallery;
pub(crate) mod hover;
mod mpv;
mod player;

pub(crate) use gallery::Gallery;
pub(crate) use player::Player;

use std::path::{Path, PathBuf};

pub(crate) enum TabMedia {
    Video(PathBuf),
    Images(gpui::Entity<Gallery>),
    Downloads(gpui::Entity<crate::downloads::Downloads>),
    Editor,
}

impl TabMedia {
    pub(crate) fn title(&self) -> &'static str {
        match self {
            Self::Video(_) => "Video",
            Self::Images(_) => "Images",
            Self::Downloads(_) => "Downloads",
            Self::Editor => "Neovim",
        }
    }
}

pub(crate) fn video_path(path: &Path) -> bool {
    path.extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "mp4"
                    | "m4v"
                    | "mkv"
                    | "webm"
                    | "mov"
                    | "avi"
                    | "mpeg"
                    | "mpg"
                    | "ts"
                    | "mts"
                    | "m2ts"
                    | "vob"
                    | "ogv"
                    | "wmv"
                    | "flv"
                    | "3gp"
            )
        })
}

pub(crate) fn gallery_image(path: &Path) -> bool {
    path.extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "jpe" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "ico"
            )
        })
}

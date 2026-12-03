use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use gpui::{
    Bounds, ObjectFit, Pixels, Point, Render, RenderImage, Window, div, img, point, prelude::*, px,
    rgb, size,
};

use super::theme::DesktopStyle;

pub(crate) const PADDING: f32 = 24.;
pub(crate) const GUTTER: f32 = 12.;

#[derive(Clone, Copy)]
pub(crate) struct FileGrid {
    pub columns: usize,
    pub width: f32,
    pub tiles: bool,
    pub tile_height: f32,
}

impl FileGrid {
    pub fn row_height(self) -> f32 {
        if self.tiles {
            self.tile_height + GUTTER
        } else {
            38.
        }
    }

    pub fn item(self, index: usize) -> Bounds<Pixels> {
        let row = index / self.columns;
        let column = index % self.columns;
        Bounds {
            origin: point(
                px(PADDING + column as f32 * (self.width + GUTTER)),
                px(row as f32 * self.row_height()),
            ),
            size: size(
                px(self.width),
                px(if self.tiles { self.tile_height } else { 34. }),
            ),
        }
    }

    pub fn intersects(self, area: Bounds<Pixels>, count: usize) -> impl Iterator<Item = usize> {
        let row_height = self.row_height();
        let total_rows = count.div_ceil(self.columns);
        let first = (f32::from(area.top()) / row_height).floor() as usize;
        let end = (f32::from(area.bottom()) / row_height).ceil() as usize;
        (first.min(total_rows) * self.columns..(end.min(total_rows) * self.columns).min(count))
            .filter(move |index| self.item(*index).intersects(&area))
    }

    pub fn item_at(self, position: Point<Pixels>, count: usize) -> Option<usize> {
        if position.x < px(PADDING) || position.y < px(0.) {
            return None;
        }
        let row = (f32::from(position.y) / self.row_height()).floor() as usize;
        let column = (f32::from(position.x - px(PADDING)) / (self.width + GUTTER)).floor() as usize;
        let index = row.checked_mul(self.columns)?.checked_add(column)?;
        (column < self.columns && index < count && self.item(index).contains(&position))
            .then_some(index)
    }
}

pub(crate) struct Marquee {
    pub tab: usize,
    pub start: Point<Pixels>,
    pub end: Point<Pixels>,
    pub pressed_at: Point<Pixels>,
    pub base: BTreeSet<usize>,
    pub active: bool,
}

impl Marquee {
    pub fn bounds(&self) -> Bounds<Pixels> {
        Bounds::from_corners(
            point(self.start.x.min(self.end.x), self.start.y.min(self.end.y)),
            point(self.start.x.max(self.end.x), self.start.y.max(self.end.y)),
        )
    }
}

#[derive(Clone, Default)]
pub(crate) struct DragFiles {
    pub(crate) items: Rc<RefCell<Vec<(PathBuf, bool)>>>,
    pub(crate) hover_tab: Rc<Cell<Option<(usize, Instant)>>>,
}

impl DragFiles {
    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        self.items
            .borrow()
            .iter()
            .map(|(path, _)| path.clone())
            .collect()
    }
}

pub(crate) struct DragPreviewItem {
    pub(crate) entry: file_engine::Entry,
    pub(crate) thumbnail: Option<Arc<RenderImage>>,
}

pub(crate) struct FileDragPreview {
    pub(crate) items: Vec<DragPreviewItem>,
    pub(crate) count: usize,
    pub(crate) offset: Point<Pixels>,
}

impl Render for FileDragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>();
        let pointer = window.mouse_position();
        let viewport = window.viewport_size();
        let height = px(16.
            + self.items.len() as f32 * 34.
            + if self.count > self.items.len() {
                18.
            } else {
                0.
            });
        let x = if pointer.x + px(224.) > viewport.width {
            px(-224.)
        } else {
            px(12.)
        };
        let y = if pointer.y + height + px(14.) > viewport.height {
            -height - px(14.)
        } else {
            px(14.)
        };
        div().relative().child(
            div()
                .relative()
                .left(self.offset.x + x)
                .top(self.offset.y + y)
                .w(px(212.))
                .p_1p5()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(style.line))
                .bg(rgb(style.rail))
                .shadow_lg()
                .text_color(rgb(style.ink))
                .text_size(px(12.))
                .flex()
                .flex_col()
                .gap_1()
                .children(self.items.iter().map(|item| {
                    let visual = if let Some(thumbnail) = &item.thumbnail {
                        img(thumbnail.clone())
                            .size(px(26.))
                            .object_fit(ObjectFit::Contain)
                            .flex_none()
                            .into_any_element()
                    } else if item.entry.kind == file_engine::EntryKind::Directory {
                        super::view::folder_mark(style, 22, false)
                    } else {
                        let (icon, name, _) = super::view::entry_visual(&item.entry);
                        style.paint_icon(name, 22, style.muted, icon)
                    };
                    div()
                        .h(px(30.))
                        .px_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(26.))
                                .flex_none()
                                .flex()
                                .justify_center()
                                .items_center()
                                .child(visual),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(item.entry.name.to_string_lossy().into_owned()),
                        )
                }))
                .when(self.count > self.items.len(), |preview| {
                    preview.child(
                        div()
                            .px_1()
                            .text_xs()
                            .text_color(rgb(style.muted))
                            .child(format!("+{} more", self.count - self.items.len())),
                    )
                }),
        )
    }
}

pub(crate) fn relative_path(base: &Path, target: &Path) -> PathBuf {
    if !base.is_absolute() || !target.is_absolute() {
        return target.to_owned();
    }
    let mut from = base.components().peekable();
    let mut to = target.components().peekable();
    while from.peek().is_some() && from.peek() == to.peek() {
        from.next();
        to.next();
    }
    let mut path = PathBuf::new();
    for part in from {
        if matches!(part, Component::Normal(_)) {
            path.push("..");
        } else {
            return target.to_owned();
        }
    }
    path.extend(to.map(|component| component.as_os_str()));
    if path.as_os_str().is_empty() {
        path.push(".");
    } else if path.as_os_str().as_encoded_bytes().starts_with(b"-") {
        path = Path::new(".").join(path);
    }
    path
}

pub(crate) fn shell_paths(base: &Path, paths: &[PathBuf], absolute: bool) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let mut text = Vec::new();
    for target in paths {
        let relative;
        let path = if absolute {
            target
        } else {
            relative = relative_path(base, target);
            &relative
        };
        let bytes = path.as_os_str().as_bytes();
        // A literal terminal control byte could submit the current line outside bracketed paste.
        if bytes.iter().any(u8::is_ascii_control) {
            return None;
        }
        if !text.is_empty() {
            text.push(b' ');
        }
        text.push(b'\'');
        for &byte in bytes {
            if byte == b'\'' {
                text.extend_from_slice(b"'\\''");
            } else {
                text.push(byte);
            }
        }
        text.push(b'\'');
    }
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_drop_quotes_relative_paths_without_submitting_a_command() {
        let paths = [
            PathBuf::from("/tmp/project/it's mine.txt"),
            PathBuf::from("/tmp/project/docs/-draft"),
        ];
        let base = Path::new("/tmp/project/docs");
        let text = shell_paths(base, &paths, false).unwrap();
        assert_eq!(text, b"'../it'\\''s mine.txt' './-draft'");
        assert!(shell_paths(base, &[PathBuf::from("/tmp/project/bad\nname")], false).is_none());
    }

    #[test]
    fn box_hits_tiles_across_rows_without_selecting_gutters() {
        let grid = FileGrid {
            columns: 3,
            width: 100.,
            tiles: true,
            tile_height: 95.,
        };
        assert_eq!(grid.item_at(point(px(130.), px(30.)), 8), None);
        assert_eq!(grid.item_at(point(px(145.), px(108.)), 8), Some(4));
        let area = Bounds::from_corners(point(px(110.), px(80.)), point(px(150.), px(130.)));
        assert_eq!(grid.intersects(area, 8).collect::<Vec<_>>(), [0, 1, 3, 4]);
    }
}

use std::{cell::RefCell, collections::BTreeSet, path::PathBuf, rc::Rc};

use gpui::{Bounds, Pixels, Point, Render, Window, div, point, prelude::*, px, rgb, size};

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
pub(crate) struct DragFiles(pub Rc<RefCell<Vec<(PathBuf, bool)>>>);

pub(crate) struct FileDragPreview(pub usize);

impl Render for FileDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>();
        div()
            .px_3()
            .py_2()
            .rounded(px(5.))
            .bg(rgb(style.rail))
            .border_1()
            .border_color(rgb(style.accent))
            .text_color(rgb(style.ink))
            .text_size(px(12.))
            .child(format!(
                "{} {}",
                self.0,
                if self.0 == 1 { "item" } else { "items" }
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

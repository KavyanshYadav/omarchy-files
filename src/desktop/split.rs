use file_engine::{EntryKind, TransferMode};
use gpui::{Context, IntoElement, Window, div, prelude::*, px, rgb, uniform_list};
use gpuikit::DefaultIcons as Icons;

use super::{browser::Browser, theme::DesktopStyle};

impl Browser {
    pub(crate) fn other_pane(&self) -> Option<usize> {
        if self.tab().terminal_only || self.tab().media.is_some() {
            return None;
        }
        let [left, right] = self.split?;
        let other = if self.tab().id == left {
            right
        } else if self.tab().id == right {
            left
        } else {
            return None;
        };
        self.tabs
            .iter()
            .position(|tab| tab.id == other && !tab.terminal_only && tab.media.is_none())
    }

    pub(crate) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().terminal_only || self.tab().media.is_some() {
            return;
        }
        if self.dashboard_open || self.lan_open || self.activity_open {
            self.activate_tab(self.active, window, cx);
        }
        if self.other_pane().is_some() {
            self.split = None;
        } else {
            let id = self.tab().id;
            let other = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(index, tab)| {
                    *index != self.active && !tab.terminal_only && tab.media.is_none()
                })
                .min_by_key(|(index, _)| index.abs_diff(self.active))
                .map(|(index, _)| index);
            let other_id = if let Some(index) = other {
                self.tabs[index].id
            } else {
                let original = self.active;
                self.add_tab(window, cx);
                let other = self.tab().id;
                self.activate_tab(original, window, cx);
                other
            };
            self.split = Some([id, other_id]);
            self.warm_other_pane(cx);
        }
        cx.notify();
    }

    pub(crate) fn focus_other_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.other_pane() {
            self.activate_tab(index, window, cx);
        }
    }

    pub(crate) fn transfer_to_pane(&mut self, mode: TransferMode, cx: &mut Context<Self>) {
        if let Some(index) = self.other_pane() {
            self.transfer_files(
                self.selected_paths(),
                self.tabs[index].path.clone(),
                mode,
                cx,
            );
        }
    }

    pub(crate) fn inactive_pane(
        &self,
        index: usize,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tab = &self.tabs[index];
        let id = tab.id;
        let style = cx.global::<DesktopStyle>().clone();
        let entity = cx.entity();
        div()
            .w(px(width))
            .flex_none()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(rgb(style.rail))
            .border_x_1()
            .border_color(rgb(style.line))
            .child(
                div()
                    .id(("focus-split", id))
                    .px_3()
                    .h(px(52.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(style.line))
                    .hover(|el| el.bg(rgb(style.hover)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |browser, _, window, cx| {
                        browser.focus_other_pane(window, cx)
                    }))
                    .child(div().truncate().child(tab.path.display().to_string())),
            )
            .when(tab.count() == 0, |el| {
                let message = if tab.loading {
                    "Loading folder…"
                } else if tab.needs_refresh {
                    "Activate pane to load folder"
                } else if tab.error.is_some() {
                    "Folder unavailable"
                } else {
                    "Empty folder"
                };
                el.child(div().p_3().text_color(rgb(style.muted)).child(message))
            })
            .when(tab.count() > 0, |el| {
                el.child(
                    uniform_list(("inactive-split", id), tab.count(), move |range, _, cx| {
                        let browser = entity.read(cx);
                        let Some(tab) = browser.tabs.iter().find(|tab| tab.id == id) else {
                            return Vec::new();
                        };
                        range
                            .filter_map(|row| {
                                let entry = tab.entry(row)?;
                                let preview = tab.path_for(row).filter(|path| {
                                    entry.kind == EntryKind::File
                                        && super::media::hover::supports(path)
                                });
                                let target = entity.clone();
                                let icon = if entry.kind == EntryKind::Directory {
                                    Icons::archive()
                                } else {
                                    Icons::file()
                                };
                                Some(
                                    div()
                                        .id(("split-entry", row))
                                        .h(px(29.))
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .cursor_pointer()
                                        .hover(|el| el.bg(rgb(style.hover)))
                                        .when(tab.is_selected(row), |el| el.bg(rgb(style.selected)))
                                        .child(
                                            icon.size(px(14.))
                                                .flex_none()
                                                .text_color(rgb(style.muted)),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .child(entry.name.to_string_lossy().into_owned()),
                                        )
                                        .when_some(preview, |el, path| {
                                            el.tooltip_show_delay(std::time::Duration::from_millis(
                                                380,
                                            ))
                                            .tooltip(
                                                move |_, cx| {
                                                    cx.new(|cx| {
                                                        super::media::hover::HoverImage::new(
                                                            path.clone(),
                                                            cx,
                                                        )
                                                    })
                                                    .into()
                                                },
                                            )
                                        })
                                        .on_click(move |_, window, cx| {
                                            target.update(cx, |browser, cx| {
                                                if let Some(index) =
                                                    browser.tabs.iter().position(|tab| tab.id == id)
                                                {
                                                    browser.activate_tab(index, window, cx);
                                                    browser.select(row, cx);
                                                }
                                            });
                                        }),
                                )
                            })
                            .collect()
                    })
                    .flex_1()
                    .min_h_0()
                    .w_full(),
                )
            })
    }
}

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use file_engine::{Entry, EntryKind, TransferMode};
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, Context, Div, ElementId, Entity,
    ExternalDragPayload, ExternalPaths, FileDragPaths, FontWeight, MouseButton, ObjectFit, Render,
    Stateful, Svg, Window, anchored, deferred, div, img, prelude::*, px, relative, rgb, rgba,
    uniform_list,
};
use gpuikit::{
    DefaultIcons as Icons,
    elements::{
        button::button,
        text_field::{Adornment, text_field},
    },
};

use super::{browser::*, commands::FileCommand};

use super::{
    selection::{DragFiles, FileDragPreview, FileGrid, GUTTER},
    theme::DesktopStyle,
};

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let width = f32::from(window.viewport_size().width);
        let compact_sidebar = width < 740.;
        let left_width = if compact_sidebar {
            48.
        } else {
            self.prefs.left.min((width - 300.).max(150.))
        };
        let preview_width = self.prefs.right.min((width - left_width - 210.).max(150.));
        let other_pane = if !self.dashboard_open && !self.lan_open && !self.activity_open {
            self.other_pane()
        } else {
            None
        };
        let other_on_left = self.split.is_some_and(|pair| pair[1] == self.tab().id);
        let other_width = if other_pane.is_some() {
            ((width - left_width) / 2.).max(100.)
        } else {
            0.
        };
        let show_preview = self.preview_open && other_pane.is_none();
        let available = width
            - other_width
            - left_width
            - if compact_sidebar { 0. } else { 5. }
            - if show_preview { preview_width + 5. } else { 0. }
            - 48.;
        self.columns = if self.tab().layout == Layout::Grid && self.tab().results.is_none() {
            ((available + 12.) / (self.prefs.grid_size + 12.))
                .floor()
                .max(1.) as usize
        } else {
            1
        };

        if !self.dashboard_open && !self.lan_open && !self.activity_open {
            let columns = self.columns;
            let tile_height = self.prefs.grid_size + 10.;
            let tab = self.tab_mut();
            tab.scroll_columns = columns;
            tab.scroll_row_height = FileGrid {
                columns,
                width: 0.,
                tiles: tab.layout == Layout::Grid && tab.results.is_none(),
                tile_height,
            }
            .row_height();
            if !tab.loading
                && tab.count() > 0
                && let Some(top_item) = tab.restore_top.take()
            {
                let row = top_item.min(tab.count() - 1) / columns;
                tab.scroll
                    .scroll_to_item_strict(row, gpui::ScrollStrategy::Top);
            }
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(style.surface))
            .text_color(rgb(style.ink))
            .font_family(style.font.clone())
            .text_size(px(13.))
            .key_context("Files")
            .on_action(
                cx.listener(|this, _: &OpenPalette, window, cx| this.open_palette(window, cx)),
            )
            .on_action(cx.listener(|this, _: &FuzzyFiles, window, cx| {
                this.run_command(FileCommand::FuzzyFiles, window, cx)
            }))
            .on_action(cx.listener(|this, action: &TabNumber, window, cx| {
                if action.0 < this.tabs.len() {
                    this.activate_tab(action.0, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ReopenTab, window, cx| {
                this.run_command(FileCommand::ReopenTab, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewFolder, window, cx| {
                this.run_command(FileCommand::NewFolder, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.add_tab(window, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if this.lan_open {
                    this.close_lan_settings(cx);
                    this.focus.focus(window, cx);
                } else if this.activity_open {
                    this.escape(window, cx);
                } else {
                    this.close_tab(this.active, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousTab, window, cx| this.step_tab(-1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &Back, _, cx| this.go_back(cx)))
            .on_action(cx.listener(|this, _: &Forward, _, cx| this.go_forward(cx)))
            .on_action(cx.listener(|this, _: &Parent, _, cx| this.parent(cx)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.navigate(this.tab().path.clone(), Navigation::Refresh, cx);
            }))
            .on_action(
                cx.listener(|this, _: &Address, window, cx| this.edit(Field::Address, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &Filter, window, cx| this.edit(Field::Filter, window, cx)),
            )
            .on_action(cx.listener(|this, _: &SearchNames, window, cx| {
                this.edit(Field::SearchNames, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SearchText, window, cx| {
                this.edit(Field::SearchText, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .on_action(
                cx.listener(|this, _: &FocusOtherPane, window, cx| {
                    this.focus_other_pane(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &UndoRename, _, cx| this.undo_rename(cx)))
            .on_action(cx.listener(|this, _: &ToggleLayout, _, cx| {
                let layout = if this.tab().layout == Layout::Grid {
                    Layout::Details
                } else {
                    Layout::Grid
                };
                this.set_layout(layout, cx);
            }))
            .child(self.tab_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.sidebar(left_width, compact_sidebar, cx))
                    .when(!compact_sidebar, |el| el.child(self.divider(true, cx)))
                    .when_some(other_pane.filter(|_| other_on_left), |el, index| {
                        el.child(self.inactive_pane(index, other_width, cx))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .when(self.lan_open, |el| {
                                el.child(page_transition("sharing-transition", self.lan_panel(cx)))
                            })
                            .when(self.dashboard_open, |el| {
                                el.child(page_transition(
                                    "dashboard-transition",
                                    self.dashboard_page(width - left_width, cx),
                                ))
                            })
                            .when(self.activity_open, |el| {
                                el.child(page_transition(
                                    "activity-transition",
                                    self.activity_panel(cx),
                                ))
                            })
                            .when(
                                !self.lan_open && !self.dashboard_open && !self.activity_open,
                                |el| {
                                    el.child(self.toolbar(cx))
                                        .when(
                                            matches!(
                                                self.field,
                                                Some(
                                                    Field::SearchNames
                                                        | Field::SearchText
                                                        | Field::Filter
                                                        | Field::FuzzyFiles
                                                )
                                            ) || self.tab().results.is_some(),
                                            |el| el.child(self.search_modes(cx)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_1()
                                                .min_h_0()
                                                .overflow_hidden()
                                                .child(page_transition(
                                                    ("file-tab-transition", self.tab().id),
                                                    self.contents(available, cx),
                                                ))
                                                .when(show_preview, |el| {
                                                    el.child(self.divider(false, cx))
                                                        .child(self.inspector(preview_width, cx))
                                                }),
                                        )
                                        .child(
                                            self.status_bar(width - left_width - other_width, cx),
                                        )
                                        .when(self.menu.is_some(), |el| {
                                            el.child(self.context_popup(cx))
                                        })
                                },
                            ),
                    )
                    .when_some(other_pane.filter(|_| !other_on_left), |el, index| {
                        el.child(self.inactive_pane(index, other_width, cx))
                    }),
            )
            .child(self.palette.clone())
    }
}

impl Browser {
    fn lan_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        use super::lan::{Protocol, SFTP_PORT, SHARE_PORT};
        let style = cx.global::<DesktopStyle>().clone();
        let mut panel = div()
            .id("lan-panel")
            .track_focus(&self.lan_focus)
            .key_context("LanPanel")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_6()
            .on_action(cx.listener(|this, _: &LanDismiss, window, cx| {
                this.close_lan_settings(cx);
                this.focus.focus(window, cx);
            }));
        let mut contents = div()
            .w_full()
            .max_w(px(700.))
            .mx_auto()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_size(px(23.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Sharing settings"),
            );
        if let Some(share) = &self.lan_share {
            let inbox = share.receiving.then(|| share.root.clone());
            let url = share.url.clone();
            let password = share.password.clone();
            contents = contents
                .child(div().child(if share.receiving {
                    format!("Receiving into {}", share.root.display())
                } else {
                    share.selection_count.map_or_else(|| format!("Read-only folder: {}", share.root.display()), |count| format!("{count} selected files · Read-only"))
                }))
                .child(div().font_family(style.mono.clone()).text_color(rgb(style.accent)).child(share.url.clone()))
                .child(div().child("Username: files"))
                .when(self.lan_reveal_password, |el| el.child(div().font_family(style.mono.clone()).child(share.password.clone())))
                .child(div().text_color(rgb(style.muted)).child(if share.protocol == Protocol::Web {
                    "Scan the QR code and sign in on the web page. Verify the self-signed HTTPS certificate before entering your password."
                } else {
                    "In VLC, open Network and add an SFTP server. Enter the address, port and username shown here, then use the sharing password."
                }))
                .child(div().text_sm().font_family(style.mono.clone()).child(format!("Fingerprint: {}", share.fingerprint)))
                .child(div().flex().flex_wrap().gap_2()
                    .when_some(inbox, |el, path| el.child(button("lan-inbox", "Open upload folder")
                        .on_click(cx.listener(move |this, _, window, cx| this.add_tab_at(path.clone(), window, cx)))))
                    .child(button("lan-copy-url", "Copy address").on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()))))
                    .child(button("lan-reveal", if self.lan_reveal_password { "Hide password" } else { "Show password" }).on_click(cx.listener(|this, _, _, cx| { this.lan_reveal_password = !this.lan_reveal_password; cx.notify(); })))
                    .child(button("lan-copy-password", "Copy password").on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(password.clone()))))
                    .child(button("lan-stop", "Stop sharing").on_click(cx.listener(|this, _, _, cx| this.stop_lan_share(cx)))))
                .child(div().w(px(176.)).p_2().bg(rgb(0xffffff))
                    .child(img(share.qr.clone()).size(px(160.)).object_fit(ObjectFit::Contain)));
        } else if self.lan_starting {
            contents = contents.child(div().child("Starting share…"));
        } else {
            contents = contents
                .child(div().child(self.lan_selection.as_ref().map_or_else(
                    || if self.lan_receive {
                        format!("Create an upload inbox in {}", self.tab().path.display())
                    } else {
                        format!("Share current folder: {}", self.tab().path.display())
                    },
                    |paths| format!("Share {} selected files", paths.len()),
                )))
                .when(self.lan_selection.is_some(), |el| el.child(
                    button("lan-scope-folder", "Use current folder instead")
                        .on_click(cx.listener(|this, _, _, cx| { this.lan_selection = None; cx.notify(); }))
                ))
                .child(div().text_color(rgb(style.muted)).child(if self.lan_receive {
                    "The phone can upload into a new Phone uploads folder. Existing files in the parent folder stay private."
                } else if self.lan_selection.is_some() {
                    "Only the selected files will be available through this read-only share."
                } else {
                    "Sharing is read-only and limited to your home directory. Web clients may access hidden files when they know their paths."
                }))
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Password"))
                .child(div().text_color(rgb(style.muted)).child(if self.lan_password_saved {
                    "Saved password is in use. Enter a new one to replace it."
                } else {
                    "A new password is generated each time unless you save one here."
                }))
                .child(text_field(&self.lan_password_input, cx).placeholder("New password (visible while typing)"))
                .child(div().flex().flex_wrap().gap_2()
                    .child(button("lan-password-save", "Save password").on_click(cx.listener(|this, _, _, cx| this.update_lan_password(true, cx))))
                    .when(self.lan_password_saved, |el| el.child(button("lan-password-reset", "Use generated passwords").on_click(cx.listener(|this, _, _, cx| this.update_lan_password(false, cx))))))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Session length: {} minutes", self.lan_minutes)))
                .child(div().flex().gap_2().children([15, 120, 240].map(|minutes| {
                    button(("lan-time", minutes as usize), format!("{minutes} min"))
                        .on_click(cx.listener(move |this, _, _, cx| { this.lan_minutes = minutes; cx.notify(); }))
                })))
                .child(div().flex().flex_wrap().gap_2()
                    .child(button("lan-start-web", if self.lan_receive { format!("Start phone uploads · {SHARE_PORT}") } else { format!("Start web · {SHARE_PORT}") }).on_click(cx.listener(|this, _, _, cx| this.start_lan_share(Protocol::Web, cx))))
                    .when(!self.lan_receive, |el| el.child(button("lan-start-sftp", format!("Start VLC / SFTP · {SFTP_PORT}")).on_click(cx.listener(|this, _, _, cx| this.start_lan_share(Protocol::Sftp, cx)))))
                    .when(!self.lan_receive && self.lan_selection.is_none(), |el| el.child(
                        button("lan-receive-switch", "Receive files from phone…")
                            .on_click(cx.listener(|this, _, window, cx| this.open_receive_share(window, cx)))
                    )));
        }
        panel = panel.child(contents.when_some(self.lan_error.clone(), |el, error| {
            el.child(div().text_color(rgb(style.error)).child(error))
        }));
        panel.into_any_element()
    }

    fn tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .bg(rgb(style.rail))
            .border_b_1()
            .border_color(rgb(style.line))
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .border_r_1()
                    .border_color(rgb(style.line))
                    .child(Icons::grid().size(px(15.)).text_color(rgb(style.accent)))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Files")),
            )
            .child(
                div()
                    .id("tabs-scroll")
                    .flex()
                    .items_center()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                        let active = index == self.active && !self.lan_open && !self.dashboard_open;
                        let element = div()
                            .id(("tab", tab.id))
                            .flex_none()
                            .h_full()
                            .w(px(148.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .border_r_1()
                            .relative()
                            .border_color(rgb(style.line))
                            .when(active, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .h(px(1.))
                                        .top_0()
                                        .left_0()
                                        .right_0()
                                        .bg(rgb(style.accent)),
                                )
                            })
                            .bg(rgb(if active { style.surface } else { style.rail }))
                            .hover(|el| {
                                el.bg(rgb(if active { style.surface } else { style.hover }))
                            })
                            .cursor_pointer()
                            .child(folder_mark(&style, 14, active))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(display_name(&tab.path)),
                            )
                            .child(
                                icon_control(
                                    &style,
                                    ("close-tab", tab.id),
                                    "window-close",
                                    Icons::cross_2(),
                                    false,
                                )
                                .size(px(24.))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_tab(index, window, cx);
                                    },
                                )),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate_tab(index, window, cx);
                            }));
                        drop_target(element, tab.path.clone(), cx.entity(), &style)
                    })),
            )
            .child(
                icon_control(
                    &style,
                    "split-view",
                    "view-split-left-right",
                    Icons::columns(),
                    self.other_pane().is_some(),
                )
                .tooltip(gpuikit::elements::tooltip::tooltip("Toggle split view"))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_split(window, cx))),
            )
            .child(
                icon_control(&style, "new-tab", "list-add", Icons::plus(), false)
                    .mx_2()
                    .on_click(cx.listener(|this, _, window, cx| this.add_tab(window, cx))),
            )
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let tab = self.tab();
        let back = tab.can_back();
        let forward = tab.can_forward();
        let toolbar = div()
            .h(px(52.))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .bg(rgb(style.surface))
            .border_b_1()
            .border_color(rgb(style.line));
        toolbar
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_none()
                    .child(
                        icon_control(&style, "back", "go-previous", Icons::arrow_left(), false)
                            .when(!back, |el| el.opacity(0.38))
                            .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
                    )
                    .child(
                        icon_control(&style, "forward", "go-next", Icons::arrow_right(), false)
                            .when(!forward, |el| el.opacity(0.38))
                            .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
                    )
                    .child(
                        icon_control(&style, "parent", "go-up", Icons::arrow_up(), false)
                            .on_click(cx.listener(|this, _, _, cx| this.parent(cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .when_some(self.field, |el, field| {
                        el.child(
                            div().w_full().key_context("FileEditor").child(
                                text_field(&self.input, cx)
                                    .placeholder(match field {
                                        Field::Address => "Enter a folder path",
                                        Field::BookmarkGroup | Field::BookmarkSelection => {
                                            "Save folder to group"
                                        }
                                        Field::NewGroup => "Name the new group",
                                        Field::RenameGroup => "Rename group",
                                        Field::Rename => "Enter a new name",
                                        Field::BatchRename => {
                                            "Enter a prefix for numbered filenames"
                                        }
                                        Field::CreateZip => "Name the ZIP archive",
                                        Field::NewFolder => "Name the new folder",
                                        Field::NewFile => "Name the new file",
                                        Field::Filter => "Filter this folder",
                                        Field::FuzzyFiles => "Match filenames in this folder",
                                        Field::SearchNames => {
                                            "Search filenames in this folder and subfolders"
                                        }
                                        Field::SearchText => {
                                            "Search text in this folder and subfolders"
                                        }
                                    })
                                    .prefix(Adornment::icon(if field == Field::Address {
                                        Icons::arrow_right()
                                    } else {
                                        Icons::magnifying_glass()
                                    })),
                            ),
                        )
                    })
                    .when(self.field.is_none(), |el| el.child(self.breadcrumbs(cx))),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        icon_control(
                            &style,
                            "filter",
                            "edit-find",
                            Icons::magnifying_glass(),
                            matches!(
                                self.field,
                                Some(Field::SearchNames | Field::SearchText | Field::FuzzyFiles)
                            ) || tab.results.is_some(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.edit(Field::SearchNames, window, cx)
                        })),
                    )
                    .child(
                        icon_control(
                            &style,
                            "grid",
                            "view-grid",
                            Icons::grid(),
                            tab.layout == Layout::Grid,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.set_layout(Layout::Grid, cx))),
                    )
                    .child(
                        icon_control(
                            &style,
                            "details",
                            "view-list",
                            Icons::list_bullet(),
                            tab.layout == Layout::Details,
                        )
                        .on_click(
                            cx.listener(|this, _, _, cx| this.set_layout(Layout::Details, cx)),
                        ),
                    )
                    .child(
                        icon_control(
                            &style,
                            "bookmark",
                            "starred",
                            Icons::star(),
                            self.prefs
                                .bookmarks
                                .iter()
                                .any(|bookmark| bookmark.path == tab.path),
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.toggle_bookmark(window, cx)),
                        ),
                    )
                    .child(
                        icon_control(
                            &style,
                            "preview",
                            "view-preview",
                            Icons::eye_open(),
                            self.preview_open,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx))),
                    )
                    .child(
                        icon_control(
                            &style,
                            "command-palette",
                            "utilities-terminal",
                            Icons::code(),
                            false,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))),
                    )
                    .child(
                        div()
                            .id("lan-open")
                            .px_2()
                            .py_1()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(rgb(if self.lan_share.is_some() {
                                style.accent
                            } else {
                                style.muted
                            }))
                            .hover(|el| el.bg(rgb(style.hover)))
                            .child(if self.lan_share.is_some() {
                                "Sharing"
                            } else {
                                "Share"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_lan_settings(window, cx);
                            })),
                    ),
            )
    }

    fn search_modes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let selected = self
            .field
            .or_else(|| self.tab().results.as_ref().map(|results| results.field));
        div()
            .h(px(38.))
            .flex_none()
            .px_4()
            .gap_2()
            .flex()
            .items_center()
            .bg(rgb(style.rail))
            .border_b_1()
            .border_color(rgb(style.line))
            .children(
                [
                    ("Filenames", Field::SearchNames),
                    ("File contents", Field::SearchText),
                    ("This folder only", Field::Filter),
                    ("Fuzzy", Field::FuzzyFiles),
                ]
                .into_iter()
                .map(|(label, field)| {
                    div()
                        .id(label)
                        .px_2()
                        .py_1()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .when(selected == Some(field), |el| {
                            el.bg(rgb(style.selected)).text_color(rgb(style.accent))
                        })
                        .hover(|el| el.bg(rgb(style.hover)))
                        .child(label)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.edit(field, window, cx)),
                        )
                }),
            )
            .when(
                matches!(
                    self.field,
                    Some(Field::SearchNames | Field::SearchText | Field::FuzzyFiles)
                ),
                |el| {
                    el.child(
                        div()
                            .ml_auto()
                            .text_size(px(11.))
                            .text_color(rgb(style.muted))
                            .child("Enter to search"),
                    )
                },
            )
    }

    fn breadcrumbs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let path = &self.tab().path;
        let (base, base_name) = if path.starts_with(&self.home) {
            (self.home.as_path(), "Home")
        } else {
            (Path::new("/"), "/")
        };
        let mut crumbs = vec![(base_name.to_owned(), base.to_path_buf())];
        let mut ancestor = base.to_path_buf();
        if let Ok(relative) = path.strip_prefix(base) {
            for component in relative.components() {
                ancestor.push(component);
                crumbs.push((
                    component.as_os_str().to_string_lossy().into_owned(),
                    ancestor.clone(),
                ));
            }
        }
        let len = crumbs.len();
        div()
            .id("address-surface")
            .size_full()
            .gap_1()
            .px_2()
            .flex()
            .items_center()
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(style.line))
            .bg(rgb(style.rail))
            .child(
                div()
                    .id("breadcrumbs")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .overflow_x_scroll()
                    .children(
                        crumbs
                            .into_iter()
                            .enumerate()
                            .map(|(index, (label, path))| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .flex_none()
                                    .when(index > 0, |el| {
                                        el.child(
                                            Icons::chevron_right()
                                                .size(px(12.))
                                                .text_color(rgb(style.muted)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id(("crumb", index))
                                            .px_1()
                                            .py_1()
                                            .rounded(px(2.))
                                            .cursor_pointer()
                                            .font_family(style.mono.clone())
                                            .text_size(px(12.))
                                            .text_color(rgb(if index + 1 == len {
                                                style.ink
                                            } else {
                                                style.muted
                                            }))
                                            .hover(|el| el.bg(rgb(style.hover)))
                                            .child(label)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.navigate(path.clone(), Navigation::Push, cx)
                                            })),
                                    )
                            }),
                    ),
            )
            .child(
                icon_control(
                    &style,
                    "edit-path",
                    "document-edit",
                    Icons::pencil_1(),
                    false,
                )
                .size(px(24.))
                .on_click(cx.listener(|this, _, window, cx| this.edit(Field::Address, window, cx))),
            )
    }

    fn divider(&self, left: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let entity = cx.entity();
        div()
            .id(if left { "resize-left" } else { "resize-right" })
            .w(px(5.))
            .h_full()
            .flex_none()
            .cursor_col_resize()
            .hover(move |el| el.bg(rgb(style.accent)))
            .on_drag(PanelDrag(left), |_, _, _, cx| cx.new(|_| EmptyDrag))
            .on_drag_move(move |event: &gpui::DragMoveEvent<PanelDrag>, window, cx| {
                let left = event.drag(cx).0;
                let x = f32::from(event.event.position.x);
                let width = f32::from(window.viewport_size().width);
                entity.update(cx, |browser, cx| {
                    if left {
                        browser.prefs.left = x.clamp(150., (width - 310.).max(150.)).min(420.);
                    } else {
                        browser.prefs.right =
                            (width - x).clamp(200., (width - 250.).max(200.)).min(620.);
                    }
                    browser.schedule_preferences_save(cx);
                });
            })
    }

    fn sidebar(&self, width: f32, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let navigation = |id, title, icon: Svg, selected| {
            div()
                .id(id)
                .h(px(34.))
                .flex_none()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .when(compact, |el| el.justify_center())
                .rounded(px(5.))
                .cursor_pointer()
                .bg(rgb(if selected { style.selected } else { style.rail }))
                .hover(|el| el.bg(rgb(style.hover)))
                .child(icon.size(px(16.)).text_color(rgb(if selected {
                    style.accent
                } else {
                    style.muted
                })))
                .tooltip(gpuikit::elements::tooltip::tooltip(title))
                .when(!compact, |el| el.child(div().truncate().child(title)))
        };
        div()
            .w(px(width))
            .min_h_0()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p(px(if compact { 5. } else { 10. }))
            .bg(rgb(style.rail))
            .border_r_1()
            .border_color(rgb(style.line))
            .child(
                navigation(
                    "sidebar-dashboard",
                    "Dashboard",
                    Icons::dashboard(),
                    self.dashboard_open,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_dashboard(window, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(!compact, |el| el.child(self.sidebar_places(cx))),
            )
            .child(
                navigation("sidebar-trash", "Trash", Icons::trash(), false)
                    .on_click(cx.listener(|this, _, window, cx| this.browse_trash(window, cx))),
            )
            .when(self.file_jobs.values().any(|job| job.visible), |el| {
                el.child(
                    div()
                        .id("active-sidebar-jobs")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.open_activity(window, cx)))
                        .child(self.sidebar_jobs(compact, &style)),
                )
            })
            .child(
                navigation(
                    "sidebar-activity",
                    if self.interrupted.is_empty() {
                        "Activity"
                    } else {
                        "Activity • Interrupted"
                    },
                    Icons::activity_log(),
                    self.activity_open,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_activity(window, cx))),
            )
            .child(
                navigation(
                    "sidebar-settings",
                    if self.lan_share.is_some() {
                        "Settings • Sharing"
                    } else {
                        "Settings"
                    },
                    Icons::gear(),
                    self.lan_open,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_lan_settings(window, cx))),
            )
    }

    fn sidebar_jobs(&self, compact: bool, style: &DesktopStyle) -> AnyElement {
        let active = self.file_jobs.values().filter(|job| job.visible).count();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded(px(5.))
            .bg(rgb(style.selected))
            .children(
                self.file_jobs
                    .iter()
                    .filter(|(_, job)| job.visible)
                    .take(if compact { 1 } else { 3 })
                    .map(|(id, job)| {
                        let label = job.label.clone();
                        let accent = style.accent;
                        let fraction = job.total.filter(|_| job.completed > 0).map(|total| {
                            (job.completed as f32 / total.max(1) as f32).clamp(0., 1.)
                        });
                        let bar = div()
                            .relative()
                            .w_full()
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(rgb(style.line))
                            .overflow_hidden();
                        let bar = match fraction {
                            Some(value) => {
                                bar.child(div().w(relative(value)).h_full().bg(rgb(accent)))
                            }
                            None => bar.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .h_full()
                                    .w(relative(0.35))
                                    .bg(rgb(accent))
                                    .with_animation(
                                        ("job-activity", *id),
                                        Animation::new(Duration::from_millis(1200))
                                            .repeat()
                                            .with_max_fps(24.),
                                        |el, phase| el.left(relative(phase)),
                                    ),
                            ),
                        };
                        div()
                            .id(("sidebar-job", *id))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .tooltip(gpuikit::elements::tooltip::tooltip(label.clone()))
                            .when(!compact, |el| {
                                el.child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(label),
                                )
                            })
                            .when(!compact && job.total.is_some(), |el| {
                                el.child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(rgb(style.muted))
                                        .child(format!(
                                            "{}/{} items · {}",
                                            job.completed,
                                            job.total.unwrap_or_default(),
                                            byte_size(job.bytes)
                                        )),
                                )
                            })
                            .child(bar)
                    }),
            )
            .when(!compact && active > 3, |el| {
                el.child(div().text_xs().child(format!("+{} more jobs", active - 3)))
            })
            .into_any_element()
    }

    fn sidebar_places(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let active = self.tab().path.as_path();
        div()
            .id("saved-places")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .pt_2()
                    .pb_3()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(style.muted))
                    .child("Places"),
            )
            .child(self.place("Home", self.home.clone(), Icons::home(), active, cx))
            .children(self.places.iter().map(|(name, path)| {
                let icon = match *name {
                    "Desktop" => Icons::desktop(),
                    "Downloads" => Icons::download(),
                    "Pictures" => Icons::image(),
                    "Music" => Icons::speaker_loud(),
                    "Videos" => Icons::video(),
                    _ => Icons::file_text(),
                };
                self.place(name, path.clone(), icon, active, cx)
            }))
            .child(
                div()
                    .mt_3()
                    .pt_3()
                    .border_t_1()
                    .border_color(rgb(style.line))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(style.muted))
                            .child("Saved folders"),
                    )
                    .child(
                        icon_control(&style, "new-group", "list-add", Icons::plus(), false)
                            .size(px(24.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.editing_group = None;
                                this.edit(Field::NewGroup, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("save-current")
                    .mx_1()
                    .px_2()
                    .h(px(31.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|el| el.bg(rgb(style.hover)))
                    .child(Icons::star().size(px(14.)).text_color(rgb(style.accent)))
                    .child(
                        if self
                            .prefs
                            .bookmarks
                            .iter()
                            .any(|bookmark| bookmark.path == self.tab().path)
                        {
                            "Remove current folder"
                        } else {
                            "Save current folder"
                        },
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_bookmark(window, cx))),
            )
            .children(self.prefs.groups.iter().map(|group| {
                let group_name = group.clone();
                let collapsed = self.prefs.collapsed.contains(group);
                let toggle_group = group.clone();
                let add_group = group.clone();
                let rename_group = group.clone();
                let remove_group = group.clone();
                let drop_group = group.clone();
                let target = cx.entity();
                let color = style.selected;
                let header = div()
                    .id(format!("group-{group}"))
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .rounded(px(4.))
                    .drag_over::<DragFiles>(move |style, _, _, _| style.bg(rgb(color)))
                    .on_drop(move |dragged: &DragFiles, _, cx| {
                        cx.stop_propagation();
                        let paths = dragged
                            .0
                            .borrow()
                            .iter()
                            .filter(|(_, is_dir)| *is_dir)
                            .map(|(path, _)| path.clone())
                            .collect();
                        target.update(cx, |browser, cx| {
                            browser.add_bookmarks_to_group(paths, &drop_group, cx)
                        });
                    })
                    .child(
                        div()
                            .id(format!("toggle-{group}"))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .hover(|el| el.bg(rgb(style.hover)))
                            .child(
                                if collapsed {
                                    Icons::chevron_right()
                                } else {
                                    Icons::chevron_down()
                                }
                                .size(px(14.))
                                .text_color(rgb(style.muted)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(group_name),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.prefs.collapsed.contains(&toggle_group) {
                                    this.prefs.collapsed.retain(|group| group != &toggle_group);
                                } else {
                                    this.prefs.collapsed.push(toggle_group.clone());
                                }
                                this.save_preferences(cx);
                            })),
                    )
                    .child(
                        icon_control(
                            &style,
                            format!("add-current-{group}"),
                            "list-add",
                            Icons::plus(),
                            false,
                        )
                        .size(px(18.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.add_bookmarks_to_group(
                                vec![this.tab().path.clone()],
                                &add_group,
                                cx,
                            );
                        })),
                    )
                    .child(
                        icon_control(
                            &style,
                            format!("rename-{group}"),
                            "document-edit",
                            Icons::pencil_1(),
                            false,
                        )
                        .size(px(18.))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.editing_group = Some(rename_group.clone());
                                this.edit(Field::RenameGroup, window, cx);
                            },
                        )),
                    )
                    .child(
                        icon_control(
                            &style,
                            format!("delete-{group}"),
                            "window-close",
                            Icons::cross_2(),
                            false,
                        )
                        .size(px(18.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.prefs.groups.retain(|name| name != &remove_group);
                            this.prefs
                                .bookmarks
                                .retain(|bookmark| bookmark.group != remove_group);
                            this.prefs.collapsed.retain(|name| name != &remove_group);
                            this.save_preferences(cx);
                        })),
                    );
                let entries = self
                    .prefs
                    .bookmarks
                    .iter()
                    .filter(|bookmark| bookmark.group == *group)
                    .map(|bookmark| {
                        let path = bookmark.path.clone();
                        let target = path.clone();
                        let remove = path.clone();
                        let name = display_name(&path);
                        let current = path == active;
                        let row = div()
                            .id(format!("bookmark-{}", path.to_string_lossy()))
                            .h(px(32.))
                            .pl_4()
                            .pr_1()
                            .gap_1()
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .when(current, |el| el.bg(rgb(style.selected)))
                            .hover(|el| el.bg(rgb(style.hover)))
                            .child(
                                div()
                                    .id(format!("open-bookmark-{}", path.to_string_lossy()))
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .cursor_pointer()
                                    .child(style.paint_icon(
                                        "folder",
                                        17,
                                        style.accent,
                                        Icons::archive(),
                                    ))
                                    .child(div().min_w_0().truncate().child(name))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dashboard_go(path.clone(), window, cx)
                                    })),
                            )
                            .child(
                                icon_control(
                                    &style,
                                    format!("remove-bookmark-{}", remove.to_string_lossy()),
                                    "window-close",
                                    Icons::cross_2(),
                                    false,
                                )
                                .size(px(18.))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.prefs
                                            .bookmarks
                                            .retain(|bookmark| bookmark.path != remove);
                                        this.save_preferences(cx);
                                    },
                                )),
                            );
                        drop_target(row, target, cx.entity(), &style)
                    })
                    .collect::<Vec<_>>();
                div()
                    .flex()
                    .flex_col()
                    .child(header)
                    .when(!collapsed, |el| el.children(entries))
            }))
            .child(
                div()
                    .mt_3()
                    .border_t_1()
                    .border_color(rgb(style.line))
                    .pt_3()
                    .child(self.place(
                        "File system",
                        PathBuf::from("/"),
                        Icons::archive(),
                        active,
                        cx,
                    )),
            )
    }

    fn place(
        &self,
        label: &'static str,
        path: PathBuf,
        icon: Svg,
        active: &Path,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let style = cx.global::<DesktopStyle>().clone();
        let current = path == active;
        let icon_name = match label {
            "Home" => "user-home",
            "Desktop" => "user-desktop",
            "Downloads" => "folder-download",
            "Documents" => "folder-documents",
            "Pictures" => "folder-pictures",
            "Music" => "folder-music",
            "Videos" => "folder-videos",
            _ => "drive-harddisk",
        };
        let target = path.clone();
        let element = div()
            .id(label)
            .h(px(35.))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .rounded(px(4.))
            .cursor_pointer()
            .text_color(rgb(if current { style.accent } else { style.ink }))
            .bg(rgb(if current { style.selected } else { style.rail }))
            .hover(|el| el.bg(rgb(if current { style.selected } else { style.hover })))
            .child(style.paint_icon(
                icon_name,
                17,
                if current { style.accent } else { style.muted },
                icon,
            ))
            .child(label)
            .on_click(
                cx.listener(move |this, _, window, cx| this.dashboard_go(path.clone(), window, cx)),
            );
        drop_target(element, target, cx.entity(), &style)
    }

    fn contents(&self, available: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let tab = self.tab();
        let results = tab.results.as_ref();
        let name = results.map_or_else(
            || display_name(&tab.path),
            |results| match results.field {
                Field::SearchText => format!("Content matching {}", results.query),
                Field::FuzzyFiles => format!("Fuzzy matches for {}", results.query),
                _ => format!("Files matching {}", results.query),
            },
        );
        let count = tab.count();
        let layout = if results.is_some() {
            Layout::Details
        } else {
            tab.layout
        };
        let columns = self.columns;
        let card_width = ((available - 12. * (columns - 1) as f32) / columns as f32 - 2.).floor();
        let entity = cx.entity();
        let grid = FileGrid {
            columns,
            width: card_width,
            tiles: layout == Layout::Grid,
            tile_height: self.prefs.grid_size + 10.,
        };
        div()
            .track_focus(&self.focus)
            .key_context("FileContents")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &Left, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &Right, _, cx| this.move_selection(1, cx)))
            .on_action(
                cx.listener(|this, _: &Up, _, cx| {
                    this.move_selection(-(this.columns as isize), cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &Down, _, cx| this.move_selection(this.columns as isize, cx)),
            )
            .on_action(cx.listener(|this, _: &PageUp, window, cx| this.move_page(-1, window, cx)))
            .on_action(cx.listener(|this, _: &PageDown, window, cx| this.move_page(1, window, cx)))
            .on_action(cx.listener(|this, _: &First, _, cx| this.select(0, cx)))
            .on_action(cx.listener(|this, _: &Last, _, cx| {
                this.select(this.tab().count().saturating_sub(1), cx)
            }))
            .on_action(cx.listener(|this, _: &GoHome, window, cx| {
                this.run_command(FileCommand::Home, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoDownloads, window, cx| {
                this.run_command(FileCommand::Downloads, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RenameFile, window, cx| {
                this.run_command(FileCommand::Rename, window, cx)
            }))
            .on_action(cx.listener(|this, _: &TrashFile, window, cx| {
                this.run_command(FileCommand::Trash, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CopyPath, window, cx| {
                this.run_command(FileCommand::CopyPath, window, cx)
            }))
            .on_action(cx.listener(|this, _: &KeyHelp, window, cx| this.show_key_help(window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_menu(event.position, None, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &Open, _, cx| this.open_selection(cx)))
            .on_action(cx.listener(|this, _: &OpenDefaultApp, window, cx| {
                this.run_command(FileCommand::DefaultApp, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSelectionCommands, window, cx| {
                this.open_actions(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ExtractArchive, _, cx| this.extract_selection(cx)))
            .on_action(cx.listener(|this, _: &SelectAllFiles, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| {
                this.extend_selection(-(this.columns as isize), cx)
            }))
            .on_action(cx.listener(|this, _: &ExtendDown, _, cx| {
                this.extend_selection(this.columns as isize, cx)
            }))
            .on_action(cx.listener(|this, _: &ExtendLeft, _, cx| this.extend_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &ExtendRight, _, cx| this.extend_selection(1, cx)))
            .on_action(cx.listener(|this, _: &CopyFile, _, cx| this.copy_selection(cx)))
            .on_action(cx.listener(|this, _: &PasteFile, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &QuickLook, _, cx| this.toggle_preview(cx)))
            .child(
                div()
                    .id("folder-header")
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_menu(event.position, None, window, cx);
                        }),
                    )
                    .h(px(83.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_6()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(29.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(style.mono.clone())
                            .text_size(px(11.))
                            .text_color(rgb(style.muted))
                            .child(if let Some(results) = results {
                                if results.loading {
                                    format!("Searching… {count} results")
                                } else if results.capped {
                                    format!("Showing first {count} results")
                                } else {
                                    format!(
                                        "{count} {}",
                                        if count == 1 { "result" } else { "results" }
                                    )
                                }
                            } else if tab.loading {
                                "Loading…".to_owned()
                            } else if !tab.query.is_empty() {
                                format!("{count} of {} items", tab.total())
                            } else {
                                format!("{count} {}", if count == 1 { "item" } else { "items" })
                            }),
                    ),
            )
            .when_some(tab.error.as_ref(), |el, error| {
                el.child(
                    div()
                        .mx_6()
                        .mb_2()
                        .px_3()
                        .py_2()
                        .rounded(px(4.))
                        .bg(rgb(style.selected))
                        .text_color(rgb(style.error))
                        .child(error.clone()),
                )
            })
            .when(count == 0, |el| {
                let empty = div()
                    .id("empty-folder")
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(style.muted))
                    .child(if results.is_some_and(|results| results.loading) {
                        "Searching…"
                    } else if results.is_some() && tab.error.is_none() {
                        "No matches for this query."
                    } else if tab.loading {
                        "Reading folder…"
                    } else if tab.error.is_some() {
                        "Choose another folder or use the address bar."
                    } else if tab.query.is_empty() {
                        "This folder is empty."
                    } else {
                        "No files match your filter."
                    });
                if tab.total_ready() {
                    el.child(drop_target(
                        empty,
                        tab.path.clone(),
                        cx.entity(),
                        cx.global::<DesktopStyle>(),
                    ))
                } else {
                    el.child(empty)
                }
            })
            .when(count > 0, |el| {
                let surface = div()
                    .id("file-selection-surface")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .on_scroll_wheel(cx.listener(|this, event: &gpui::ScrollWheelEvent, _, cx| {
                        if event.modifiers.control
                            && this.tab().layout == Layout::Grid
                            && this.tab().results.is_none()
                        {
                            let delta = match event.delta {
                                gpui::ScrollDelta::Lines(point) => point.y,
                                gpui::ScrollDelta::Pixels(point) => f32::from(point.y),
                            };
                            if delta != 0. {
                                this.prefs.grid_size =
                                    (this.prefs.grid_size + delta.signum() * 16.).clamp(100., 240.);
                                this.marquee = None;
                                this.schedule_preferences_save(cx);
                            }
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            this.focus.focus(window, cx);
                            this.start_marquee(event.position, event.modifiers.control, grid, cx);
                        }),
                    )
                    .on_mouse_move(
                        cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                            this.update_marquee(event, grid, cx)
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.finish_marquee(cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.finish_marquee(cx)),
                    )
                    .child(
                        uniform_list(
                            "file-items",
                            count.div_ceil(columns),
                            move |range, _, cx| {
                                if grid.tiles {
                                    let paths: Vec<_> = {
                                        let tab = entity.read(cx).tab();
                                        range
                                            .clone()
                                            .flat_map(|row| {
                                                row * columns..((row + 1) * columns).min(count)
                                            })
                                            .filter_map(|index| {
                                                let entry = tab.entry(index)?;
                                                let path = tab.path_for(index)?;
                                                (entry.kind == EntryKind::File
                                                    && is_thumbnail_image(&path))
                                                .then_some(path)
                                            })
                                            .collect()
                                    };
                                    entity.update(cx, |browser, cx| {
                                        for path in paths {
                                            browser.request_thumbnail(path, cx);
                                        }
                                    });
                                }
                                let browser = entity.read(cx);
                                let tab = browser.tab();
                                range
                                    .map(|row| {
                                        let start = row * columns;
                                        div()
                                            .px_6()
                                            .flex()
                                            .gap(px(GUTTER))
                                            .h(px(grid.row_height()))
                                            .children(
                                                (start..(start + columns).min(count)).filter_map(
                                                    |index| {
                                                        let entry = tab.entry(index)?;
                                                        let selected = tab.is_selected(index);
                                                        let path = tab.path_for(index)?;
                                                        Some(file_item(
                                                            entry,
                                                            index,
                                                            selected,
                                                            layout,
                                                            card_width,
                                                            search_detail(tab, index),
                                                            &style,
                                                            entity.clone(),
                                                            tab.id,
                                                            path,
                                                            grid.tile_height,
                                                            browser
                                                                .thumbnails
                                                                .get(&tab.path_for(index)?)
                                                                .and_then(Clone::clone),
                                                        ))
                                                    },
                                                ),
                                            )
                                    })
                                    .collect()
                            },
                        )
                        .track_scroll(&tab.scroll)
                        .size_full(),
                    )
                    .when_some(self.marquee_bounds(), |surface, rect| {
                        surface.child(
                            div()
                                .absolute()
                                .left(rect.origin.x)
                                .top(rect.origin.y)
                                .w(rect.size.width)
                                .h(rect.size.height)
                                .border_1()
                                .border_color(rgb(cx.global::<DesktopStyle>().accent))
                                .bg(rgba((cx.global::<DesktopStyle>().accent << 8) | 0x29)),
                        )
                    });
                el.child(drop_target(
                    surface,
                    tab.path.clone(),
                    cx.entity(),
                    cx.global::<DesktopStyle>(),
                ))
            })
    }

    fn context_popup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let menu = self.menu.as_ref().expect("context menu is open");
        let origin = menu.origin;
        let rows = menu
            .items
            .iter()
            .enumerate()
            .map(|(index, spec)| {
                div()
                    .id(("context-row", index))
                    .h(px(30.))
                    .w_full()
                    .px_3()
                    .gap_5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .when(index == menu.selected, |el| el.bg(rgb(style.selected)))
                    .hover(|el| el.bg(rgb(style.hover)))
                    .text_color(rgb(if spec.command == FileCommand::Trash {
                        style.error
                    } else {
                        style.ink
                    }))
                    .child(spec.label)
                    .when(!spec.shortcut.is_empty(), |el| {
                        el.child(
                            div()
                                .font_family(style.mono.clone())
                                .text_size(px(10.))
                                .text_color(rgb(style.muted))
                                .child(spec.shortcut),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_menu(Some(index), window, cx)
                    }))
            })
            .collect::<Vec<_>>();
        deferred(
            anchored().position(origin).child(
                div()
                    .id("files-context-menu")
                    .track_focus(&self.menu_focus)
                    .key_context("FileMenu")
                    .occlude()
                    .min_w(px(225.))
                    .max_h(px(440.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .py_1()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgb(style.line))
                    .bg(rgb(style.rail))
                    .shadow_lg()
                    .on_mouse_down_out(
                        cx.listener(|this, _, window, cx| this.dismiss_menu(window, cx)),
                    )
                    .on_action(cx.listener(|this, _: &MenuDismiss, window, cx| {
                        this.dismiss_menu(window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &MenuNext, _, cx| this.step_menu(1, cx)))
                    .on_action(cx.listener(|this, _: &MenuPrevious, _, cx| this.step_menu(-1, cx)))
                    .on_action(cx.listener(|this, _: &MenuSelect, window, cx| {
                        this.choose_menu(None, window, cx)
                    }))
                    .children(rows),
            ),
        )
        .with_priority(5)
    }

    fn inspector(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let selected = self
            .tab()
            .selection
            .and_then(|index| self.tab().entry(index));
        let panel = div()
            .id("quick-look")
            .flex_none()
            .w(px(width))
            .min_h_0()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(rgb(style.line))
            .bg(rgb(style.rail))
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .border_b_1()
                    .border_color(rgb(style.line))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Quick Look"))
                    .child(
                        icon_control(
                            &style,
                            "close-preview",
                            "window-close",
                            Icons::cross_2(),
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx))),
                    ),
            );
        let Some(entry) = selected else {
            return panel.child(
                div()
                    .p_4()
                    .text_color(rgb(style.muted))
                    .child("Select a file or folder."),
            );
        };
        let (icon, icon_name, kind) = entry_visual(entry);
        panel.child(
            div()
                .id("preview-content")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .mb_4()
                        .min_w_0()
                        .child(style.paint_icon(icon_name, 24, style.muted, icon))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(entry.name.to_string_lossy().into_owned()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(style.muted))
                                        .child(kind),
                                ),
                        ),
                )
                .child(match &self.preview {
                    None => div()
                        .text_color(rgb(style.muted))
                        .child("Loading preview…")
                        .into_any_element(),
                    Some(Err(error)) => div()
                        .text_color(rgb(style.accent))
                        .child(error.clone())
                        .into_any_element(),
                    Some(Ok(preview)) => div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(preview_body(&style, preview))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .border_t_1()
                                .border_color(rgb(style.line))
                                .pt_3()
                                .font_family(style.mono.clone())
                                .text_size(px(11.))
                                .text_color(rgb(style.muted))
                                .child(if entry.kind == EntryKind::Directory {
                                    "Folder".to_owned()
                                } else {
                                    byte_size(preview.size)
                                })
                                .child(format!("{:03o}", preview.mode)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(button("open-previewed-file", "Open").on_click(
                                    cx.listener(|this, _, _, cx| this.open_selection(cx)),
                                ))
                                .when(entry.kind == EntryKind::File, |el| {
                                    el.child(button("copy-previewed-file", "Copy").on_click(
                                        cx.listener(|this, _, _, cx| this.copy_selection(cx)),
                                    ))
                                }),
                        )
                        .into_any_element(),
                }),
        )
    }

    fn status_bar(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let tab = self.tab();
        let selection = tab.selection.and_then(|index| tab.entry(index));
        let status = self
            .notice
            .clone()
            .filter(|_| self.marquee.is_none())
            .unwrap_or_else(|| {
                if tab.selected_count() > 1 {
                    format!("{} selected", tab.selected_count())
                } else {
                    selection.map_or_else(
                        || tab.path.to_string_lossy().into_owned(),
                        |entry| entry.name.to_string_lossy().into_owned(),
                    )
                }
            });
        div()
            .h(px(36.))
            .flex_none()
            .flex()
            .justify_between()
            .items_center()
            .gap_3()
            .px_4()
            .border_t_1()
            .border_color(rgb(style.line))
            .bg(rgb(style.rail))
            .text_color(rgb(style.muted))
            .text_size(px(11.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(style.mono.clone())
                    .child(status),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_4()
                    .when(self.can_extract(), |el| {
                        el.child(
                            div()
                                .id("extract-archive")
                                .px_2()
                                .py_1()
                                .rounded(px(3.))
                                .bg(rgb(style.selected))
                                .text_color(rgb(style.accent))
                                .cursor_pointer()
                                .child("Extract")
                                .on_click(cx.listener(|this, _, _, cx| this.extract_selection(cx))),
                        )
                    })
                    .when(!self.copied_files.is_empty(), |el| {
                        el.child(
                            div()
                                .id("paste-file")
                                .px_2()
                                .py_1()
                                .rounded(px(3.))
                                .bg(rgb(style.selected))
                                .text_color(rgb(style.accent))
                                .cursor_pointer()
                                .child("Paste")
                                .on_click(cx.listener(|this, _, _, cx| this.paste(cx))),
                        )
                    })
                    .when(width > 575., |el| {
                        el.child(key_hint(&style, "Ctrl+T", "New tab"))
                    })
                    .child(key_hint(&style, "Ctrl+F", "Search"))
                    .child(key_hint(&style, "Space", "Quick Look")),
            )
    }
}

fn search_detail(tab: &Tab, index: usize) -> Option<String> {
    let row = tab.results.as_ref()?.rows.get(index)?;
    let path = row
        .hit
        .path
        .strip_prefix(&tab.path)
        .unwrap_or(&row.hit.path);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if let Some(text) = &row.hit.text {
        let sample: String = String::from_utf8_lossy(&text.bytes)
            .trim()
            .chars()
            .take(100)
            .collect();
        Some(format!(
            "{} · line {} · {sample}",
            parent.display(),
            text.line
        ))
    } else {
        Some(parent.display().to_string())
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn icon_control(
    style: &DesktopStyle,
    id: impl Into<ElementId>,
    name: &str,
    icon: Svg,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(30.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .when(active, |el| el.bg(rgb(style.selected)))
        .hover(|el| el.bg(rgb(if active { style.selected } else { style.hover })))
        .child(style.paint_icon(
            name,
            16,
            if active { style.accent } else { style.muted },
            icon,
        ))
}

fn folder_mark(style: &DesktopStyle, width: u16, active: bool) -> AnyElement {
    style.paint_icon(
        "folder",
        width,
        if active { style.accent } else { style.muted },
        Icons::archive(),
    )
}

fn entry_visual(entry: &Entry) -> (Svg, &'static str, String) {
    if entry.kind == EntryKind::Directory {
        return (Icons::archive(), "folder", "Folder".to_owned());
    }
    if entry.kind == EntryKind::Symlink {
        return (
            Icons::arrow_top_right(),
            "emblem-symbolic-link",
            "Link".to_owned(),
        );
    }
    let ext = Path::new(&entry.name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let label = if ext.is_empty() {
        "File".to_owned()
    } else {
        ext.to_uppercase()
    };
    let (icon, icon_name) = match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "svg" => (Icons::image(), "image-x-generic"),
        "zip" | "tar" | "gz" | "xz" | "rar" | "7z" | "zst" => {
            (Icons::archive(), "package-x-generic")
        }
        "mp4" | "mkv" | "webm" => (Icons::video(), "video-x-generic"),
        "mp3" | "wav" | "flac" | "ogg" => (Icons::speaker_loud(), "audio-x-generic"),
        "rs" | "py" | "ts" | "js" | "json" | "toml" | "sh" => (Icons::code(), "text-x-script"),
        "pdf" => (Icons::file_text(), "application-pdf"),
        _ => (Icons::file_text(), "text-x-generic"),
    };
    (icon, icon_name, label)
}

fn is_thumbnail_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "ico"
            )
        })
}

fn file_item(
    entry: &Entry,
    index: usize,
    selected: bool,
    layout: Layout,
    width: f32,
    detail: Option<String>,
    style: &DesktopStyle,
    entity: Entity<Browser>,
    tab: usize,
    path: PathBuf,
    tile_height: f32,
    thumbnail: Option<std::sync::Arc<gpui::RenderImage>>,
) -> impl IntoElement {
    let (icon, icon_name, kind) = entry_visual(entry);
    let name = entry.name.to_string_lossy().into_owned();
    let card = layout == Layout::Grid;
    let click_target = entity.clone();
    let menu_target = entity.clone();
    let drag_target = entity.clone();
    let menu_path = path.clone();
    let item = div()
        .id(("entry", index))
        .w(px(width))
        .flex_none()
        .min_w_0()
        .flex()
        .rounded(px(4.))
        .cursor_pointer()
        .bg(rgb(if selected {
            style.selected
        } else {
            style.surface
        }))
        .hover(|el| {
            el.bg(rgb(if selected {
                style.selected
            } else {
                style.hover
            }))
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            menu_target.update(cx, |browser, cx| {
                if browser.tab().id == tab
                    && browser.tab().path_for(index).as_ref() == Some(&menu_path)
                {
                    cx.stop_propagation();
                    browser.open_menu(event.position, Some(index), window, cx);
                }
            });
        })
        .on_click(move |event, window, cx: &mut App| {
            click_target.update(cx, |browser, cx| {
                browser.focus.focus(window, cx);
                browser.click_file(index, event.modifiers(), cx);
                if event.click_count() > 1 && !event.modifiers().modified() {
                    browser.open_selection(cx);
                }
            });
        })
        .on_drag(DragFiles::default(), move |dragged, _, _, cx| {
            drag_target.update(cx, |browser, cx| {
                if !browser.tab().is_selected(index) {
                    browser.select(index, cx);
                }
                let tab = browser.tab();
                *dragged.0.borrow_mut() = tab
                    .selected_indices()
                    .filter_map(|index| {
                        Some((
                            tab.path_for(index)?,
                            tab.entry(index)?.kind == EntryKind::Directory,
                        ))
                    })
                    .collect();
            });
            let count = dragged.0.borrow().len();
            cx.new(|_| FileDragPreview(count))
        })
        .external_drag_payload(|dragged: &DragFiles, _, _| {
            Some(ExternalDragPayload::Files(FileDragPaths::new(
                dragged.0.borrow().iter().cloned(),
            )))
        });
    let row = if card {
        let icon_size: u16 = if tile_height < 135. {
            48
        } else if tile_height < 175. {
            64
        } else if tile_height < 220. {
            96
        } else {
            128
        };
        item.h(px(tile_height))
            .flex_col()
            .justify_center()
            .items_center()
            .gap_2()
            .px_3()
            .child(if let Some(thumbnail) = thumbnail {
                img(thumbnail)
                    .w(px(icon_size as f32))
                    .h(px(icon_size as f32))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else if entry.kind == EntryKind::Directory {
                folder_mark(style, icon_size, selected)
            } else {
                style.paint_icon(icon_name, icon_size, style.muted, icon)
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_center()
                    .truncate()
                    .child(name),
            )
    } else {
        item.h(px(34.))
            .items_center()
            .gap_3()
            .px_2()
            .child(if entry.kind == EntryKind::Directory {
                folder_mark(style, 17, selected)
            } else {
                style.paint_icon(icon_name, 17, style.muted, icon)
            })
            .child(div().flex_1().min_w_0().truncate().child(name))
            .when_some(detail, |el, detail| {
                el.child(
                    div()
                        .w(px((width * 0.54).min(530.)))
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(rgb(style.muted))
                        .child(detail),
                )
            })
            .child(
                div()
                    .max_w(px(100.))
                    .truncate()
                    .font_family(style.mono.clone())
                    .text_size(px(11.))
                    .text_color(rgb(style.muted))
                    .child(kind),
            )
    };
    if entry.kind == EntryKind::Directory {
        drop_target(row, path, entity, style)
    } else {
        row
    }
}

fn drop_target(
    element: Stateful<Div>,
    folder: PathBuf,
    entity: Entity<Browser>,
    style: &DesktopStyle,
) -> Stateful<Div> {
    let accent = style.accent;
    let background = style.selected;
    let internal = entity.clone();
    let internal_folder = folder.clone();
    element
        .drag_over::<DragFiles>(move |style, _, _, _| {
            style.bg(rgb(background)).border_color(rgb(accent))
        })
        .drag_over::<ExternalPaths>(move |style, _, _, _| {
            style.bg(rgb(background)).border_color(rgb(accent))
        })
        .on_drop(move |payload: &DragFiles, window, cx| {
            cx.stop_propagation();
            let paths: Vec<_> = payload
                .0
                .borrow()
                .iter()
                .map(|(path, _)| path.clone())
                .filter(|path| path.parent() != Some(internal_folder.as_path()))
                .collect();
            let mode = if window.modifiers().control {
                TransferMode::Copy
            } else {
                TransferMode::Auto
            };
            internal.update(cx, |browser, cx| {
                browser.transfer_files(paths, internal_folder.clone(), mode, cx)
            });
        })
        .on_drop(move |payload: &ExternalPaths, _, cx| {
            cx.stop_propagation();
            let paths = payload.paths().to_vec();
            entity.update(cx, |browser, cx| {
                browser.transfer_files(paths, folder.clone(), TransferMode::Copy, cx)
            });
        })
}

fn preview_body(style: &DesktopStyle, preview: &Preview) -> AnyElement {
    match &preview.body {
        PreviewBody::Image => img(preview.path.clone())
            .w_full()
            .h(px(175.))
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        PreviewBody::Text(text) => div()
            .p_2()
            .bg(rgb(style.surface))
            .rounded(px(4.))
            .font_family(style.mono.clone())
            .text_size(px(10.))
            .child(text.clone())
            .into_any_element(),
        PreviewBody::Unavailable => div()
            .text_color(rgb(style.muted))
            .text_size(px(12.))
            .child("Preview unavailable")
            .into_any_element(),
    }
}

pub(crate) fn byte_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024. * 1024.))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

fn page_transition(id: impl Into<ElementId>, page: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(page)
        .with_animation(
            id,
            Animation::new(Duration::from_millis(150))
                .with_easing(|value| 1. - (1. - value).powi(2)),
            |el, progress| el.opacity(0.80 + 0.20 * progress),
        )
}

fn key_hint(style: &DesktopStyle, key: &'static str, label: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .px_1()
                .rounded(px(2.))
                .border_1()
                .border_color(rgb(style.line))
                .font_family(style.mono.clone())
                .text_color(rgb(style.ink))
                .child(key),
        )
        .child(label)
}

#[derive(Clone)]
struct PanelDrag(bool);
struct EmptyDrag;
impl Render for EmptyDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

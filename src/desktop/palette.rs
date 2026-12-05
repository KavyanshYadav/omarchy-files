use gpui::{
    Animation, AnimationExt, App, AppContext, Context, Entity, EventEmitter, Focusable,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Svg, Window, actions, deferred, div,
    prelude::FluentBuilder, px, rgb, rgba,
};
use gpuikit::{
    DefaultIcons as Icons,
    elements::command::CommandItem,
    input::{InputState, InputStateEvent},
};
use std::time::Duration;

use super::{commands::command_matches, theme::DesktopStyle};

actions!(files_palette, [Next, Previous, Run, Dismiss]);

#[derive(Clone)]
pub enum PaletteEvent {
    Dismissed,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Category {
    Open,
    Files,
    Clipboard,
    Archives,
    Utilities,
    Sharing,
    Search,
    Navigation,
    View,
    Workspace,
    Trash,
    Places,
    Saved,
    RecentFolders,
    Tabs,
}

impl Category {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Open => "Open & inspect",
            Self::Files => "File operations",
            Self::Clipboard => "Clipboard",
            Self::Archives => "Archives",
            Self::Utilities => "Utilities",
            Self::Sharing => "Sharing",
            Self::Search => "Search",
            Self::Navigation => "Navigation",
            Self::View => "View",
            Self::Workspace => "Workspace",
            Self::Trash => "Trash",
            Self::Places => "Places",
            Self::Saved => "Saved folders",
            Self::RecentFolders => "Recent folders",
            Self::Tabs => "Open tabs",
        }
    }

    fn icon(self) -> Svg {
        match self {
            Self::Open => Icons::open_in_new_window(),
            Self::Files => Icons::pencil_1(),
            Self::Clipboard => Icons::copy(),
            Self::Archives => Icons::archive(),
            Self::Utilities => Icons::lightning_bolt(),
            Self::Sharing => Icons::share_2(),
            Self::Search => Icons::magnifying_glass(),
            Self::Navigation => Icons::move_(),
            Self::View => Icons::layout(),
            Self::Workspace => Icons::dashboard(),
            Self::Trash => Icons::trash(),
            Self::Places => Icons::archive(),
            Self::Saved => Icons::star(),
            Self::RecentFolders => Icons::archive(),
            Self::Tabs => Icons::layers(),
        }
    }

    fn color(self, style: &DesktopStyle) -> u32 {
        match self {
            Self::Trash => style.error,
            Self::Open
            | Self::Files
            | Self::Clipboard
            | Self::Archives
            | Self::Utilities
            | Self::Sharing
            | Self::Saved => style.accent,
            _ => style.muted,
        }
    }
}

fn tint(base: u32, accent: u32) -> u32 {
    [0, 8, 16].into_iter().fold(0, |color, shift| {
        let background = (base >> shift) & 255;
        let foreground = (accent >> shift) & 255;
        color | (((background * 7 + foreground) / 8) << shift)
    })
}

pub struct Palette {
    query: Entity<InputState>,
    items: Vec<CommandItem>,
    matches: Vec<usize>,
    selected: usize,
    scroll: ScrollHandle,
    open: bool,
    scopes: Option<(usize, usize)>,
    categories: Vec<Category>,
    recent: Vec<usize>,
    selection: Option<SharedString>,
    show_groups: bool,
    animations: bool,
    _subscription: Subscription,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Palette {
    pub fn bind(cx: &mut App) {
        cx.bind_keys([
            KeyBinding::new("down", Next, Some("FilesPalette > Input")),
            KeyBinding::new("up", Previous, Some("FilesPalette > Input")),
            KeyBinding::new("shift-k", Previous, Some("FilesPalette > Input")),
            KeyBinding::new("shift-j", Next, Some("FilesPalette > Input")),
            KeyBinding::new("enter", Run, Some("FilesPalette > Input")),
            KeyBinding::new("escape", Dismiss, Some("FilesPalette > Input")),
        ]);
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(InputState::new_singleline);
        let subscription = cx.subscribe_in(&query, window, |this: &mut Self, _, event, _, cx| {
            if matches!(event, InputStateEvent::TextChanged) {
                this.rematch(cx);
            }
        });
        Self {
            query,
            items: Vec::new(),
            matches: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            open: false,
            scopes: None,
            categories: Vec::new(),
            recent: Vec::new(),
            selection: None,
            show_groups: false,
            animations: true,
            _subscription: subscription,
        }
    }

    pub fn set_animations(&mut self, animations: bool, cx: &mut Context<Self>) {
        self.animations = animations;
        cx.notify();
    }

    pub fn set_items(&mut self, items: Vec<CommandItem>, cx: &mut Context<Self>) {
        self.items = items;
        self.scopes = None;
        self.categories.clear();
        self.recent.clear();
        self.selection = None;
        self.rematch(cx);
    }

    pub(crate) fn set_catalog(
        &mut self,
        items: Vec<CommandItem>,
        categories: Vec<Category>,
        recent: Vec<usize>,
        selection: Option<SharedString>,
    ) {
        self.items = items;
        self.categories = categories;
        self.recent = recent;
        self.selection = selection;
        self.scopes = None;
    }

    pub fn set_scopes(&mut self, commands_end: usize, folders_end: usize) {
        self.scopes = Some((commands_end, folders_end));
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.query
            .update(cx, |query, cx| query.set_content_silent("", cx));
        self.rematch(cx);
        self.query.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(crate) fn show_tabs(&mut self, cx: &mut Context<Self>) {
        self.query.update(cx, |query, cx| query.set_content_silent("t ", cx));
        self.rematch(cx);
        cx.notify();
    }

    fn rematch(&mut self, cx: &mut Context<Self>) {
        let (scope, query) = palette_scope(self.query.read(cx).content(), self.scopes.is_some());
        self.matches = command_matches(query, &self.items);
        self.show_groups = query.trim().is_empty() && !self.categories.is_empty();
        if let Some((commands_end, folders_end)) = self.scopes {
            self.matches.retain(|index| match scope {
                Scope::All => *index < folders_end,
                Scope::Commands => *index < commands_end,
                Scope::Folders => *index >= commands_end && *index < folders_end,
                Scope::Tabs => *index >= folders_end,
            });
        }
        if self.show_groups {
            self.matches.retain(|index| !self.items[*index].disabled);
            if matches!(scope, Scope::All | Scope::Commands) {
                let recent: Vec<_> = self
                    .recent
                    .iter()
                    .copied()
                    .filter(|&index| self.items.get(index).is_some_and(|item| !item.disabled))
                    .collect();
                self.matches.retain(|index| !recent.contains(index));
                self.matches.splice(..0, recent);
            }
        }
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.selected = self
            .matches
            .iter()
            .position(|index| !self.items[*index].disabled)
            .unwrap_or(0);
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        for distance in 1..=self.matches.len() {
            let index = (self.selected as isize + delta * distance as isize)
                .rem_euclid(self.matches.len() as isize) as usize;
            if !self.items[self.matches[index]].disabled {
                self.selected = index;
                self.scroll.scroll_to_item(index);
                break;
            }
        }
        cx.notify();
    }

    fn run(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self
            .matches
            .get(row)
            .and_then(|index| self.items.get(*index))
        else {
            return;
        };
        if item.disabled {
            return;
        }
        let callback = item.on_run.clone();
        self.open = false;
        cx.notify();
        if let Some(callback) = callback {
            window.defer(cx, move |window, cx| callback(window, cx));
        }
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            cx.emit(PaletteEvent::Dismissed);
            cx.notify();
        }
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let style = cx.global::<DesktopStyle>().clone();
        let width = f32::from(window.viewport_size().width);
        let height = f32::from(window.viewport_size().height);
        let panel_width = (width * 0.72).clamp(320., 1000.).min((width - 24.).max(0.));
        let results_height = (height * 0.60)
            .clamp(100., 640.)
            .min((height - 135.).max(70.));
        let top = (height * 0.105).clamp(18., 100.);
        let mut last_group = None;
        let rows = self
            .matches
            .iter()
            .enumerate()
            .map(|(row, index)| {
                let item = &self.items[*index];
                let selected = row == self.selected && !item.disabled;
                let disabled = item.disabled;
                let category = self.categories.get(*index).copied();
                let group = if self.show_groups && self.recent.contains(index) {
                    Some("Recent commands")
                } else {
                    category.map(Category::label).filter(|_| self.show_groups)
                };
                let heading = group.filter(|_| last_group != group);
                last_group = group;
                let icon_color = category.map_or(style.muted, |group| group.color(&style));
                let icon = item
                    .icon
                    .as_ref()
                    .map(|icon| icon())
                    .or_else(|| category.map(Category::icon));
                let command = div()
                    .id(("palette-command", row))
                    .h(px(if item.subtitle.is_some() { 52. } else { 42. }))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .px_4()
                    .mx_2()
                    .rounded(px(4.))
                    .bg(rgb(if selected { style.selected } else { style.rail }))
                    .text_color(rgb(if disabled { style.muted } else { style.ink }))
                    .when(!disabled, |el| {
                        el.cursor_pointer()
                            .hover(|el| el.bg(rgb(style.hover)))
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.run(row, window, cx)),
                            )
                    })
                    .when_some(icon, |el, icon| {
                        el.child(
                            div()
                                .size(px(28.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .bg(rgb(tint(style.rail, icon_color)))
                                .child(icon.size(px(15.)).text_color(rgb(if disabled {
                                    style.muted
                                } else {
                                    icon_color
                                }))),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(item.label.clone()))
                            .when_some(item.subtitle.clone(), |el, subtitle| {
                                el.child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(rgb(style.muted))
                                        .child(subtitle),
                                )
                            }),
                    )
                    .when_some(
                        category.filter(|_| !self.show_groups && panel_width >= 520.),
                        |el, group| {
                            el.child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(rgb(style.muted))
                                    .child(group.label()),
                            )
                        },
                    )
                    .when_some(item.shortcut.clone(), |el, shortcut| {
                        el.child(
                            div()
                                .flex_none()
                                .font_family(style.mono.clone())
                                .text_size(px(11.))
                                .text_color(rgb(style.muted))
                                .child(shortcut),
                        )
                    });
                div()
                    .flex_none()
                    .when_some(heading, |el, heading| {
                        el.child(
                            div()
                                .px_6()
                                .pt_2()
                                .pb_1()
                                .text_size(px(11.))
                                .text_color(rgb(style.muted))
                                .child(heading),
                        )
                    })
                    .child(command)
            })
            .collect::<Vec<_>>();
        let query = self.query.clone();
        let animations = self.animations;
        deferred(
            div()
                .id("palette-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .key_context("FilesPalette")
                .flex()
                .flex_col()
                .items_center()
                .pt(px(top))
                .bg(rgba(0x00000099))
                .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
                .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
                .on_action(
                    cx.listener(|this, _: &Run, window, cx| this.run(this.selected, window, cx)),
                )
                .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.dismiss(cx)))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.dismiss(cx)),
                )
                .child(
                    div()
                        .id("palette-panel")
                        .occlude()
                        .w(px(panel_width))
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .bg(rgb(style.rail))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(style.line))
                        .shadow_lg()
                        .when_some(self.selection.clone(), |el, selection| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .px_4()
                                    .pt_3()
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(px(12.))
                                            .text_color(rgb(style.accent))
                                            .child("Selection actions"),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .min_w_0()
                                            .text_size(px(12.))
                                            .text_color(rgb(style.muted))
                                            .child(selection),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .h(px(58.))
                                .flex()
                                .items_center()
                                .gap_3()
                                .px_4()
                                .border_b_1()
                                .border_color(rgb(style.line))
                                .child(
                                    gpuikit::DefaultIcons::magnifying_glass()
                                        .size(px(18.))
                                        .text_color(rgb(style.muted)),
                                )
                                .child(
                                    gpuikit::elements::input::input(&query, cx)
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .text_size(px(15.))
                                        .text_color(rgb(style.ink))
                                        .placeholder(if self.selection.is_some() {
                                            "Search selection actions…"
                                        } else {
                                            "Search commands…"
                                        }),
                                )
                                .child(
                                    div()
                                        .font_family(style.mono.clone())
                                        .text_size(px(10.))
                                        .text_color(rgb(style.muted))
                                        .child("ESC"),
                                ),
                        )
                        .child(
                            div()
                                .id("palette-results")
                                .track_scroll(&self.scroll)
                                .max_h(px(results_height))
                                .overflow_y_scroll()
                                .py_2()
                                .flex()
                                .flex_col()
                                .children(rows)
                                .when(self.matches.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .px_4()
                                            .py_4()
                                            .text_color(rgb(style.muted))
                                            .child("No results found"),
                                    )
                                }),
                        )
                        .when(self.scopes.is_some(), |el| {
                            el.child(
                                div()
                                    .px_4()
                                    .py_2()
                                    .border_t_1()
                                    .border_color(rgb(style.line))
                                    .text_size(px(11.))
                                    .text_color(rgb(style.muted))
                                    .child(
                                        "g  Saved folders    ·    t  Open tabs    ·    >  Commands",
                                    ),
                            )
                        })
                        .with_animation(
                            "palette-appearance",
                            Animation::new(Duration::from_millis(if animations { 140 } else { 1 })),
                            move |el, progress| {
                                el.opacity(if animations { 0.8 + progress * 0.2 } else { 1. })
                            },
                        ),
                ),
        )
        .with_priority(10)
        .into_any_element()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    All,
    Folders,
    Tabs,
    Commands,
}

fn palette_scope(query: &str, enabled: bool) -> (Scope, &str) {
    if !enabled {
        return (Scope::All, query);
    }
    let query = query.trim_start();
    if let Some(rest) = query.strip_prefix('>') {
        return (Scope::Commands, rest.trim_start());
    }
    for (prefix, scope) in [('g', Scope::Folders), ('t', Scope::Tabs)] {
        if query == prefix.to_string() {
            return (scope, "");
        }
        if let Some(rest) = query
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix(' '))
        {
            return (scope, rest.trim_start());
        }
    }
    (Scope::All, query)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefixes_are_scoped_without_hijacking_normal_words() {
        assert_eq!(palette_scope("g", true), (Scope::Folders, ""));
        assert_eq!(
            palette_scope("g project", true),
            (Scope::Folders, "project")
        );
        assert_eq!(palette_scope("t work", true), (Scope::Tabs, "work"));
        assert_eq!(palette_scope(">new", true), (Scope::Commands, "new"));
        assert_eq!(palette_scope("grid", true), (Scope::All, "grid"));
        assert_eq!(palette_scope("g", false), (Scope::All, "g"));
    }
}

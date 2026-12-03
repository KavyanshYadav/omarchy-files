use gpui::{AnyElement, Context, Focusable, FontWeight, Window, div, prelude::*, px, rgb};
use gpuikit::{
    DefaultIcons as Icons,
    a11y::FocusNavigation,
    elements::{button::button, text_field::text_field},
};

use super::{
    browser::{Browser, LanDismiss, NextSettingsSection, PreviousSettingsSection},
    keymap::{self, SHORTCUTS, Shortcut},
    theme::DesktopStyle,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Section {
    #[default]
    General,
    Appearance,
    Keyboard,
    Sharing,
    Downloads,
}

const SECTIONS: [Section; 5] = [
    Section::General,
    Section::Appearance,
    Section::Keyboard,
    Section::Sharing,
    Section::Downloads,
];

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Keyboard => "Keyboard",
            Self::Sharing => "Sharing",
            Self::Downloads => "Downloads",
        }
    }

    fn icon(self) -> gpui::Svg {
        match self {
            Self::General => Icons::gear(),
            Self::Appearance => Icons::desktop(),
            Self::Keyboard => Icons::keyboard(),
            Self::Sharing => Icons::share_2(),
            Self::Downloads => Icons::download(),
        }
    }
}

impl Browser {
    pub(crate) fn shortcut_hint(&self, id: &str, default: &str) -> String {
        self.prefs
            .shortcuts
            .get(id)
            .cloned()
            .unwrap_or_else(|| default.to_owned())
    }

    pub(crate) fn open_settings(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dashboard_open = false;
        self.activity_open = false;
        self.lan_open = true;
        self.field = None;
        self.menu = None;
        self.settings_section = section;
        self.settings_edit = None;
        self.settings_error = None;
        if section == Section::Sharing {
            match super::lan::saved_password(&self.home) {
                Ok(password) => self.lan_password_saved = password.is_some(),
                Err(error) => self.lan_error = Some(error.to_string()),
            }
        }
        self.lan_focus.focus(window, cx);
        cx.notify();
    }

    fn edit_shortcut(&mut self, shortcut: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_edit = Some(shortcut);
        self.settings_error = None;
        let value = shortcut.value(&self.prefs.shortcuts).to_owned();
        self.settings_input.update(cx, |input, cx| {
            input.set_content_silent(value, cx);
            input.focus_handle(cx).focus(window, cx);
            input.select_all(&Default::default(), window, cx);
        });
        cx.notify();
    }

    pub(crate) fn save_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shortcut) = self.settings_edit else {
            return;
        };
        let value = self
            .settings_input
            .read(cx)
            .content()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if let Err(error) = keymap::validate(shortcut, &value, &self.prefs.shortcuts, cx) {
            self.settings_error = Some(error);
            cx.notify();
            return;
        }
        if value == shortcut.default {
            self.prefs.shortcuts.remove(shortcut.id);
        } else {
            self.prefs.shortcuts.insert(shortcut.id.into(), value);
        }
        self.finish_shortcut_edit(window, cx);
    }

    fn finish_shortcut_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        keymap::apply(&self.prefs.shortcuts, cx);
        self.cancel_shortcut_edit(window, cx);
        self.save_preferences(cx);
    }

    fn cancel_shortcut_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_edit = None;
        self.settings_error = None;
        self.lan_focus.focus(window, cx);
        cx.notify();
    }

    fn step_settings(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let index = (self.settings_section as isize + step).rem_euclid(SECTIONS.len() as isize);
        self.open_settings(SECTIONS[index as usize], window, cx);
    }

    pub(crate) fn settings_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let active = self.settings_section;
        div()
            .id("settings-page")
            .track_focus(&self.lan_focus)
            .moves_focus_on_tab()
            .key_context("LanPanel")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .on_action(cx.listener(|browser, _: &NextSettingsSection, window, cx| {
                browser.step_settings(1, window, cx);
            }))
            .on_action(
                cx.listener(|browser, _: &PreviousSettingsSection, window, cx| {
                    browser.step_settings(-1, window, cx);
                }),
            )
            .on_action(cx.listener(|browser, _: &LanDismiss, window, cx| {
                if browser.settings_edit.is_some() {
                    browser.cancel_shortcut_edit(window, cx);
                } else {
                    browser.close_lan_settings(cx);
                    browser.focus.focus(window, cx);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .border_b_1()
                    .border_color(rgb(style.line))
                    .child(
                        div()
                            .max_w(px(900.))
                            .w_full()
                            .mx_auto()
                            .px_5()
                            .pt_5()
                            .pb_3()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(px(25.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Settings"),
                            )
                            .child(div().flex().flex_wrap().gap_2().children(SECTIONS.map(
                                |section| {
                                    let selected = active == section;
                                    div()
                                        .id(("settings-section", section as usize))
                                        .h(px(32.))
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .rounded(px(5.))
                                        .bg(rgb(if selected { style.selected } else { style.rail }))
                                        .hover(|el| el.bg(rgb(style.hover)))
                                        .cursor_pointer()
                                        .child(section.icon().size(px(15.)).text_color(rgb(
                                            if selected { style.accent } else { style.muted },
                                        )))
                                        .child(section.title())
                                        .when(
                                            section == Section::Sharing && self.lan_share.is_some(),
                                            |el| {
                                                el.child(
                                                    div()
                                                        .size(px(6.))
                                                        .rounded_full()
                                                        .bg(rgb(style.accent)),
                                                )
                                            },
                                        )
                                        .on_click(cx.listener(move |browser, _, window, cx| {
                                            browser.open_settings(section, window, cx)
                                        }))
                                },
                            ))),
                    ),
            )
            .child(
                div()
                    .id(("settings-scroll", active as usize))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .max_w(px(900.))
                            .w_full()
                            .mx_auto()
                            .p_5()
                            .flex()
                            .flex_col()
                            .child(match active {
                                Section::General => self.general_settings(cx),
                                Section::Appearance => self.appearance_settings(cx),
                                Section::Keyboard => self.keyboard_settings(cx),
                                Section::Sharing => self.lan_panel(cx),
                                Section::Downloads => super::downloads::settings(cx),
                            }),
                    ),
            )
    }

    fn general_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let style = cx.global::<DesktopStyle>().clone();
        div()
            .flex()
            .flex_col()
            .child(setting_row(
                &style,
                "Launch to Dashboard",
                "Open the Dashboard when Files starts without a folder argument.",
                button(
                    "startup-dashboard",
                    if self.prefs.start_dashboard {
                        "On"
                    } else {
                        "Off"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.start_dashboard = !this.prefs.start_dashboard;
                    this.save_preferences(cx);
                })),
            ))
            .child(setting_row(
                &style,
                "Restore tabs",
                "Reopen the previous workspace, including the active tab and split panes.",
                button(
                    "restore-tabs",
                    if self.prefs.restore_tabs { "On" } else { "Off" },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.restore_tabs = !this.prefs.restore_tabs;
                    this.save_preferences(cx);
                })),
            ))
            .child(setting_row(
                &style,
                "Remember recent commands",
                "Show recently used commands at the top of the command palette.",
                button(
                    "remember-commands",
                    if self.prefs.remember_commands {
                        "On"
                    } else {
                        "Off"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.remember_commands = !this.prefs.remember_commands;
                    if !this.prefs.remember_commands {
                        this.prefs.recent_commands.clear();
                    }
                    this.save_preferences(cx);
                })),
            ))
            .into_any_element()
    }

    fn appearance_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let style = cx.global::<DesktopStyle>().clone();
        div()
            .flex()
            .flex_col()
            .child(setting_row(
                &style,
                "Color theme",
                "Follow Omarchy or choose an app-only light or dark theme.",
                button("theme-mode", self.prefs.theme_mode.label()).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.prefs.theme_mode = this.prefs.theme_mode.next();
                        super::theme::set_appearance(
                            cx,
                            this.prefs.theme_mode,
                            this.prefs.system_icons,
                        );
                        this.save_preferences(cx);
                    },
                )),
            ))
            .child(setting_row(
                &style,
                "File icons",
                "Use the desktop icon theme or the built-in icons.",
                button(
                    "icon-mode",
                    if self.prefs.system_icons {
                        "System"
                    } else {
                        "Built-in"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.system_icons = !this.prefs.system_icons;
                    super::theme::set_appearance(
                        cx,
                        this.prefs.theme_mode,
                        this.prefs.system_icons,
                    );
                    this.save_preferences(cx);
                })),
            ))
            .child(setting_row(
                &style,
                "Default view for new tabs",
                "Existing tabs keep their chosen layout.",
                button(
                    "default-layout",
                    if self.prefs.details_by_default {
                        "Details"
                    } else {
                        "Grid"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.details_by_default = !this.prefs.details_by_default;
                    this.save_preferences(cx);
                })),
            ))
            .child(setting_row(
                &style,
                "Grid item size",
                "Use Ctrl + scroll in the file grid to adjust this in place.",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button("grid-shrink", "−")
                            .disabled(self.prefs.grid_size <= 100.)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.prefs.grid_size = (this.prefs.grid_size - 12.).max(100.);
                                this.save_preferences(cx);
                            })),
                    )
                    .child(
                        div()
                            .text_color(rgb(style.muted))
                            .child(format!("{:.0} px", self.prefs.grid_size)),
                    )
                    .child(
                        button("grid-grow", "+")
                            .disabled(self.prefs.grid_size >= 240.)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.prefs.grid_size = (this.prefs.grid_size + 12.).min(240.);
                                this.save_preferences(cx);
                            })),
                    ),
            ))
            .child(setting_row(
                &style,
                "Open Quick Look on launch",
                "Start with the preview panel visible in the file view.",
                button(
                    "preview-at-start",
                    if self.prefs.preview_at_start {
                        "On"
                    } else {
                        "Off"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.preview_at_start = !this.prefs.preview_at_start;
                    this.save_preferences(cx);
                })),
            ))
            .child(setting_row(
                &style,
                "Interface animations",
                "Animate page changes, the command palette, and background activity.",
                button(
                    "interface-motion",
                    if self.prefs.animations { "On" } else { "Off" },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.animations = !this.prefs.animations;
                    this.palette.update(cx, |palette, cx| {
                        palette.set_animations(this.prefs.animations, cx)
                    });
                    this.save_preferences(cx);
                })),
            ))
            .child(setting_row(
                &style,
                "Panel widths",
                "Drag the panel dividers in the file view to resize them.",
                button("reset-panel-widths", "Reset widths").on_click(cx.listener(
                    |this, _, _, cx| {
                        let defaults = super::preferences::Preferences::default();
                        this.prefs.left = defaults.left;
                        this.prefs.right = defaults.right;
                        this.save_preferences(cx);
                    },
                )),
            ))
            .into_any_element()
    }

    fn keyboard_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let style = cx.global::<DesktopStyle>().clone();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .pb_2()
                    .child(
                        div().text_color(rgb(style.muted)).child(
                            "Changes apply immediately. Enter shortcuts like ctrl-p or g g.",
                        ),
                    )
                    .child(
                        button("reset-shortcuts", "Reset shortcuts")
                            .disabled(self.prefs.shortcuts.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.prefs.shortcuts.clear();
                                this.finish_shortcut_edit(window, cx);
                            })),
                    ),
            )
            .children(
                SHORTCUTS
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(index, shortcut)| {
                        let editing = self
                            .settings_edit
                            .is_some_and(|current| current.id == shortcut.id);
                        let custom = self.prefs.shortcuts.contains_key(shortcut.id);
                        let description = if shortcut.context_in_file_view() {
                            "File view"
                        } else {
                            "App-wide"
                        };
                        div()
                            .flex()
                            .flex_col()
                            .child(setting_row(
                                &style,
                                shortcut.title,
                                description,
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_end()
                                    .gap_2()
                                    .when(editing, |el| {
                                        el.child(
                                            div()
                                                .w(px(142.))
                                                .child(text_field(&self.settings_input, cx)),
                                        )
                                        .child(button(("save-shortcut", index), "Save").on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.save_shortcut(window, cx)
                                            }),
                                        ))
                                        .child(
                                            button(("cancel-shortcut", index), "Cancel").on_click(
                                                cx.listener(|this, _, window, cx| {
                                                    this.cancel_shortcut_edit(window, cx)
                                                }),
                                            ),
                                        )
                                    })
                                    .when(!editing, |el| {
                                        el.child(
                                            button(
                                                ("edit-shortcut", index),
                                                shortcut.value(&self.prefs.shortcuts).to_owned(),
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    this.edit_shortcut(shortcut, window, cx)
                                                }),
                                            ),
                                        )
                                        .when(
                                            custom,
                                            |el| {
                                                el.child(
                                                    button(("reset-shortcut", index), "Reset")
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                let mut remaining =
                                                                    this.prefs.shortcuts.clone();
                                                                remaining.remove(shortcut.id);
                                                                match keymap::validate(
                                                                    shortcut,
                                                                    shortcut.default,
                                                                    &remaining,
                                                                    cx,
                                                                ) {
                                                                    Ok(()) => {
                                                                        this.prefs.shortcuts =
                                                                            remaining;
                                                                        this.finish_shortcut_edit(
                                                                            window, cx,
                                                                        );
                                                                    }
                                                                    Err(error) => {
                                                                        this.edit_shortcut(
                                                                            shortcut, window, cx,
                                                                        );
                                                                        this.settings_error =
                                                                            Some(error);
                                                                        cx.notify();
                                                                    }
                                                                }
                                                            },
                                                        )),
                                                )
                                            },
                                        )
                                    }),
                            ))
                            .when_some(
                                self.settings_error.as_ref().filter(|_| editing),
                                |el, error| {
                                    el.child(
                                        div()
                                            .text_color(rgb(style.error))
                                            .text_size(px(12.))
                                            .pt_2()
                                            .child(error.clone()),
                                    )
                                },
                            )
                    }),
            )
            .into_any_element()
    }
}

fn setting_row(
    style: &DesktopStyle,
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_x_5()
        .gap_y_2()
        .py_3()
        .border_b_1()
        .border_color(rgb(style.line))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(style.muted))
                        .child(description),
                ),
        )
        .child(div().flex_none().child(control))
}

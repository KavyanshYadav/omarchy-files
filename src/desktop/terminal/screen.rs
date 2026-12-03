use gpui::{
    Bounds, Context, FontStyle, FontWeight, MouseButton, Render, TextAlign, TextRun,
    UnderlineStyle, Window, canvas, div, fill, font, point, prelude::*, px, rgb, size,
};
use vt100::Color;

use super::Terminal;
use crate::theme::DesktopStyle;

const FONT_SIZE: f32 = 13.;
const ROW_HEIGHT: f32 = 19.;

impl Render for Terminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = cx.global::<DesktopStyle>().clone();
        let focused = self.focus.is_focused(window);
        let font = font(style.mono.clone());
        let cell_width = window
            .text_system()
            .shape_line(
                "M".into(),
                px(FONT_SIZE),
                &[TextRun {
                    len: 1,
                    font: font.clone(),
                    color: rgb(style.ink).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            )
            .width
            .max(px(5.));
        let entity = cx.entity();
        let parser = self.screen.clone();
        let display = canvas(
            move |bounds, window, cx| {
                let rows = (f32::from(bounds.size.height) / ROW_HEIGHT)
                    .floor()
                    .clamp(1., 200.) as u16;
                let cols = (f32::from(bounds.size.width) / f32::from(cell_width))
                    .floor()
                    .clamp(1., 350.) as u16;
                if entity.read(cx).dimensions != (rows, cols) {
                    window.defer(cx, move |_, cx| {
                        entity.update(cx, |terminal, cx| terminal.resize(rows, cols, cx))
                    });
                }
                (rows, cols)
            },
            move |bounds, (rows, cols), window, cx| {
                let Ok(parser) = parser.lock() else { return };
                let screen = parser.screen();
                let (cursor_row, cursor_col) = screen.cursor_position();
                for row in 0..rows {
                    let mut text = String::with_capacity(cols as usize);
                    let mut runs: Vec<TextRun> = Vec::new();
                    for col in 0..cols {
                        let Some(cell) = screen.cell(row, col) else {
                            break;
                        };
                        if cell.is_wide_continuation() {
                            continue;
                        }
                        let contents = if cell.has_contents() {
                            cell.contents()
                        } else {
                            " "
                        };
                        let mut fg = terminal_color(cell.fgcolor(), style.ink);
                        let mut bg = terminal_color(cell.bgcolor(), style.surface);
                        if cell.inverse() {
                            std::mem::swap(&mut fg, &mut bg);
                        }
                        if focused
                            && !screen.hide_cursor()
                            && screen.scrollback() == 0
                            && row == cursor_row
                            && col == cursor_col
                        {
                            fg = style.surface;
                            bg = style.accent;
                        }
                        let mut font = font.clone();
                        if cell.bold() {
                            font.weight = FontWeight::BOLD;
                        }
                        if cell.italic() {
                            font.style = FontStyle::Italic;
                        }
                        let fg = rgb(fg).into();
                        let mut run = TextRun {
                            len: contents.len(),
                            font,
                            color: fg,
                            background_color: (bg != style.surface).then(|| rgb(bg).into()),
                            underline: cell.underline().then(|| UnderlineStyle {
                                color: Some(fg),
                                thickness: px(1.),
                                wavy: false,
                            }),
                            strikethrough: None,
                        };
                        if let Some(previous) = runs.last_mut()
                            && previous.color == run.color
                            && previous.background_color == run.background_color
                            && previous.underline == run.underline
                            && previous.font == run.font
                        {
                            previous.len += run.len;
                        } else {
                            run.len = contents.len();
                            runs.push(run);
                        }
                        text.push_str(contents);
                    }
                    if !text.is_empty() {
                        let origin = point(
                            bounds.origin.x,
                            bounds.origin.y + px(ROW_HEIGHT * row as f32),
                        );
                        let line = window.text_system().shape_line(
                            text.into(),
                            px(FONT_SIZE),
                            &runs,
                            None,
                        );
                        let _ = line.paint_background(
                            origin,
                            px(ROW_HEIGHT),
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                        let _ =
                            line.paint(origin, px(ROW_HEIGHT), TextAlign::Left, None, window, cx);
                    }
                }
                if !focused
                    && !screen.hide_cursor()
                    && screen.scrollback() == 0
                    && cursor_row < rows
                    && cursor_col < cols
                {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(
                                bounds.origin.x + cell_width * cursor_col as f32,
                                bounds.origin.y
                                    + px(ROW_HEIGHT * cursor_row as f32 + ROW_HEIGHT - 2.),
                            ),
                            size(cell_width, px(1.)),
                        ),
                        rgb(style.muted),
                    ));
                }
            },
        )
        .size_full();
        let status = self.status().map(str::to_owned);
        let base = cx.global::<DesktopStyle>().clone();
        div()
            .id("embedded-terminal")
            .track_focus(&self.focus)
            .key_context("EmbeddedTerminal")
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .p_2()
            .overflow_hidden()
            .bg(rgb(base.surface))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|terminal, _, window, cx| terminal.focus.focus(window, cx)),
            )
            .on_key_down(cx.listener(Self::key))
            .on_scroll_wheel(
                cx.listener(|terminal, event: &gpui::ScrollWheelEvent, _, cx| {
                    let lines = f32::from(event.delta.pixel_delta(px(ROW_HEIGHT)).y) / ROW_HEIGHT;
                    if let Ok(mut parser) = terminal.screen.lock() {
                        let screen = parser.screen_mut();
                        if !screen.alternate_screen() {
                            let next =
                                (screen.scrollback() as i64 + lines.round() as i64).max(0) as usize;
                            screen.set_scrollback(next);
                        }
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .when_some(status, |el, status| {
                el.child(
                    div()
                        .flex_none()
                        .pb_1()
                        .text_xs()
                        .text_color(rgb(base.muted))
                        .child(status),
                )
            })
            .child(div().flex_1().min_h_0().child(display))
    }
}

fn terminal_color(color: Color, default: u32) -> u32 {
    const ANSI: [u32; 16] = [
        0x303438, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf, 0x616973,
        0xff7b87, 0xb7dc91, 0xf1d68e, 0x83c4ff, 0xdb9ced, 0x7dd6df, 0xe6eaf0,
    ];
    match color {
        Color::Default => default,
        Color::Rgb(r, g, b) => (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
        Color::Idx(index) if index < 16 => ANSI[index as usize],
        Color::Idx(index) if index >= 232 => u32::from(8 + (index - 232) * 10) * 0x010101,
        Color::Idx(index) => {
            let value = u32::from(index - 16);
            let component = |value| if value == 0 { 0 } else { 55 + value * 40 };
            (component(value / 36) << 16) | (component(value / 6 % 6) << 8) | component(value % 6)
        }
    }
}

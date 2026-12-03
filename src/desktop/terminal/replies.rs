use std::sync::mpsc::SyncSender;

#[derive(Default)]
pub(super) struct Replies {
    input: Option<SyncSender<Vec<u8>>>,
    foreground: u32,
    background: u32,
}

impl Replies {
    pub(super) fn new(input: SyncSender<Vec<u8>>, foreground: u32, background: u32) -> Self {
        Self {
            input: Some(input),
            foreground,
            background,
        }
    }

    fn send(&self, response: impl Into<Vec<u8>>) {
        if let Some(input) = &self.input {
            let _ = input.try_send(response.into());
        }
    }
}

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        first: Option<u8>,
        second: Option<u8>,
        params: &[&[u16]],
        final_byte: char,
    ) {
        if second.is_some() {
            return;
        }
        match (first, params, final_byte) {
            (None, [[5]], 'n') => self.send(b"\x1b[0n".to_vec()),
            (None | Some(b'?'), [[6]], 'n') => {
                let (row, column) = screen.cursor_position();
                let prefix = if first.is_some() { "?" } else { "" };
                self.send(format!("\x1b[{prefix}{};{}R", row + 1, column + 1));
            }
            (None, [] | [[0]], 'c') => self.send(b"\x1b[?1;2c".to_vec()),
            (Some(b'>'), [] | [[0]], 'c') => self.send(b"\x1b[>0;0;0c".to_vec()),
            _ => {}
        }
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, parts: &[&[u8]]) {
        let [key, b"?"] = parts else { return };
        let (key, color) = match *key {
            b"10" => (10, self.foreground),
            b"11" => (11, self.background),
            _ => return,
        };
        let red = ((color >> 16) & 0xff) * 257;
        let green = ((color >> 8) & 0xff) * 257;
        let blue = (color & 0xff) * 257;
        self.send(format!(
            "\x1b]{key};rgb:{red:04x}/{green:04x}/{blue:04x}\x1b\\"
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU16, sync::mpsc};

    use super::Replies;

    #[test]
    fn reports_cursor_position_and_default_background_for_terminal_programs() {
        let (input, replies) = mpsc::sync_channel(4);
        let mut parser = vt100::Parser::new_with_callbacks(
            NonZeroU16::new(24).unwrap(),
            NonZeroU16::new(80).unwrap(),
            0,
            Replies::new(input, 0x123456, 0xabcdef),
        );
        parser.process(b"\x1b[4;9H\x1b[");
        parser.process(b"6n\x1b]11;?\x07");
        assert_eq!(replies.try_recv().unwrap(), b"\x1b[4;9R");
        assert_eq!(
            replies.try_recv().unwrap(),
            b"\x1b]11;rgb:abab/cdcd/efef\x1b\\"
        );
    }
}

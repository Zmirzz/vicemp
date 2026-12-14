//! The chat box: what it shows and what typing does, with no game calls. The session fiber feeds
//! it keys and chat lines and draws what [`ChatUi::draw`] returns through ScriptHook VI's
//! `UI_DRAW_RECT` / `UI_DRAW_TEXT` (see `crate::session`).
//!
//! Keys: **T** opens it, **Enter** sends the line, **Escape** closes it, **Backspace** deletes.
//! While it is open the fiber keeps keys from the game (`input_block`). Lines starting with `/`
//! are commands for the server's resources.

use std::collections::VecDeque;

/// A key event from the game window, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A key went down (or repeated): a Windows virtual-key code.
    Down(u32),
    /// The character that key press typed, with the keyboard layout and Shift applied.
    Char(char),
    /// A key went up: a Windows virtual-key code. ScriptHook VI calls the keyboard callback with
    /// `is_down` 0 for `WM_KEYUP` / `WM_SYSKEYUP` (`src/core/callbacks.h`, `TranslateKeyMessage`,
    /// commit 013488cf5df54dd37fa4eea86fb6bb32750ad223).
    Up(u32),
}

/// Windows virtual-key codes (`WinUser.h`).
pub mod vk {
    pub const BACK: u32 = 0x08;
    pub const TAB: u32 = 0x09;
    pub const RETURN: u32 = 0x0D;
    pub const ESCAPE: u32 = 0x1B;
    pub const T: u32 = 0x54;
}

/// One thing to draw this frame. Coordinates are 0..1 of the screen from the top left.
#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    Rect { pos: [f32; 2], size: [f32; 2], rgba: u32 },
    Text { text: String, pos: [f32; 2], scale: f32, rgba: u32 },
}

/// Lines kept.
pub const KEEP: usize = 50;
/// Lines shown at once.
pub const SHOWN: usize = 8;
/// How long a line stays on screen while the box is closed, microseconds.
pub const SHOW_FOR_US: u64 = 15_000_000;
/// Longest line the box lets the player type, bytes (the protocol's `MAX_SAY`).
pub const MAX_INPUT: usize = vicemp_protocol::MAX_SAY;

const LEFT: f32 = 0.015;
const TOP: f32 = 0.30;
const LINE: f32 = 0.026;
const WIDTH: f32 = 0.38;
const SCALE: f32 = 0.33;
const WHITE: u32 = 0xFFFF_FFFF;
const SERVER: u32 = 0xFFD7_6EFF;
const BACKDROP: u32 = 0x0000_0090;

struct Shown {
    from: Option<String>,
    text: String,
    at_us: u64,
}

#[derive(Default)]
pub struct ChatUi {
    lines: VecDeque<Shown>,
    input: Option<String>,
    /// The `t` the opening key types is not part of the line.
    skip_char: bool,
}

/// Text as the box shows it: no control characters, and no `~`, which the game's own HUD text
/// would read as markup if a later version drew through it.
pub(crate) fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && *c != '~').collect()
}

impl ChatUi {
    pub fn is_open(&self) -> bool {
        self.input.is_some()
    }

    /// A line from the server: `from` is the player's name, `None` for the server itself.
    pub fn push(&mut self, from: Option<String>, text: &str, now_us: u64) {
        if self.lines.len() == KEEP {
            self.lines.pop_front();
        }
        self.lines.push_back(Shown { from: from.map(|f| clean(&f)), text: clean(text), at_us: now_us });
    }

    /// Handles one key; returns a line to send when Enter finishes one. `can_open` is false while
    /// the game is not in a state to type into (loading, menus).
    pub fn key(&mut self, key: Key, can_open: bool) -> Option<String> {
        let Some(input) = self.input.as_mut() else {
            if key == Key::Down(vk::T) && can_open {
                self.input = Some(String::new());
                self.skip_char = true;
            }
            return None;
        };
        match key {
            Key::Down(vk::RETURN) => {
                let line = self.input.take().unwrap_or_default();
                let line = line.trim();
                return (!line.is_empty()).then(|| line.to_string());
            }
            Key::Up(_) => return None,
            Key::Down(vk::ESCAPE) => self.input = None,
            Key::Down(vk::BACK) => {
                input.pop();
            }
            Key::Down(_) => {}
            Key::Char(c) => {
                if std::mem::take(&mut self.skip_char) && c.eq_ignore_ascii_case(&'t') {
                    return None;
                }
                if !c.is_control() && input.len() + c.len_utf8() <= MAX_INPUT {
                    input.push(c);
                }
            }
        }
        if let Key::Down(_) = key {
            self.skip_char = false;
        }
        None
    }

    /// Closes the box without sending (the session ended, or the game left the world).
    pub fn close(&mut self) {
        self.input = None;
    }

    /// What to draw this frame: the recent lines (all of the last [`SHOWN`] while open), and the
    /// line being typed.
    pub fn draw(&self, now_us: u64) -> Vec<Draw> {
        let open = self.is_open();
        let visible: Vec<&Shown> = self
            .lines
            .iter()
            .rev()
            .take(SHOWN)
            .filter(|l| open || now_us.saturating_sub(l.at_us) < SHOW_FOR_US)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let mut out = Vec::new();
        let rows = visible.len() + usize::from(open);
        if rows == 0 {
            return out;
        }
        if open {
            out.push(Draw::Rect { pos: [LEFT - 0.005, TOP - 0.005], size: [WIDTH, rows as f32 * LINE + 0.01], rgba: BACKDROP });
        }
        for (i, l) in visible.iter().enumerate() {
            let pos = [LEFT, TOP + i as f32 * LINE];
            let (text, rgba) = match &l.from {
                Some(name) => (format!("{name}: {}", l.text), WHITE),
                None => (l.text.clone(), SERVER),
            };
            out.push(Draw::Text { text, pos, scale: SCALE, rgba });
        }
        if let Some(input) = &self.input {
            out.push(Draw::Text {
                text: format!("> {}_", clean(input)),
                pos: [LEFT, TOP + visible.len() as f32 * LINE],
                scale: SCALE,
                rgba: WHITE,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(ui: &mut ChatUi, s: &str) {
        for c in s.chars() {
            ui.key(Key::Down(c.to_ascii_uppercase() as u32), true);
            ui.key(Key::Char(c), true);
        }
    }

    #[test]
    fn t_opens_enter_sends_escape_cancels() {
        let mut ui = ChatUi::default();
        assert_eq!(ui.key(Key::Down(vk::T), false), None);
        assert!(!ui.is_open(), "not while the game cannot take typing");
        ui.key(Key::Down(vk::T), true);
        ui.key(Key::Char('t'), true);
        assert!(ui.is_open());
        typed(&mut ui, "that hit");
        ui.key(Key::Down(vk::BACK), true);
        assert_eq!(ui.key(Key::Down(vk::RETURN), true), Some("that hi".into()), "the opening t is not typed; later ones are");
        assert!(!ui.is_open());

        ui.key(Key::Down(vk::T), true);
        typed(&mut ui, "never mind");
        ui.key(Key::Down(vk::ESCAPE), true);
        assert!(!ui.is_open());
        ui.key(Key::Down(vk::T), true);
        assert_eq!(ui.key(Key::Down(vk::RETURN), true), None, "an empty line is not sent");
    }

    #[test]
    fn typing_is_bounded_and_clean() {
        let mut ui = ChatUi::default();
        ui.key(Key::Down(vk::T), true);
        for _ in 0..MAX_INPUT + 20 {
            ui.key(Key::Char('é'), true);
        }
        ui.key(Key::Char('\u{7}'), true);
        ui.key(Key::Up(vk::T), true);
        assert!(ui.is_open(), "a key going up does nothing");
        let line = ui.key(Key::Down(vk::RETURN), true).unwrap();
        assert!(line.len() <= MAX_INPUT && line.chars().all(|c| c == 'é'));
    }

    #[test]
    fn lines_fade_unless_the_box_is_open() {
        let mut ui = ChatUi::default();
        ui.push(Some("Alice".into()), "hi ~r~red", 0);
        ui.push(None, "Welcome", 1);
        assert_eq!(
            ui.draw(1_000_000),
            [
                Draw::Text { text: "Alice: hi rred".into(), pos: [LEFT, TOP], scale: SCALE, rgba: WHITE },
                Draw::Text { text: "Welcome".into(), pos: [LEFT, TOP + LINE], scale: SCALE, rgba: SERVER },
            ]
        );
        assert!(ui.draw(SHOW_FOR_US + 2).is_empty(), "faded");
        ui.key(Key::Down(vk::T), true);
        let open = ui.draw(SHOW_FOR_US + 2);
        assert!(matches!(open[0], Draw::Rect { .. }), "a backdrop while typing");
        assert_eq!(open.len(), 4, "backdrop, both lines again, and the input line");
        assert!(matches!(&open[3], Draw::Text { text, .. } if text == "> _"));
    }

    #[test]
    fn only_the_newest_lines_show() {
        let mut ui = ChatUi::default();
        for i in 0..KEEP + 5 {
            ui.push(None, &format!("line {i}"), 0);
        }
        let d = ui.draw(1);
        assert_eq!(d.len(), SHOWN);
        assert!(matches!(&d[SHOWN - 1], Draw::Text { text, .. } if *text == format!("line {}", KEEP + 4)));
    }
}

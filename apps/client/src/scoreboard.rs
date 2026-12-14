//! The scoreboard: every player on the server with id and ping, shown while **Tab** is held. Like
//! the chat box ([`crate::chat`]) it makes no game calls: the session fiber feeds it keys and draws
//! what [`ScoreboardUi::draw`] returns through ScriptHook VI's `UI_DRAW_RECT` / `UI_DRAW_TEXT`.
//!
//! Tab is never kept from the game: the board only reads it. It is not shown while the chat box is
//! open, outside the world, or when the host cannot draw (then nothing is shown at all, and nothing
//! is sent to notifications instead).

use vicemp_client_core::ScoreRow;

use crate::chat::{Draw, Key, clean, vk};

/// Rows shown at most; past this a last line says how many more there are.
pub const SHOWN: usize = 24;

const LEFT: f32 = 0.30;
const TOP: f32 = 0.12;
const WIDTH: f32 = 0.40;
const LINE: f32 = 0.026;
const PAD: f32 = 0.008;
const SCALE: f32 = 0.33;
/// Column offsets from `LEFT`: id, name, ping.
const COL_ID: f32 = PAD;
const COL_NAME: f32 = 0.05;
const COL_PING: f32 = 0.31;
const WHITE: u32 = 0xFFFF_FFFF;
const DIM: u32 = 0xB4B4_B4FF;
const ME: u32 = 0x6ED7_FFFF;
const BACKDROP: u32 = 0x0000_00B4;

#[derive(Default)]
pub struct ScoreboardUi {
    held: bool,
}

impl ScoreboardUi {
    /// Tab down shows it, Tab up hides it; other keys do nothing.
    pub fn key(&mut self, key: Key) {
        match key {
            Key::Down(vk::TAB) => self.held = true,
            Key::Up(vk::TAB) => self.held = false,
            _ => {}
        }
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    /// Forgets that Tab is down (the game left the world; a key-up may be missed meanwhile).
    pub fn release(&mut self) {
        self.held = false;
    }

    /// What to draw this frame while Tab is held: a backdrop, a title with the player count, a
    /// header, and one row per player (the local player's in its own colour).
    pub fn draw(&self, rows: &[ScoreRow]) -> Vec<Draw> {
        if !self.held {
            return Vec::new();
        }
        let shown = rows.len().min(SHOWN);
        let more = rows.len() - shown;
        let lines = 2 + shown + usize::from(more > 0);
        let mut out = vec![Draw::Rect { pos: [LEFT, TOP], size: [WIDTH, lines as f32 * LINE + 2.0 * PAD], rgba: BACKDROP }];
        let y = |line: usize| TOP + PAD + line as f32 * LINE;
        let text =
            |text: String, col: f32, line: usize, rgba: u32| Draw::Text { text, pos: [LEFT + col, y(line)], scale: SCALE, rgba };
        let count = if rows.len() == 1 { "1 player".to_string() } else { format!("{} players", rows.len()) };
        out.push(text(count, COL_ID, 0, WHITE));
        out.push(text("ID".into(), COL_ID, 1, DIM));
        out.push(text("Name".into(), COL_NAME, 1, DIM));
        out.push(text("Ping".into(), COL_PING, 1, DIM));
        for (i, r) in rows.iter().take(shown).enumerate() {
            let rgba = if r.me { ME } else { WHITE };
            out.push(text(r.id.0.to_string(), COL_ID, 2 + i, rgba));
            out.push(text(clean(&r.name), COL_NAME, 2 + i, rgba));
            out.push(text(r.ping_ms.map_or("-".into(), |ms| format!("{ms} ms")), COL_PING, 2 + i, rgba));
        }
        if more > 0 {
            out.push(text(format!("and {more} more"), COL_NAME, 2 + shown, DIM));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vicemp_protocol::PlayerId;

    fn row(id: u16, name: &str, ping_ms: Option<u16>, me: bool) -> ScoreRow {
        ScoreRow { id: PlayerId(id), name: name.into(), ping_ms, me }
    }

    fn texts(d: &[Draw]) -> Vec<&str> {
        d.iter()
            .filter_map(|d| match d {
                Draw::Text { text, .. } => Some(text.as_str()),
                Draw::Rect { .. } => None,
            })
            .collect()
    }

    #[test]
    fn shows_only_while_tab_is_held() {
        let mut ui = ScoreboardUi::default();
        let rows = [row(1, "Alice", Some(48), true)];
        assert!(ui.draw(&rows).is_empty());
        ui.key(Key::Down(vk::T));
        ui.key(Key::Char('\t'));
        assert!(!ui.is_held(), "only Tab");
        ui.key(Key::Down(vk::TAB));
        ui.key(Key::Down(vk::TAB)); // auto-repeat
        assert!(!ui.draw(&rows).is_empty());
        ui.key(Key::Up(vk::T));
        assert!(ui.is_held(), "another key going up");
        ui.key(Key::Up(vk::TAB));
        assert!(ui.draw(&rows).is_empty());
        ui.key(Key::Down(vk::TAB));
        ui.release();
        assert!(ui.draw(&rows).is_empty());
    }

    #[test]
    fn layout_rows_columns_and_colours() {
        let mut ui = ScoreboardUi::default();
        ui.key(Key::Down(vk::TAB));
        let rows = [row(1, "Alice", Some(48), false), row(3, "Bob ~r~", None, true)];
        let d = ui.draw(&rows);
        assert_eq!(d[0], Draw::Rect { pos: [LEFT, TOP], size: [WIDTH, 4.0 * LINE + 2.0 * PAD], rgba: BACKDROP });
        assert_eq!(texts(&d), ["2 players", "ID", "Name", "Ping", "1", "Alice", "48 ms", "3", "Bob r", "-"]);
        let y2 = TOP + PAD + 2.0 * LINE;
        assert_eq!(d[5], Draw::Text { text: "1".into(), pos: [LEFT + COL_ID, y2], scale: SCALE, rgba: WHITE });
        assert_eq!(d[7], Draw::Text { text: "48 ms".into(), pos: [LEFT + COL_PING, y2], scale: SCALE, rgba: WHITE });
        assert!(
            matches!(&d[9], Draw::Text { rgba: ME, pos, .. } if *pos == [LEFT + COL_NAME, y2 + LINE]),
            "own row in its colour"
        );
        // Everything stays on the screen and inside the backdrop.
        for item in &d {
            if let Draw::Text { pos, .. } = item {
                assert!(pos[0] >= LEFT && pos[0] < LEFT + WIDTH && pos[1] >= TOP && pos[1] < TOP + 4.0 * LINE + 2.0 * PAD);
            }
        }
    }

    #[test]
    fn long_lists_are_cut_with_a_count() {
        let mut ui = ScoreboardUi::default();
        ui.key(Key::Down(vk::TAB));
        let rows: Vec<ScoreRow> = (1..=SHOWN as u16 + 6).map(|i| row(i, &format!("P{i}"), Some(i), false)).collect();
        let d = ui.draw(&rows);
        let t = texts(&d);
        assert_eq!(t[0], format!("{} players", SHOWN + 6));
        assert_eq!(*t.last().unwrap(), "and 6 more");
        assert_eq!(t.len(), 1 + 3 + 3 * SHOWN + 1);
        let Draw::Rect { size, .. } = d[0] else { panic!("backdrop first") };
        assert!(TOP + size[1] <= 1.0, "fits on the screen");
        assert_eq!(texts(&ui.draw(&rows[..1]))[0], "1 player");
    }
}

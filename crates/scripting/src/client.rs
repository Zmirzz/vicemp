//! Sandboxed client scripts consume snapshots. This runtime has no access to the game or server.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, LuaOptions, StdLib, Value};

use crate::{Limits, limit_state};

pub const MAX_SOURCE_BYTES: usize = 64 * 1024;
const LIMITS: Limits = Limits { memory_bytes: 8 * 1024 * 1024, call_budget: Duration::from_millis(10) };
const MAX_LOG_LINES: usize = 4;
const MAX_LOG_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub player_id: u16,
    pub player_count: usize,
    pub rtt_ms: Option<u64>,
    pub world_minutes: Option<u16>,
}

pub struct ClientScript {
    callback: Function,
    lua: Lua,
    deadline: Rc<Cell<Instant>>,
    log: Rc<RefCell<Vec<String>>>,
}

impl ClientScript {
    /// Loads a source chunk that returns a callback taking one read-only snapshot.
    pub fn load(source: &str) -> mlua::Result<Self> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(mlua::Error::runtime("client script exceeds 64 KiB"));
        }
        let lua = Lua::new_with(StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8, LuaOptions::default())?;
        let deadline = limit_state(&lua, LIMITS)?;
        let log = Rc::new(RefCell::new(Vec::new()));
        let print_log = log.clone();
        let globals = lua.globals();
        // Remove dynamic loading, environment helpers and ways to catch a budget interrupt.
        for name in ["require", "load", "loadstring", "loadfile", "dofile", "getfenv", "setfenv", "pcall", "xpcall"] {
            globals.set(name, Value::Nil)?;
        }
        globals.set(
            "print",
            lua.create_function(move |_, line: mlua::String| {
                let mut log = print_log.borrow_mut();
                if log.len() < MAX_LOG_LINES {
                    let bytes = line.as_bytes();
                    let clipped = &bytes[..bytes.len().min(MAX_LOG_BYTES)];
                    let safe = String::from_utf8_lossy(clipped)
                        .char_indices()
                        .take_while(|(offset, c)| offset + c.len_utf8() <= MAX_LOG_BYTES)
                        .map(|(_, c)| c)
                        .filter(|c| !c.is_control())
                        .collect();
                    log.push(safe);
                }
                Ok(())
            })?,
        )?;
        lua.sandbox(true)?;
        deadline.set(Instant::now() + LIMITS.call_budget);
        let callback = lua.load(source).set_name("@client.lua").set_mode(mlua::ChunkMode::Text).eval::<Function>()?;
        Ok(Self { callback, lua, deadline, log })
    }

    pub fn sample(&self, snapshot: Snapshot) -> mlua::Result<()> {
        self.deadline.set(Instant::now() + LIMITS.call_budget);
        let view = self.lua.create_table()?;
        view.set("playerId", snapshot.player_id)?;
        view.set("playerCount", snapshot.player_count)?;
        view.set("rttMs", snapshot.rtt_ms)?;
        view.set("worldMinutes", snapshot.world_minutes)?;
        view.set_readonly(true);
        self.callback.call::<()>(view)
    }

    pub fn take_log(&self) -> Vec<String> {
        self.log.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPSHOT: Snapshot = Snapshot { player_id: 7, player_count: 2, rtt_ms: None, world_minutes: Some(720) };

    #[test]
    fn scripts_receive_only_the_client_view_and_can_keep_local_state() {
        let script = ClientScript::load(
            r#"
            assert(io == nil and os == nil and require == nil and loadstring == nil)
            assert(coroutine == nil and pcall == nil and xpcall == nil and vicemp == nil)
            local count = 0
            return function(view)
                assert(view.rttMs == nil and view.worldMinutes == 720)
                count += 1
                print(string.format("%d: %d/%d", count, view.playerId, view.playerCount))
            end
            "#,
        )
        .unwrap();
        script.sample(SNAPSHOT).unwrap();
        script.sample(SNAPSHOT).unwrap();
        assert_eq!(script.take_log(), ["1: 7/2", "2: 7/2"]);
    }

    #[test]
    fn snapshots_are_read_only() {
        let script = ClientScript::load("return function(view) view.playerId = 99 end").unwrap();
        let error = script.sample(SNAPSHOT).unwrap_err();
        assert!(error.to_string().contains("readonly"), "{error}");
    }

    #[test]
    fn runtime_and_startup_have_time_budgets() {
        let Err(startup) = ClientScript::load("while true do end") else { panic!("startup exceeded its budget") };
        assert!(startup.to_string().contains("time budget"), "{startup}");
        let script = ClientScript::load("return function() while true do end end").unwrap();
        let callback = script.sample(SNAPSHOT).unwrap_err();
        assert!(callback.to_string().contains("time budget"), "{callback}");
    }

    #[test]
    fn source_memory_and_log_output_are_bounded() {
        assert!(ClientScript::load(&" ".repeat(MAX_SOURCE_BYTES + 1)).is_err());
        let script = ClientScript::load("return function() local text = string.rep('a', 9 * 1024 * 1024) end").unwrap();
        assert!(matches!(script.sample(SNAPSHOT).unwrap_err(), mlua::Error::MemoryError(_)));
        let script =
            ClientScript::load(r#"return function() for i = 1, 10 do print("\n" .. string.rep(string.char(255), 512)) end end"#)
                .unwrap();
        script.sample(SNAPSHOT).unwrap();
        let log = script.take_log();
        assert_eq!(log.len(), MAX_LOG_LINES);
        assert!(log.iter().all(|l| l.len() <= MAX_LOG_BYTES && !l.contains('\n')));
    }
}

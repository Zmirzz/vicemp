//! Server scripting for ViceMP: resources written in Luau, run by the dedicated server.
//!
//! This crate knows nothing about sockets or the server's internals. The server hands it a view of
//! the world ([`PlayerView`]) and calls it when something happens ([`ScriptHost::player_joined`],
//! [`ScriptHost::allow_hit`], ...); scripts answer by queueing [`Action`]s, which the server applies
//! after the call. That keeps scripts away from anything they could corrupt and makes every call
//! testable without a server.
//!
//! Rules (ROADMAP Phase 3, ARCHITECTURE.md D8, AGENTS.md rule 6):
//! - **Server side only.** Scripts are read from the server's own disk and never sent to clients.
//! - **Each resource has its own Luau state**, in Luau's sandbox mode: the standard library is
//!   read-only, there is no `io`, `os.execute`, `require` or `loadstring`-from-bytecode, and
//!   resources cannot see each other's globals.
//! - **Limits**: each state has a memory cap, and every call into a script (the main chunk, an event
//!   handler, a timer, a command) has a time budget, enforced through Luau's interrupt. A script that
//!   goes over is stopped with an error, which is logged; the server carries on.
//!
//! The scripting API is described in `docs/scripting.md`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, MultiValue, RegistryKey, Table, Value, VmState};
use serde::Deserialize;

/// What a script may know about a connected player.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerView {
    pub id: u16,
    pub name: String,
    /// Last reported position of the player's character, metres.
    pub pos: [f64; 3],
    /// `(health, max)` as the player's game last reported it.
    pub health: Option<(u16, u16)>,
    pub world: u16,
}

/// What scripts ask the server to do. Applied by the server after the call that queued it.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Kick {
        id: u16,
        reason: String,
    },
    /// Minutes since midnight.
    SetTime {
        minutes: u16,
    },
    /// A weather name or `0x...` hash, as `world.weather` in `server.toml` takes it; empty clears it.
    SetWeather {
        weather: String,
    },
    /// Put a player's character at `pos` (metres, as [`PlayerView::pos`] reports positions).
    Teleport {
        id: u16,
        pos: [f64; 3],
    },
    /// Set a player's character's health; 0 kills it.
    SetHealth {
        id: u16,
        health: u16,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most memory one resource's state may hold.
    pub memory_bytes: usize,
    /// Longest one call into a script may run.
    pub call_budget: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self { memory_bytes: 64 << 20, call_budget: Duration::from_millis(50) }
    }
}

/// `resource.toml` in a resource's folder.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Manifest {
    pub description: String,
    /// The script to run, relative to the resource's folder.
    pub main: Option<String>,
}

/// State every resource shares: the world view, the queue of actions and the log.
#[derive(Default)]
struct Shared {
    players: RefCell<BTreeMap<u16, PlayerView>>,
    actions: RefCell<Vec<Action>>,
    log: RefCell<Vec<String>>,
    now_us: Cell<u64>,
}

/// One resource's own state, kept in its Luau state's app data.
#[derive(Default)]
struct Own {
    name: String,
    handlers: HashMap<String, Vec<RegistryKey>>,
    commands: HashMap<String, RegistryKey>,
    timers: BTreeMap<u64, Timer>,
    next_timer: u64,
}

struct Timer {
    due_us: u64,
    every_us: Option<u64>,
    func: RegistryKey,
}

struct Resource {
    name: String,
    lua: Lua,
    deadline: Rc<Cell<Instant>>,
}

/// Every loaded resource.
pub struct ScriptHost {
    limits: Limits,
    shared: Rc<Shared>,
    resources: Vec<Resource>,
}

/// Names of the events scripts can handle with `vicemp.on`.
pub const EVENTS: [&str; 4] = ["playerJoin", "playerLeave", "playerDeath", "playerHit"];

/// Longest text scripts may pass to `vicemp.log` or `vicemp.kick`, bytes.
const MAX_TEXT: usize = 500;

impl ScriptHost {
    pub fn new(limits: Limits) -> Self {
        Self { limits, shared: Rc::new(Shared::default()), resources: Vec::new() }
    }

    pub fn resources(&self) -> impl Iterator<Item = &str> {
        self.resources.iter().map(|r| r.name.as_str())
    }

    /// Loads `dir/<name>/resource.toml` and its main script, then starts it.
    pub fn load_dir(&mut self, dir: &Path, name: &str) -> Result<(), String> {
        if !valid_resource_name(name) {
            return Err(format!("{name:?} is not a resource name (letters, digits, - and _)"));
        }
        let root = dir.join(name);
        let manifest_path = root.join("resource.toml");
        let manifest: Manifest = match std::fs::read_to_string(&manifest_path) {
            Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", manifest_path.display()))?,
            Err(e) => return Err(format!("{}: {e}", manifest_path.display())),
        };
        let main = manifest.main.as_deref().unwrap_or("server.lua");
        if main.contains("..") || Path::new(main).is_absolute() {
            return Err(format!("{name}: main {main:?} must stay inside the resource folder"));
        }
        let path = root.join(main);
        let source = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.start(name, &source)
    }

    /// Starts a resource from source. A resource of the same name is stopped first.
    pub fn start(&mut self, name: &str, source: &str) -> Result<(), String> {
        if !valid_resource_name(name) {
            return Err(format!("{name:?} is not a resource name (letters, digits, - and _)"));
        }
        self.stop(name);
        let res = self.new_state(name).map_err(|e| format!("{name}: {e}"))?;
        res.deadline.set(Instant::now() + self.limits.call_budget);
        res.lua.load(source).set_name(format!("@{name}")).exec().map_err(|e| format!("{name}: {e}"))?;
        self.resources.push(res);
        Ok(())
    }

    /// Stops a resource: its handlers, commands and timers go with it.
    pub fn stop(&mut self, name: &str) -> bool {
        let before = self.resources.len();
        self.resources.retain(|r| r.name != name);
        before != self.resources.len()
    }

    fn new_state(&self, name: &str) -> mlua::Result<Resource> {
        let lua = Lua::new();
        lua.set_memory_limit(self.limits.memory_bytes)?;
        let deadline = Rc::new(Cell::new(Instant::now() + self.limits.call_budget));
        {
            let deadline = deadline.clone();
            lua.set_interrupt(move |_| {
                if Instant::now() > deadline.get() {
                    Err(mlua::Error::runtime("the script ran longer than its time budget"))
                } else {
                    Ok(VmState::Continue)
                }
            });
        }
        lua.set_app_data(Own { name: name.to_string(), ..Own::default() });
        lua.set_app_data(self.shared.clone());
        lua.globals().set("vicemp", api(&lua)?)?;
        // `print` goes to the server log too.
        lua.globals().set("print", lua.create_function(|lua, args: MultiValue| log_line(lua, &args))?)?;
        // mlua's `require` loads modules from the file system: not for resources.
        lua.globals().set("require", Value::Nil)?;
        lua.sandbox(true)?;
        Ok(Resource { name: name.to_string(), lua, deadline })
    }

    /// Replaces the world view scripts read (called by the server once per tick, or before events).
    pub fn set_players(&mut self, players: impl IntoIterator<Item = PlayerView>) {
        *self.shared.players.borrow_mut() = players.into_iter().map(|p| (p.id, p)).collect();
    }

    /// Runs due timers. `now_us` is the server's clock.
    pub fn tick(&mut self, now_us: u64) {
        self.shared.now_us.set(now_us);
        for i in 0..self.resources.len() {
            loop {
                let lua = &self.resources[i].lua;
                let due = {
                    let mut own = lua.app_data_mut::<Own>().expect("set at creation");
                    // The earliest due first; equal times in the order they were set.
                    let Some((&id, _)) =
                        own.timers.iter().filter(|(_, t)| t.due_us <= now_us).min_by_key(|(id, t)| (t.due_us, **id))
                    else {
                        break;
                    };
                    let t = own.timers.remove(&id).expect("found");
                    match lua.registry_value::<Function>(&t.func) {
                        Ok(f) => {
                            if let Some(every) = t.every_us {
                                own.timers.insert(id, Timer { due_us: now_us + every, ..t });
                            }
                            Some(f)
                        }
                        Err(_) => None,
                    }
                };
                if let Some(f) = due {
                    self.call(i, "a timer", &f, ());
                }
            }
        }
    }

    pub fn player_joined(&mut self, id: u16, name: &str) {
        self.emit("playerJoin", |_| Ok((id, name.to_string())));
    }

    /// `reason` is one of "quit", "timeout", "kicked", "replaced".
    pub fn player_left(&mut self, id: u16, reason: &str) {
        self.emit("playerLeave", |_| Ok((id, reason.to_string())));
    }

    pub fn player_died(&mut self, id: u16, killer: Option<u16>) {
        self.emit("playerDeath", |_| Ok((id, killer)));
    }

    /// Asks every `playerHit` handler; a hit stands unless one returns `false`.
    pub fn allow_hit(&mut self, attacker: u16, victim: u16, amount: u16) -> bool {
        let mut allow = true;
        for i in 0..self.resources.len() {
            for f in self.handlers(i, "playerHit") {
                if let Some(v) = self.call(i, "a playerHit handler", &f, (attacker, victim, amount)) {
                    if matches!(v.front(), Some(Value::Boolean(false))) {
                        allow = false;
                    }
                }
            }
        }
        allow
    }

    /// Runs the console command `name` if a resource registered it. `false` when none did.
    pub fn command(&mut self, name: &str, args: &[String]) -> bool {
        for i in 0..self.resources.len() {
            let f = {
                let lua = &self.resources[i].lua;
                let own = lua.app_data_ref::<Own>().expect("set at creation");
                own.commands.get(name).and_then(|k| lua.registry_value::<Function>(k).ok())
            };
            if let Some(f) = f {
                let lua = &self.resources[i].lua;
                let args: MultiValue =
                    args.iter().map(|a| lua.create_string(a).map(Value::String).unwrap_or(Value::Nil)).collect();
                self.call(i, &format!("command {name}"), &f, args);
                return true;
            }
        }
        false
    }

    /// Actions queued since the last call.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut *self.shared.actions.borrow_mut())
    }

    /// Log lines (script output and errors) since the last call, each prefixed with its resource.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.shared.log.borrow_mut())
    }

    fn handlers(&self, i: usize, event: &str) -> Vec<Function> {
        let lua = &self.resources[i].lua;
        let own = lua.app_data_ref::<Own>().expect("set at creation");
        own.handlers.get(event).map(|ks| ks.iter().filter_map(|k| lua.registry_value(k).ok()).collect()).unwrap_or_default()
    }

    fn emit<A: mlua::IntoLuaMulti + Clone>(&mut self, event: &str, args: impl Fn(&Lua) -> mlua::Result<A>) {
        for i in 0..self.resources.len() {
            for f in self.handlers(i, event) {
                if let Ok(a) = args(&self.resources[i].lua) {
                    self.call(i, &format!("a {event} handler"), &f, a);
                }
            }
        }
    }

    /// Calls `f` in resource `i` within the time budget; errors are logged, never raised.
    fn call(&self, i: usize, what: &str, f: &Function, args: impl mlua::IntoLuaMulti) -> Option<MultiValue> {
        let r = &self.resources[i];
        r.deadline.set(Instant::now() + self.limits.call_budget);
        match f.call::<MultiValue>(args) {
            Ok(v) => Some(v),
            Err(e) => {
                self.shared.log.borrow_mut().push(format!("[{}] error in {what}: {e}", r.name));
                None
            }
        }
    }
}

/// 1-64 letters, digits, `-` and `_`.
pub fn valid_resource_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn shared(lua: &Lua) -> Rc<Shared> {
    lua.app_data_ref::<Rc<Shared>>().expect("set at creation").clone()
}

fn own_name(lua: &Lua) -> String {
    lua.app_data_ref::<Own>().expect("set at creation").name.clone()
}

fn text(s: &str) -> String {
    let mut t: String = s.chars().filter(|c| !c.is_control()).collect();
    if t.len() > MAX_TEXT {
        let mut end = MAX_TEXT;
        while !t.is_char_boundary(end) {
            end -= 1;
        }
        t.truncate(end);
    }
    t
}

fn log_line(lua: &Lua, args: &MultiValue) -> mlua::Result<()> {
    let parts: Vec<String> = args.iter().map(|v| v.to_string().unwrap_or_else(|_| format!("{v:?}"))).collect();
    shared(lua).log.borrow_mut().push(format!("[{}] {}", own_name(lua), text(&parts.join(" "))));
    Ok(())
}

fn player_table(lua: &Lua, p: &PlayerView) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("id", p.id)?;
    t.set("name", p.name.as_str())?;
    t.set("x", p.pos[0])?;
    t.set("y", p.pos[1])?;
    t.set("z", p.pos[2])?;
    t.set("world", p.world)?;
    if let Some((h, m)) = p.health {
        t.set("health", h)?;
        t.set("maxHealth", m)?;
    }
    Ok(t)
}

fn add_timer(lua: &Lua, ms: f64, func: Function, repeat: bool) -> mlua::Result<u64> {
    if !ms.is_finite() || ms < 0.0 {
        return Err(mlua::Error::runtime("the delay must be a number of milliseconds, 0 or more"));
    }
    let every = ((ms * 1000.0) as u64).max(if repeat { 1000 } else { 0 });
    let now = shared(lua).now_us.get();
    let key = lua.create_registry_value(func)?;
    let mut own = lua.app_data_mut::<Own>().expect("set at creation");
    if own.timers.len() >= 10_000 {
        return Err(mlua::Error::runtime("too many timers"));
    }
    own.next_timer += 1;
    let id = own.next_timer;
    own.timers.insert(id, Timer { due_us: now + every, every_us: repeat.then_some(every), func: key });
    Ok(id)
}

/// The `vicemp` table.
fn api(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set(
        "on",
        lua.create_function(|lua, (event, func): (String, Function)| {
            if !EVENTS.contains(&event.as_str()) {
                return Err(mlua::Error::runtime(format!("unknown event {event:?}; events: {}", EVENTS.join(", "))));
            }
            let key = lua.create_registry_value(func)?;
            lua.app_data_mut::<Own>().expect("set at creation").handlers.entry(event).or_default().push(key);
            Ok(())
        })?,
    )?;
    t.set(
        "command",
        lua.create_function(|lua, (name, func): (String, Function)| {
            if !valid_resource_name(&name) {
                return Err(mlua::Error::runtime("command names are letters, digits, - and _"));
            }
            let key = lua.create_registry_value(func)?;
            lua.app_data_mut::<Own>().expect("set at creation").commands.insert(name, key);
            Ok(())
        })?,
    )?;
    t.set("log", lua.create_function(|lua, args: MultiValue| log_line(lua, &args))?)?;
    t.set(
        "players",
        lua.create_function(|lua, ()| {
            let s = shared(lua);
            let list = lua.create_table()?;
            for (i, p) in s.players.borrow().values().enumerate() {
                list.set(i + 1, player_table(lua, p)?)?;
            }
            Ok(list)
        })?,
    )?;
    t.set(
        "player",
        lua.create_function(|lua, id: u16| {
            let s = shared(lua);
            let p = s.players.borrow().get(&id).cloned();
            p.map(|p| player_table(lua, &p)).transpose()
        })?,
    )?;
    t.set(
        "kick",
        lua.create_function(|lua, (id, reason): (u16, Option<String>)| {
            let reason = text(reason.as_deref().unwrap_or(""));
            shared(lua).actions.borrow_mut().push(Action::Kick { id, reason });
            Ok(())
        })?,
    )?;
    t.set(
        "setTime",
        lua.create_function(|lua, (hours, minutes): (u16, Option<u16>)| {
            let minutes = minutes.unwrap_or(0);
            if hours > 23 || minutes > 59 {
                return Err(mlua::Error::runtime("setTime(hours 0-23, minutes 0-59)"));
            }
            shared(lua).actions.borrow_mut().push(Action::SetTime { minutes: hours * 60 + minutes });
            Ok(())
        })?,
    )?;
    t.set(
        "setWeather",
        lua.create_function(|lua, weather: String| {
            shared(lua).actions.borrow_mut().push(Action::SetWeather { weather: text(&weather) });
            Ok(())
        })?,
    )?;
    t.set(
        "setPosition",
        lua.create_function(|lua, (id, x, y, z): (u16, f64, f64, f64)| {
            if ![x, y, z].iter().all(|v| v.is_finite()) {
                return Err(mlua::Error::runtime("setPosition(id, x, y, z) takes finite numbers"));
            }
            shared(lua).actions.borrow_mut().push(Action::Teleport { id, pos: [x, y, z] });
            Ok(())
        })?,
    )?;
    t.set(
        "setHealth",
        lua.create_function(|lua, (id, health): (u16, u16)| {
            shared(lua).actions.borrow_mut().push(Action::SetHealth { id, health });
            Ok(())
        })?,
    )?;
    t.set("setTimeout", lua.create_function(|lua, (ms, f): (f64, Function)| add_timer(lua, ms, f, false))?)?;
    t.set("setInterval", lua.create_function(|lua, (ms, f): (f64, Function)| add_timer(lua, ms, f, true))?)?;
    t.set(
        "clearTimer",
        lua.create_function(|lua, id: u64| Ok(lua.app_data_mut::<Own>().expect("set at creation").timers.remove(&id).is_some()))?,
    )?;
    t.set("time", lua.create_function(|lua, ()| Ok(shared(lua).now_us.get() as f64 / 1000.0))?)?;
    Ok(t)
}

#[cfg(test)]
mod tests;

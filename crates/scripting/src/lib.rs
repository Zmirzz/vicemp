//! Server scripting for ViceMP: resources written in Luau, run by the dedicated server.
//!
//! This crate knows nothing about sockets or the server's internals. The server hands it a view of
//! the world ([`PlayerView`]) and calls it when something happens ([`ScriptHost::player_joined`],
//! [`ScriptHost::allow_hit`], ...); scripts answer by queueing [`Action`]s, which the server applies
//! after the call. That keeps scripts away from anything they could corrupt and makes every call
//! testable without a server.
//!
//! Rules (ROADMAP Phase 3, ARCHITECTURE.md D8, AGENTS.md rule 6):
//! - **Local source.** Server resources are read from the server's own disk and never sent to
//!   clients. The separate [client] runtime has its own read-only API.
//! - **Each resource has its own Luau state**, in Luau's sandbox mode: the standard library is
//!   read-only, there is no `io`, `os.execute`, `require` or `loadstring`-from-bytecode, and
//!   resources cannot see each other's globals.
//! - **Limits**: each state has a memory cap, and every call into a script (the main chunk, an event
//!   handler, a timer, a command) has a time budget, enforced through Luau's interrupt. A script that
//!   goes over is stopped with an error, which is logged; the server carries on.
//! - **Exports** (`vicemp.export` / `vicemp.call`) call straight into another resource's state.
//!   Arguments and results are copied as plain data, never shared; the callee runs with its own
//!   time budget, capped by the deadline of the call that started the chain, so a chain of exports
//!   holds the server no longer than one call's budget.
//!
//! The scripting API is described in `docs/scripting.md`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, MultiValue, RegistryKey, Table, Value, VmState, WeakLua};
use serde::{Deserialize, Serialize};

pub mod client;

fn limit_state(lua: &Lua, limits: Limits) -> mlua::Result<Rc<Cell<Instant>>> {
    lua.set_memory_limit(limits.memory_bytes)?;
    let deadline = Rc::new(Cell::new(Instant::now() + limits.call_budget));
    let interrupt_deadline = deadline.clone();
    lua.set_interrupt(move |_| {
        if Instant::now() > interrupt_deadline.get() {
            Err(mlua::Error::runtime("the script ran longer than its time budget"))
        } else {
            Ok(VmState::Continue)
        }
    });
    Ok(deadline)
}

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
    /// Round trip between the server and the player's client, milliseconds, as the server
    /// measures it; `None` until measured.
    pub ping: Option<u16>,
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
    /// Give a player's character a weapon: the game's item hash and an amount (0 or 1: the game's
    /// own; more: that many times the standard amount).
    GiveWeapon {
        id: u16,
        weapon: u32,
        amount: u16,
    },
    /// A chat line from the server to one player, or to everyone (`to: None`).
    Message {
        to: Option<u16>,
        text: String,
    },
    /// Move a player to another world: players see only those in their own world.
    SetWorld {
        id: u16,
        world: u16,
    },
    /// Kick a player and refuse their name and address from now on.
    Ban {
        id: u16,
        reason: String,
    },
}

/// What a resource may do. Resources started from a folder get only what their `resource.toml`
/// lists in `permissions`; reading the world, logging, timers and events need none.
pub const PERMISSIONS: [(&str, &str); 5] = [
    ("admin", "kick and ban players"),
    ("players", "move players, set their health and their world"),
    ("weapons", "give players weapons"),
    ("world", "set the time of day and the weather"),
    ("chat", "send chat messages"),
];

/// A weapon as scripts and the console name it: `0x` and 1-8 hex digits, or a decimal number;
/// never 0. What the number means is the game's business (an item hash).
pub fn weapon_hash(text: &str) -> Result<u32, String> {
    let t = text.trim();
    let parsed = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) if (1..=8).contains(&hex.len()) => u32::from_str_radix(hex, 16).ok(),
        Some(_) => None,
        None => t.parse::<u32>().ok(),
    };
    match parsed {
        Some(0) | None => Err(format!("{t:?} is not a weapon: want 0x and up to 8 hex digits, not 0")),
        Some(h) => Ok(h),
    }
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

/// What a script may know about the server it runs in (`vicemp.server()`). The server sets it
/// with [`ScriptHost::set_server_info`]; the player count comes from the world view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerInfo {
    pub name: String,
    pub max_players: u16,
    /// Simulation ticks per second.
    pub tick_rate: u8,
}

/// `resource.toml` in a resource's folder.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Manifest {
    pub description: String,
    /// The script to run, relative to the resource's folder.
    pub main: Option<String>,
    /// Names from [`PERMISSIONS`].
    pub permissions: Vec<String>,
    /// Settings the script reads as `vicemp.config`: text, numbers, booleans, and arrays and
    /// tables of those, at most [`MAX_CONFIG_VALUES`] values and [`MAX_CONFIG_TEXT`] bytes of text.
    pub config: Option<toml::Table>,
}

/// A value that crosses from one Luau state to another (`vicemp.emit`, `vicemp.call`, a
/// resource's `[config]`) or to JSON: plain data only, copied, never shared.
#[derive(Clone, Debug, PartialEq)]
enum Data {
    Nil,
    Bool(bool),
    Int(i64),
    Num(f64),
    Str(String),
    Table(Vec<(Data, Data)>),
}

/// Most values one emitted event, one export call's arguments or results, or one JSON document
/// may carry, counting table keys and values.
const MAX_DATA_VALUES: usize = 10_000;
/// Deepest table nesting in plain data (a table that holds itself goes over this).
const MAX_DATA_DEPTH: usize = 16;
/// Most nested `vicemp.call`s (a resource calling an export that calls an export ...).
const MAX_CALL_DEPTH: usize = 8;
/// Longest text `vicemp.json.decode` reads and `vicemp.json.encode` writes, bytes.
const MAX_JSON_BYTES: usize = 256 * 1024;
/// Most values in a resource's `[config]`, counting table keys and values.
pub const MAX_CONFIG_VALUES: usize = 1000;
/// Most bytes of text (keys and values) in a resource's `[config]`.
pub const MAX_CONFIG_TEXT: usize = 64 * 1024;
/// Shortest period of `vicemp.setInterval`, milliseconds; shorter periods are raised to it. Timers
/// run on server ticks anyway (20 per second by default), and a short interval is the CPU cost an
/// `onTick` would have been.
pub const MIN_INTERVAL_MS: u64 = 50;
/// Most emitted events delivered per call into the host, so two resources that answer each
/// other's events cannot run the server forever.
const MAX_DELIVERIES: usize = 1000;

/// A stored value (`vicemp.store`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum Stored {
    Bool(bool),
    Num(f64),
    Str(String),
}

/// Most keys one resource may store.
const MAX_STORE_KEYS: usize = 1000;
/// Longest stored key and string value, bytes.
const MAX_STORE_KEY: usize = 128;
const MAX_STORE_VALUE: usize = 4096;

/// State every resource shares: the world view, the queue of actions and the log.
#[derive(Default)]
struct Shared {
    players: RefCell<BTreeMap<u16, PlayerView>>,
    actions: RefCell<Vec<Action>>,
    log: RefCell<Vec<String>>,
    now_us: Cell<u64>,
    /// Events resources emitted, delivered after the call that emitted them.
    emitted: RefCell<Vec<(String, Vec<Data>)>>,
    /// Running resources in start order, for `vicemp.call` and `vicemp.resources`. Weak, so a
    /// state never keeps another (or itself, through its app data) alive.
    peers: RefCell<Vec<Peer>>,
    server: RefCell<ServerInfo>,
    call_budget: Cell<Duration>,
    /// The deadline of the call into scripts that is running now: no export it calls may run past it.
    cap: Cell<Option<Instant>>,
    /// How many `vicemp.call`s are running inside each other.
    call_depth: Cell<usize>,
}

struct Peer {
    name: String,
    lua: WeakLua,
    deadline: Rc<Cell<Instant>>,
}

/// One resource's own state, kept in its Luau state's app data.
#[derive(Default)]
struct Own {
    name: String,
    handlers: HashMap<String, Vec<RegistryKey>>,
    commands: HashMap<String, RegistryKey>,
    player_commands: HashMap<String, RegistryKey>,
    exports: HashMap<String, RegistryKey>,
    timers: BTreeMap<u64, Timer>,
    next_timer: u64,
    /// `None`: every permission (resources started from code, not from a folder).
    permissions: Option<BTreeSet<String>>,
    store: BTreeMap<String, Stored>,
    store_dirty: bool,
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
    /// Where `vicemp.store` keeps each resource's values (`<dir>/<resource>.toml`); `None` keeps
    /// them in memory only.
    store_dir: Option<PathBuf>,
}

/// Names of the server's own events scripts can handle with `vicemp.on`. Any other valid name is
/// an event resources send each other with `vicemp.emit`.
pub const EVENTS: [&str; 9] = [
    "playerConnecting",
    "playerJoin",
    "playerLeave",
    "playerDeath",
    "playerHit",
    "playerChat",
    "playerTooFast",
    "resourceStart",
    "resourceStop",
];

/// Longest text scripts may pass to `vicemp.log` or `vicemp.kick`, bytes.
const MAX_TEXT: usize = 500;

impl ScriptHost {
    pub fn new(limits: Limits) -> Self {
        let shared = Shared::default();
        shared.call_budget.set(limits.call_budget);
        Self { limits, shared: Rc::new(shared), resources: Vec::new(), store_dir: None }
    }

    /// What `vicemp.server()` reports besides the player count.
    pub fn set_server_info(&mut self, info: ServerInfo) {
        *self.shared.server.borrow_mut() = info;
    }

    /// Keeps `vicemp.store` values in `dir`, one file per resource, read when a resource starts.
    pub fn with_store(mut self, dir: PathBuf) -> Self {
        self.store_dir = Some(dir);
        self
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
        for p in &manifest.permissions {
            if !PERMISSIONS.iter().any(|(n, _)| n == p) {
                let known: Vec<&str> = PERMISSIONS.iter().map(|(n, _)| *n).collect();
                return Err(format!("{name}: unknown permission {p:?}; permissions: {}", known.join(", ")));
            }
        }
        let config = match &manifest.config {
            Some(c) => config_data(c).map_err(|e| format!("{name}: [config] {e}"))?,
            None => Data::Table(Vec::new()),
        };
        let path = root.join(main);
        let source = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.start_with(name, &source, Some(manifest.permissions.into_iter().collect()), config)
    }

    /// Starts a resource from source, with every permission (the server's own code decides to run
    /// it). A resource of the same name is stopped first.
    pub fn start(&mut self, name: &str, source: &str) -> Result<(), String> {
        self.start_with(name, source, None, Data::Table(Vec::new()))
    }

    fn start_with(
        &mut self,
        name: &str,
        source: &str,
        permissions: Option<BTreeSet<String>>,
        config: Data,
    ) -> Result<(), String> {
        if !valid_resource_name(name) {
            return Err(format!("{name:?} is not a resource name (letters, digits, - and _)"));
        }
        self.stop(name);
        let store = self.read_store(name)?;
        let res = self.new_state(name, permissions, store, &config).map_err(|e| format!("{name}: {e}"))?;
        // Listed while its main chunk runs, so it can call its own exports and see itself.
        self.shared.peers.borrow_mut().push(Peer { name: name.to_string(), lua: res.lua.weak(), deadline: res.deadline.clone() });
        let deadline = Instant::now() + self.limits.call_budget;
        res.deadline.set(deadline);
        self.shared.cap.set(Some(deadline));
        let ran = res.lua.load(source).set_name(format!("@{name}")).exec();
        self.shared.cap.set(None);
        if let Err(e) = ran {
            self.shared.peers.borrow_mut().retain(|p| p.name != name);
            return Err(format!("{name}: {e}"));
        }
        self.resources.push(res);
        self.emit_except(name, "resourceStart", |_| Ok(name.to_string()));
        self.deliver();
        Ok(())
    }

    /// Stops a resource: its handlers, commands, exports and timers go with it; its stored values
    /// are saved. The other resources hear `resourceStop`.
    pub fn stop(&mut self, name: &str) -> bool {
        let Some(i) = self.resources.iter().position(|r| r.name == name) else { return false };
        self.save_store(i);
        self.resources.remove(i);
        self.shared.peers.borrow_mut().retain(|p| p.name != name);
        self.emit("resourceStop", |_| Ok(name.to_string()));
        self.deliver();
        true
    }

    fn store_path(&self, name: &str) -> Option<PathBuf> {
        self.store_dir.as_ref().map(|d| d.join(format!("{name}.toml")))
    }

    fn read_store(&self, name: &str) -> Result<BTreeMap<String, Stored>, String> {
        let Some(path) = self.store_path(name) else { return Ok(BTreeMap::new()) };
        match std::fs::read_to_string(&path) {
            Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Writes resource `i`'s stored values if they changed. Failures are logged.
    fn save_store(&self, i: usize) {
        let r = &self.resources[i];
        let Some(path) = self.store_path(&r.name) else { return };
        let mut own = r.lua.app_data_mut::<Own>().expect("set at creation");
        if !own.store_dirty {
            return;
        }
        own.store_dirty = false;
        let result = toml::to_string(&own.store).map_err(|e| e.to_string()).and_then(|t| {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            // Write a new file and rename it over the old one, so a crash never leaves half a file.
            let tmp = path.with_extension("toml.tmp");
            std::fs::write(&tmp, t).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
        });
        if let Err(e) = result {
            self.shared.log.borrow_mut().push(format!("[{}] could not save {}: {e}", r.name, path.display()));
        }
    }

    /// Saves every resource's changed values (also done on each tick and on stop).
    pub fn save_all(&self) {
        for i in 0..self.resources.len() {
            self.save_store(i);
        }
    }

    fn new_state(
        &self,
        name: &str,
        permissions: Option<BTreeSet<String>>,
        store: BTreeMap<String, Stored>,
        config: &Data,
    ) -> mlua::Result<Resource> {
        let lua = Lua::new();
        let deadline = limit_state(&lua, self.limits)?;
        lua.set_app_data(Own { name: name.to_string(), permissions, store, ..Own::default() });
        lua.set_app_data(self.shared.clone());
        let vicemp = api(&lua)?;
        vicemp.set("config", to_lua_readonly(&lua, config)?)?;
        lua.globals().set("vicemp", vicemp)?;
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
        self.deliver();
        self.save_all();
    }

    /// Asks every `playerConnecting` handler about a player trying to join. A handler refuses by
    /// returning `false` or a reason (a string); the first refusal stands.
    pub fn allow_connect(&mut self, name: &str, address: &str) -> Result<(), String> {
        let mut refusal = None;
        for i in 0..self.resources.len() {
            for f in self.handlers(i, "playerConnecting") {
                if refusal.is_some() {
                    break;
                }
                if let Some(v) = self.call(i, "a playerConnecting handler", &f, (name.to_string(), address.to_string())) {
                    match v.front() {
                        Some(Value::Boolean(false)) => refusal = Some("refused by the server".to_string()),
                        Some(Value::String(s)) => refusal = Some(text(&s.to_string_lossy())),
                        _ => {}
                    }
                }
            }
        }
        self.deliver();
        refusal.map_or(Ok(()), Err)
    }

    /// Asks every `playerChat` handler about a chat line; it is shown unless one returns `false`.
    pub fn allow_chat(&mut self, id: u16, line: &str) -> bool {
        let allow = self.ask("playerChat", |_| Ok((id, line.to_string())));
        self.deliver();
        allow
    }

    /// Runs the player command `/name` if a resource registered it with `vicemp.playerCommand`.
    /// `false` when none did.
    pub fn player_command(&mut self, id: u16, name: &str, args: &[String]) -> bool {
        let handled = self.run_command(name, true, |lua| {
            let mut v: Vec<Value> = vec![Value::Integer(id as i64)];
            for a in args {
                v.push(lua.create_string(a).map(Value::String).unwrap_or(Value::Nil));
            }
            MultiValue::from_iter(v)
        });
        self.deliver();
        handled
    }

    pub fn player_joined(&mut self, id: u16, name: &str) {
        self.emit("playerJoin", |_| Ok((id, name.to_string())));
        self.deliver();
    }

    /// `reason` is one of "quit", "timeout", "kicked", "replaced".
    pub fn player_left(&mut self, id: u16, reason: &str) {
        self.emit("playerLeave", |_| Ok((id, reason.to_string())));
        self.deliver();
    }

    /// A player's character moved `metres` in `seconds`, faster than `movement.max_speed`.
    pub fn player_too_fast(&mut self, id: u16, metres: f64, seconds: f64) {
        self.emit("playerTooFast", |_| Ok((id, metres, seconds)));
        self.deliver();
    }

    pub fn player_died(&mut self, id: u16, killer: Option<u16>) {
        self.emit("playerDeath", |_| Ok((id, killer)));
        self.deliver();
    }

    /// Asks every `playerHit` handler; a hit stands unless one returns `false`.
    pub fn allow_hit(&mut self, attacker: u16, victim: u16, amount: u16) -> bool {
        let allow = self.ask("playerHit", |_| Ok((attacker, victim, amount)));
        self.deliver();
        allow
    }

    /// Calls every handler of `event`; `false` when any returned `false`.
    fn ask<A: mlua::IntoLuaMulti + Clone>(&mut self, event: &str, args: impl Fn(&Lua) -> mlua::Result<A>) -> bool {
        let mut allow = true;
        for i in 0..self.resources.len() {
            for f in self.handlers(i, event) {
                if let Ok(a) = args(&self.resources[i].lua) {
                    if let Some(v) = self.call(i, &format!("a {event} handler"), &f, a) {
                        if matches!(v.front(), Some(Value::Boolean(false))) {
                            allow = false;
                        }
                    }
                }
            }
        }
        allow
    }

    /// Runs the console command `name` if a resource registered it. `false` when none did.
    pub fn command(&mut self, name: &str, args: &[String]) -> bool {
        let handled = self.run_command(name, false, |lua| {
            args.iter().map(|a| lua.create_string(a).map(Value::String).unwrap_or(Value::Nil)).collect()
        });
        self.deliver();
        handled
    }

    fn run_command(&mut self, name: &str, player: bool, args: impl Fn(&Lua) -> MultiValue) -> bool {
        for i in 0..self.resources.len() {
            let f = {
                let lua = &self.resources[i].lua;
                let own = lua.app_data_ref::<Own>().expect("set at creation");
                let table = if player { &own.player_commands } else { &own.commands };
                table.get(name).and_then(|k| lua.registry_value::<Function>(k).ok())
            };
            if let Some(f) = f {
                let a = args(&self.resources[i].lua);
                self.call(i, &format!("command {name}"), &f, a);
                return true;
            }
        }
        false
    }

    /// Delivers events resources emitted, in order, to every resource's handlers (the emitter's
    /// own included). Handlers may emit more; past [`MAX_DELIVERIES`] in one go the rest are
    /// dropped with a log line.
    fn deliver(&mut self) {
        let mut delivered = 0;
        loop {
            let batch = std::mem::take(&mut *self.shared.emitted.borrow_mut());
            if batch.is_empty() {
                return;
            }
            for (event, values) in batch {
                if delivered == MAX_DELIVERIES {
                    self.shared.log.borrow_mut().push(format!(
                        "more than {MAX_DELIVERIES} emitted events in one go; dropped the rest (a loop between handlers?)"
                    ));
                    self.shared.emitted.borrow_mut().clear();
                    return;
                }
                delivered += 1;
                self.emit(&event, |lua| values.iter().map(|d| to_lua(lua, d)).collect::<mlua::Result<MultiValue>>());
            }
        }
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
        self.emit_except("", event, args);
    }

    /// Calls every handler of `event` in every resource but `skip`.
    fn emit_except<A: mlua::IntoLuaMulti + Clone>(&mut self, skip: &str, event: &str, args: impl Fn(&Lua) -> mlua::Result<A>) {
        for i in 0..self.resources.len() {
            if self.resources[i].name == skip {
                continue;
            }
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
        let deadline = Instant::now() + self.limits.call_budget;
        r.deadline.set(deadline);
        self.shared.cap.set(Some(deadline));
        let result = f.call::<MultiValue>(args);
        self.shared.cap.set(None);
        match result {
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

/// An error unless the calling resource holds `permission`.
fn need(lua: &Lua, permission: &str) -> mlua::Result<()> {
    let own = lua.app_data_ref::<Own>().expect("set at creation");
    match &own.permissions {
        Some(p) if !p.contains(permission) => Err(mlua::Error::runtime(format!(
            "resource {} lacks the {permission:?} permission (add it to permissions in its resource.toml)",
            own.name
        ))),
        _ => Ok(()),
    }
}

fn push(lua: &Lua, permission: &str, action: Action) -> mlua::Result<()> {
    need(lua, permission)?;
    shared(lua).actions.borrow_mut().push(action);
    Ok(())
}

/// Event names resources may use: 1-64 letters, digits, `-`, `_`, `:` and `.`.
fn valid_event_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_:.".contains(c))
}

/// Copies a Luau value as plain data. `what` finishes the error messages: "emitted", "passed
/// between resources", "encoded as JSON".
fn from_lua(v: &Value, depth: usize, count: &mut usize, what: &str) -> mlua::Result<Data> {
    *count += 1;
    if *count > MAX_DATA_VALUES {
        return Err(mlua::Error::runtime(format!("too many values to be {what} (at most {MAX_DATA_VALUES})")));
    }
    Ok(match v {
        Value::Nil => Data::Nil,
        Value::Boolean(b) => Data::Bool(*b),
        Value::Integer(i) => Data::Int(*i),
        Value::Number(n) => Data::Num(*n),
        Value::String(s) => Data::Str(s.to_str()?.to_string()),
        Value::Table(t) => {
            if depth >= MAX_DATA_DEPTH {
                return Err(mlua::Error::runtime(format!(
                    "tables nested too deep (more than {MAX_DATA_DEPTH}, or a table that holds itself) to be {what}"
                )));
            }
            let mut entries = Vec::new();
            for pair in t.pairs::<Value, Value>() {
                let (k, v) = pair?;
                entries.push((from_lua(&k, depth + 1, count, what)?, from_lua(&v, depth + 1, count, what)?));
            }
            Data::Table(entries)
        }
        other => {
            return Err(mlua::Error::runtime(format!("a {} cannot be {what}: plain data only", other.type_name())));
        }
    })
}

fn to_lua(lua: &Lua, d: &Data) -> mlua::Result<Value> {
    Ok(match d {
        Data::Nil => Value::Nil,
        Data::Bool(b) => Value::Boolean(*b),
        Data::Int(i) => Value::Integer(*i),
        Data::Num(n) => Value::Number(*n),
        Data::Str(s) => Value::String(lua.create_string(s)?),
        Data::Table(entries) => {
            let t = lua.create_table()?;
            for (k, v) in entries {
                t.raw_set(to_lua(lua, k)?, to_lua(lua, v)?)?;
            }
            Value::Table(t)
        }
    })
}

/// Like [`to_lua`], with every table made read-only (`vicemp.config`).
fn to_lua_readonly(lua: &Lua, d: &Data) -> mlua::Result<Value> {
    Ok(match d {
        Data::Table(entries) => {
            let t = lua.create_table()?;
            for (k, v) in entries {
                t.raw_set(to_lua(lua, k)?, to_lua_readonly(lua, v)?)?;
            }
            t.set_readonly(true);
            Value::Table(t)
        }
        other => to_lua(lua, other)?,
    })
}

/// A resource's `[config]` as plain data, within [`MAX_CONFIG_VALUES`], [`MAX_CONFIG_TEXT`] and
/// [`MAX_DATA_DEPTH`].
fn config_data(config: &toml::Table) -> Result<Data, String> {
    struct Budget {
        values: usize,
        bytes: usize,
    }
    impl Budget {
        fn value(&mut self) -> Result<(), String> {
            self.values += 1;
            if self.values > MAX_CONFIG_VALUES {
                return Err(format!("has more than {MAX_CONFIG_VALUES} values"));
            }
            Ok(())
        }
        fn text(&mut self, s: &str) -> Result<Data, String> {
            self.bytes += s.len();
            if self.bytes > MAX_CONFIG_TEXT {
                return Err(format!("has more than {MAX_CONFIG_TEXT} bytes of text"));
            }
            Ok(Data::Str(s.to_string()))
        }
    }
    fn value(v: &toml::Value, depth: usize, b: &mut Budget) -> Result<Data, String> {
        b.value()?;
        Ok(match v {
            toml::Value::String(s) => b.text(s)?,
            toml::Value::Integer(i) => Data::Int(*i),
            toml::Value::Float(f) if f.is_finite() => Data::Num(*f),
            toml::Value::Float(_) => return Err("holds a number that is not finite".into()),
            toml::Value::Boolean(v) => Data::Bool(*v),
            toml::Value::Datetime(_) => return Err("holds a date or time; write it as text".into()),
            toml::Value::Array(items) => {
                if depth >= MAX_DATA_DEPTH {
                    return Err(format!("is nested more than {MAX_DATA_DEPTH} deep"));
                }
                let mut entries = Vec::new();
                for (i, v) in items.iter().enumerate() {
                    entries.push((Data::Int(i as i64 + 1), value(v, depth + 1, b)?));
                }
                Data::Table(entries)
            }
            toml::Value::Table(t) => {
                if depth >= MAX_DATA_DEPTH {
                    return Err(format!("is nested more than {MAX_DATA_DEPTH} deep"));
                }
                table(t, depth + 1, b)?
            }
        })
    }
    fn table(t: &toml::Table, depth: usize, b: &mut Budget) -> Result<Data, String> {
        let mut entries = Vec::new();
        for (k, v) in t {
            b.value()?;
            entries.push((b.text(k)?, value(v, depth, b)?));
        }
        Ok(Data::Table(entries))
    }
    table(config, 0, &mut Budget { values: 0, bytes: 0 })
}

/// Plain data as JSON. A table whose keys are exactly 1 to n is an array; one whose keys are all
/// text is an object; an empty table is an empty object. Anything else has no JSON form.
fn to_json(d: &Data) -> Result<serde_json::Value, String> {
    use serde_json::Value as J;
    Ok(match d {
        Data::Nil => J::Null,
        Data::Bool(b) => J::Bool(*b),
        Data::Int(i) => J::from(*i),
        Data::Num(n) => serde_json::Number::from_f64(*n).map(J::Number).ok_or("NaN and infinities have no JSON form")?,
        Data::Str(s) => J::String(s.clone()),
        Data::Table(entries) => {
            let mut list: Vec<(i64, &Data)> =
                entries.iter().filter_map(|(k, v)| if let Data::Int(i) = k { Some((*i, v)) } else { None }).collect();
            if !entries.is_empty() && list.len() == entries.len() {
                list.sort_by_key(|(i, _)| *i);
                if list.iter().enumerate().all(|(n, (i, _))| *i == n as i64 + 1) {
                    return Ok(J::Array(list.iter().map(|(_, v)| to_json(v)).collect::<Result<_, _>>()?));
                }
            }
            let mut map = serde_json::Map::new();
            for (k, v) in entries {
                let Data::Str(k) = k else {
                    return Err("only a list (keys 1 to n) or a table with text keys has a JSON form".into());
                };
                map.insert(k.clone(), to_json(v)?);
            }
            J::Object(map)
        }
    })
}

/// JSON as plain data, within [`MAX_DATA_VALUES`] and [`MAX_DATA_DEPTH`]. `null` becomes `nil`.
fn from_json(v: &serde_json::Value, depth: usize, count: &mut usize) -> Result<Data, String> {
    use serde_json::Value as J;
    *count += 1;
    if *count > MAX_DATA_VALUES {
        return Err(format!("more than {MAX_DATA_VALUES} values"));
    }
    if depth > MAX_DATA_DEPTH {
        return Err(format!("nested more than {MAX_DATA_DEPTH} deep"));
    }
    Ok(match v {
        J::Null => Data::Nil,
        J::Bool(b) => Data::Bool(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => Data::Int(i),
            None => Data::Num(n.as_f64().unwrap_or(f64::NAN)),
        },
        J::String(s) => Data::Str(s.clone()),
        J::Array(items) => {
            let mut entries = Vec::new();
            for (i, v) in items.iter().enumerate() {
                entries.push((Data::Int(i as i64 + 1), from_json(v, depth + 1, count)?));
            }
            Data::Table(entries)
        }
        J::Object(map) => {
            let mut entries = Vec::new();
            for (k, v) in map {
                *count += 1;
                entries.push((Data::Str(k.clone()), from_json(v, depth + 1, count)?));
            }
            Data::Table(entries)
        }
    })
}

/// The first line of an error, without mlua's "runtime error: " prefix or the traceback.
fn short(e: &mlua::Error) -> String {
    let s = match e {
        mlua::Error::RuntimeError(m) => m.clone(),
        other => other.to_string(),
    };
    s.lines().next().unwrap_or_default().to_string()
}

/// `nil, message`: how `vicemp.call` and `vicemp.json` report a failure to the script.
fn failure(lua: &Lua, message: &str) -> mlua::Result<MultiValue> {
    Ok(MultiValue::from_iter([Value::Nil, Value::String(lua.create_string(text(message))?)]))
}

/// The `vicemp.json` table.
fn json_api(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set(
        "encode",
        lua.create_function(|lua, value: Value| {
            let mut count = 0;
            let data = match from_lua(&value, 0, &mut count, "encoded as JSON") {
                Ok(d) => d,
                Err(e) => return failure(lua, &short(&e)),
            };
            match to_json(&data).and_then(|j| serde_json::to_string(&j).map_err(|e| e.to_string())) {
                Ok(s) if s.len() > MAX_JSON_BYTES => failure(lua, &format!("JSON text is at most {MAX_JSON_BYTES} bytes")),
                Ok(s) => Ok(MultiValue::from_iter([Value::String(lua.create_string(s)?)])),
                Err(e) => failure(lua, &e),
            }
        })?,
    )?;
    t.set(
        "decode",
        lua.create_function(|lua, input: mlua::String| {
            let bytes = input.as_bytes();
            if bytes.len() > MAX_JSON_BYTES {
                return failure(lua, &format!("JSON text is at most {MAX_JSON_BYTES} bytes"));
            }
            let json: serde_json::Value = match serde_json::from_slice(&bytes) {
                Ok(j) => j,
                Err(e) => return failure(lua, &format!("not JSON: {e}")),
            };
            let mut count = 0;
            match from_json(&json, 0, &mut count) {
                Ok(d) => Ok(MultiValue::from_iter([to_lua(lua, &d)?])),
                Err(e) => failure(lua, &format!("JSON too large: {e}")),
            }
        })?,
    )?;
    t.set_readonly(true);
    Ok(t)
}

/// `vicemp.call(resource, name, ...)`: runs another resource's export with copies of the
/// arguments and returns copies of its results, or `nil, message`.
fn call_export(lua: &Lua, resource: &str, name: &str, args: MultiValue) -> mlua::Result<MultiValue> {
    let s = shared(lua);
    if s.call_depth.get() >= MAX_CALL_DEPTH {
        return failure(lua, &format!("exports called more than {MAX_CALL_DEPTH} deep"));
    }
    let mut count = 0;
    let values: Vec<Data> = match args.iter().map(|v| from_lua(v, 0, &mut count, "passed to another resource")).collect() {
        Ok(v) => v,
        Err(e) => return failure(lua, &short(&e)),
    };
    let peer = s.peers.borrow().iter().find(|p| p.name == resource).map(|p| (p.lua.clone(), p.deadline.clone()));
    let Some((callee, deadline)) = peer.and_then(|(l, d)| Some((l.try_upgrade()?, d))) else {
        return failure(lua, &format!("no running resource {resource:?}"));
    };
    let f = {
        let own = callee.app_data_ref::<Own>().expect("set at creation");
        own.exports.get(name).and_then(|k| callee.registry_value::<Function>(k).ok())
    };
    let Some(f) = f else { return failure(lua, &format!("resource {resource:?} has no export {name:?}")) };
    let callee_args = match values.iter().map(|d| to_lua(&callee, d)).collect::<mlua::Result<MultiValue>>() {
        Ok(a) => a,
        Err(e) => return failure(lua, &format!("{resource}.{name}: {}", short(&e))),
    };
    // The callee's own budget, never past the deadline of the call that started the chain.
    let old = deadline.get();
    let mut until = Instant::now() + s.call_budget.get();
    if let Some(cap) = s.cap.get() {
        until = until.min(cap);
    }
    deadline.set(until);
    s.call_depth.set(s.call_depth.get() + 1);
    let result = f.call::<MultiValue>(callee_args);
    s.call_depth.set(s.call_depth.get() - 1);
    deadline.set(old);
    let results = match result {
        Ok(r) => r,
        Err(e) => {
            let caller = own_name(lua);
            s.log.borrow_mut().push(text(&format!("[{resource}] error in export {name} (called by {caller}): {e}")));
            return failure(lua, &format!("{resource}.{name}: {}", short(&e)));
        }
    };
    let mut count = 0;
    let copied: mlua::Result<Vec<Data>> =
        results.iter().map(|v| from_lua(v, 0, &mut count, "returned to another resource")).collect();
    match copied {
        Ok(c) => c.iter().map(|d| to_lua(lua, d)).collect(),
        Err(e) => failure(lua, &format!("{resource}.{name}: {}", short(&e))),
    }
}

/// The `vicemp.store` table: values kept for the resource across restarts.
fn store_api(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set(
        "get",
        lua.create_function(|lua, key: String| {
            let own = lua.app_data_ref::<Own>().expect("set at creation");
            Ok(match own.store.get(&key) {
                None => Value::Nil,
                Some(Stored::Bool(b)) => Value::Boolean(*b),
                Some(Stored::Num(n)) => Value::Number(*n),
                Some(Stored::Str(s)) => Value::String(lua.create_string(s)?),
            })
        })?,
    )?;
    t.set(
        "set",
        lua.create_function(|lua, (key, value): (String, Value)| {
            if key.is_empty() || key.len() > MAX_STORE_KEY || key.chars().any(char::is_control) {
                return Err(mlua::Error::runtime(format!("store keys are 1-{MAX_STORE_KEY} bytes of text")));
            }
            let stored = match value {
                Value::Nil => None,
                Value::Boolean(b) => Some(Stored::Bool(b)),
                Value::Integer(i) => Some(Stored::Num(i as f64)),
                Value::Number(n) if n.is_finite() => Some(Stored::Num(n)),
                Value::String(s) => {
                    let s = s.to_str()?.to_string();
                    if s.len() > MAX_STORE_VALUE {
                        return Err(mlua::Error::runtime(format!("stored text is at most {MAX_STORE_VALUE} bytes")));
                    }
                    Some(Stored::Str(s))
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "a {} cannot be stored: text, finite numbers, booleans, or nil to remove",
                        other.type_name()
                    )));
                }
            };
            let mut own = lua.app_data_mut::<Own>().expect("set at creation");
            match stored {
                None => {
                    own.store.remove(&key);
                }
                Some(v) => {
                    if !own.store.contains_key(&key) && own.store.len() >= MAX_STORE_KEYS {
                        return Err(mlua::Error::runtime(format!("a resource stores at most {MAX_STORE_KEYS} keys")));
                    }
                    own.store.insert(key, v);
                }
            }
            own.store_dirty = true;
            Ok(())
        })?,
    )?;
    t.set(
        "keys",
        lua.create_function(|lua, ()| {
            let own = lua.app_data_ref::<Own>().expect("set at creation");
            lua.create_sequence_from(own.store.keys().cloned())
        })?,
    )?;
    Ok(t)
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
    if let Some(ms) = p.ping {
        t.set("ping", ms)?;
    }
    Ok(t)
}

fn add_timer(lua: &Lua, ms: f64, func: Function, repeat: bool) -> mlua::Result<u64> {
    if !ms.is_finite() || ms < 0.0 {
        return Err(mlua::Error::runtime("the delay must be a number of milliseconds, 0 or more"));
    }
    let every = ((ms * 1000.0) as u64).max(if repeat { MIN_INTERVAL_MS * 1000 } else { 0 });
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
            if !valid_event_name(&event) {
                return Err(mlua::Error::runtime(format!(
                    "{event:?} is not an event name (1-64 letters, digits, - _ : .); the server's events: {}",
                    EVENTS.join(", ")
                )));
            }
            // A built-in name in the wrong case is a typo that would never fire.
            if let Some(real) = EVENTS.iter().find(|e| e.eq_ignore_ascii_case(&event) && **e != event) {
                return Err(mlua::Error::runtime(format!("unknown event {event:?}: did you mean {real:?}?")));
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
    t.set(
        "playerCommand",
        lua.create_function(|lua, (name, func): (String, Function)| {
            if !valid_resource_name(&name) {
                return Err(mlua::Error::runtime("command names are letters, digits, - and _"));
            }
            let key = lua.create_registry_value(func)?;
            lua.app_data_mut::<Own>().expect("set at creation").player_commands.insert(name, key);
            Ok(())
        })?,
    )?;
    t.set(
        "emit",
        lua.create_function(|lua, (event, args): (String, MultiValue)| {
            if !valid_event_name(&event) || EVENTS.contains(&event.as_str()) {
                return Err(mlua::Error::runtime(format!("{event:?} cannot be emitted: use a name of your own")));
            }
            let mut count = 0;
            let values = args.iter().map(|v| from_lua(v, 0, &mut count, "emitted")).collect::<mlua::Result<Vec<_>>>()?;
            let s = shared(lua);
            if s.emitted.borrow().len() >= MAX_DELIVERIES {
                return Err(mlua::Error::runtime("too many events emitted at once"));
            }
            s.emitted.borrow_mut().push((event, values));
            Ok(())
        })?,
    )?;
    let store = store_api(lua)?;
    store.set_readonly(true);
    t.set("store", store)?;
    t.set("json", json_api(lua)?)?;
    t.set(
        "export",
        lua.create_function(|lua, (name, func): (String, Function)| {
            if !valid_resource_name(&name) {
                return Err(mlua::Error::runtime("export names are 1-64 letters, digits, - and _"));
            }
            let key = lua.create_registry_value(func)?;
            lua.app_data_mut::<Own>().expect("set at creation").exports.insert(name, key);
            Ok(())
        })?,
    )?;
    t.set(
        "call",
        lua.create_function(|lua, (resource, name, args): (String, String, MultiValue)| {
            call_export(lua, &resource, &name, args)
        })?,
    )?;
    t.set(
        "server",
        lua.create_function(|lua, ()| {
            let s = shared(lua);
            let info = s.server.borrow();
            let t = lua.create_table()?;
            t.set("name", info.name.as_str())?;
            t.set("maxPlayers", info.max_players)?;
            t.set("tickRate", info.tick_rate)?;
            t.set("playerCount", s.players.borrow().len())?;
            Ok(t)
        })?,
    )?;
    t.set("resource", lua.create_function(|lua, ()| Ok(own_name(lua)))?)?;
    t.set(
        "resources",
        lua.create_function(|lua, ()| {
            let names: Vec<String> = shared(lua).peers.borrow().iter().map(|p| p.name.clone()).collect();
            lua.create_sequence_from(names)
        })?,
    )?;

    t.set("hasPermission", lua.create_function(|lua, permission: String| Ok(need(lua, &permission).is_ok()))?)?;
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
            push(lua, "admin", Action::Kick { id, reason: text(reason.as_deref().unwrap_or("")) })
        })?,
    )?;
    t.set(
        "ban",
        lua.create_function(|lua, (id, reason): (u16, Option<String>)| {
            push(lua, "admin", Action::Ban { id, reason: text(reason.as_deref().unwrap_or("")) })
        })?,
    )?;
    t.set(
        "sendMessage",
        lua.create_function(|lua, (to, message): (Option<u16>, String)| {
            push(lua, "chat", Action::Message { to, text: text(&message) })
        })?,
    )?;
    t.set("setWorld", lua.create_function(|lua, (id, world): (u16, u16)| push(lua, "players", Action::SetWorld { id, world }))?)?;
    t.set(
        "setTime",
        lua.create_function(|lua, (hours, minutes): (u16, Option<u16>)| {
            let minutes = minutes.unwrap_or(0);
            if hours > 23 || minutes > 59 {
                return Err(mlua::Error::runtime("setTime(hours 0-23, minutes 0-59)"));
            }
            push(lua, "world", Action::SetTime { minutes: hours * 60 + minutes })
        })?,
    )?;
    t.set(
        "setWeather",
        lua.create_function(|lua, weather: String| push(lua, "world", Action::SetWeather { weather: text(&weather) }))?,
    )?;
    t.set(
        "setPosition",
        lua.create_function(|lua, (id, x, y, z): (u16, f64, f64, f64)| {
            if ![x, y, z].iter().all(|v| v.is_finite()) {
                return Err(mlua::Error::runtime("setPosition(id, x, y, z) takes finite numbers"));
            }
            push(lua, "players", Action::Teleport { id, pos: [x, y, z] })
        })?,
    )?;
    t.set(
        "giveWeapon",
        lua.create_function(|lua, (id, weapon, amount): (u16, Value, Option<u16>)| {
            let weapon = match &weapon {
                Value::Integer(n) => u32::try_from(*n).ok().filter(|h| *h != 0),
                Value::Number(n) if n.fract() == 0.0 && *n >= 1.0 && *n <= u32::MAX as f64 => Some(*n as u32),
                Value::String(s) => s.to_str().ok().and_then(|s| weapon_hash(&s).ok()),
                _ => None,
            };
            let Some(weapon) = weapon else {
                return Err(mlua::Error::runtime("giveWeapon(id, weapon, amount): weapon is a hash, e.g. \"0x9B877501\""));
            };
            push(lua, "weapons", Action::GiveWeapon { id, weapon, amount: amount.unwrap_or(1) })
        })?,
    )?;
    t.set(
        "setHealth",
        lua.create_function(|lua, (id, health): (u16, u16)| push(lua, "players", Action::SetHealth { id, health }))?,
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

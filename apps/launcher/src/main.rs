#![windows_subsystem = "windows"]
mod desktop;
mod release;
mod settings;
use desktop::window_action;
use serde_json::{Value as V, json};
use std::{
    env, fs,
    io::{Read, Seek, SeekFrom, Write},
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, OnceLock},
};
use tauri::{WebviewUrl, WebviewWindowBuilder};
include!(concat!(env!("OUT_DIR"), "/payload.rs"));
type Result<T> = std::result::Result<T, String>;
static BASE: OnceLock<PathBuf> = OnceLock::new();
static HOST: Mutex<Option<Child>> = Mutex::new(None);
static MUTATE: Mutex<()> = Mutex::new(());
static SAVE: Mutex<()> = Mutex::new(());
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn base() -> &'static Path {
    BASE.get().unwrap()
}
fn root() -> PathBuf {
    base().join("app").join(ID)
}
fn safe(path: &Path) -> Result<()> {
    for parent in path.ancestors() {
        match fs::symlink_metadata(parent) {
            Ok(m) if m.file_attributes() & 1024 != 0 => return Err(format!("Linked path refused: {}", parent.display())),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(err(e)),
            _ => {}
        }
    }
    Ok(())
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    safe(path)?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    safe(&tmp)?;
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(err)?;
    f.write_all(bytes).map_err(err)?;
    drop(f);
    fs::rename(tmp, path).map_err(err)
}
fn prepare() -> Result<fs::File> {
    let dir = env::current_exe().map_err(err)?.parent().unwrap().canonicalize().map_err(err)?;
    let plain = dir.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let protected = PathBuf::from(env::var_os("APPDATA").ok_or("APPDATA missing")?).join("app.skuza.vodka");
    if plain.as_bytes().get(1) != Some(&b':') || plain.to_lowercase().starts_with(&protected.to_string_lossy().to_lowercase()) {
        return Err("Use a local folder outside Vodka".into());
    }
    BASE.set(PathBuf::from(plain).join("portable")).unwrap();
    safe(&root())?;
    fs::create_dir_all(root()).map_err(err)?;
    let lock = base().join("launcher.lock");
    safe(&lock)?;
    let file = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock).map_err(err)?;
    file.try_lock().map_err(|_| "ViceMP is already running")?;
    for (name, data) in FILES {
        let path = root().join(name);
        safe(&path)?;
        fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
        if fs::read(&path).as_deref().ok() != Some(*data) {
            write(&path, data)?
        }
    }
    safe(&base().join("webview"))?;
    Ok(file)
}
/// Every child process. `PSModulePath` is cleared because Windows PowerShell 5.1 (the launcher's
/// scripts and `vodka-test.cmd`) cannot load its own modules from a PowerShell 7 module path, which
/// it inherits when ViceMP is started from PowerShell 7 (`Get-AuthenticodeSignature` then fails
/// with CouldNotAutoloadMatchingModule); without it, 5.1 builds its default path.
fn cmd(path: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(path);
    c.creation_flags(0x08000000)
        .current_dir(root())
        .env_remove("VICEMP_SESSION_PASSWORD")
        .env_remove("VICEMP_HOST_PASSWORD")
        .env_remove("PSModulePath");
    c
}
fn server() -> Command {
    cmd(root().join(r"target\release\vicemp-server.exe"))
}
fn capture(c: &mut Command) -> Result<String> {
    let out = c.output().map_err(err)?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if out.status.success() { Ok(text) } else { Err(format!("{} {}", text, String::from_utf8_lossy(&out.stderr))) }
}
fn endpoint(s: &str) -> bool {
    let Some((host, port)) = s.rsplit_once(':') else { return false };
    if port.is_empty() || !port.bytes().all(|c| c.is_ascii_digit()) || port.parse::<u16>().unwrap_or(0) == 0 {
        return false;
    }
    if host.starts_with('[') {
        return s.parse::<std::net::SocketAddrV6>().is_ok();
    }
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn field<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn runtime(city: bool) -> Result<(PathBuf, String, Vec<String>)> {
    let kind = if city { "larpcity" } else { "vodka" };
    let suffix = if city { r"bin\larp.exe" } else { "vodka.exe" };
    let folder = base().join(kind);
    let marker = base().join(format!("{kind}.active"));
    safe(&marker)?;
    let active = if marker.exists() { fs::read_to_string(marker).map_err(err)?.trim().to_owned() } else { "Original".into() };
    safe(&folder.join("versions"))?;
    let mut choices = vec![];
    if folder.join(suffix).is_file() {
        choices.push("Original".into())
    }
    if let Ok(entries) = fs::read_dir(folder.join("versions")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if hex(&name, 16) && entry.path().join(suffix).is_file() {
                choices.push(name)
            }
        }
    }
    let path = if active == "Original" {
        folder.join(suffix)
    } else if hex(&active, 16) {
        folder.join("versions").join(&active).join(suffix)
    } else {
        return Err("Invalid build marker".into());
    };
    safe(&path)?;
    Ok((path, active, choices))
}
fn detect() -> V {
    let mut path = base().join("launch.json");
    if !path.exists() {
        path = PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join(r"app.skuza.vodka\launcher-config.json")
    }
    let config = fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<V>(s.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default();
    json!({"game":env::var("LARP_GAME_DIR").unwrap_or_else(|_|field(&config["paths"],"gameDir").into()),"vodka":env::var("VODKA_EXE").unwrap_or_else(|_|field(&config["paths"],"larpExe").into())})
}
fn launch(p: &V) -> Result<V> {
    let addr = field(p, "address");
    let nick = field(p, "player");
    let pin = field(p, "pin");
    if !endpoint(addr)
        || nick.is_empty()
        || nick.len() > 32
        || nick.starts_with(['-', '.'])
        || !nick.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err("Check address and player name (1–32 letters, digits, dot, dash or underscore).".into());
    }
    if !pin.is_empty() && !hex(pin, 64) {
        return Err("Expected 64 hexadecimal digits for the public key".into());
    }
    let game = Path::new(field(p, "game"));
    if !game.is_absolute() || !game.join("game_scarlett_master.exe").is_file() {
        return Err("Choose your game folder in Setup.".into());
    }
    let city = p["city"] == true;
    let (binary, version, _) = runtime(city)?;
    let mut c = cmd(PathBuf::from(env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe"));
    c.args(["/d", "/c", r"scripts\vodka-test.cmd", "-Server", addr, "-Name", nick])
        .env("VICEMP_PORTABLE", base())
        .env("LARP_GAME_DIR", game)
        .env_remove("VICEMP_CONSOLE");
    if binary.is_file() {
        c.env("VODKA_EXE", binary);
    } else if city || version != "Original" {
        return Err("Install or activate a runtime first".into());
    }
    if city {
        c.arg("-LarpCity");
    }
    if !pin.is_empty() {
        c.args(["-ServerKey", pin]);
    }
    if let mode @ ("series-s" | "series-x") = field(p, "console") {
        c.env("VICEMP_CONSOLE", mode);
    }
    if p["dry"] == true {
        return capture(c.arg("-DryRun")).map(V::String);
    }
    c.env("VICEMP_SESSION_PASSWORD", field(p, "password"));
    let mut slot = desktop::SESSION.lock().map_err(err)?;
    if slot.is_some() {
        return Err("A game session is already running".into());
    }
    let file = base().join("last-launch.log");
    safe(&file)?;
    let out = fs::File::create(file).map_err(err)?;
    let started = std::time::SystemTime::now();
    write(&base().join("session.json"), br#"{"interrupted":true}"#)?;
    let child = c.stdout(out.try_clone().map_err(err)?).stderr(out).spawn().map_err(err)?;
    *slot = Some((child, city, started));
    Ok(json!("Launch requested. Check Activity for startup output."))
}

fn host(p: &V) -> Result<V> {
    let mut slot = HOST.lock().map_err(err)?;
    if let Some(child) = slot.as_mut()
        && child.try_wait().map_err(err)?.is_some()
    {
        *slot = None
    }
    let action = field(p, "action");
    if action == "status" {
        return Ok(json!(slot.is_some()));
    }
    if action == "start" {
        if slot.is_some() {
            return Err("A host is already running".into());
        }
        let name = field(p, "name").trim();
        let port = p["port"].as_u64().unwrap_or(0);
        let capacity = p["capacity"].as_u64().unwrap_or(0);
        if name.is_empty()
            || name.len() > 64
            || name.chars().any(char::is_control)
            || !(1..=65535).contains(&port)
            || !(1..=1000).contains(&capacity)
        {
            return Err("Check name, UDP port and capacity".into());
        }
        let ip = if p["share"] == true { "0.0.0.0" } else { "127.0.0.1" };
        let folder = base().join(if testing() { "test-host" } else { "host" });
        for file in ["server.key", "launcher.toml", "bans.toml", "host.log", "console.log"] {
            safe(&folder.join(file))?
        }
        fs::create_dir_all(&folder).map_err(err)?;
        // The packaged resources run from the app folder; their stored data stays in the host
        // folder (`[resources] data` defaults to `data` beside the config).
        let resources = root().join("server").join("resources");
        let start: Vec<&str> = if resources.join("freeroam").join("resource.toml").is_file() { vec!["freeroam"] } else { vec![] };
        let config = toml::to_string(&json!({
            "server":{"name":name,"bind":format!("{ip}:{port}"),"max_players":capacity,"log_file":"host.log"},
            "resources":{"dir":resources.to_string_lossy(),"start":start},
        }))
        .map_err(err)?;
        write(&folder.join("launcher.toml"), config.as_bytes())?;
        let log = fs::File::create(folder.join("console.log")).map_err(err)?;
        let mut child = server()
            .args(["--config", "launcher.toml"])
            .current_dir(folder)
            .env("VICEMP_HOST_PASSWORD", field(p, "password"))
            .stdin(Stdio::piped())
            .stderr(log.try_clone().map_err(err)?)
            .stdout(log)
            .spawn()
            .map_err(err)?;
        std::thread::sleep(std::time::Duration::from_millis(450));
        if child.try_wait().map_err(err)?.is_some() {
            return Err("Server exited. Check the console log.".into());
        }
        *slot = Some(child);
        return Ok(json!(true));
    }
    let child = slot.as_mut().ok_or("No running server")?;
    let line = if action == "stop" { "quit" } else { field(p, "line") };
    if line.is_empty() || line.len() > 512 || line.chars().any(char::is_control) {
        return Err("Enter one server command".into());
    }
    writeln!(child.stdin.as_mut().ok_or("No server console")?, "{line}").map_err(err)?;
    if action == "stop" {
        child.wait().map_err(err)?;
        *slot = None;
    }
    Ok(json!(slot.is_some()))
}
fn log_tail(path: &Path) -> Result<V> {
    safe(path)?;
    let mut f = fs::File::open(path).map_err(err)?;
    let start = f.metadata().map_err(err)?.len().saturating_sub(32768);
    f.seek(SeekFrom::Start(start)).map_err(err)?;
    let mut buf = Vec::new();
    f.take(32768).read_to_end(&mut buf).map_err(err)?;
    Ok(json!(String::from_utf8_lossy(&buf)))
}
fn work(op: &str, p: V) -> Result<V> {
    let profile = base().join("browser.json");
    safe(&profile)?;
    let _operation = if matches!(op, "activate" | "install" | "cache" | "launch" | "settings") {
        Some(MUTATE.lock().map_err(err)?)
    } else {
        None
    };
    if matches!(op, "activate" | "install") || (op == "settings" && p.get("changes").is_some()) {
        desktop::idle()?
    }
    match op {
        "compare" => release::compare(p["city"] == true),
        "dismiss" => {
            desktop::idle()?;
            write(&base().join("session.json"), b"null")?;
            Ok(V::Null)
        }
        "news" | "update" | "rollback" => release::handle(op),
        "directory" => release::directory(field(&p, "url")),
        "settings" => settings::handle(&p),
        "check" if testing() => {
            let port = std::net::UdpSocket::bind("127.0.0.1:0").map_err(err)?.local_addr().map_err(err)?.port();
            let started = host(&json!({"action":"start","name":"ViceMP test","port":port,"capacity":8,"password":"test"}))?;
            let answer = work("query", json!({"address":format!("127.0.0.1:{port}")}));
            host(&json!({"action":"command","line":"status"}))?;
            host(&json!({"action":"stop"}))?;
            let info = answer?;
            if started != true || info["locked"] != true || info["capacity"] != 8 || info["protocol_match"] != true {
                return Err("Loopback host check failed".into());
            }
            let machine = desktop::machine()?;
            if machine["ram"].as_u64().unwrap_or_default() == 0 {
                return Err("RAM detection failed".into());
            }
            let mut report = String::from("Password-protected loopback server, status and shutdown passed.");
            // Only exercise dry runs when the packaging test has supplied inert fixtures.
            let fixture = base().join("test-fixture");
            if fixture.join("game_scarlett_master.exe").is_file() {
                for city in [false, true] {
                    let output = launch(&json!({"address":"127.0.0.1:7788","player":"Fixture","city":city,
                        "dry":true,"game":fixture,"console":"series-s","pin":"a".repeat(64)}))?;
                    let text = output.as_str().unwrap_or_default();
                    let expected = if city { base().join("larpcity") } else { base().into() };
                    if !text.contains("Dry run: nothing started")
                        || !text.contains("--console series-s")
                        || !text.contains(&format!("LARP_DATA_DIR={}", expected.join("data").display()))
                        || !text.contains(&format!("VICEMP_SERVER_KEY={}", "a".repeat(64)))
                    {
                        return Err(format!("Dry run mismatch: {text}"));
                    }
                }
                report.push_str(" Both portable dry runs passed.");
            }
            report.push_str(" Hardware detection passed.");
            Ok(json!(report))
        }
        "init" => {
            let mut value = desktop::read_profile(&profile)?;
            let recovered = profile.exists() && value.is_none();
            if recovered {
                let broken = base().join(format!(
                    "browser-{}.corrupt",
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
                ));
                safe(&broken)?;
                fs::rename(&profile, broken).map_err(err)?;
                value = desktop::read_profile(&base().join("browser.backup.json"))?;
                if let Some(v) = &value {
                    write(&profile, v.to_string().as_bytes())?
                }
            }
            let session = base().join("session.json");
            safe(&session)?;
            let previous = fs::read(session)
                .ok()
                .and_then(|b| serde_json::from_slice::<V>(&b).ok())
                .filter(|v| v["exit"].is_i64() || v["interrupted"] == true);
            Ok(
                json!({"profile":value,"recovered":recovered,"previous":previous,"detected":detect(),"portable":base(),"test":testing(),"version":env!("CARGO_PKG_VERSION")}),
            )
        }
        "machine" => desktop::machine(),
        "session" => desktop::status(),
        "presence" => desktop::presence(field(&p, "id")),
        "cache" => desktop::cache(&p),
        "links" => desktop::links(p["enable"] == true),
        "link" => {
            let path = base().join("pending-link");
            safe(&path)?;
            if !path.exists() {
                return Ok(V::Null);
            }
            let s = fs::read_to_string(&path).map_err(err)?;
            fs::remove_file(path).map_err(err)?;
            Ok(json!(endpoint(&s).then_some(s)))
        }
        "save" => {
            let _guard = SAVE.lock().map_err(err)?;
            let bytes = serde_json::to_vec_pretty(&p).map_err(err)?;
            if bytes.len() > 262144 || !desktop::valid_profile(&p) || p.get("password").is_some() {
                return Err("Invalid profile".into());
            }
            if let Some(old) = desktop::read_profile(&profile)? {
                write(&base().join("browser.backup.json"), old.to_string().as_bytes())?
            }
            write(&profile, &bytes)?;
            Ok(V::Null)
        }
        "detect" => Ok(detect()),
        "game" => {
            Ok(json!(rfd::FileDialog::new().set_title("Select the folder containing game_scarlett_master.exe").pick_folder()))
        }
        "import" => {
            let Some(file) = rfd::FileDialog::new().add_filter("Server list", &["txt"]).pick_file() else { return Ok(json!([])) };
            if file.metadata().map_err(err)?.len() > 32768 {
                return Err("List exceeds 32 KiB".into());
            }
            let text = fs::read_to_string(file).map_err(err)?;
            let list: Vec<_> = text.lines().map(str::trim).filter(|s| !s.is_empty() && !s.starts_with('#')).collect();
            if list.is_empty() || list.len() > 64 || !list.iter().all(|s| endpoint(s)) {
                return Err("Use up to 64 host:port entries".into());
            }
            Ok(json!(list))
        }
        "export" => {
            let list: Vec<String> = serde_json::from_value(p).map_err(err)?;
            if list.is_empty() || list.len() > 64 || !list.iter().all(|s| endpoint(s)) {
                return Err("Select valid favorites first".into());
            }
            let file = base().join(format!(
                "favorites-{}.txt",
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()
            ));
            write(&file, list.join("\r\n").as_bytes())?;
            Ok(json!(file))
        }
        "query" => {
            let addr = field(&p, "address");
            if !endpoint(addr) {
                return Err("Invalid address".into());
            }
            let text = capture(server().args(["--query-json", addr]))?;
            serde_json::from_str(&text).map_err(err)
        }
        "lan" => serde_json::from_str(&capture(server().arg("--discover-lan"))?).map_err(err),
        "host" => host(&p),
        "launch" => launch(&p),
        "log" => {
            let path = match field(&p, "kind") {
                "server" => base().join(r"host\console.log"),
                "client" => desktop::client_log(p["city"] == true)?,
                _ => base().join("last-launch.log"),
            };
            log_tail(&path)
        }
        "runtime" => {
            let city = p["city"] == true;
            let (path, active, choices) = runtime(city)?;
            let detected = detect();
            let available = path.is_file() || (!city && active == "Original" && Path::new(field(&detected, "vodka")).is_file());
            Ok(
                json!({"active":active,"choices":choices,"available":available,"game":Path::new(field(&p,"game")).join("game_scarlett_master.exe").is_file(),"server":root().join("target/release/vicemp-server.exe").is_file(),"client":root().join("target/release/vicemp.dll").is_file(),"hook":root().join("target/vise/bundle/vise/vise_core.dll").is_file() && root().join("target/release/vicemp_vise.dll").is_file()}),
            )
        }
        "hardware" | "activate" | "install" | "tracker" => {
            let mut c =
                cmd(PathBuf::from(env::var_os("SystemRoot").unwrap()).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
            c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", r"scripts\launcher-runtime.ps1", op])
                .env("VMP_KIND", if p["city"] == true { "LarpCity" } else { "Vodka" })
                .env("VMP_HASH", field(&p, "hash"))
                .env("VMP_VERSION", field(&p, "version"));
            if op == "install" {
                let Some(path) = rfd::FileDialog::new().add_filter("Trusted runtime ZIP", &["zip"]).pick_file() else {
                    return Ok(V::Null);
                };
                c.env("VMP_PATH", path);
            }
            capture(&mut c).map(V::String)
        }
        _ => Err("Unknown operation".into()),
    }
}
fn testing() -> bool {
    env::args().nth(1).as_deref() == Some("--self-test")
}
#[tauri::command]
async fn request(op: String, p: V) -> Result<V> {
    tauri::async_runtime::spawn_blocking(move || work(&op, p)).await.map_err(err)?
}
#[tauri::command]
fn test_done(app: tauri::AppHandle, report: String) {
    if testing() {
        let ok = report.starts_with("PASS");
        let written = write(&base().join("self-test.log"), report.as_bytes()).is_ok();
        app.exit(if ok && written { 0 } else { 1 })
    }
}
fn run() -> Result<()> {
    let result = prepare();
    if let Some(a) = desktop::link()
        && (result.is_ok() || matches!(&result,Err(e) if e=="ViceMP is already running"))
    {
        write(&base().join("pending-link"), a.as_bytes())?;
        if result.is_err() {
            return Ok(());
        }
    }
    let _lock = result?;
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![request, test_done, window_action])
        .setup(|app| {
            let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("ViceMP")
                .decorations(false)
                .inner_size(1240., 810.)
                .min_inner_size(960., 650.)
                .data_directory(base().join("webview"))
                .visible(!testing())
                .on_navigation(|url| {
                    url.scheme() == "http" && url.host_str() == Some("tauri.localhost") || url.scheme() == "tauri"
                })
                .build()?;
            if !testing() {
                tauri::tray::TrayIconBuilder::new()
                    .tooltip("ViceMP")
                    .icon(app.default_window_icon().ok_or("Missing icon")?.clone())
                    .on_tray_icon_event(move |_, event| {
                        if let tauri::tray::TrayIconEvent::Click { .. } = event {
                            let _ = window_action(win.clone(), "show".into());
                        }
                    })
                    .build(app)?;
            }
            if testing() {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(30));
                    handle.exit(2);
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .map_err(err)?;
    app.run(|_, event| {
        if let tauri::RunEvent::Exit = event {
            let _ = host(&json!({"action":"stop"}));
        }
    });
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        if !testing() {
            rfd::MessageDialog::new().set_title("ViceMP").set_description(&e).show();
        }
        std::process::exit(1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses() {
        for addr in ["localhost:1", "server.example:7788", "[::1]:65535"] {
            assert!(endpoint(addr))
        }
        for addr in ["-x:2", "x:0", "x:65536", "host:1&dir", "x:1%", "[invalid]:7788", "x:1\n", "x:1|dir", "x:1+3"] {
            assert!(!endpoint(addr))
        }
    }
    #[test]
    fn keys() {
        assert!(hex(&"a".repeat(64), 64));
        assert!(!hex(&"z".repeat(64), 64))
    }
}

use super::*;
use std::time::SystemTime;
use windows::Win32::{
    Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
    System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
};
use windows_registry::CURRENT_USER;
static IPC: Mutex<Option<fs::File>> = Mutex::new(None);
pub static SESSION: Mutex<Option<(Child, bool, SystemTime)>> = Mutex::new(None);
pub fn idle() -> Result<()> {
    if SESSION.lock().map_err(err)?.is_some() {
        return Err("Close the game first".into());
    }
    Ok(())
}
pub fn machine() -> Result<V> {
    let mut mem = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let mut gpus = vec![];
    // DXGI owns adapter lifetimes. Both output structures have fixed size.
    unsafe {
        GlobalMemoryStatusEx(&mut mem).map_err(err)?;
        let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(err)?;
        for i in 0..64 {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let desc = adapter.GetDesc1().map_err(err)?;
            if desc.Flags & 2 != 0 {
                continue;
            }
            let name = String::from_utf16_lossy(&desc.Description);
            gpus.push(json!({"name":name.trim_end_matches('\0'),"mb":desc.DedicatedVideoMemory/1048576}));
        }
    }
    Ok(json!({"ram":mem.ullTotalPhys/1048576,"gpus":gpus}))
}
pub fn status() -> Result<V> {
    let mut slot = SESSION.lock().map_err(err)?;
    let Some((child, city, time)) = slot.as_mut() else { return Ok(V::Null) };
    if let Some(exit) = child.try_wait().map_err(err)? {
        *slot = None;
        *IPC.lock().map_err(err)? = None;
        let result = json!({"exit":exit.code().unwrap_or(-1)});
        write(&base().join("session.json"), result.to_string().as_bytes())?;
        return Ok(result);
    }
    let path = client_log(*city)?;
    safe(&path)?;
    let mut line = String::new();
    if fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|t| t >= *time)
        && let Ok(V::String(log)) = log_tail(&path)
    {
        line = log
            .lines()
            .rev()
            .find(|s| s.contains("session: ") && s.contains("; rtt "))
            .unwrap_or_default()
            .chars()
            .take(180)
            .collect();
    }
    Ok(json!({"running":true,"line":line,"elapsed":time.elapsed().unwrap_or_default().as_secs()}))
}
pub fn client_log(city: bool) -> Result<PathBuf> {
    let dir = if city { runtime(true)?.0.parent().unwrap().parent().unwrap().to_owned() } else { base().into() };
    Ok(dir.join(r"mods\shvi\plugins\vicemp.log"))
}
pub fn presence(id: &str) -> Result<V> {
    let mut ipc = IPC.lock().map_err(err)?;
    *ipc = None;
    if id.is_empty() {
        return Ok(V::Null);
    }
    if !(17..=20).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Invalid Discord application ID".into());
    }
    let mut pipe = (0..10)
        .find_map(|i| fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{i}")).ok())
        .ok_or("Discord desktop IPC unavailable")?;
    for (op, data) in [
        (0u32, json!({"v":1,"client_id":id})),
        (
            1,
            json!({"cmd":"SET_ACTIVITY","args":{"pid":std::process::id(),"activity":{"details":"Playing ViceMP"}},"nonce":"vicemp"}),
        ),
    ] {
        let bytes = data.to_string();
        let packet = [&op.to_le_bytes()[..], &(bytes.len() as u32).to_le_bytes(), bytes.as_bytes()].concat();
        pipe.write_all(&packet).map_err(err)?;
    }
    *ipc = Some(pipe);
    Ok(V::Null)
}
pub fn links(enable: bool) -> Result<V> {
    let key = r"Software\Classes\vicemp";
    let command = r"shell\open\command";
    let target = format!(r#""{}" "%1""#, env::current_exe().map_err(err)?.display());
    if let Ok(existing) = CURRENT_USER.open(key) {
        if existing.open(command).and_then(|k| k.get_string("")).ok().as_deref() != Some(&target) {
            return Err("Another application owns vicemp://".into());
        }
        if !enable {
            CURRENT_USER.remove_tree(key).map_err(err)?
        }
    } else if enable {
        let k = CURRENT_USER.create(key).map_err(err)?;
        k.set_string("", "URL:ViceMP").map_err(err)?;
        k.set_string("URL Protocol", "").map_err(err)?;
        k.create(command).and_then(|k| k.set_string("", target)).map_err(err)?;
    }
    Ok(json!(enable))
}
pub fn link() -> Option<String> {
    let arg = env::args().nth(1)?;
    let address = arg.strip_prefix("vicemp://connect/")?.trim_end_matches('/');
    endpoint(address).then(|| address.into())
}
fn size(dir: &Path, depth: u8) -> Result<u64> {
    safe(dir)?;
    if depth > 64 {
        return Err("Cache nesting limit".into());
    }
    let mut sum = 0;
    if dir.exists() {
        for item in fs::read_dir(dir).map_err(err)? {
            let path = item.map_err(err)?.path();
            safe(&path)?;
            let m = fs::metadata(&path).map_err(err)?;
            sum += if m.is_dir() { size(&path, depth + 1)? } else { m.len() };
        }
    }
    Ok(sum)
}
pub fn cache(p: &V) -> Result<V> {
    let _guard = SAVE.lock().map_err(err)?;
    let dir = if p["city"] == true { base().join("larpcity") } else { base().into() };
    let live = dir.join("cache");
    let old = dir.join("cache.previous");
    let (a, b) = (size(&live, 0)?, size(&old, 0)?);
    let (src, dst) = match field(p, "action") {
        "archive" => (&live, &old),
        "restore" => (&old, &live),
        "delete" => {
            idle()?;
            fs::remove_dir_all(old).map_err(err)?;
            return Ok(V::Null);
        }
        _ => return Ok(json!({"active":a,"backup":b,"live":live.exists(),"old":old.exists()})),
    };
    idle()?;
    if dst.exists() {
        return Err("Destination already exists".into());
    }
    fs::rename(src, dst).map_err(err)?;
    Ok(V::Null)
}
pub fn valid_profile(v: &V) -> bool {
    v.is_object()
        && ["game", "player", "lang", "console", "build", "accent", "directory", "discordId"]
            .iter()
            .all(|k| v.get(*k).is_none() || v[*k].is_string())
        && (v["avatar"].is_null() || v["avatar"].is_string())
        && (v.get("city").is_none() || v["city"].is_boolean())
        && ["servers", "history", "profiles"].iter().all(|k| {
            v[*k].is_null()
                || v[*k].as_array().is_some_and(|a| {
                    a.iter().all(|s| {
                        if *k == "profiles" {
                            s["name"].is_string()
                                && s["player"].is_string()
                                && s["console"].is_string()
                                && s["graphics"].as_object().is_some_and(|o| o.values().all(V::is_string))
                                && s["city"].is_boolean()
                        } else {
                            s["Address"].is_string()
                                && ["Date", "Runtime", "Pin", "description", "tags", "country"]
                                    .iter()
                                    .all(|key| s[*key].is_null() || s[*key].is_string())
                        }
                    })
                })
        })
}
pub fn read_profile(path: &Path) -> Result<Option<V>> {
    safe(path)?;
    if !path.exists() {
        return Ok(None);
    }
    if fs::metadata(path).map_err(err)?.len() > 262144 {
        return Ok(None);
    }
    Ok(serde_json::from_slice::<V>(&fs::read(path).map_err(err)?).ok().filter(valid_profile))
}
#[tauri::command]
pub fn window_action(window: tauri::WebviewWindow, action: String) -> Result<()> {
    match action.as_str() {
        "drag" => window.start_dragging(),
        "min" => window.minimize(),
        "max" => {
            if window.is_maximized().map_err(err)? {
                window.unmaximize()
            } else {
                window.maximize()
            }
        }
        "hide" => window.hide(),
        "show" => window.show().and_then(|_| window.unminimize()).and_then(|_| window.set_focus()),
        "close" => window.close(),
        _ => return Err("Invalid window action".into()),
    }
    .map_err(err)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_cache_roundtrip() {
        let root = env::temp_dir().join(format!("vicemp-cache-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        BASE.set(root.clone()).unwrap();
        let active = root.join("cache");
        fs::create_dir(&active).unwrap();
        fs::write(active.join("test"), b"test").unwrap();
        assert_eq!(cache(&json!({})).unwrap()["active"], 4);
        cache(&json!({"action":"archive"})).unwrap();
        assert_eq!(cache(&json!({})).unwrap()["backup"], 4);
        assert_eq!(cache(&json!({"city":true})).unwrap()["backup"], 0);
        cache(&json!({"action":"restore"})).unwrap();
        assert_eq!(fs::read(active.join("test")).unwrap(), b"test");
        fs::remove_dir_all(root).unwrap()
    }
    #[test]
    fn recovery() {
        assert!(!valid_profile(&json!({"servers":[null]})));
        assert!(!valid_profile(&json!({"player":{}})));
        assert!(valid_profile(&json!({"player":"abc","servers":[{"Address":"localhost:1"}]})));
    }
}

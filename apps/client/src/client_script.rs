//! The client scripting worker. Disk reads and Luau calls stay on this thread.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::mpsc::Receiver;

use vicemp_scripting::client::{ClientScript, MAX_SOURCE_BYTES, Snapshot};

const FILE: &str = "client.lua";

pub(crate) fn run(portable: Option<&Path>, isolated: &Path, samples: Receiver<Snapshot>, log: &dyn Fn(&str)) {
    let result = run_samples(portable, isolated, samples, log);
    if let Err(why) = result {
        let line: String = why.chars().filter(|c| !c.is_control()).take(300).collect();
        log(&format!("client script stopped: {line}"));
    }
}

fn run_samples(portable: Option<&Path>, isolated: &Path, samples: Receiver<Snapshot>, log: &dyn Fn(&str)) -> Result<(), String> {
    let Ok(first) = samples.recv() else { return Ok(()) };
    let source = read_source(portable.ok_or("VICEMP_PORTABLE is not set")?, isolated)?;
    let script = ClientScript::load(&source).map_err(|e| e.to_string())?;
    log("client script: loaded portable client.lua");
    for line in script.take_log() {
        log(&format!("client script: {line}"));
    }
    for sample in std::iter::once(first).chain(samples) {
        script.sample(sample).map_err(|e| e.to_string())?;
        for line in script.take_log() {
            log(&format!("client script: {line}"));
        }
    }
    Ok(())
}

fn read_source(portable: &Path, isolated: &Path) -> Result<String, String> {
    let read_error = |e: std::io::Error| format!("{FILE}: {e}");
    require_local_disk(portable)?;
    let portable = portable.canonicalize().map_err(read_error)?;
    let isolated = isolated.canonicalize().map_err(read_error)?;
    if !isolated.starts_with(&portable) || isolated != portable.join("data").canonicalize().map_err(read_error)? {
        return Err("the isolated data folder is outside this portable setup".into());
    }
    let path = portable.join(FILE).canonicalize().map_err(read_error)?;
    require_local_disk(&path)?;
    if !path.starts_with(&portable) || !path.metadata().map_err(read_error)?.is_file() {
        return Err("client.lua must be a regular file inside the portable folder".into());
    }
    let file = File::open(path).map_err(read_error)?;
    let mut bytes = Vec::new();
    file.take((MAX_SOURCE_BYTES + 1) as u64).read_to_end(&mut bytes).map_err(read_error)?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err("client.lua exceeds 64 KiB".into());
    }
    String::from_utf8(bytes).map_err(|_| "client.lua must be UTF-8".into())
}

#[cfg(windows)]
fn require_local_disk(path: &Path) -> Result<(), String> {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};

    if let Some(Component::Prefix(prefix)) = path.components().next() {
        if let Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) = prefix.kind() {
            let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
            // SAFETY: root is a NUL-terminated drive root, kept alive for the call.
            if matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, DRIVE_FIXED | DRIVE_REMOVABLE) {
                return Ok(());
            }
        }
    }
    Err("client scripts must be on a local disk".into())
}

// The game plugin uses this worker on Windows. The portable loader is also exercised by tests on Linux.
#[cfg(not(windows))]
fn require_local_disk(path: &Path) -> Result<(), String> {
    if path.is_absolute() { Ok(()) } else { Err("client scripts require an absolute portable path".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, fs, sync::mpsc};

    #[test]
    fn worker_reads_only_the_portable_source_and_stops_on_a_callback_error() {
        let portable = std::env::temp_dir().join(format!("vicemp-client-script-{}", std::process::id()));
        fs::create_dir(&portable).unwrap();
        let data = portable.join("data");
        fs::create_dir(&data).unwrap();
        let file = portable.join(FILE);
        fs::write(
            &file,
            r#"return function(view)
                if view.playerCount == 2 then print("joined") else error("bad sample") end
            end"#,
        )
        .unwrap();

        assert!(read_source(&portable, portable.parent().unwrap()).is_err());
        let lines = RefCell::new(Vec::new());
        let (sender, receiver) = mpsc::sync_channel(2);
        let sample = Snapshot { player_id: 1, player_count: 2, rtt_ms: None, world_minutes: None };
        sender.send(sample).unwrap();
        sender.send(Snapshot { player_count: 3, ..sample }).unwrap();
        drop(sender);
        run(Some(&portable), &data, receiver, &|line| lines.borrow_mut().push(line.to_owned()));

        fs::remove_file(file).unwrap();
        fs::remove_dir(data).unwrap();
        fs::remove_dir(portable).unwrap();
        let lines = lines.into_inner();
        assert_eq!(&lines[..2], ["client script: loaded portable client.lua", "client script: joined"]);
        assert_eq!(lines.len(), 3);
        assert!(lines[2].starts_with("client script stopped:") && lines[2].contains("bad sample"), "{lines:?}");
    }
}

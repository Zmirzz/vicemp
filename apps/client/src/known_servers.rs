//! Server keys the client remembers: trust on first use, as SSH does with host keys.
//!
//! The first join to a server takes whatever key it proves it holds and writes it to
//! `known_servers.txt` in ViceMP's own portable folder; every later join to that server must show
//! the same key, or the client refuses it. A key the player pinned (`VICEMP_SERVER_KEY`,
//! `vodka-test.cmd -ServerKey`) is checked instead and is not written. The file is never written
//! anywhere but the portable folder (AGENTS.md rule 10), and an entry is never replaced: a server
//! with a new key is refused until the player deletes its line.
//!
//! Format: one `server key` pair per line, the server as the player typed it (lowercase) and the
//! key as 64 hex digits; `#` starts a comment.

use std::path::{Path, PathBuf};

use vicemp_secure::{key_hex, parse_key_hex};

pub const FILE_NAME: &str = "known_servers.txt";

/// The file's place: `<portable>\known_servers.txt`, only when the portable folder is known
/// (`VICEMP_PORTABLE`, which `vodka-test.cmd` sets) and holds this run's isolated data folder, so
/// the file can only ever land in ViceMP's own folder.
pub fn path(portable: Option<&Path>, isolated_data: &Path) -> Result<PathBuf, String> {
    let portable = portable.filter(|p| !p.as_os_str().is_empty()).ok_or("VICEMP_PORTABLE is not set")?;
    if !isolated_data.starts_with(portable) {
        return Err(format!("the test data folder {} is not inside {}", isolated_data.display(), portable.display()));
    }
    Ok(portable.join(FILE_NAME))
}

fn normalise(server: &str) -> String {
    server.trim().to_ascii_lowercase()
}

/// The key remembered for `server`, if any.
pub fn lookup(text: &str, server: &str) -> Option<[u8; 32]> {
    let server = normalise(server);
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).find_map(|l| {
        let (name, key) = l.split_once(char::is_whitespace)?;
        (name == server).then(|| parse_key_hex(key)).flatten()
    })
}

/// What [`remember`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Remembered {
    Added,
    AlreadyKnown,
}

/// Adds `server`'s key to `text`. A different key already there is an error: it is never replaced.
pub fn add(text: &str, server: &str, key: &[u8; 32]) -> Result<Option<String>, String> {
    match lookup(text, server) {
        Some(k) if k == *key => Ok(None),
        Some(k) => Err(format!("{} is remembered with key {}, not {}", normalise(server), key_hex(&k), key_hex(key))),
        None => {
            let mut out = if text.is_empty() {
                "# Servers this ViceMP client joined, and the key each proved it holds.\n# Delete a line to trust that server's key again.\n".to_string()
            } else {
                text.to_string()
            };
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&format!("{} {}\n", normalise(server), key_hex(key)));
            Ok(Some(out))
        }
    }
}

/// Reads the remembered key for `server` from `file` (none if the file does not exist yet).
pub fn read(file: &Path, server: &str) -> Result<Option<[u8; 32]>, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(lookup(&text, server)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// Remembers `server`'s key in `file`, written through a temporary file beside it.
pub fn remember(file: &Path, server: &str, key: &[u8; 32]) -> Result<Remembered, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let Some(new) = add(&text, server, key)? else { return Ok(Remembered::AlreadyKnown) };
    let tmp = file.with_extension("txt.tmp");
    std::fs::write(&tmp, new).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, file).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(Remembered::Added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_lookup_and_never_replace() {
        let a = [1u8; 32];
        let b = [2u8; 32];
        let t = add("", "Example.org:7788", &a).unwrap().unwrap();
        assert!(t.starts_with('#'));
        assert_eq!(lookup(&t, "example.org:7788"), Some(a));
        assert_eq!(lookup(&t, " EXAMPLE.ORG:7788 "), Some(a));
        assert_eq!(lookup(&t, "other:7788"), None);
        assert_eq!(add(&t, "example.org:7788", &a).unwrap(), None, "already known");
        assert!(add(&t, "example.org:7788", &b).unwrap_err().contains(&key_hex(&a)));
        let t2 = add(&t, "127.0.0.1:7788", &b).unwrap().unwrap();
        assert_eq!(lookup(&t2, "127.0.0.1:7788"), Some(b));
        assert_eq!(lookup(&t2, "example.org:7788"), Some(a));
        assert_eq!(lookup("# x\nbroken line\nexample.org:7788 nothex\n", "example.org:7788"), None);
    }

    #[test]
    fn only_inside_the_portable_folder() {
        let portable = Path::new("C:/ViceMP/portable");
        assert_eq!(path(Some(portable), &portable.join("data")).unwrap(), portable.join(FILE_NAME));
        assert!(path(None, &portable.join("data")).is_err());
        assert!(path(Some(Path::new("")), &portable.join("data")).is_err());
        assert!(path(Some(portable), Path::new("C:/Users/x/AppData/Local/larp/data")).is_err());
    }

    #[test]
    fn remember_writes_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("vicemp-known-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(FILE_NAME);
        let _ = std::fs::remove_file(&file);
        assert_eq!(read(&file, "s:1").unwrap(), None);
        assert_eq!(remember(&file, "s:1", &[3; 32]).unwrap(), Remembered::Added);
        assert_eq!(remember(&file, "s:1", &[3; 32]).unwrap(), Remembered::AlreadyKnown);
        assert!(remember(&file, "s:1", &[4; 32]).is_err());
        assert_eq!(read(&file, "s:1").unwrap(), Some([3; 32]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

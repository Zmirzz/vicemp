//! Runner metadata in settings.json comes from the pinned sources in UPSTREAM.md.
//! Only known key/value pairs are writable. No user-supplied paths or raw INI writes.
use super::{Result, SAVE, V, base, err, fs, json, safe, write};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn path(root: &Path, city: bool) -> PathBuf {
    let dir = if city { root.join("larpcity") } else { root.to_owned() };
    dir.join(r"data\7952987A\settings.ini")
}

fn read(file: &Path) -> Result<String> {
    safe(file)?;
    match fs::metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(err(e)),
        Ok(m) if m.len() > 1024 * 1024 => Err("settings.ini exceeds 1 MiB".into()),
        Ok(_) => fs::read_to_string(file).map_err(err),
    }
}

fn catalog(city: bool) -> V {
    let mut defs: V = serde_json::from_str(include_str!("settings.json")).expect("packaged settings catalog");
    defs[if city { "city" } else { "vodka" }].take()
}

// Return the exact byte range to replace, leaving spacing, comments and line endings intact.
fn entry(line: &str) -> Option<(&str, std::ops::Range<usize>)> {
    let (key, tail) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() || key.starts_with([';', '#', '[']) {
        return None;
    }
    let value = tail.trim_start_matches([' ', '\t']);
    let start = line.len() - value.len();
    let end = value.split([';', '#']).next()?.trim_end().len();
    Some((key, start..start + end))
}

fn edit(text: &str, defs: &V, changes: &V) -> Result<(String, V)> {
    let changes = changes.as_object().ok_or("Expected settings changes")?;
    for (key, value) in changes {
        let options = defs[key]["values"].as_array().ok_or_else(|| format!("Unknown setting: {key}"))?;
        if value != "default" && !options.contains(value) {
            return Err(format!("Invalid value for {key}"));
        }
    }
    let aliases: BTreeMap<_, _> =
        defs.as_object().unwrap().iter().filter_map(|(k, d)| Some((d["alias"].as_str()?, k.as_str()))).collect();
    let bom = if text.starts_with('\u{feff}') { "\u{feff}" } else { "" };
    let newline = if text.is_empty() || text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut values = json!({});
    let mut lines = Vec::new();
    for line in text[bom.len()..].split_inclusive('\n') {
        let mut out = line.to_owned();
        if let Some((key, range)) = entry(line) {
            let name = aliases.get(key).copied().unwrap_or(key);
            if !defs[name].is_null() {
                let current = line[range.clone()].trim_matches('"');
                let val = changes.get(name).and_then(V::as_str).unwrap_or(current);
                values[name] = json!(val);
                if changes.contains_key(name) {
                    out.replace_range(range, val);
                }
            }
        }
        lines.push(out);
    }
    for group in ["picture", "untested"] {
        let mut added = String::new();
        for (key, value) in changes {
            if values[key].is_null() && defs[key]["group"] == group && value != "default" {
                added.push_str(&format!("{key} = {}{newline}", value.as_str().unwrap()));
                values[key] = value.clone();
            }
        }
        if added.is_empty() {
            continue;
        }
        let header = format!("[{group}]");
        let index = if let Some(i) = lines.iter().position(|l| l.trim().eq_ignore_ascii_case(&header)) {
            i + 1
        } else {
            added.insert_str(0, &format!("{header}{newline}"));
            lines.len()
        };
        if index > 0 && !lines[index - 1].ends_with('\n') {
            added.insert_str(0, newline)
        }
        lines.insert(index, added);
    }
    Ok((format!("{bom}{}", lines.concat()), values))
}

fn update(root: &Path, request: &V) -> Result<V> {
    let city = request["city"].as_bool().ok_or("Select a runtime")?;
    let file = path(root, city);
    let source = read(&file)?;
    let defs = catalog(city);
    if request.get("changes").is_some() && request["original"].as_str() != Some(source.as_str()) {
        return Err("The runner changed settings.ini. Reload before saving.".into());
    }
    let empty = json!({});
    let (text, values) = edit(&source, &defs, request.get("changes").unwrap_or(&empty))?;
    if text != source {
        if text.len() > 1024 * 1024 {
            return Err("Settings exceed 1 MiB".into());
        }
        fs::create_dir_all(file.parent().unwrap()).map_err(err)?;
        if file.exists() {
            write(&file.with_extension("ini.bak"), source.as_bytes())?
        }
        if read(&file)? != source {
            return Err("Settings changed during save. Reload first.".into());
        }
        write(&file, text.as_bytes())?;
    }
    Ok(json!({"original":text,"values":values,"exists":file.exists(),"path":file}))
}

pub fn handle(request: &V) -> Result<V> {
    let _guard = SAVE.lock().map_err(err)?;
    update(base(), request)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_file_and_rejects_bad_values() {
        let src = "\u{feff}; keep\r\n[picture]\r\n  reflex = off  # note\r\nextra = \"x#y\"\r\nreflex=off\r\n[layer]\r\nfoo=bar";
        let defs = catalog(false);
        let (output, v) = edit(src, &defs, &json!({"reflex":"on","frame_rate":"60"})).unwrap();
        assert_eq!(output, src.replace("off", "on").replace("[picture]\r\n", "[picture]\r\nframe_rate = 60\r\n"));
        assert_eq!(v["reflex"], "on");
        assert!(edit(src, &defs, &json!({"reflex":"on\nfoo=bar"})).is_err());
        assert!(edit(src, &defs, &json!({"cache_dir":"default"})).is_err());
        assert!(edit(src, &defs, &json!({"frame_generator":"mvfg"})).is_err());
        assert!(edit(src, &catalog(true), &json!({"frame_generator":"mvfg"})).is_ok());
    }
    #[test]
    fn portable_profiles_and_conflicts() {
        let tmp = std::env::temp_dir().join(format!(
            "vicemp-settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir(&tmp).unwrap();
        for city in [false, true] {
            let read = update(&tmp, &json!({"city":city})).unwrap();
            assert_eq!(read["exists"], false);
            let change = json!({"city":city,"original":"","changes":{"reflex":"on"}});
            let saved = update(&tmp, &change).unwrap();
            assert!(update(&tmp, &change).is_err());
            let reset = update(&tmp, &json!({"city":city,"original":saved["original"],"changes":{"reflex":"default"}})).unwrap();
            assert_eq!(reset["values"]["reflex"], "default");
            assert_eq!(fs::read_to_string(path(&tmp, city).with_extension("ini.bak")).unwrap(), saved["original"]);
        }
        fs::remove_dir_all(tmp).unwrap();
    }
}

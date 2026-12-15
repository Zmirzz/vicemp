use super::*;
use semver::Version;
use sha2::{Digest, Sha256};
const FEED: &str = "https://api.github.com/repos/Zmirzz/vicemp/releases/latest";
fn fetch(url: &str, limit: usize) -> Result<Vec<u8>> {
    if !url.starts_with("https://") || url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return Err("Use an HTTPS URL".into());
    }
    let mut c = cmd(PathBuf::from(env::var_os("SystemRoot").unwrap()).join(r"System32\curl.exe"));
    let mut child = c
        .args([
            "-q",
            "--globoff",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--location",
            "--max-redirs",
            "3",
            "--fail",
            "--silent",
            "--show-error",
            "--max-time",
            "60",
            "--max-filesize",
            &limit.to_string(),
            "--url",
            url,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(err)?;
    let mut bytes = Vec::new();
    child.stdout.take().unwrap().take(limit as u64 + 1).read_to_end(&mut bytes).map_err(err)?;
    let out = child.wait_with_output().map_err(err)?;
    if !out.status.success() || bytes.len() > limit {
        return Err(format!("Download failed: {}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(bytes)
}
pub fn directory(url: &str) -> Result<V> {
    let feed: V = serde_json::from_slice(&fetch(url, 524288)?).map_err(err)?;
    parse_directory(&feed)
}
fn parse_directory(feed: &V) -> Result<V> {
    let mut rows = Vec::new();
    for s in feed["servers"].as_array().ok_or("Expected a servers array")?.iter().take(64) {
        let addr = field(s, "address");
        if !endpoint(addr) {
            return Err("Invalid directory endpoint".into());
        }
        let text = |k, n| field(s, k).chars().filter(|c| !c.is_control()).take(n).collect::<String>();
        let tags = s["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(V::as_str)
            .take(6)
            .map(|t| t.chars().take(22).collect::<String>())
            .collect::<Vec<_>>()
            .join(" · ");
        rows.push(json!({"Address":addr,"description":text("description",300),"country":text("country",2),"title":text("name",64),"tags":tags}));
    }
    Ok(json!(rows))
}
pub fn compare(city: bool) -> Result<V> {
    let repo = if city { "larpcity/larp" } else { "skuza-oss/vodka" };
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let feed: V = serde_json::from_slice(&fetch(&url, 1048576)?).map_err(err)?;
    let (_, active, installed) = runtime(city)?;
    let mut packages = Vec::new();
    for asset in feed["assets"].as_array().ok_or("Missing release assets")?.iter().take(100) {
        let name = field(asset, "name");
        if !name.to_lowercase().ends_with(".zip") {
            continue;
        }
        let hash = field(asset, "digest").strip_prefix("sha256:").filter(|h| hex(h, 64)).unwrap_or_default();
        let state = if hash.is_empty() {
            "unknown"
        } else if hash.starts_with(&active) {
            "active"
        } else if installed.iter().any(|id| hash.starts_with(id)) {
            "installed"
        } else {
            "different"
        };
        packages.push(json!({"name":name,"hash":hash,"state":state}))
    }
    Ok(json!({"tag":field(&feed,"tag_name"),"packages":packages,"city":city,"active":active}))
}
fn release() -> Result<V> {
    let feed: V = serde_json::from_slice(&fetch(FEED, 1048576)?).map_err(err)?;
    let v = Version::parse(field(&feed, "tag_name").trim_start_matches('v')).map_err(err)?;
    let asset = feed["assets"].as_array().ok_or("Missing release assets")?.iter().find(|a| a["name"] == "ViceMP.exe");
    let newer = v > Version::parse(env!("CARGO_PKG_VERSION")).unwrap() && v.pre.is_empty();
    Ok(
        json!({"newer":newer,"version":v.to_string(),"notes":field(&feed,"body").chars().take(6000).collect::<String>(),"digest":asset.and_then(|a|a["digest"].as_str()),"url":asset.and_then(|a|a["browser_download_url"].as_str())}),
    )
}
static UPDATE: Mutex<bool> = Mutex::new(false);
fn powershell() -> Command {
    let mut c = cmd(PathBuf::from(env::var_os("SystemRoot").unwrap()).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    c.args(["-NoProfile", "-NonInteractive", "-Command"]);
    c
}
const VERIFY: &str = r#"
$ErrorActionPreference='Stop'
function CheckFile($path){
 $sig=Get-AuthenticodeSignature -LiteralPath $path
 if($sig.Status -ne 'Valid' -or $sig.SignatureType -ne 'Authenticode' -or (Get-Item -LiteralPath $path).VersionInfo.ProductName -ne 'ViceMP'){throw 'Signed ViceMP build required'}
 $sig.SignerCertificate.GetCertHashString()
}
$current=CheckFile $env:VMP_EXE
if($env:VMP_NEXT){
 if((CheckFile $env:VMP_NEXT) -ne $current){throw 'Publisher mismatch'}
 if($env:VMP_VERSION -and (Get-Item -LiteralPath $env:VMP_NEXT).VersionInfo.ProductVersion -ne $env:VMP_VERSION){throw 'Version mismatch'}
 if((Get-FileHash -LiteralPath $env:VMP_NEXT).Hash -ne $env:VMP_DIGEST){throw 'Checksum mismatch'}
}
"#;
pub fn handle(op: &str) -> Result<V> {
    let exe = env::current_exe().map_err(err)?;
    let backup = base().join("ViceMP.previous.exe");
    safe(&backup)?;
    let mut check = powershell();
    check.env("VMP_EXE", &exe).env_remove("VMP_NEXT").arg(VERIFY);
    if op == "news" {
        let mut r = release().unwrap_or_else(
            |e| json!({"version":env!("CARGO_PKG_VERSION"),"notes":format!("Release feed unavailable: {e}"),"offline":true}),
        );
        r["signed"] = json!(capture(&mut check).is_ok());
        r["backup"] = json!(backup.exists());
        return Ok(r);
    }
    let mut pending = UPDATE.lock().map_err(err)?;
    if *pending {
        return Err("Update already queued".into());
    }
    desktop::idle()?;
    capture(&mut check)?;
    let (bytes, version) = if op == "rollback" {
        (fs::read(&backup).map_err(err)?, String::new())
    } else {
        let info = release()?;
        let version = field(&info, "version");
        let url = field(&info, "url");
        if info["newer"] != true || url != format!("https://github.com/Zmirzz/vicemp/releases/download/v{version}/ViceMP.exe") {
            return Err("No matching launcher release".into());
        }
        let digest = field(&info, "digest").strip_prefix("sha256:").filter(|h| hex(h, 64)).ok_or("Release checksum missing")?;
        let bytes = fetch(url, 128 * 1024 * 1024)?;
        if format!("{:x}", Sha256::digest(&bytes)) != digest {
            return Err("Bad release checksum".into());
        }
        (bytes, version.to_owned())
    };
    let next = base().join("ViceMP.next.exe");
    write(&next, &bytes)?;
    let mut c = powershell();
    c.env("VMP_EXE", &exe)
        .env("VMP_NEXT", &next)
        .env("VMP_VERSION", version)
        .env("VMP_DIGEST", format!("{:x}", Sha256::digest(&bytes)))
        .env("VMP_BACKUP", backup)
        .env("VMP_PID", std::process::id().to_string());
    capture(c.arg(VERIFY))?;
    let mut helper = powershell();
    helper.envs(c.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))));
    helper.arg(format!(
        r#"try {{
 Wait-Process -Id $env:VMP_PID -ErrorAction SilentlyContinue
 {VERIFY}
 [IO.File]::Replace($env:VMP_NEXT,$env:VMP_EXE,$env:VMP_BACKUP)
 }} catch {{ [Console]::Error.WriteLine($_);exit 1 }}"#
    ));
    let log = base().join("update.log");
    safe(&log)?;
    helper.stderr(fs::File::create(log).map_err(err)?).spawn().map_err(err)?;
    *pending = true;
    Ok(json!(true))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unsigned_input() {
        let path = env::current_exe().unwrap();
        let result = Command::new(
            PathBuf::from(env::var_os("SystemRoot").unwrap()).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        )
        .args(["-NoProfile", "-NonInteractive", "-Command", VERIFY])
        .env("VMP_EXE", path)
        .env_remove("VMP_NEXT")
        .env_remove("PSModulePath") // as cmd() does for every child
        .output()
        .unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success(), "stdout: {}\nstderr: {stderr}", String::from_utf8_lossy(&result.stdout));
        assert!(stderr.contains("Signed ViceMP build required"), "stderr: {stderr}");
    }
    #[test]
    fn directory_never_imports_trust() {
        let rows = parse_directory(&json!({"servers":[{"address":"example.org:1","Pin":"bad","tags":["race"]}]})).unwrap();
        assert!(rows[0]["Pin"].is_null());
        assert_eq!(rows[0]["tags"], "race");
        assert!(parse_directory(&json!({"servers":[{"address":"bad&:1"}]})).is_err());
    }
}

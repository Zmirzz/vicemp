use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};
fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).parent().unwrap().parent().unwrap().to_owned();
    let list = root.join("target/launcher-build/files.txt");
    println!("cargo:rerun-if-changed={}", list.display());
    println!("cargo:rerun-if-changed=dist");
    let mut hash = Sha256::new();
    let mut items = String::new();
    for file in fs::read_to_string(list).expect("run scripts/build-launcher.ps1").lines() {
        let path = root.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        hash.update(file.as_bytes());
        hash.update(Sha256::digest(fs::read(&path).unwrap()));
        items.push_str(&format!("({file:?},include_bytes!({path:?})),\n"));
    }
    let id = format!("{:x}", hash.finalize());
    let generated = format!("const ID:&str={:?};\nconst FILES:&[(&str,&[u8])]=&[{items}];", &id[..20]);
    fs::write(PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("payload.rs"), generated).unwrap();
    tauri_build::build()
}

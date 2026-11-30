use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_embedded_payload)");
    println!("cargo:rerun-if-env-changed=MURMUR_SETUP_PAYLOAD_EXE");

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let workspace_root = Path::new(&manifest_dir)
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."));

    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("assets/murmur.ico").display()
    );

    let candidate_payload = std::env::var("MURMUR_SETUP_PAYLOAD_EXE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root.join("target/release/murmur.exe"));

    println!(
        "cargo:rerun-if-changed={}",
        candidate_payload.display()
    );

    if candidate_payload.is_file() {
        let abs = std::fs::canonicalize(&candidate_payload).unwrap_or(candidate_payload);
        println!("cargo:rustc-cfg=has_embedded_payload");
        println!("cargo:rustc-env=MURMUR_EMBED_EXE_PATH={}", abs.display());
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        let icon_path = workspace_root.join("assets/murmur.ico");
        if icon_path.is_file() {
            res.set_icon(&icon_path.to_string_lossy());
        }
        res.set("ProductName", "Murmur Setup");
        res.set("FileDescription", "Murmur Installer for Windows");
        res.set("CompanyName", "Murmur");
        res.set("LegalCopyright", "MIT License");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource compile skipped: {e}");
        }
    }
}

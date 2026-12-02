use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use ed25519_dalek::{Signer, SigningKey};
use flow_core::{
    RELEASE_SIGNING_PUBKEY_HEX, ReleaseAsset, ReleaseAssets, ReleaseManifest, SemVer,
    canonical_signing_payload, sha256_file, verify_manifest_signature,
};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};
use zip::write::SimpleFileOptions;

const GITHUB_OWNER: &str = "SubhamCrid";
const GITHUB_REPO: &str = "murmur";
const RELEASES_BRANCH: &str = "releases";
const TAG_PREFIX: &str = "windows-v";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage();
        return Ok(());
    };
    let rest = &args[1..];

    match cmd {
        "icon" => cmd_icon(),
        "keygen" => cmd_keygen(rest),
        "version" | "bump" => cmd_version(rest),
        "build" => cmd_build(rest),
        "release" => cmd_release(rest),
        "purge-cdn" => cmd_purge_cdn(rest),
        "verify-cdn" => cmd_verify_cdn(),
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        other => bail!("unknown xtask subcommand '{other}'. Run `cargo xtask --help`."),
    }
}

fn print_usage() {
    println!(
        "\
Murmur Release & Build Tooling (cargo xtask)

Commands:
  cargo xtask icon                              Generate assets/murmur.ico
  cargo keygen [--force]                        Generate Ed25519 signing keypair
  cargo bump <patch|minor|major|X.Y.Z> [--commit] [--push] [--tag] [--notes \"...\"]
                                                Bump workspace version, sync Cargo.lock & optionally tag/push
  cargo build-release [--bump ...] [--skip-checks]
                                                Run clippy/tests, locked release build & package dist/
  cargo release [--bump ...] [--commit] [--build] [--dry-run] [--force] [--critical]
                [--allow-dirty] [--ci-release] [--tag <tag>] [--notes \"...\"] [--notes-file <path>] [--no-push]
                                                Publish GitHub Release + orphan `releases` manifests
  cargo purge-cdn [paths...]                    Invalidate jsDelivr CDN cache (@releases)
  cargo verify-cdn                              Verify Raw GitHub, jsDelivr & GitHub Releases health"
    );
}

fn workspace_root() -> Result<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .map(Path::to_path_buf)
        .context("failed to resolve workspace root")
}

fn load_dotenv(root: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let env_path = root.join(".env");
    let Ok(content) = fs::read_to_string(env_path) else {
        return map;
    };
    for line in content.trim_start_matches('\u{FEFF}').lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_string();
            let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn env_or_dotenv(dotenv: &BTreeMap<String, String>, key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| dotenv.get(key).cloned())
}

// ---------------------------------------------------------------------------
// 1. Icon generation (`assets/murmur.ico`)
// ---------------------------------------------------------------------------

fn cmd_icon() -> Result<()> {
    let root = workspace_root()?;
    let out = root.join("assets").join("murmur.ico");
    generate_murmur_ico(&out)?;
    println!("Generated {}", out.display());
    Ok(())
}

fn generate_murmur_ico(dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let sizes = [16u32, 32, 48, 256];
    let mut frames = Vec::with_capacity(sizes.len());
    for &sz in &sizes {
        frames.push((sz, render_icon_dib(sz)?));
    }

    let mut ico = Vec::new();
    // ICONDIR: reserved(2)=0, type(2)=1 (ICO), count(2)
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&(frames.len() as u16).to_le_bytes());

    let mut offset = 6 + frames.len() * 16;
    for (sz, data) in &frames {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        ico.push(dim); // width
        ico.push(dim); // height
        ico.push(0); // color count
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bpp
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
    }
    for (_, data) in frames {
        ico.extend_from_slice(&data);
    }

    fs::write(dest, ico)?;
    Ok(())
}

fn render_icon_dib(size: u32) -> Result<Vec<u8>> {
    let mut pixmap = Pixmap::new(size, size).context("failed to allocate icon pixmap")?;
    let s = size as f32 / 32.0;

    let bg = Color::from_rgba8(20, 20, 24, 255);
    let accent = Color::from_rgba8(167, 139, 250, 255);
    let fg = Color::from_rgba8(244, 244, 245, 255);

    let mut pb = PathBuilder::new();
    let r = 8.5 * s;
    let m = 1.5 * s;
    let e = size as f32 - m;
    pb.move_to(m + r, m);
    pb.line_to(e - r, m);
    pb.quad_to(e, m, e, m + r);
    pb.line_to(e, e - r);
    pb.quad_to(e, e, e - r, e);
    pb.line_to(m + r, e);
    pb.quad_to(m, e, m, e - r);
    pb.line_to(m, m + r);
    pb.quad_to(m, m, m + r, m);
    pb.close();

    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(bg);
        paint.anti_alias = true;
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    for (idx, (x, y, h)) in [
        (7.0, 12.0, 8.0),
        (12.0, 7.0, 18.0),
        (17.0, 10.0, 12.0),
        (22.0, 13.0, 6.0),
    ]
    .into_iter()
    .enumerate()
    {
        let mut bar_paint = Paint::default();
        bar_paint.set_color(if idx == 1 { accent } else { fg });
        bar_paint.anti_alias = true;
        if let Some(rect) = Rect::from_xywh(x * s, y * s, 3.0 * s, h * s) {
            pixmap.fill_rect(rect, &bar_paint, Transform::identity(), None);
        }
    }

    // Build BITMAPINFOHEADER + bottom-up BGRA pixels + AND mask (0s)
    let rgba = pixmap.data();
    let w = size as usize;
    let h = size as usize;
    let and_row_bytes = w.div_ceil(32) * 4;
    let mut dib = Vec::with_capacity(40 + w * h * 4 + and_row_bytes * h);

    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&((w * h * 4) as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());

    // tiny-skia stores premultiplied RGBA; un-premultiply for clean Windows alpha ICO.
    for row in (0..h).rev() {
        for col in 0..w {
            let p = (row * w + col) * 4;
            let (r, g, b, a) = (rgba[p], rgba[p + 1], rgba[p + 2], rgba[p + 3]);
            let (ur, ug, ub) = if a == 0 || a == 255 {
                (r, g, b)
            } else {
                let af = a as f32 / 255.0;
                (
                    ((r as f32 / af).round()).min(255.0) as u8,
                    ((g as f32 / af).round()).min(255.0) as u8,
                    ((b as f32 / af).round()).min(255.0) as u8,
                )
            };
            dib.extend_from_slice(&[ub, ug, ur, a]);
        }
    }
    dib.resize(dib.len() + and_row_bytes * h, 0);
    Ok(dib)
}

// ---------------------------------------------------------------------------
// 2. Ed25519 Keygen (`cargo keygen`)
// ---------------------------------------------------------------------------

fn cmd_keygen(args: &[String]) -> Result<()> {
    let root = workspace_root()?;
    let force = args.iter().any(|a| a == "--force");
    let key_path = root.join(".keys").join("murmur-release.key");
    if key_path.exists() && !force {
        bail!(
            "signing key already exists at '{}'. Pass --force to rotate keys.",
            key_path.display()
        );
    }

    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let signing_key = SigningKey::from_bytes(&seed);
    let seed_hex = hex_encode(&signing_key.to_bytes());
    let pubkey_hex = hex_encode(&signing_key.verifying_key().to_bytes());

    if let Some(parent) = key_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&key_path, format!("{seed_hex}\n"))?;

    let pubkey_rs = root
        .join("crates")
        .join("flow-core")
        .join("src")
        .join("updater_pubkey.rs");
    let content = format!(
        "/// Hex-encoded 32-byte Ed25519 public key used to verify release manifests (`windows/latest.json`).\n\
         /// Updated automatically by `cargo keygen` (`cargo xtask keygen`).\n\
         pub const RELEASE_SIGNING_PUBKEY_HEX: &str =\n\
             \"{pubkey_hex}\";\n"
    );
    fs::write(&pubkey_rs, content)?;

    println!("====================================================");
    println!("Murmur Ed25519 Release Keypair Generated");
    println!("  Private key: {} (gitignored — BACK THIS UP!)", key_path.display());
    println!("  Public key:  {pubkey_hex}");
    println!("  Embedded in: {}", pubkey_rs.display());
    println!("====================================================");
    Ok(())
}

// ---------------------------------------------------------------------------
// 3. Version Bumping (`cargo bump`)
// ---------------------------------------------------------------------------

fn cmd_version(args: &[String]) -> Result<()> {
    let root = workspace_root()?;
    let bump_arg = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(String::as_str)
        .unwrap_or("patch");
    let commit = args.iter().any(|a| a == "--commit");
    let push = args.iter().any(|a| a == "--push");
    let tag = args.iter().any(|a| a == "--tag");

    if tag && !commit {
        bail!("--tag requires --commit so the tag points to the bumped version commit");
    }
    if push && !commit {
        bail!("--push requires --commit");
    }

    let current_ver = read_workspace_version(&root)?;
    let target_ver = compute_next_version(&current_ver, bump_arg)?;
    let tag_name = format!("{TAG_PREFIX}{target_ver}");
    if tag {
        let tag_exists = git_output(&root, &["tag", "-l", &tag_name])
            .map(|s| s.lines().any(|l| l.trim() == tag_name))
            .unwrap_or(false);
        if tag_exists {
            bail!("Release tag '{tag_name}' already exists.");
        }
    }

    let tag_msg = if tag {
        resolve_bump_tag_message(args, &tag_name)?
    } else {
        String::new()
    };

    let (old_ver, new_ver) = bump_workspace_version(&root, bump_arg)?;

    println!("Refreshing Cargo.lock...");
    let status = Command::new("cargo")
        .args(["update", "--workspace", "--offline"])
        .current_dir(&root)
        .status()
        .context("failed to run cargo update --workspace")?;
    if !status.success() {
        let fallback = Command::new("cargo")
            .args(["update", "--workspace"])
            .current_dir(&root)
            .status()?;
        if !fallback.success() {
            bail!("cargo update --workspace failed");
        }
    }

    if commit {
        git_checked(&root, &["add", "Cargo.toml", "Cargo.lock"])?;
        let staged = git_output(&root, &["diff", "--cached", "--name-only"]).unwrap_or_default();
        if !staged.trim().is_empty() {
            git_checked(
                &root,
                &[
                    "commit",
                    "-m",
                    &format!("chore(release): bump version to v{new_ver}"),
                ],
            )?;
        }
        if tag {
            git_checked(&root, &["tag", "-a", &tag_name, "-m", &tag_msg])?;
        }
        if push {
            git_checked(&root, &["push", "origin", "HEAD"])?;
            if tag {
                git_checked(&root, &["push", "origin", &tag_name])?;
            }
        }
    }

    println!("====================================================");
    println!("Murmur Version Bumped");
    println!("  Version: {old_ver} -> {new_ver} ({bump_arg})");
    if tag {
        println!("  Tag:     {tag_name}{}", if push { " (pushed -> CI release triggered)" } else { " (local)" });
    }
    println!("====================================================");
    Ok(())
}

fn resolve_bump_tag_message(args: &[String], tag_name: &str) -> Result<String> {
    if let Some(p) = flag_value(args, "--notes-file") {
        let content = fs::read_to_string(p)?;
        let trimmed = content.trim_start_matches('\u{FEFF}').trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if let Some(notes) = flag_value(args, "--notes")
        && !notes.trim().is_empty()
    {
        return Ok(notes.trim().to_string());
    }
    Ok(format!("Release Murmur {tag_name}"))
}

fn read_workspace_version(root: &Path) -> Result<String> {
    let cargo_toml = fs::read_to_string(root.join("Cargo.toml"))?;
    extract_workspace_version(&cargo_toml)
}

fn extract_workspace_version(cargo_toml: &str) -> Result<String> {
    let mut in_pkg = false;
    for line in cargo_toml.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_pkg = t == "[workspace.package]";
            continue;
        }
        if in_pkg && t.starts_with("version") && let Some((_, rhs)) = t.split_once('=') {
            let ver = rhs.trim().trim_matches('"').to_string();
            SemVer::parse(&ver).map_err(|e| anyhow::anyhow!(e))?;
            return Ok(ver);
        }
    }
    bail!("could not find [workspace.package] version in Cargo.toml")
}

fn compute_next_version(current: &str, bump: &str) -> Result<String> {
    let cur = SemVer::parse(current).map_err(|e| anyhow::anyhow!(e))?;
    let next = match bump {
        "major" => SemVer {
            major: cur.major + 1,
            minor: 0,
            patch: 0,
            pre: None,
        },
        "minor" => SemVer {
            major: cur.major,
            minor: cur.minor + 1,
            patch: 0,
            pre: None,
        },
        "patch" => SemVer {
            major: cur.major,
            minor: cur.minor,
            patch: cur.patch + 1,
            pre: None,
        },
        explicit => SemVer::parse(explicit).map_err(|e| anyhow::anyhow!(e))?,
    };
    Ok(next.to_string())
}

fn bump_workspace_version(root: &Path, bump: &str) -> Result<(String, String)> {
    let path = root.join("Cargo.toml");
    let raw = fs::read_to_string(&path)?;
    let old_ver = extract_workspace_version(&raw)?;
    let new_ver = compute_next_version(&old_ver, bump)?;
    let updated = replace_workspace_version_in_toml(&raw, &new_ver)?;
    fs::write(&path, updated)?;
    Ok((old_ver, new_ver))
}

fn replace_workspace_version_in_toml(raw: &str, new_ver: &str) -> Result<String> {
    let mut out = String::with_capacity(raw.len() + 16);
    let mut in_pkg = false;
    let mut replaced = false;
    for line in raw.split_inclusive('\n') {
        let t = line.trim();
        if t.starts_with('[') {
            in_pkg = t == "[workspace.package]";
            out.push_str(line);
            continue;
        }
        if in_pkg && !replaced && t.starts_with("version") && t.contains('=') {
            let line_ending = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
            out.push_str(&format!("version = \"{new_ver}\"{line_ending}"));
            replaced = true;
            continue;
        }
        out.push_str(line);
    }
    if !replaced {
        bail!("failed to replace [workspace.package] version in Cargo.toml");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 4. Reproducible Build & Packaging (`cargo build-release`)
// ---------------------------------------------------------------------------

fn cmd_build(args: &[String]) -> Result<()> {
    let root = workspace_root()?;
    if let Some(bump) = flag_value(args, "--bump") {
        cmd_version(&[bump])?;
    }
    let skip_checks = args.iter().any(|a| a == "--skip-checks");
    build_and_package(&root, skip_checks)
}

fn build_and_package(root: &Path, skip_checks: bool) -> Result<()> {
    let version = read_workspace_version(root)?;
    let icon_path = root.join("assets").join("murmur.ico");
    if !icon_path.is_file() {
        generate_murmur_ico(&icon_path)?;
    }

    println!("====================================================");
    println!("Murmur Reproducible Release Build (v{version})");
    println!("====================================================");

    if !skip_checks {
        println!("\n[1/4] Running clippy (--all-targets -D warnings)...");
        run_checked(
            Command::new("cargo")
                .args(["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"])
                .current_dir(root),
            "cargo clippy",
        )?;

        println!("\n[2/4] Running workspace tests...");
        run_checked(
            Command::new("cargo")
                .args(["test", "--workspace"])
                .current_dir(root),
            "cargo test",
        )?;
    } else {
        println!("\n[1-2/4] Skipping clippy and tests (--skip-checks)...");
    }

    println!("\n[3/4] Building murmur.exe (--release --locked)...");
    run_checked(
        Command::new("cargo")
            .args(["build", "--release", "--locked", "-p", "flow-app"])
            .current_dir(root),
        "cargo build flow-app",
    )?;

    let built_exe = root.join("target").join("release").join("murmur.exe");
    if !built_exe.is_file() {
        bail!("expected built binary at '{}'", built_exe.display());
    }

    println!("\n[4/4] Building murmur-setup.exe (--release --locked)...");
    run_checked(
        Command::new("cargo")
            .args(["build", "--release", "--locked", "-p", "flow-setup"])
            .env("MURMUR_SETUP_PAYLOAD_EXE", &built_exe)
            .current_dir(root),
        "cargo build flow-setup",
    )?;

    let built_setup = root.join("target").join("release").join("murmur-setup.exe");
    if !built_setup.is_file() {
        bail!("expected setup binary at '{}'", built_setup.display());
    }

    let dist_dir = root.join("dist").join(format!("v{version}"));
    if dist_dir.exists() {
        fs::remove_dir_all(&dist_dir)?;
    }
    fs::create_dir_all(&dist_dir)?;

    let exe_name = format!("Murmur-v{version}-win64.exe");
    let zip_name = format!("Murmur-v{version}-win64.zip");
    let setup_name = format!("Murmur-Setup-v{version}.exe");

    let exe_path = dist_dir.join(&exe_name);
    let zip_path = dist_dir.join(&zip_name);
    let setup_path = dist_dir.join(&setup_name);

    fs::copy(&built_exe, &exe_path)?;
    fs::copy(&built_setup, &setup_path)?;
    create_portable_zip(root, &built_exe, &zip_path)?;

    let exe_sha = sha256_file(&exe_path).map_err(|e| anyhow::anyhow!(e))?;
    let zip_sha = sha256_file(&zip_path).map_err(|e| anyhow::anyhow!(e))?;
    let setup_sha = sha256_file(&setup_path).map_err(|e| anyhow::anyhow!(e))?;
    let sums = format!("{exe_sha}  {exe_name}\n{zip_sha}  {zip_name}\n{setup_sha}  {setup_name}\n");
    fs::write(dist_dir.join("SHA256SUMS.txt"), sums)?;

    println!("\nPackaged release artifacts in {}:", dist_dir.display());
    for p in [&exe_path, &zip_path, &setup_path] {
        let mb = fs::metadata(p)?.len() as f64 / (1024.0 * 1024.0);
        println!("  - {} ({mb:.2} MB)", p.file_name().unwrap().to_string_lossy());
    }

    Ok(())
}

fn create_portable_zip(root: &Path, exe_path: &Path, zip_dest: &Path) -> Result<()> {
    let file = File::create(zip_dest)?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    for (disk_path, entry_name) in [
        (exe_path.to_path_buf(), "murmur.exe"),
        (root.join("README.md"), "README.md"),
        (root.join("LICENSE"), "LICENSE"),
    ] {
        if disk_path.is_file() {
            zip.start_file(entry_name, opts)?;
            let mut f = File::open(&disk_path)?;
            let mut buf = Vec::new();
            f.read_to_end(&mut buf)?;
            zip.write_all(&buf)?;
        }
    }
    zip.finish()?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 5. Release Coordinator (`cargo release`)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnifiedVersionJson {
    updated_at: String,
    windows: UnifiedPlatformEntry,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnifiedPlatformEntry {
    version: String,
    tag: String,
    published_at: String,
    manifest_url: String,
    setup_url: String,
    exe_url: String,
}

fn cmd_release(args: &[String]) -> Result<()> {
    let root = workspace_root()?;
    let dotenv = load_dotenv(&root);

    let dry_run = args.iter().any(|a| a == "--dry-run");
    let force = args.iter().any(|a| a == "--force");
    let critical = args.iter().any(|a| a == "--critical");
    let no_push = args.iter().any(|a| a == "--no-push");
    let do_build = args.iter().any(|a| a == "--build");
    let do_commit = args.iter().any(|a| a == "--commit");
    let allow_dirty = args.iter().any(|a| a == "--allow-dirty");
    let skip_checks = args.iter().any(|a| a == "--skip-checks");
    let ci_release = args.iter().any(|a| a == "--ci-release");
    let expected_tag = flag_value(args, "--tag");
    let triggered_by_tag = expected_tag.is_some();
    let bump = flag_value(args, "--bump");

    // Pre-flight checks BEFORE mutating version or running long builds.
    let (signing_key, pubkey_hex) = load_signing_key(&root, &dotenv, dry_run)?;
    let github_token = env_or_dotenv(&dotenv, "GITHUB_TOKEN");
    let use_gh_cli = github_token.is_none() && gh_cli_authenticated();
    if !dry_run && !no_push && github_token.is_none() && !use_gh_cli {
        bail!(
            "No GitHub credentials found. Set GITHUB_TOKEN in .env/environment or run `gh auth login`."
        );
    }

    if !dry_run && !allow_dirty {
        let dirty = git_output(&root, &["status", "--porcelain"]).unwrap_or_default();
        if !dirty.trim().is_empty() {
            bail!(
                "Working tree on current branch has uncommitted changes:\n{}\n\
                 Commit & push your source changes first (or pass --allow-dirty for local testing).",
                dirty.trim()
            );
        }
    }

    if do_build {
        if let Some(b) = bump.as_deref() {
            let mut bump_args = vec![b.to_string()];
            if do_commit {
                bump_args.push("--commit".to_string());
            }
            cmd_version(&bump_args)?;
        }
        build_and_package(&root, skip_checks)?;
    } else if let Some(b) = bump {
        bail!("--bump '{b}' requires --build (or run `cargo bump {b}` + `cargo build-release` first)");
    }

    let version = read_workspace_version(&root)?;
    let tag_name = validate_ci_release_tag(expected_tag.as_deref(), &version)?;

    let dist_dir = root.join("dist").join(format!("v{version}"));
    let exe_name = format!("Murmur-v{version}-win64.exe");
    let zip_name = format!("Murmur-v{version}-win64.zip");
    let setup_name = format!("Murmur-Setup-v{version}.exe");
    let exe_path = dist_dir.join(&exe_name);
    let zip_path = dist_dir.join(&zip_name);
    let setup_path = dist_dir.join(&setup_name);

    for p in [&exe_path, &zip_path, &setup_path] {
        if !p.is_file() {
            bail!(
                "missing release artifact '{}'. Run `cargo build-release` (or pass --build) first.",
                p.display()
            );
        }
    }

    let tag_exists = git_output(&root, &["tag", "-l", &tag_name])
        .map(|s| s.lines().any(|l| l.trim() == tag_name))
        .unwrap_or(false);
    if tag_exists && !force && !triggered_by_tag {
        if ci_release {
            bail!(
                "Release tag '{tag_name}' already exists. Bump Cargo.toml via PR first or enable 'force'."
            );
        }
        println!("Release tag '{tag_name}' already exists. Pass --force to overwrite.");
        return Ok(());
    }

    let changelog = resolve_changelog(args, &version)?;
    let published_at = iso8601_now();

    let exe_asset = make_asset(&tag_name, &exe_name, &exe_path)?;
    let zip_asset = make_asset(&tag_name, &zip_name, &zip_path)?;
    let setup_asset = make_asset(&tag_name, &setup_name, &setup_path)?;

    let prev_manifest = read_previous_releases_manifest(&root, !dry_run && !no_push);
    let last_critical_version =
        compute_last_critical_version(&version, critical, prev_manifest.as_ref());

    let mut manifest = ReleaseManifest {
        version: version.clone(),
        tag: tag_name.clone(),
        published_at: published_at.clone(),
        min_supported_version: "0.1.0".to_string(),
        is_critical: critical,
        last_critical_version,
        changelog: changelog.clone(),
        assets: ReleaseAssets {
            exe: exe_asset,
            zip: zip_asset,
            setup: setup_asset,
        },
        signature: String::new(),
    };
    let sig = signing_key.sign(canonical_signing_payload(&manifest).as_bytes());
    manifest.signature = hex_encode(&sig.to_bytes());
    verify_manifest_signature(&manifest, &pubkey_hex).map_err(|e| anyhow::anyhow!(e))?;

    let manifest_json = serde_json::to_string_pretty(&manifest)? + "\n";
    let version_json = serde_json::to_string_pretty(&UnifiedVersionJson {
        updated_at: published_at.clone(),
        windows: UnifiedPlatformEntry {
            version: version.clone(),
            tag: tag_name.clone(),
            published_at,
            manifest_url: format!(
                "https://raw.githubusercontent.com/{GITHUB_OWNER}/{GITHUB_REPO}/{RELEASES_BRANCH}/windows/latest.json"
            ),
            setup_url: manifest.assets.setup.download_url.clone(),
            exe_url: manifest.assets.exe.download_url.clone(),
        },
    })? + "\n";

    println!("====================================================");
    println!("Murmur Release Coordinator ({tag_name})");
    println!("  Mode: {}", if dry_run { "DRY-RUN" } else { "PRODUCTION" });
    println!("====================================================");

    if dry_run {
        println!("\n[DRY-RUN] Signed windows/latest.json:\n{manifest_json}");
        println!("[DRY-RUN] Verified Ed25519 signature & artifact hashes. No files or git state modified.");
        return Ok(());
    }

    // Ensure current branch commits (e.g. from `--commit`) are pushed before tagging.
    // In `--ci-release` mode, `main` is PR-protected and must not receive direct pushes.
    if !no_push && !ci_release {
        git_checked(&root, &["push", "origin", "HEAD"])?;
    }

    // 1. Update orphan `releases` branch via isolated git worktree (never touches `main`).
    publish_manifest_to_releases_branch(
        &root,
        &version,
        &manifest_json,
        &version_json,
        &manifest,
        no_push,
    )?;

    // 2. Tag `main` HEAD (never commits release manifests to `main`) and push tag.
    // When triggered by pushing a tag (`--tag`), the tag already exists on `origin`.
    if !triggered_by_tag {
        if tag_exists && force {
            let _ = git_checked(&root, &["tag", "-d", &tag_name]);
        }
        git_checked(
            &root,
            &["tag", "-a", &tag_name, "-m", &format!("Release Murmur {tag_name}")],
        )?;
        if !no_push {
            if force {
                git_checked(&root, &["push", "origin", &tag_name, "--force"])?;
            } else {
                git_checked(&root, &["push", "origin", &tag_name])?;
            }
        }
    }

    // 3. Create GitHub Release and upload binary assets + fallback manifest.
    let latest_tmp = dist_dir.join("windows-latest.json");
    fs::write(&latest_tmp, &manifest_json)?;
    let upload_files = [
        (&exe_path, exe_name.as_str()),
        (&zip_path, zip_name.as_str()),
        (&setup_path, setup_name.as_str()),
        (&latest_tmp, "windows-latest.json"),
    ];

    if let Some(token) = github_token {
        publish_github_release_rest(&token, &tag_name, &version, &changelog, &upload_files, force)?;
    } else {
        publish_github_release_gh(&tag_name, &version, &changelog, &upload_files, force)?;
    }

    // 4. Purge jsDelivr CDN & verify endpoints.
    let _ = cmd_purge_cdn(&[]);
    let _ = cmd_verify_cdn();

    println!("\nMurmur {tag_name} released cleanly.");
    Ok(())
}

fn load_signing_key(
    root: &Path,
    dotenv: &BTreeMap<String, String>,
    allow_ephemeral: bool,
) -> Result<(SigningKey, String)> {
    let key_hex = env_or_dotenv(dotenv, "MURMUR_SIGNING_KEY").or_else(|| {
        fs::read_to_string(root.join(".keys").join("murmur-release.key"))
            .ok()
            .map(|s| s.trim_start_matches('\u{FEFF}').trim().to_string())
            .filter(|s| !s.is_empty())
    });

    if let Some(hex) = key_hex {
        let seed = decode_hex_32(&hex)?;
        let sk = SigningKey::from_bytes(&seed);
        let pk_hex = hex_encode(&sk.verifying_key().to_bytes());
        if !allow_ephemeral && !pk_hex.eq_ignore_ascii_case(RELEASE_SIGNING_PUBKEY_HEX) {
            bail!(
                "signing key public key ({pk_hex}) does not match embedded RELEASE_SIGNING_PUBKEY_HEX ({RELEASE_SIGNING_PUBKEY_HEX}). Rebuild after `cargo keygen`."
            );
        }
        return Ok((sk, pk_hex));
    }

    if allow_ephemeral {
        println!("[DRY-RUN] Warning: no .keys/murmur-release.key found; using ephemeral test key.");
        let mut seed = [0u8; 32];
        OsRng.fill_bytes(&mut seed);
        let sk = SigningKey::from_bytes(&seed);
        let pk_hex = hex_encode(&sk.verifying_key().to_bytes());
        return Ok((sk, pk_hex));
    }

    bail!("Ed25519 signing key missing. Run `cargo keygen` or set MURMUR_SIGNING_KEY.")
}

fn make_asset(tag_name: &str, file_name: &str, file_path: &Path) -> Result<ReleaseAsset> {
    let sha256 = sha256_file(file_path).map_err(|e| anyhow::anyhow!(e))?;
    let size_bytes = fs::metadata(file_path)?.len();
    Ok(ReleaseAsset {
        file_name: file_name.to_string(),
        download_url: format!(
            "https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases/download/{tag_name}/{file_name}"
        ),
        size_bytes,
        sha256,
    })
}

fn validate_ci_release_tag(expected_tag: Option<&str>, version: &str) -> Result<String> {
    let tag_name = format!("{TAG_PREFIX}{version}");
    if let Some(exp) = expected_tag {
        let trimmed = exp.trim();
        if trimmed != tag_name {
            bail!(
                "Release tag '{trimmed}' does not match Cargo.toml workspace version '{version}' (expected '{tag_name}'). Bump Cargo.toml via PR before tagging."
            );
        }
    }
    Ok(tag_name)
}

fn resolve_changelog(args: &[String], version: &str) -> Result<String> {
    if let Some(p) = flag_value(args, "--notes-file") {
        let content = fs::read_to_string(p)?;
        let trimmed = content.trim_start_matches('\u{FEFF}').trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if let Some(notes) = flag_value(args, "--notes")
        && !notes.trim().is_empty()
    {
        return Ok(notes);
    }
    Ok(format!(
        "### Murmur v{version}\n- Performance, accuracy, and reliability improvements"
    ))
}

fn read_previous_releases_manifest(root: &Path, fetch_remote: bool) -> Option<ReleaseManifest> {
    if fetch_remote {
        let _ = Command::new("git")
            .args(["fetch", "origin", RELEASES_BRANCH])
            .current_dir(root)
            .output();
    }
    for spec in [
        format!("origin/{RELEASES_BRANCH}:windows/latest.json"),
        format!("{RELEASES_BRANCH}:windows/latest.json"),
    ] {
        if let Some(raw) = git_output(root, &["show", &spec])
            && let Ok(parsed) = serde_json::from_str::<ReleaseManifest>(&raw)
        {
            return Some(parsed);
        }
    }
    None
}

fn compute_last_critical_version(
    version: &str,
    critical: bool,
    prev: Option<&ReleaseManifest>,
) -> Option<String> {
    if critical {
        return Some(version.to_string());
    }
    let prev = prev?;
    let current_sv = SemVer::parse(version).ok()?;
    let candidate = if prev.is_critical && prev.version != version {
        Some(prev.version.clone())
    } else {
        prev.last_critical_version.clone()
    }?;
    let cand_sv = SemVer::parse(&candidate).ok()?;
    (cand_sv < current_sv).then_some(candidate)
}

fn publish_manifest_to_releases_branch(
    root: &Path,
    version: &str,
    manifest_json: &str,
    version_json: &str,
    manifest: &ReleaseManifest,
    no_push: bool,
) -> Result<()> {
    let worktree_dir = std::env::temp_dir().join(format!("murmur-releases-wt-{}", std::process::id()));
    if worktree_dir.exists() {
        let _ = fs::remove_dir_all(&worktree_dir);
    }
    let _ = Command::new("git")
        .args(["worktree", "prune"])
        .current_dir(root)
        .output();

    ensure_orphan_releases_branch(root)?;

    let wt_str = worktree_dir.to_string_lossy().to_string();
    git_checked(root, &["worktree", "add", &wt_str, RELEASES_BRANCH])?;

    let write_res = (|| -> Result<()> {
        let win_dir = worktree_dir.join("windows");
        fs::create_dir_all(&win_dir)?;
        fs::write(win_dir.join("latest.json"), manifest_json)?;
        fs::write(worktree_dir.join("version.json"), version_json)?;
        fs::write(
            worktree_dir.join("README.md"),
            render_releases_readme(version, manifest),
        )?;

        git_checked(&worktree_dir, &["add", "-A"])?;
        let dirty = git_output(&worktree_dir, &["status", "--porcelain"]).unwrap_or_default();
        if !dirty.trim().is_empty() {
            git_checked(
                &worktree_dir,
                &[
                    "commit",
                    "-m",
                    &format!("release(windows): v{version} [skip ci]"),
                ],
            )?;
        }
        if !no_push {
            git_checked(&worktree_dir, &["push", "origin", RELEASES_BRANCH])?;
        }
        Ok(())
    })();

    let _ = Command::new("git")
        .args(["worktree", "remove", "--force", &wt_str])
        .current_dir(root)
        .output();
    let _ = fs::remove_dir_all(&worktree_dir);
    write_res
}

fn ensure_orphan_releases_branch(root: &Path) -> Result<()> {
    let local_exists = Command::new("git")
        .args(["rev-parse", "--verify", &format!("refs/heads/{RELEASES_BRANCH}")])
        .current_dir(root)
        .output()
        .is_ok_and(|o| o.status.success());

    if local_exists {
        let _ = Command::new("git")
            .args(["fetch", "origin", RELEASES_BRANCH])
            .current_dir(root)
            .output();
        let remote_ref = format!("refs/remotes/origin/{RELEASES_BRANCH}");
        let remote_exists = Command::new("git")
            .args(["rev-parse", "--verify", &remote_ref])
            .current_dir(root)
            .output()
            .is_ok_and(|o| o.status.success());
        if remote_exists {
            let _ = git_checked(
                root,
                &["branch", "-f", RELEASES_BRANCH, &remote_ref],
            );
        }
        return Ok(());
    }

    let fetched = Command::new("git")
        .args([
            "fetch",
            "origin",
            &format!("{RELEASES_BRANCH}:{RELEASES_BRANCH}"),
        ])
        .current_dir(root)
        .output()
        .is_ok_and(|o| o.status.success());
    if fetched {
        return Ok(());
    }

    // Bootstrap an empty orphan commit compatible with every Git version.
    let empty_tree = git_checked(root, &["hash-object", "-t", "tree", "--stdin"])?;
    let commit_sha = git_checked(
        root,
        &[
            "commit-tree",
            empty_tree.trim(),
            "-m",
            "chore: initialize orphan releases branch",
        ],
    )?;
    git_checked(
        root,
        &[
            "update-ref",
            &format!("refs/heads/{RELEASES_BRANCH}"),
            commit_sha.trim(),
        ],
    )?;
    Ok(())
}

fn render_releases_readme(version: &str, manifest: &ReleaseManifest) -> String {
    format!(
        "# Murmur Official Releases\n\n\
         This orphan branch hosts only live, Ed25519-signed platform update manifests.\n\
         Full release history and binaries live under [GitHub Releases](https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases).\n\n\
         ## Windows\n\
         - **Latest Version:** `v{version}` (`{}`)\n\
         - **Manifest:** `windows/latest.json`\n\
         - **Artifacts:** `{}` | `{}` | `{}`\n",
        manifest.tag,
        manifest.assets.setup.file_name,
        manifest.assets.exe.file_name,
        manifest.assets.zip.file_name
    )
}

fn publish_github_release_rest(
    token: &str,
    tag_name: &str,
    version: &str,
    changelog: &str,
    assets: &[(&PathBuf, &str); 4],
    force: bool,
) -> Result<()> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(120))
        .build();
    let base = format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}");

    if force
        && let Ok(existing) = agent
            .get(&format!("{base}/releases/tags/{tag_name}"))
            .set("Authorization", &format!("Bearer {token}"))
            .set("Accept", "application/vnd.github+json")
            .set("User-Agent", "Murmur-Release-Manager")
            .call()
        && let Ok(val) = existing.into_json::<serde_json::Value>()
        && let Some(id) = val.get("id").and_then(|v| v.as_u64())
    {
        let _ = agent
            .delete(&format!("{base}/releases/{id}"))
            .set("Authorization", &format!("Bearer {token}"))
            .set("Accept", "application/vnd.github+json")
            .set("User-Agent", "Murmur-Release-Manager")
            .call();
    }

    let body = serde_json::json!({
        "tag_name": tag_name,
        "name": format!("Murmur v{version} (Windows)"),
        "body": changelog,
        "draft": false,
        "prerelease": false
    });

    let resp = agent
        .post(&format!("{base}/releases"))
        .set("Authorization", &format!("Bearer {token}"))
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", "Murmur-Release-Manager")
        .set("X-GitHub-Api-Version", "2022-11-28")
        .send_json(body)
        .context("failed to create GitHub Release")?;

    let created: serde_json::Value = resp.into_json()?;
    let upload_tmpl = created
        .get("upload_url")
        .and_then(|v| v.as_str())
        .context("GitHub Release missing upload_url")?;
    let upload_base = upload_tmpl.split('{').next().unwrap_or(upload_tmpl);

    for (path, name) in assets {
        let bytes = fs::read(path)?;
        println!(
            "  Uploading {name} ({:.2} MB)...",
            bytes.len() as f64 / (1024.0 * 1024.0)
        );
        let url = format!("{upload_base}?name={name}");
        agent
            .post(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/octet-stream")
            .set("User-Agent", "Murmur-Release-Manager")
            .send_bytes(&bytes)
            .with_context(|| format!("failed to upload asset {name}"))?;
    }
    Ok(())
}

fn gh_cli_authenticated() -> bool {
    Command::new("gh")
        .args(["auth", "status"])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn publish_github_release_gh(
    tag_name: &str,
    version: &str,
    changelog: &str,
    assets: &[(&PathBuf, &str); 4],
    force: bool,
) -> Result<()> {
    if force {
        let _ = Command::new("gh")
            .args(["release", "delete", tag_name, "-y"])
            .output();
    }
    let mut cmd = Command::new("gh");
    cmd.args([
        "release",
        "create",
        tag_name,
        "--title",
        &format!("Murmur v{version} (Windows)"),
        "--notes",
        changelog,
    ]);
    for (p, _) in assets {
        cmd.arg(p);
    }
    run_checked(&mut cmd, "gh release create")
}

// ---------------------------------------------------------------------------
// 6. CDN Purge & Health Verification
// ---------------------------------------------------------------------------

fn cmd_purge_cdn(args: &[String]) -> Result<()> {
    let files: Vec<String> = if args.is_empty() {
        vec!["windows/latest.json".to_string(), "version.json".to_string()]
    } else {
        args.to_vec()
    };

    println!("Purging jsDelivr CDN cache (@{RELEASES_BRANCH})...");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .build();

    for file in files {
        let url = format!(
            "https://purge.jsdelivr.net/gh/{GITHUB_OWNER}/{GITHUB_REPO}@{RELEASES_BRANCH}/{file}"
        );
        match agent.get(&url).call() {
            Ok(resp) => println!("  Purged {file} (HTTP {})", resp.status()),
            Err(e) => println!("  Warning: purge failed for {file}: {e}"),
        }
    }
    Ok(())
}

fn cmd_verify_cdn() -> Result<()> {
    let ts = unix_now_secs();
    let endpoints = [
        (
            "Windows (Raw GitHub)",
            format!("https://raw.githubusercontent.com/{GITHUB_OWNER}/{GITHUB_REPO}/{RELEASES_BRANCH}/windows/latest.json?t={ts}"),
            true,
        ),
        (
            "Windows (jsDelivr CDN)",
            format!("https://cdn.jsdelivr.net/gh/{GITHUB_OWNER}/{GITHUB_REPO}@{RELEASES_BRANCH}/windows/latest.json?t={ts}"),
            true,
        ),
        (
            "Unified version.json",
            format!("https://raw.githubusercontent.com/{GITHUB_OWNER}/{GITHUB_REPO}/{RELEASES_BRANCH}/version.json?t={ts}"),
            false,
        ),
    ];

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .build();

    println!("Verifying CDN & Manifest Health ({GITHUB_OWNER}/{GITHUB_REPO}@{RELEASES_BRANCH}):");
    println!("{:<28} {:<10} {:<10} {:<12} Status", "Endpoint", "HTTP", "Latency", "Version");
    for (name, url, verify_sig) in endpoints {
        let start = Instant::now();
        match agent
            .get(&url)
            .set("Cache-Control", "no-cache, no-store, must-revalidate")
            .call()
        {
            Ok(resp) => {
                let code = resp.status();
                let ms = start.elapsed().as_millis();
                let text = resp.into_string().unwrap_or_default();
                if verify_sig {
                    match serde_json::from_str::<ReleaseManifest>(&text) {
                        Ok(m) => {
                            let sig_ok = verify_manifest_signature(&m, RELEASE_SIGNING_PUBKEY_HEX);
                            let health = match sig_ok {
                                Ok(()) => "Healthy (Ed25519 OK)".to_string(),
                                Err(e) => format!("Sig Warn: {e}"),
                            };
                            println!("{name:<28} {code:<10} {ms:<10} v{:<11} {health}", m.version);
                        }
                        Err(e) => println!("{name:<28} {code:<10} {ms:<10} {:<12} Parse Err: {e}", "N/A"),
                    }
                } else {
                    let ver = serde_json::from_str::<serde_json::Value>(&text)
                        .ok()
                        .and_then(|v| v.get("windows")?.get("version")?.as_str().map(str::to_string))
                        .unwrap_or_else(|| "?".to_string());
                    println!("{name:<28} {code:<10} {ms:<10} v{ver:<11} Healthy");
                }
            }
            Err(e) => {
                let ms = start.elapsed().as_millis();
                println!("{name:<28} {:<10} {ms:<10} {:<12} Err: {e}", "ERR", "N/A");
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    if let Some(eq) = args.iter().find_map(|a| a.strip_prefix(&format!("{flag}="))) {
        return Some(eq.to_string());
    }
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn run_checked(cmd: &mut Command, label: &str) -> Result<()> {
    let status = cmd.status().with_context(|| format!("failed to spawn {label}"))?;
    if !status.success() {
        bail!("{label} exited with status {status}");
    }
    Ok(())
}

fn git_checked(cwd: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .with_context(|| format!("failed to run git {:?}", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git {:?} failed: {}", args, stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn git_output(cwd: &Path, args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
}

fn decode_hex_32(hex: &str) -> Result<[u8; 32]> {
    let clean = hex.trim();
    if clean.len() != 64 {
        bail!("expected 64 hex chars for 32-byte key, got {}", clean.len());
    }
    let mut out = [0u8; 32];
    for (i, chunk) in clean.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let s = std::str::from_utf8(chunk)?;
        out[i] = u8::from_str_radix(s, 16)?;
    }
    Ok(out)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn iso8601_now() -> String {
    let secs = unix_now_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_version_bump_preserves_formatting() {
        let sample = "[workspace]\nresolver = \"2\"\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2024\"\n";
        assert_eq!(extract_workspace_version(sample).unwrap(), "0.1.0");
        assert_eq!(compute_next_version("0.1.0", "patch").unwrap(), "0.1.1");
        assert_eq!(compute_next_version("0.1.5", "minor").unwrap(), "0.2.0");
        assert_eq!(compute_next_version("0.2.5", "major").unwrap(), "1.0.0");
        assert_eq!(compute_next_version("0.1.0", "2.0.0").unwrap(), "2.0.0");

        let replaced = replace_workspace_version_in_toml(sample, "0.2.0").unwrap();
        assert_eq!(extract_workspace_version(&replaced).unwrap(), "0.2.0");
        assert!(replaced.contains("edition = \"2024\""));
    }

    #[test]
    fn orphan_releases_branch_overwrites_cleanly_in_temp_repo() {
        let tmp = std::env::temp_dir().join(format!("murmur_xtask_git_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        git_checked(&tmp, &["init", "-b", "main"]).unwrap();
        git_checked(&tmp, &["config", "user.email", "test@example.com"]).unwrap();
        git_checked(&tmp, &["config", "user.name", "Test"]).unwrap();
        fs::write(tmp.join("README.md"), "main").unwrap();
        git_checked(&tmp, &["add", "."]).unwrap();
        git_checked(&tmp, &["commit", "-m", "init"]).unwrap();

        let dummy_manifest = ReleaseManifest {
            version: "0.2.0".into(),
            tag: "windows-v0.2.0".into(),
            published_at: "2026-11-30T00:00:00Z".into(),
            min_supported_version: "0.1.0".into(),
            is_critical: false,
            last_critical_version: None,
            changelog: "notes".into(),
            assets: ReleaseAssets {
                exe: ReleaseAsset {
                    file_name: "Murmur-v0.2.0-win64.exe".into(),
                    download_url: "https://example.com/exe".into(),
                    size_bytes: 1,
                    sha256: "a".repeat(64),
                },
                zip: ReleaseAsset {
                    file_name: "Murmur-v0.2.0-win64.zip".into(),
                    download_url: "https://example.com/zip".into(),
                    size_bytes: 1,
                    sha256: "b".repeat(64),
                },
                setup: ReleaseAsset {
                    file_name: "Murmur-Setup-v0.2.0.exe".into(),
                    download_url: "https://example.com/setup".into(),
                    size_bytes: 1,
                    sha256: "c".repeat(64),
                },
            },
            signature: "d".repeat(128),
        };

        publish_manifest_to_releases_branch(
            &tmp,
            "0.2.0",
            "{\"version\":\"0.2.0\"}\n",
            "{\"windows\":{\"version\":\"0.2.0\"}}\n",
            &dummy_manifest,
            true,
        )
        .unwrap();

        // Main branch must still have only README.md
        assert!(!tmp.join("windows").exists());
        let latest = git_checked(&tmp, &["show", "releases:windows/latest.json"]).unwrap();
        assert!(latest.contains("0.2.0"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn last_critical_version_propagates_without_leaking_is_critical() {
        let base = ReleaseManifest {
            version: "0.1.2".into(),
            tag: "windows-v0.1.2".into(),
            published_at: "2026-11-30T00:00:00Z".into(),
            min_supported_version: "0.1.0".into(),
            is_critical: true,
            last_critical_version: Some("0.1.2".into()),
            changelog: "crit".into(),
            assets: ReleaseAssets {
                exe: ReleaseAsset {
                    file_name: "e".into(),
                    download_url: "u".into(),
                    size_bytes: 1,
                    sha256: "a".repeat(64),
                },
                zip: ReleaseAsset {
                    file_name: "z".into(),
                    download_url: "u".into(),
                    size_bytes: 1,
                    sha256: "b".repeat(64),
                },
                setup: ReleaseAsset {
                    file_name: "s".into(),
                    download_url: "u".into(),
                    size_bytes: 1,
                    sha256: "c".repeat(64),
                },
            },
            signature: "d".repeat(128),
        };

        // Non-critical v0.1.3 after critical v0.1.2 carries lastCriticalVersion="0.1.2"
        assert_eq!(
            compute_last_critical_version("0.1.3", false, Some(&base)),
            Some("0.1.2".to_string())
        );

        // Non-critical v0.1.4 after non-critical v0.1.3 still keeps "0.1.2"
        let mut v013 = base.clone();
        v013.version = "0.1.3".into();
        v013.is_critical = false;
        assert_eq!(
            compute_last_critical_version("0.1.4", false, Some(&v013)),
            Some("0.1.2".to_string())
        );

        // --force re-releasing v0.1.2 without --critical clears critical mark for v0.1.2
        assert_eq!(compute_last_critical_version("0.1.2", false, Some(&base)), None);

        // Critical release always sets lastCriticalVersion to itself
        assert_eq!(
            compute_last_critical_version("0.1.4", true, Some(&v013)),
            Some("0.1.4".to_string())
        );
    }

    #[test]
    fn ci_release_tag_validation_and_notes_file_fallback_work() {
        assert_eq!(
            validate_ci_release_tag(Some("windows-v0.1.2"), "0.1.2").unwrap(),
            "windows-v0.1.2"
        );
        assert!(validate_ci_release_tag(Some("windows-v0.1.3"), "0.1.2").is_err());

        let tmp = std::env::temp_dir().join(format!("murmur_notes_test_{}.md", std::process::id()));
        fs::write(&tmp, "\u{FEFF}  \n").unwrap();
        let fallback = resolve_changelog(
            &["--notes-file".into(), tmp.display().to_string()],
            "0.1.2",
        )
        .unwrap();
        assert!(fallback.contains("Murmur v0.1.2"));

        fs::write(&tmp, "### Custom\n- Item 1\n").unwrap();
        let custom = resolve_changelog(
            &["--notes-file".into(), tmp.display().to_string()],
            "0.1.2",
        )
        .unwrap();
        assert_eq!(custom, "### Custom\n- Item 1");
        let _ = fs::remove_file(&tmp);

        assert_eq!(
            resolve_bump_tag_message(&[], "windows-v0.1.3").unwrap(),
            "Release Murmur windows-v0.1.3"
        );
        assert_eq!(
            resolve_bump_tag_message(&["--notes".into(), "Fix bug".into()], "windows-v0.1.3")
                .unwrap(),
            "Fix bug"
        );
    }
}

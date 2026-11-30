use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use directories::ProjectDirs;
use moonshine_ffi::MoonshineArch;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::is_valid_model_dir;

const MOONSHINE_WHEEL_URL: &str = "https://files.pythonhosted.org/packages/7f/07/aafde753e2819bc5dca333b45a90f3dad475a41da2c97ddd60ccc6e37479/moonshine_voice-0.1.6-py3-none-win_amd64.whl";
const MOONSHINE_WHEEL_SHA256: &str =
    "29a54f9249d41735db62b1f97272905cf114554f293c166f0f4f81655a4a2cfc";

const LLAMA_WIN_CPU_URL: &str = "https://github.com/ggml-org/llama.cpp/releases/download/b12855/llama-b12855-bin-win-cpu-x64.zip";
const LLAMA_WIN_CPU_SHA256: &str =
    "1779f4a2536035a2e0e83d8c405705dc335e656962da28ad0e2696563c4d9959";

const MOONSHINE_STREAMING_FILES: &[&str] = &[
    "adapter.ort",
    "cross_kv.ort",
    "decoder_kv.ort",
    "encoder.ort",
    "frontend.model.ort",
    "frontend.weights.ort",
    "streaming_config.json",
    "tokenizer.bin",
];

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum LlmModelId {
    #[default]
    #[serde(alias = "SmolLm2_135M")]
    Lfm25_350M,
}

impl LlmModelId {
    pub fn all() -> &'static [Self] {
        &[Self::Lfm25_350M]
    }

    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Lfm25_350M => "lfm2.5-350m-qad-q4_0",
        }
    }

    pub fn gguf_filename(self) -> &'static str {
        match self {
            Self::Lfm25_350M => "LFM2.5-350M-QAD-Q4_0.gguf",
        }
    }

    pub fn download_url(self) -> &'static str {
        match self {
            Self::Lfm25_350M => {
                "https://huggingface.co/LiquidAI/LFM2.5-350M-GGUF/resolve/main/LFM2.5-350M-QAD-Q4_0.gguf"
            }
        }
    }

    pub fn sha256(self) -> &'static str {
        match self {
            Self::Lfm25_350M => {
                "3d10b6ab8fc91a919534b9558e266255aca0bbc7f6d015963599aa9e74e05b1d"
            }
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Lfm25_350M => "Liquid LFM2.5 350M (QAD Q4_0)",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            Self::Lfm25_350M => "2026 Hybrid SLM · High instruction accuracy · Auto-swaps under 300 MB RAM",
        }
    }

    pub fn est_disk_mb(self) -> f64 {
        match self {
            Self::Lfm25_350M => 209.1,
        }
    }

    pub fn est_active_ram_mb(self) -> u64 {
        match self {
            Self::Lfm25_350M => 267,
        }
    }

    pub fn supports_coresident_with_tiny(self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogTarget {
    Speech(MoonshineArch),
    Llm(LlmModelId),
}

impl CatalogTarget {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Speech(arch) => speech_display_name(arch),
            Self::Llm(id) => id.display_name(),
        }
    }
}

pub fn speech_display_name(arch: MoonshineArch) -> &'static str {
    match arch {
        MoonshineArch::TinyStreaming => "Moonshine Tiny Streaming (English)",
        MoonshineArch::SmallStreaming => "Moonshine Small Streaming (English)",
        MoonshineArch::MediumStreaming => "Moonshine Medium Streaming (English)",
    }
}

pub fn speech_tagline(arch: MoonshineArch) -> &'static str {
    match arch {
        MoonshineArch::TinyStreaming => "Fastest · ~100 MB RAM · Fits alongside Ultra-Light AI under 300 MB",
        MoonshineArch::SmallStreaming => "Recommended · ~220 MB RAM · High accuracy; swaps cleanly with AI",
        MoonshineArch::MediumStreaming => "Highest accuracy · ~360 MB RAM · Exceeds 300 MB active budget",
    }
}

pub fn speech_est_disk_mb(arch: MoonshineArch) -> f64 {
    match arch {
        MoonshineArch::TinyStreaming => 43.3,
        MoonshineArch::SmallStreaming => 135.9,
        MoonshineArch::MediumStreaming => 256.8,
    }
}

pub fn speech_est_active_ram_mb(arch: MoonshineArch) -> u64 {
    match arch {
        MoonshineArch::TinyStreaming => 105,
        MoonshineArch::SmallStreaming => 220,
        MoonshineArch::MediumStreaming => 360,
    }
}

pub fn speech_fits_300mb_budget(arch: MoonshineArch) -> bool {
    !matches!(arch, MoonshineArch::MediumStreaming)
}

#[derive(Debug, Clone, PartialEq)]
pub struct LlmCatalogInfo {
    pub id: LlmModelId,
    pub path: PathBuf,
    pub available: bool,
    pub runtime_available: bool,
    pub size_mb: f64,
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub target: CatalogTarget,
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_mbps: f64,
}

#[derive(Debug, Clone)]
pub enum InstallOutcome {
    Completed(CatalogTarget),
    Cancelled(CatalogTarget),
    Failed(CatalogTarget, String),
}

pub fn local_app_data_root() -> Option<PathBuf> {
    ProjectDirs::from("com", "Murmur", "Murmur").map(|p| p.data_local_dir().to_path_buf())
}

/// Ordered candidate roots for reading existing models and vendor runtimes.
pub fn candidate_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        push_unique_root(&mut roots, cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(5) {
            push_unique_root(&mut roots, ancestor.to_path_buf());
        }
    }
    if let Some(app_data) = local_app_data_root() {
        push_unique_root(&mut roots, app_data);
    }
    roots
}

fn push_unique_root(roots: &mut Vec<PathBuf>, p: PathBuf) {
    if !roots.iter().any(|existing| existing == &p) {
        roots.push(p);
    }
}

/// Picks the best writable root for installing new models/runtimes:
/// prefers a repo/exe-local root that already has `models/` or `vendor/` (and is writable),
/// then cwd if it looks like a workspace (`Cargo.toml` or `models/`), then `%LOCALAPPDATA%\Murmur`.
pub fn writable_storage_root() -> PathBuf {
    for root in candidate_roots() {
        let looks_like_app_root = root.join("models").is_dir()
            || root.join("vendor").is_dir()
            || root.join("Cargo.toml").is_file();
        if looks_like_app_root && is_dir_writable(&root.join("models")) {
            return root;
        }
    }
    if let Some(app_data) = local_app_data_root()
        && is_dir_writable(&app_data.join("models"))
    {
        return app_data;
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn is_dir_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".murmur_write_probe");
    match File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn resolve_speech_model_dir(arch: MoonshineArch) -> Option<PathBuf> {
    let rel = Path::new(arch.default_dir_name());
    for root in candidate_roots() {
        let candidate = root.join(rel);
        if is_valid_model_dir(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn resolve_llm_model_file(id: LlmModelId) -> Option<PathBuf> {
    for root in candidate_roots() {
        let candidate = root
            .join("models")
            .join(id.dir_name())
            .join(id.gguf_filename());
        if candidate.is_file() && candidate.metadata().is_ok_and(|m| m.len() > 1024 * 1024) {
            return Some(candidate);
        }
    }
    None
}

pub fn resolve_llama_server_path() -> Option<PathBuf> {
    for root in candidate_roots() {
        let exe = root
            .join("vendor")
            .join("llama")
            .join("windows-x86_64")
            .join("llama-server.exe");
        if exe.is_file() {
            return Some(exe);
        }
    }
    None
}

pub fn is_moonshine_runtime_installed(explicit_lib_dir: Option<&Path>) -> bool {
    if let Some(p) = explicit_lib_dir
        && p.join("moonshine.dll").is_file()
        && p.join("onnxruntime.dll").is_file()
    {
        return true;
    }
    for root in candidate_roots() {
        let dir = root.join("vendor").join("moonshine").join("windows-x86_64");
        if dir.join("moonshine.dll").is_file() && dir.join("onnxruntime.dll").is_file() {
            return true;
        }
    }
    false
}

pub fn is_llm_ready(id: LlmModelId) -> bool {
    resolve_llm_model_file(id).is_some() && resolve_llama_server_path().is_some()
}

pub fn scan_llm_models() -> Vec<LlmCatalogInfo> {
    let runtime_available = resolve_llama_server_path().is_some();
    let default_root = writable_storage_root();
    LlmModelId::all()
        .iter()
        .map(|&id| {
            let found = resolve_llm_model_file(id);
            let available = found.is_some();
            let path = found.unwrap_or_else(|| {
                default_root
                    .join("models")
                    .join(id.dir_name())
                    .join(id.gguf_filename())
            });
            let size_mb = if available {
                path.metadata()
                    .map(|m| (m.len() as f64) / (1024.0 * 1024.0))
                    .unwrap_or(0.0)
            } else {
                0.0
            };
            LlmCatalogInfo {
                id,
                path,
                available,
                runtime_available,
                size_mb,
            }
        })
        .collect()
}

pub fn total_local_assets_disk_mb() -> f64 {
    let mut seen = Vec::new();
    let mut bytes = 0u64;
    for root in candidate_roots() {
        for sub in ["models", "vendor"] {
            let dir = root.join(sub);
            if dir.is_dir()
                && let Ok(canon) = fs::canonicalize(&dir)
                && !seen.contains(&canon)
            {
                seen.push(canon);
                bytes += dir_bytes_recursive(&dir);
            }
        }
    }
    (bytes as f64) / (1024.0 * 1024.0)
}

fn dir_bytes_recursive(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            sum += dir_bytes_recursive(&path);
        } else if let Ok(meta) = entry.metadata() {
            sum += meta.len();
        }
    }
    sum
}

pub fn install_catalog_target<F>(
    target: CatalogTarget,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> InstallOutcome
where
    F: FnMut(DownloadProgress),
{
    let root = writable_storage_root();
    match target {
        CatalogTarget::Speech(arch) => {
            if !is_moonshine_runtime_installed(None)
                && let Err(e) = ensure_moonshine_runtime(&root, target, cancel, &mut on_progress)
            {
                return outcome_from_err(target, e);
            }
            if let Err(e) = install_moonshine_model(&root, arch, cancel, &mut on_progress) {
                return outcome_from_err(target, e);
            }
            InstallOutcome::Completed(target)
        }
        CatalogTarget::Llm(id) => {
            if resolve_llama_server_path().is_none()
                && let Err(e) = ensure_llama_runtime(&root, target, cancel, &mut on_progress)
            {
                return outcome_from_err(target, e);
            }
            if let Err(e) = install_llm_model(&root, id, cancel, &mut on_progress) {
                return outcome_from_err(target, e);
            }
            InstallOutcome::Completed(target)
        }
    }
}

pub fn uninstall_catalog_target(
    target: CatalogTarget,
    remove_unused_llama_runtime: bool,
) -> Result<(), String> {
    match target {
        CatalogTarget::Speech(arch) => {
            let rel = Path::new(arch.default_dir_name());
            for root in candidate_roots() {
                let dir = root.join(rel);
                if dir.is_dir() {
                    fs::remove_dir_all(&dir).map_err(|e| format!("Failed removing {}: {e}", dir.display()))?;
                }
            }
            Ok(())
        }
        CatalogTarget::Llm(id) => {
            for root in candidate_roots() {
                let dir = root.join("models").join(id.dir_name());
                if dir.is_dir() {
                    fs::remove_dir_all(&dir).map_err(|e| format!("Failed removing {}: {e}", dir.display()))?;
                }
            }
            if remove_unused_llama_runtime {
                let any_left = LlmModelId::all()
                    .iter()
                    .any(|&other| resolve_llm_model_file(other).is_some());
                if !any_left {
                    for root in candidate_roots() {
                        let llama_dir = root.join("vendor").join("llama");
                        if llama_dir.is_dir() {
                            let _ = fs::remove_dir_all(&llama_dir);
                        }
                    }
                }
            }
            Ok(())
        }
    }
}

fn outcome_from_err(target: CatalogTarget, err: InstallErr) -> InstallOutcome {
    match err {
        InstallErr::Cancelled => InstallOutcome::Cancelled(target),
        InstallErr::Msg(m) => InstallOutcome::Failed(target, m),
    }
}

enum InstallErr {
    Cancelled,
    Msg(String),
}

fn ensure_moonshine_runtime<F>(
    root: &Path,
    target: CatalogTarget,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(), InstallErr>
where
    F: FnMut(DownloadProgress),
{
    let vendor_dir = root.join("vendor").join("moonshine").join("windows-x86_64");
    fs::create_dir_all(&vendor_dir).map_err(|e| InstallErr::Msg(e.to_string()))?;
    let wheel_path = vendor_dir.join("moonshine_voice.whl");

    download_file_checked(
        MOONSHINE_WHEEL_URL,
        &wheel_path,
        Some(MOONSHINE_WHEEL_SHA256),
        target,
        "Downloading Speech Runtime",
        cancel,
        on_progress,
    )?;

    on_progress(DownloadProgress {
        target,
        stage: "Extracting Speech DLLs...".into(),
        downloaded_bytes: 1,
        total_bytes: 1,
        speed_mbps: 0.0,
    });

    let res = extract_zip_entries(
        &wheel_path,
        &vendor_dir,
        &["moonshine.dll", "onnxruntime.dll"],
        false,
    );
    let _ = fs::remove_file(&wheel_path);
    res.map_err(InstallErr::Msg)
}

fn ensure_llama_runtime<F>(
    root: &Path,
    target: CatalogTarget,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(), InstallErr>
where
    F: FnMut(DownloadProgress),
{
    let vendor_dir = root.join("vendor").join("llama").join("windows-x86_64");
    fs::create_dir_all(&vendor_dir).map_err(|e| InstallErr::Msg(e.to_string()))?;
    let zip_path = vendor_dir.join("llama-win-cpu-x64.zip");

    download_file_checked(
        LLAMA_WIN_CPU_URL,
        &zip_path,
        Some(LLAMA_WIN_CPU_SHA256),
        target,
        "Downloading Local AI Engine (~24 MB)",
        cancel,
        on_progress,
    )?;

    on_progress(DownloadProgress {
        target,
        stage: "Extracting Local AI Engine...".into(),
        downloaded_bytes: 1,
        total_bytes: 1,
        speed_mbps: 0.0,
    });

    let res = extract_zip_entries(&zip_path, &vendor_dir, &["llama-server.exe"], true);
    let _ = fs::remove_file(&zip_path);
    res.map_err(InstallErr::Msg)
}

fn install_moonshine_model<F>(
    root: &Path,
    arch: MoonshineArch,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(), InstallErr>
where
    F: FnMut(DownloadProgress),
{
    let model_slug = match arch {
        MoonshineArch::TinyStreaming => "tiny-streaming-en",
        MoonshineArch::SmallStreaming => "small-streaming-en",
        MoonshineArch::MediumStreaming => "medium-streaming-en",
    };
    let dest_dir = root.join(arch.default_dir_name());
    fs::create_dir_all(&dest_dir).map_err(|e| InstallErr::Msg(e.to_string()))?;

    let total_files = MOONSHINE_STREAMING_FILES.len();
    for (idx, file_name) in MOONSHINE_STREAMING_FILES.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(InstallErr::Cancelled);
        }
        let dest_file = dest_dir.join(file_name);
        if dest_file.is_file() && dest_file.metadata().is_ok_and(|m| m.len() > 0) {
            continue;
        }
        let url = format!(
            "https://download.moonshine.ai/model/{model_slug}/quantized_26_11_02/{file_name}"
        );
        let stage = format!("Downloading {file_name} ({}/{total_files})", idx + 1);
        download_file_checked(
            &url,
            &dest_file,
            None,
            CatalogTarget::Speech(arch),
            &stage,
            cancel,
            on_progress,
        )?;
    }

    if !is_valid_model_dir(&dest_dir) {
        return Err(InstallErr::Msg(
            "Model files incomplete after download".into(),
        ));
    }
    Ok(())
}

fn install_llm_model<F>(
    root: &Path,
    id: LlmModelId,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(), InstallErr>
where
    F: FnMut(DownloadProgress),
{
    let dest_dir = root.join("models").join(id.dir_name());
    fs::create_dir_all(&dest_dir).map_err(|e| InstallErr::Msg(e.to_string()))?;
    let dest_file = dest_dir.join(id.gguf_filename());
    let stage = format!("Downloading {}", id.display_name());
    download_file_checked(
        id.download_url(),
        &dest_file,
        Some(id.sha256()),
        CatalogTarget::Llm(id),
        &stage,
        cancel,
        on_progress,
    )
}

fn download_file_checked<F>(
    url: &str,
    dest: &Path,
    expected_sha256: Option<&str>,
    target: CatalogTarget,
    stage: &str,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(), InstallErr>
where
    F: FnMut(DownloadProgress),
{
    if dest.is_file() {
        if let Some(expected) = expected_sha256 {
            if verify_file_sha256(dest, expected).is_ok_and(|ok| ok) {
                return Ok(());
            }
        } else if dest.metadata().is_ok_and(|m| m.len() > 0) {
            return Ok(());
        }
    }

    let part_path = dest.with_extension("part");
    let _ = fs::remove_file(&part_path);

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(45))
        .build();
    let resp = agent
        .get(url)
        .set("User-Agent", "Murmur/0.1")
        .call()
        .map_err(|e| InstallErr::Msg(format!("Download error: {e}")))?;

    let total_bytes = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);

    let mut reader = resp.into_reader();
    let mut out = File::create(&part_path).map_err(|e| InstallErr::Msg(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let started = Instant::now();
    let mut last_emit = Instant::now();

    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(out);
            let _ = fs::remove_file(&part_path);
            return Err(InstallErr::Cancelled);
        }
        let n = reader.read(&mut buf).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            InstallErr::Msg(format!("Stream read error: {e}"))
        })?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            InstallErr::Msg(e.to_string())
        })?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;

        if last_emit.elapsed().as_millis() >= 90 {
            let elapsed = started.elapsed().as_secs_f64().max(0.05);
            let speed_mbps = (downloaded as f64 / (1024.0 * 1024.0)) / elapsed;
            on_progress(DownloadProgress {
                target,
                stage: stage.to_string(),
                downloaded_bytes: downloaded,
                total_bytes,
                speed_mbps,
            });
            last_emit = Instant::now();
        }
    }
    out.flush().map_err(|e| InstallErr::Msg(e.to_string()))?;
    drop(out);

    if let Some(expected) = expected_sha256 {
        let actual = format!("{:x}", hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&part_path);
            return Err(InstallErr::Msg(format!(
                "Checksum mismatch for {}: expected {expected}, got {actual}",
                dest.file_name().and_then(|n| n.to_str()).unwrap_or("file")
            )));
        }
    }

    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&part_path, dest).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        InstallErr::Msg(e.to_string())
    })?;

    let elapsed = started.elapsed().as_secs_f64().max(0.05);
    on_progress(DownloadProgress {
        target,
        stage: stage.to_string(),
        downloaded_bytes: downloaded,
        total_bytes: total_bytes.max(downloaded),
        speed_mbps: (downloaded as f64 / (1024.0 * 1024.0)) / elapsed,
    });
    Ok(())
}

fn verify_file_sha256(path: &Path, expected_hex: &str) -> std::io::Result<bool> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = format!("{:x}", hasher.finalize());
    Ok(actual.eq_ignore_ascii_case(expected_hex))
}

fn extract_zip_entries(
    zip_path: &Path,
    dest_dir: &Path,
    exact_leaves: &[&str],
    include_all_dlls: bool,
) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let Some(leaf) = Path::new(entry.name())
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string)
        else {
            continue;
        };
        let want = exact_leaves.iter().any(|&w| leaf.eq_ignore_ascii_case(w))
            || (include_all_dlls && leaf.to_ascii_lowercase().ends_with(".dll"));
        if !want {
            continue;
        }
        let out_path = dest_dir.join(&leaf);
        let mut out = File::create(&out_path).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_sha256_matches_and_rejects_mismatch() {
        let tmp = std::env::temp_dir().join(format!("murmur_sha_test_{}.bin", std::process::id()));
        fs::write(&tmp, b"murmur-local-ai").unwrap();
        let expected = format!("{:x}", Sha256::digest(b"murmur-local-ai"));
        assert!(verify_file_sha256(&tmp, &expected).unwrap());
        assert!(!verify_file_sha256(&tmp, "0000").unwrap());
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn llm_catalog_metadata_respects_300mb_budget_flags() {
        assert!(!LlmModelId::Lfm25_350M.supports_coresident_with_tiny());
        assert!(speech_fits_300mb_budget(MoonshineArch::TinyStreaming));
        assert!(speech_fits_300mb_budget(MoonshineArch::SmallStreaming));
        assert!(!speech_fits_300mb_budget(MoonshineArch::MediumStreaming));
    }
}

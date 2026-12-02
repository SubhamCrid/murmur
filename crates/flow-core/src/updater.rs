use std::cmp::Ordering as CmpOrdering;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model_catalog::local_app_data_root;
use crate::updater_pubkey::RELEASE_SIGNING_PUBKEY_HEX;

pub const GITHUB_OWNER: &str = "SubhamCrid";
pub const GITHUB_REPO: &str = "murmur";
pub const PLATFORM_NAME: &str = "windows";
pub const TAG_PREFIX: &str = "windows-v";

const UPDATE_MUTEX_NAME: &str = "Local\\MurmurUpdateMutex";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    pub fn parse(input: &str) -> Result<Self, String> {
        let trimmed = input.trim().trim_start_matches('v');
        let (core, pre) = match trimmed.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
            Some((_, _)) => return Err(format!("invalid prerelease in version '{input}'")),
            None => (trimmed, None),
        };
        let mut parts = core.split('.');
        let major = parts
            .next()
            .ok_or_else(|| format!("missing major in '{input}'"))?
            .parse::<u64>()
            .map_err(|_| format!("invalid major in '{input}'"))?;
        let minor = parts
            .next()
            .ok_or_else(|| format!("missing minor in '{input}'"))?
            .parse::<u64>()
            .map_err(|_| format!("invalid minor in '{input}'"))?;
        let patch = parts
            .next()
            .ok_or_else(|| format!("missing patch in '{input}'"))?
            .parse::<u64>()
            .map_err(|_| format!("invalid patch in '{input}'"))?;
        if parts.next().is_some() {
            return Err(format!("too many version components in '{input}'"));
        }
        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl std::fmt::Display for SemVer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.pre {
            Some(pre) => write!(f, "{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => CmpOrdering::Equal,
                (None, Some(_)) => CmpOrdering::Greater,
                (Some(_), None) => CmpOrdering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseAsset {
    pub file_name: String,
    pub download_url: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseAssets {
    pub exe: ReleaseAsset,
    pub zip: ReleaseAsset,
    pub setup: ReleaseAsset,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseManifest {
    pub version: String,
    pub tag: String,
    pub published_at: String,
    pub min_supported_version: String,
    pub is_critical: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_critical_version: Option<String>,
    pub changelog: String,
    pub assets: ReleaseAssets,
    pub signature: String,
}

pub fn is_manifest_critical_for(manifest: &ReleaseManifest, current_ver: &str) -> bool {
    if manifest.is_critical {
        return true;
    }
    if let Some(crit_str) = manifest.last_critical_version.as_deref()
        && let (Ok(cur), Ok(crit)) = (SemVer::parse(current_ver), SemVer::parse(crit_str))
    {
        return cur < crit;
    }
    false
}

pub fn canonical_signing_payload(manifest: &ReleaseManifest) -> String {
    format!(
        "murmur-release-v1\n\
         platform={PLATFORM_NAME}\n\
         version={}\n\
         tag={}\n\
         published_at={}\n\
         min_supported_version={}\n\
         is_critical={}\n\
         last_critical_version={}\n\
         exe={}:{}:{}\n\
         zip={}:{}:{}\n\
         setup={}:{}:{}",
        manifest.version,
        manifest.tag,
        manifest.published_at,
        manifest.min_supported_version,
        manifest.is_critical,
        manifest.last_critical_version.as_deref().unwrap_or(""),
        manifest.assets.exe.file_name,
        manifest.assets.exe.size_bytes,
        manifest.assets.exe.sha256.to_ascii_lowercase(),
        manifest.assets.zip.file_name,
        manifest.assets.zip.size_bytes,
        manifest.assets.zip.sha256.to_ascii_lowercase(),
        manifest.assets.setup.file_name,
        manifest.assets.setup.size_bytes,
        manifest.assets.setup.sha256.to_ascii_lowercase(),
    )
}

pub fn verify_manifest_signature(manifest: &ReleaseManifest, pubkey_hex: &str) -> Result<(), String> {
    let pk_bytes = decode_hex_fixed::<32>(pubkey_hex)
        .map_err(|e| format!("invalid embedded release public key: {e}"))?;
    if pk_bytes.iter().all(|&b| b == 0) {
        return Err("release signing public key is not configured".to_string());
    }
    let sig_bytes = decode_hex_fixed::<64>(&manifest.signature)
        .map_err(|e| format!("invalid manifest signature encoding: {e}"))?;

    let verifying_key = VerifyingKey::from_bytes(&pk_bytes)
        .map_err(|e| format!("invalid Ed25519 public key: {e}"))?;
    let signature = Signature::from_bytes(&sig_bytes);
    let payload = canonical_signing_payload(manifest);

    verifying_key
        .verify(payload.as_bytes(), &signature)
        .map_err(|_| "manifest Ed25519 signature verification failed".to_string())
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    Available,
    UpToDate,
    Downloading,
    Downloaded,
    Installing,
    RolledBack,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UpdateStateSnapshot {
    pub status: UpdateStatus,
    pub current_version: String,
    pub available_version: Option<String>,
    pub changelog: Option<String>,
    pub is_critical: bool,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
    pub speed_mbps: f64,
    pub staged_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_sha256: Option<String>,
    pub release_url: Option<String>,
    pub last_checked_unix: Option<u64>,
    pub rolled_back_from: Option<String>,
    pub error: Option<String>,
}

impl Default for UpdateStateSnapshot {
    fn default() -> Self {
        Self {
            status: UpdateStatus::Idle,
            current_version: current_version().to_string(),
            available_version: None,
            changelog: None,
            is_critical: false,
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: 0,
            speed_mbps: 0.0,
            staged_path: None,
            staged_sha256: None,
            release_url: None,
            last_checked_unix: None,
            rolled_back_from: None,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    Installed,
    Portable,
}

impl InstallMode {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Installed => "Installed (Per-User)",
            Self::Portable => "Portable",
        }
    }
}

pub fn installed_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("Programs").join("Murmur");
    }
    local_app_data_root()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("bin")
}

pub fn detect_install_mode() -> InstallMode {
    let Ok(exe) = std::env::current_exe() else {
        return InstallMode::Portable;
    };
    let inst = installed_dir();
    if exe
        .parent()
        .is_some_and(|p| paths_equal_case_insensitive(p, &inst))
    {
        return InstallMode::Installed;
    }
    InstallMode::Portable
}

pub fn updates_dir() -> PathBuf {
    local_app_data_root()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("updates")
}

pub fn staged_binary_path(version: &str) -> PathBuf {
    updates_dir().join(format!("murmur-staged-v{version}.exe"))
}

pub fn staged_manifest_path(version: &str) -> PathBuf {
    updates_dir().join(format!("murmur-staged-v{version}.manifest.json"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdateInfo {
    pub version: String,
    pub path: PathBuf,
    pub sha256: String,
}

pub fn update_journal_path() -> PathBuf {
    updates_dir().join("update_journal.json")
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum JournalState {
    #[default]
    Idle,
    PendingVerification,
    Committed,
    RolledBack,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UpdateJournal {
    pub state: JournalState,
    pub target_version: Option<String>,
    pub previous_version: Option<String>,
    pub target_exe: Option<PathBuf>,
    pub backup_exe: Option<PathBuf>,
    pub attempt_count: u32,
    pub updated_at_unix: u64,
    pub last_error: Option<String>,
    pub last_rolled_back_version: Option<String>,
    pub blacklisted_versions: Vec<String>,
}

impl UpdateJournal {
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn load() -> Self {
        Self::load_from(&update_journal_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create updates directory: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize update journal: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("failed to write journal temp file: {e}"))?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path).map_err(|e| format!("failed to commit journal file: {e}"))?;
        Ok(())
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&update_journal_path())
    }

    pub fn is_blacklisted(&self, version: &str) -> bool {
        self.blacklisted_versions.iter().any(|v| v == version)
    }

    pub fn blacklist_version(&mut self, version: &str) {
        if !self.is_blacklisted(version) {
            self.blacklisted_versions.push(version.to_string());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalAction {
    Continue,
    RollbackRequired {
        failed_version: String,
        previous_version: String,
        target_exe: PathBuf,
        backup_exe: PathBuf,
    },
}

pub fn check_and_advance_update_journal_at(
    journal_path: &Path,
    current_ver: &str,
) -> JournalAction {
    let mut journal = UpdateJournal::load_from(journal_path);
    if journal.state != JournalState::PendingVerification {
        return JournalAction::Continue;
    }
    if journal.target_version.as_deref() != Some(current_ver) {
        return JournalAction::Continue;
    }

    if journal.attempt_count >= 2
        && let (Some(target_exe), Some(backup_exe)) =
            (journal.target_exe.clone(), journal.backup_exe.clone())
        && backup_exe.is_file()
    {
        let prev = journal
            .previous_version
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        return JournalAction::RollbackRequired {
            failed_version: current_ver.to_string(),
            previous_version: prev,
            target_exe,
            backup_exe,
        };
    }

    journal.attempt_count = journal.attempt_count.saturating_add(1);
    journal.updated_at_unix = unix_now_secs();
    let _ = journal.save_to(journal_path);
    JournalAction::Continue
}

pub fn check_and_advance_update_journal() -> JournalAction {
    check_and_advance_update_journal_at(&update_journal_path(), current_version())
}

pub fn pending_upgrade_previous_version() -> Option<String> {
    let journal = UpdateJournal::load();
    if journal.state == JournalState::PendingVerification
        && journal.target_version.as_deref() == Some(current_version())
    {
        return journal.previous_version;
    }
    None
}

pub fn commit_update_journal_at(
    journal_path: &Path,
    updates_root: &Path,
    current_ver: &str,
    db_path: Option<&Path>,
) {
    let mut journal = UpdateJournal::load_from(journal_path);
    let was_pending = journal.state == JournalState::PendingVerification
        && journal.target_version.as_deref() == Some(current_ver);

    let target_exe = journal
        .target_exe
        .clone()
        .or_else(|| std::env::current_exe().ok());

    if was_pending {
        journal.state = JournalState::Committed;
        journal.attempt_count = 0;
        journal.last_error = None;
        journal.updated_at_unix = unix_now_secs();
        let _ = journal.save_to(journal_path);
    }

    cleanup_stale_update_artifacts_in(
        updates_root,
        target_exe.as_deref(),
        db_path,
        journal.state != JournalState::PendingVerification,
    );
}

pub fn commit_update_journal(db_path: Option<&Path>) {
    commit_update_journal_at(&update_journal_path(), &updates_dir(), current_version(), db_path);
}

pub fn cleanup_stale_update_artifacts_in(
    updates_root: &Path,
    target_exe: Option<&Path>,
    db_path: Option<&Path>,
    clean_backups: bool,
) {
    if clean_backups && let Some(exe) = target_exe {
        let old_path = exe.with_file_name(format!(
            "{}.old",
            exe.file_name().and_then(|n| n.to_str()).unwrap_or("murmur.exe")
        ));
        let new_path = exe.with_file_name(format!(
            "{}.new",
            exe.file_name().and_then(|n| n.to_str()).unwrap_or("murmur.exe")
        ));
        let _ = fs::remove_file(old_path);
        let _ = fs::remove_file(new_path);
    }

    if clean_backups && let Some(db) = db_path && let Some(db_dir) = db.parent() {
        let db_name = db
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("murmur.db");
        let prefix = format!("{db_name}.pre-v");
        if let Ok(entries) = fs::read_dir(db_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Some(name) = p.file_name().and_then(|n| n.to_str())
                    && name.starts_with(&prefix)
                    && name.ends_with(".bak")
                {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }

    if clean_backups && let Ok(entries) = fs::read_dir(updates_root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                && name.starts_with("murmur-staged-v")
                && (name.ends_with(".exe")
                    || name.ends_with(".part")
                    || name.ends_with(".manifest.json"))
            {
                let _ = fs::remove_file(p);
            }
        }
    }
}

pub fn find_ready_staged_update(current_ver: &str) -> Option<StagedUpdateInfo> {
    find_ready_staged_update_in(
        &updates_dir(),
        &update_journal_path(),
        current_ver,
        RELEASE_SIGNING_PUBKEY_HEX,
    )
}

pub fn find_ready_staged_update_in(
    updates_root: &Path,
    journal_path: &Path,
    current_ver: &str,
    pubkey_hex: &str,
) -> Option<StagedUpdateInfo> {
    let journal = UpdateJournal::load_from(journal_path);
    let current = SemVer::parse(current_ver).ok()?;
    let Ok(entries) = fs::read_dir(updates_root) else {
        return None;
    };
    let mut best: Option<(SemVer, StagedUpdateInfo)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(ver_str) = name
            .strip_prefix("murmur-staged-v")
            .and_then(|s| s.strip_suffix(".exe"))
        else {
            continue;
        };
        if journal.is_blacklisted(ver_str) {
            continue;
        }
        let Ok(ver) = SemVer::parse(ver_str) else {
            continue;
        };
        if ver <= current {
            continue;
        }
        let manifest_path = updates_root.join(format!("murmur-staged-v{ver_str}.manifest.json"));
        let verified_sha = verify_staged_pair(&path, &manifest_path, ver_str, pubkey_hex);
        let Some(sha256) = verified_sha else {
            let _ = fs::remove_file(&path);
            let _ = fs::remove_file(&manifest_path);
            continue;
        };
        if best.as_ref().is_none_or(|(b, _)| ver > *b) {
            best = Some((
                ver,
                StagedUpdateInfo {
                    version: ver_str.to_string(),
                    path,
                    sha256,
                },
            ));
        }
    }
    best.map(|(_, info)| info)
}

fn verify_staged_pair(
    exe_path: &Path,
    manifest_path: &Path,
    expected_ver: &str,
    pubkey_hex: &str,
) -> Option<String> {
    let raw = fs::read_to_string(manifest_path).ok()?;
    let manifest: ReleaseManifest = serde_json::from_str(&raw).ok()?;
    if manifest.version != expected_ver {
        return None;
    }
    verify_manifest_signature(&manifest, pubkey_hex).ok()?;
    let actual_sha = sha256_file(exe_path).ok()?;
    if !actual_sha.eq_ignore_ascii_case(&manifest.assets.exe.sha256) {
        return None;
    }
    Some(manifest.assets.exe.sha256)
}

pub fn fetch_latest_manifest() -> Result<ReleaseManifest, String> {
    fetch_latest_manifest_with_pubkey(RELEASE_SIGNING_PUBKEY_HEX)
}

pub fn fetch_latest_manifest_with_pubkey(pubkey_hex: &str) -> Result<ReleaseManifest, String> {
    let ts = unix_now_secs();
    let urls = [
        format!(
            "https://raw.githubusercontent.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases/{PLATFORM_NAME}/latest.json?t={ts}"
        ),
        format!(
            "https://cdn.jsdelivr.net/gh/{GITHUB_OWNER}/{GITHUB_REPO}@releases/{PLATFORM_NAME}/latest.json?t={ts}"
        ),
    ];

    let mut errors = Vec::new();
    for url in &urls {
        match fetch_and_verify_manifest_url(url, pubkey_hex) {
            Ok(m) => return Ok(m),
            Err(e) => errors.push(format!("{url}: {e}")),
        }
    }

    match fetch_manifest_via_github_releases_api(pubkey_hex) {
        Ok(m) => Ok(m),
        Err(e) => {
            errors.push(format!("GitHub Releases API: {e}"));
            Err(format!("all update mirrors failed: {}", errors.join(" | ")))
        }
    }
}

fn fetch_and_verify_manifest_url(url: &str, pubkey_hex: &str) -> Result<ReleaseManifest, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .build();

    let resp = agent
        .get(url)
        .set("Cache-Control", "no-cache, no-store, must-revalidate")
        .set("Pragma", "no-cache")
        .set("User-Agent", &format!("Murmur/{}", current_version()))
        .call()
        .map_err(|e| format!("HTTP request failed: {e}"))?;

    let manifest: ReleaseManifest = resp
        .into_json()
        .map_err(|e| format!("invalid manifest JSON: {e}"))?;

    verify_manifest_signature(&manifest, pubkey_hex)?;
    SemVer::parse(&manifest.version)?;
    if let Some(crit) = manifest.last_critical_version.as_deref() {
        SemVer::parse(crit)?;
    }
    Ok(manifest)
}

fn fetch_manifest_via_github_releases_api(pubkey_hex: &str) -> Result<ReleaseManifest, String> {
    let api_url =
        format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases?per_page=10");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .build();

    let resp = agent
        .get(&api_url)
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", &format!("Murmur/{}", current_version()))
        .call()
        .map_err(|e| format!("GitHub API failed: {e}"))?;

    let releases: Vec<serde_json::Value> = resp
        .into_json()
        .map_err(|e| format!("invalid GitHub API JSON: {e}"))?;

    for rel in releases {
        if rel.get("draft").and_then(|v| v.as_bool()).unwrap_or(false)
            || rel
                .get("prerelease")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        {
            continue;
        }
        let Some(tag) = rel.get("tag_name").and_then(|v| v.as_str()) else {
            continue;
        };
        if !tag.starts_with(TAG_PREFIX) {
            continue;
        }
        if let Some(assets) = rel.get("assets").and_then(|v| v.as_array()) {
            for asset in assets {
                let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if name == "windows-latest.json"
                    && let Some(dl) = asset.get("browser_download_url").and_then(|v| v.as_str())
                {
                    return fetch_and_verify_manifest_url(dl, pubkey_hex);
                }
            }
        }
    }

    Err("no signed Windows release manifest found on GitHub Releases".to_string())
}

pub fn check_target_dir_writable(target_exe: &Path) -> Result<(), String> {
    let Some(dir) = target_exe.parent() else {
        return Err("cannot determine Murmur installation directory".to_string());
    };
    fs::create_dir_all(dir)
        .map_err(|e| format!("target directory '{}' is not accessible: {e}", dir.display()))?;
    let probe = dir.join(".murmur_update_write_probe");
    match File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(format!(
            "Murmur directory '{}' is read-only ({e}); move Murmur to a user-writable folder or run elevated",
            dir.display()
        )),
    }
}

pub fn required_disk_bytes(asset_size_bytes: u64) -> u64 {
    asset_size_bytes.saturating_mul(5) / 2
}

pub fn check_disk_space_for_update(dir: &Path, asset_size_bytes: u64) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("failed to prepare updates folder: {e}"))?;
    let required = required_disk_bytes(asset_size_bytes);
    if let Some(free) = available_disk_bytes(dir)
        && free < required
    {
        return Err(format!(
            "insufficient disk space in '{}': need {:.1} MB free, have {:.1} MB",
            dir.display(),
            required as f64 / (1024.0 * 1024.0),
            free as f64 / (1024.0 * 1024.0)
        ));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn available_disk_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;

    let wide: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_available = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_available),
            None,
            None,
        )
    };
    ok.ok().map(|()| free_available)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn available_disk_bytes(_dir: &Path) -> Option<u64> {
    None
}

#[derive(Debug, Clone)]
pub struct UpdateDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
    pub speed_mbps: f64,
}

pub fn download_update_binary<F>(
    manifest: &ReleaseManifest,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(UpdateDownloadProgress),
{
    let updates_root = updates_dir();
    check_disk_space_for_update(&updates_root, manifest.assets.exe.size_bytes)?;

    if let Ok(exe) = std::env::current_exe() {
        check_target_dir_writable(&exe)?;
    }

    let final_path = staged_binary_path(&manifest.version);
    let manifest_path = staged_manifest_path(&manifest.version);
    if final_path.is_file()
        && let Ok(hash) = sha256_file(&final_path)
        && hash.eq_ignore_ascii_case(&manifest.assets.exe.sha256)
    {
        write_staged_manifest(&manifest_path, manifest)?;
        return Ok(final_path);
    }

    let part_path = updates_root.join(format!("murmur-staged-v{}.exe.part", manifest.version));
    let _ = fs::remove_file(&part_path);

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build();

    let resp = agent
        .get(&manifest.assets.exe.download_url)
        .set("User-Agent", &format!("Murmur/{}", current_version()))
        .call()
        .map_err(|e| format!("update download failed: {e}"))?;

    let header_len = resp
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(manifest.assets.exe.size_bytes);
    let total_bytes = header_len.max(manifest.assets.exe.size_bytes);

    let mut reader = resp.into_reader();
    let mut file =
        File::create(&part_path).map_err(|e| format!("failed to create staged file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let started = Instant::now();
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err("download cancelled".to_string());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("download read failed: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("staged write failed: {e}"))?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;

        if last_emit.elapsed() >= Duration::from_millis(120) {
            let secs = started.elapsed().as_secs_f64().max(0.05);
            let speed_mbps = (downloaded as f64 / (1024.0 * 1024.0)) / secs;
            let percent = downloaded
                .saturating_mul(100)
                .checked_div(total_bytes)
                .map_or(0, |p| p.min(99) as u8);
            on_progress(UpdateDownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes,
                percent,
                speed_mbps,
            });
            last_emit = Instant::now();
        }
    }

    file.sync_all()
        .map_err(|e| format!("failed to flush staged binary: {e}"))?;
    drop(file);

    if manifest.assets.exe.size_bytes > 0 && downloaded != manifest.assets.exe.size_bytes {
        let _ = fs::remove_file(&part_path);
        return Err(format!(
            "downloaded size mismatch: expected {} bytes, got {downloaded}",
            manifest.assets.exe.size_bytes
        ));
    }

    let actual_sha256 = hex_encode(&hasher.finalize());
    if !actual_sha256.eq_ignore_ascii_case(&manifest.assets.exe.sha256) {
        let _ = fs::remove_file(&part_path);
        return Err(format!(
            "SHA-256 verification failed: expected {}, got {actual_sha256}",
            manifest.assets.exe.sha256
        ));
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path)
        .map_err(|e| format!("failed to finalize staged binary: {e}"))?;
    write_staged_manifest(&manifest_path, manifest)?;

    on_progress(UpdateDownloadProgress {
        downloaded_bytes: downloaded,
        total_bytes: downloaded,
        percent: 100,
        speed_mbps: (downloaded as f64 / (1024.0 * 1024.0))
            / started.elapsed().as_secs_f64().max(0.05),
    });

    Ok(final_path)
}

fn write_staged_manifest(path: &Path, manifest: &ReleaseManifest) -> Result<(), String> {
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("failed to serialize staged manifest: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("failed to write staged manifest: {e}"))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| format!("failed to commit staged manifest: {e}"))?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelaunchMode {
    None,
    Daemon,
    DaemonAndUi,
}

pub fn spawn_apply_update(
    staged_exe: &Path,
    target_exe: &Path,
    new_version: &str,
    expected_sha256: Option<&str>,
    relaunch: RelaunchMode,
) -> Result<(), String> {
    if !staged_exe.is_file() {
        return Err(format!(
            "staged update binary not found at '{}'",
            staged_exe.display()
        ));
    }
    check_target_dir_writable(target_exe)?;

    let mut cmd = Command::new(staged_exe);
    cmd.arg("--apply-update")
        .arg("--target")
        .arg(target_exe)
        .arg("--pid")
        .arg(std::process::id().to_string())
        .arg("--prev-version")
        .arg(current_version())
        .arg("--new-version")
        .arg(new_version);

    if let Some(sha) = expected_sha256 {
        cmd.arg("--sha256").arg(sha);
    }
    match relaunch {
        RelaunchMode::None => {
            cmd.arg("--no-relaunch");
        }
        RelaunchMode::Daemon => {
            cmd.arg("--relaunch");
        }
        RelaunchMode::DaemonAndUi => {
            cmd.arg("--relaunch-ui");
        }
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }

    cmd.spawn()
        .map_err(|e| format!("failed to launch updater helper: {e}"))?;
    Ok(())
}

pub fn spawn_rollback_update(
    backup_exe: &Path,
    target_exe: &Path,
    failed_version: &str,
    previous_version: &str,
) -> Result<(), String> {
    let mut cmd = Command::new(backup_exe);
    cmd.arg("--rollback-update")
        .arg("--target")
        .arg(target_exe)
        .arg("--pid")
        .arg(std::process::id().to_string())
        .arg("--failed-version")
        .arg(failed_version)
        .arg("--prev-version")
        .arg(previous_version);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }

    cmd.spawn()
        .map_err(|e| format!("failed to launch rollback helper: {e}"))?;
    Ok(())
}

pub fn run_apply_update_cli(args: &[String]) -> Result<(), String> {
    let target_exe = PathBuf::from(
        arg_value(args, "--target").ok_or_else(|| "missing --target argument".to_string())?,
    );
    let wait_pid = arg_value(args, "--pid")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let prev_version = arg_value(args, "--prev-version")
        .unwrap_or_else(|| "0.0.0".to_string());
    let new_version = arg_value(args, "--new-version")
        .unwrap_or_else(|| current_version().to_string());
    let expected_sha = arg_value(args, "--sha256");

    let relaunch = if args.iter().any(|a| a == "--relaunch-ui") {
        RelaunchMode::DaemonAndUi
    } else if args.iter().any(|a| a == "--no-relaunch") {
        RelaunchMode::None
    } else {
        RelaunchMode::Daemon
    };

    let self_exe =
        std::env::current_exe().map_err(|e| format!("cannot resolve staged exe path: {e}"))?;

    let _mutex = acquire_update_mutex(Duration::from_secs(10))?;
    wait_for_pid_exit(wait_pid, Duration::from_secs(15));
    wait_for_target_processes_exit(&target_exe, std::process::id(), Duration::from_secs(15));

    let backup_exe = atomic_swap_binary(&self_exe, &target_exe, expected_sha.as_deref())?;

    let mut journal = UpdateJournal::load();
    journal.state = JournalState::PendingVerification;
    journal.target_version = Some(new_version.clone());
    journal.previous_version = Some(prev_version);
    journal.target_exe = Some(target_exe.clone());
    journal.backup_exe = Some(backup_exe);
    journal.attempt_count = 0;
    journal.updated_at_unix = unix_now_secs();
    journal.last_error = None;
    let _ = journal.save();

    sync_installed_registry_metadata(&target_exe, &new_version);
    relaunch_target(&target_exe, relaunch);
    Ok(())
}

pub fn run_rollback_update_cli(args: &[String]) -> Result<(), String> {
    let target_exe = PathBuf::from(
        arg_value(args, "--target").ok_or_else(|| "missing --target argument".to_string())?,
    );
    let wait_pid = arg_value(args, "--pid")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let failed_version = arg_value(args, "--failed-version").unwrap_or_default();
    let prev_version = arg_value(args, "--prev-version")
        .unwrap_or_else(|| current_version().to_string());

    let self_exe =
        std::env::current_exe().map_err(|e| format!("cannot resolve backup exe path: {e}"))?;

    let _mutex = acquire_update_mutex(Duration::from_secs(10))?;
    wait_for_pid_exit(wait_pid, Duration::from_secs(15));
    wait_for_target_processes_exit(&target_exe, std::process::id(), Duration::from_secs(15));

    let _ = atomic_swap_binary(&self_exe, &target_exe, None)?;

    let mut journal = UpdateJournal::load();
    if !failed_version.is_empty() {
        journal.blacklist_version(&failed_version);
        journal.last_rolled_back_version = Some(failed_version.clone());
    }
    journal.state = JournalState::RolledBack;
    journal.target_version = Some(prev_version.clone());
    journal.attempt_count = 0;
    journal.updated_at_unix = unix_now_secs();
    journal.last_error = Some(format!(
        "Automatically rolled back from broken version v{failed_version}"
    ));
    let _ = journal.save();

    sync_installed_registry_metadata(&target_exe, &prev_version);
    relaunch_target(&target_exe, RelaunchMode::Daemon);
    Ok(())
}

fn relaunch_target(target_exe: &Path, relaunch: RelaunchMode) {
    match relaunch {
        RelaunchMode::None => {}
        RelaunchMode::Daemon => {
            let _ = spawn_detached(target_exe, &[]);
        }
        RelaunchMode::DaemonAndUi => {
            let _ = spawn_detached(target_exe, &[]);
            std::thread::sleep(Duration::from_millis(250));
            let _ = spawn_detached(target_exe, &["--ui"]);
        }
    }
}

fn spawn_detached(exe: &Path, args: &[&str]) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(DETACHED_PROCESS);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to spawn '{}': {e}", exe.display()))
}

pub fn atomic_swap_binary(
    source_exe: &Path,
    target_exe: &Path,
    expected_sha256: Option<&str>,
) -> Result<PathBuf, String> {
    check_target_dir_writable(target_exe)?;

    let source_hash = sha256_file(source_exe)?;
    if let Some(expected) = expected_sha256
        && !source_hash.eq_ignore_ascii_case(expected)
    {
        return Err(format!(
            "staged binary SHA-256 mismatch before swap: expected {expected}, got {source_hash}"
        ));
    }

    let base_name = target_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("murmur.exe");
    let new_path = target_exe.with_file_name(format!("{base_name}.new"));
    let old_path = target_exe.with_file_name(format!("{base_name}.old"));

    let _ = fs::remove_file(&new_path);
    {
        let mut src = File::open(source_exe)
            .map_err(|e| format!("failed to open source binary '{}': {e}", source_exe.display()))?;
        let mut dst = File::create(&new_path)
            .map_err(|e| format!("failed to create '{}': {e}", new_path.display()))?;
        std::io::copy(&mut src, &mut dst)
            .map_err(|e| format!("failed to copy binary to '{}': {e}", new_path.display()))?;
        dst.sync_all()
            .map_err(|e| format!("failed to flush '{}': {e}", new_path.display()))?;
    }

    let new_hash = sha256_file(&new_path)?;
    if new_hash != source_hash {
        let _ = fs::remove_file(&new_path);
        return Err("copied .new binary failed integrity verification".to_string());
    }

    let backoff = [50u64, 100, 200, 350, 500, 800, 1000, 1500, 2000, 2500];
    let mut moved_old = false;

    if target_exe.exists() {
        let _ = fs::remove_file(&old_path);
        let mut last_err = None;
        for delay_ms in backoff {
            match move_file_replace(target_exe, &old_path) {
                Ok(()) => {
                    moved_old = true;
                    last_err = None;
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(Duration::from_millis(delay_ms));
                }
            }
        }
        if let Some(err) = last_err {
            let _ = fs::remove_file(&new_path);
            return Err(format!("could not move existing binary to .old: {err}"));
        }
    }

    let mut swap_err = None;
    for delay_ms in [0u64, 100, 250, 500, 1000] {
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        match move_file_replace(&new_path, target_exe) {
            Ok(()) => {
                swap_err = None;
                break;
            }
            Err(e) => swap_err = Some(e),
        }
    }

    if let Some(err) = swap_err {
        if moved_old && old_path.exists() {
            let _ = move_file_replace(&old_path, target_exe);
        }
        let _ = fs::remove_file(&new_path);
        return Err(format!("atomic MoveFileExW swap failed: {err}"));
    }

    Ok(old_path)
}

#[cfg(target_os = "windows")]
fn move_file_replace(from: &Path, to: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    let from_w: Vec<u16> = from
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to_w: Vec<u16> = to
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        MoveFileExW(
            PCWSTR(from_w.as_ptr()),
            PCWSTR(to_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| format!("{e}"))
}

#[cfg(not(target_os = "windows"))]
fn move_file_replace(from: &Path, to: &Path) -> Result<(), String> {
    fs::rename(from, to).map_err(|e| format!("{e}"))
}

#[cfg(target_os = "windows")]
pub struct UpdateMutexGuard(windows::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl Drop for UpdateMutexGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(self.0);
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub struct UpdateMutexGuard;

#[cfg(target_os = "windows")]
pub fn acquire_update_mutex(timeout: Duration) -> Result<UpdateMutexGuard, String> {
    use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
    use windows::core::PCWSTR;

    let wide: Vec<u16> = UPDATE_MUTEX_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }
        .map_err(|e| format!("failed to create update mutex: {e}"))?;

    let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
    let wait = unsafe { WaitForSingleObject(handle, ms) };
    if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
        Ok(UpdateMutexGuard(handle))
    } else {
        unsafe {
            let _ = CloseHandle(handle);
        }
        Err("another Murmur update operation is currently in progress".to_string())
    }
}

#[cfg(not(target_os = "windows"))]
pub fn acquire_update_mutex(_timeout: Duration) -> Result<UpdateMutexGuard, String> {
    Ok(UpdateMutexGuard)
}

#[cfg(target_os = "windows")]
pub fn wait_for_pid_exit(pid: u32, timeout: Duration) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

    if pid == 0 || pid == std::process::id() {
        return;
    }
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            let _ = WaitForSingleObject(handle, ms);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn wait_for_pid_exit(_pid: u32, _timeout: Duration) {}

#[cfg(target_os = "windows")]
pub fn wait_for_target_processes_exit(target_exe: &Path, exclude_pid: u32, timeout: Duration) {
    use windows::Win32::Foundation::{CloseHandle, MAX_PATH};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        QueryFullProcessImageNameW, WaitForSingleObject,
    };
    use windows::core::PWSTR;

    let deadline = Instant::now() + timeout;
    let canonical_target = fs::canonicalize(target_exe).unwrap_or_else(|_| target_exe.to_path_buf());

    loop {
        let mut matched_handles = Vec::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                break;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let pid = entry.th32ProcessID;
                    if pid > 4
                        && pid != exclude_pid
                        && pid != std::process::id()
                        && let Ok(proc_handle) = OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                            false,
                            pid,
                        )
                    {
                        let mut buf = [0u16; MAX_PATH as usize * 2];
                        let mut len = buf.len() as u32;
                        let ok = QueryFullProcessImageNameW(
                            proc_handle,
                            PROCESS_NAME_FORMAT(0),
                            PWSTR(buf.as_mut_ptr()),
                            &mut len,
                        );
                        if ok.is_ok() {
                            let img = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
                            let img_canon = fs::canonicalize(&img).unwrap_or(img);
                            if paths_equal_case_insensitive(&img_canon, &canonical_target) {
                                matched_handles.push(proc_handle);
                            } else {
                                let _ = CloseHandle(proc_handle);
                            }
                        } else {
                            let _ = CloseHandle(proc_handle);
                        }
                    }
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }

        if matched_handles.is_empty() {
            break;
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            for h in matched_handles {
                unsafe {
                    let _ = CloseHandle(h);
                }
            }
            break;
        }

        let slice_ms = remaining.as_millis().min(500) as u32;
        for h in matched_handles {
            unsafe {
                let _ = WaitForSingleObject(h, slice_ms);
                let _ = CloseHandle(h);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn wait_for_target_processes_exit(_target_exe: &Path, _exclude_pid: u32, _timeout: Duration) {}

pub fn sync_installed_registry_metadata(target_exe: &Path, version: &str) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let uninstall_key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Murmur";
        let query = Command::new("reg.exe")
            .args(["query", uninstall_key])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        if query.is_ok_and(|o| o.status.success()) {
            let _ = Command::new("reg.exe")
                .args([
                    "add",
                    uninstall_key,
                    "/v",
                    "DisplayVersion",
                    "/t",
                    "REG_SZ",
                    "/d",
                    version,
                    "/f",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            let _ = Command::new("reg.exe")
                .args([
                    "add",
                    uninstall_key,
                    "/v",
                    "DisplayIcon",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &target_exe.display().to_string(),
                    "/f",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }

        let run_key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let run_query = Command::new("reg.exe")
            .args(["query", run_key, "/v", "Murmur"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        if run_query.is_ok_and(|o| o.status.success()) {
            let _ = Command::new("reg.exe")
                .args([
                    "add",
                    run_key,
                    "/v",
                    "Murmur",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &format!("\"{}\"", target_exe.display()),
                    "/f",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (target_exe, version);
    }
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("failed to open '{}': {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn paths_equal_case_insensitive(a: &Path, b: &Path) -> bool {
    let sa = a.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let sb = b.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    sa.eq_ignore_ascii_case(&sb)
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].clone())
}

fn decode_hex_fixed<const N: usize>(hex: &str) -> Result<[u8; N], String> {
    let clean = hex.trim();
    if clean.len() != N * 2 {
        return Err(format!("expected {} hex chars, got {}", N * 2, clean.len()));
    }
    let mut out = [0u8; N];
    for (i, chunk) in clean.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let s = std::str::from_utf8(chunk).map_err(|_| "non-utf8 hex")?;
        out[i] = u8::from_str_radix(s, 16).map_err(|_| format!("invalid hex byte '{s}'"))?;
    }
    Ok(out)
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn sample_manifest() -> ReleaseManifest {
        ReleaseManifest {
            version: "0.2.0".into(),
            tag: "windows-v0.2.0".into(),
            published_at: "2026-11-30T12:00:00Z".into(),
            min_supported_version: "0.1.0".into(),
            is_critical: false,
            last_critical_version: None,
            changelog: "Bug fixes".into(),
            assets: ReleaseAssets {
                exe: ReleaseAsset {
                    file_name: "Murmur-v0.2.0-win64.exe".into(),
                    download_url: "https://example.com/exe".into(),
                    size_bytes: 1024,
                    sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                },
                zip: ReleaseAsset {
                    file_name: "Murmur-v0.2.0-win64.zip".into(),
                    download_url: "https://example.com/zip".into(),
                    size_bytes: 2048,
                    sha256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                },
                setup: ReleaseAsset {
                    file_name: "Murmur-Setup-v0.2.0.exe".into(),
                    download_url: "https://example.com/setup".into(),
                    size_bytes: 4096,
                    sha256: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc".into(),
                },
            },
            signature: String::new(),
        }
    }

    #[test]
    fn semver_ordering_handles_prereleases() {
        let v010 = SemVer::parse("0.1.0").unwrap();
        let v020_rc = SemVer::parse("v0.2.0-rc.1").unwrap();
        let v020 = SemVer::parse("0.2.0").unwrap();
        let v100 = SemVer::parse("1.0.0").unwrap();
        assert!(v010 < v020_rc);
        assert!(v020_rc < v020);
        assert!(v020 < v100);
    }

    #[test]
    fn ed25519_signature_accepts_valid_and_rejects_tampering() {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk_hex = hex_encode(&sk.verifying_key().to_bytes());

        let mut manifest = sample_manifest();
        let sig = sk.sign(canonical_signing_payload(&manifest).as_bytes());
        manifest.signature = hex_encode(&sig.to_bytes());

        assert!(verify_manifest_signature(&manifest, &pk_hex).is_ok());

        let mut tampered_ver = manifest.clone();
        tampered_ver.version = "0.2.1".into();
        assert!(verify_manifest_signature(&tampered_ver, &pk_hex).is_err());

        let mut tampered_hash = manifest.clone();
        tampered_hash.assets.exe.sha256 =
            "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd".into();
        assert!(verify_manifest_signature(&tampered_hash, &pk_hex).is_err());

        let mut critical_manifest = sample_manifest();
        critical_manifest.is_critical = true;
        let crit_sig = sk.sign(canonical_signing_payload(&critical_manifest).as_bytes());
        critical_manifest.signature = hex_encode(&crit_sig.to_bytes());
        assert!(verify_manifest_signature(&critical_manifest, &pk_hex).is_ok());

        let mut tampered_critical = critical_manifest.clone();
        tampered_critical.is_critical = false;
        assert!(verify_manifest_signature(&tampered_critical, &pk_hex).is_err());

        let mut carried_manifest = sample_manifest();
        carried_manifest.version = "0.1.3".into();
        carried_manifest.is_critical = false;
        carried_manifest.last_critical_version = Some("0.1.2".into());
        let carried_sig = sk.sign(canonical_signing_payload(&carried_manifest).as_bytes());
        carried_manifest.signature = hex_encode(&carried_sig.to_bytes());
        assert!(verify_manifest_signature(&carried_manifest, &pk_hex).is_ok());

        let mut tampered_last_crit = carried_manifest.clone();
        tampered_last_crit.last_critical_version = Some("0.1.1".into());
        assert!(verify_manifest_signature(&tampered_last_crit, &pk_hex).is_err());

        assert!(verify_manifest_signature(&manifest, RELEASE_SIGNING_PUBKEY_HEX).is_err());
    }

    #[test]
    fn last_critical_version_alerts_only_older_clients() {
        let mut m = sample_manifest();
        m.version = "0.1.3".into();
        m.is_critical = false;
        m.last_critical_version = Some("0.1.2".into());

        assert!(is_manifest_critical_for(&m, "0.1.1"));
        assert!(!is_manifest_critical_for(&m, "0.1.2"));
        assert!(!is_manifest_critical_for(&m, "0.1.3"));

        m.is_critical = true;
        assert!(is_manifest_critical_for(&m, "0.1.2"));

        m.is_critical = false;
        m.last_critical_version = None;
        assert!(!is_manifest_critical_for(&m, "0.1.1"));
    }

    #[test]
    fn journal_crash_loop_triggers_rollback_after_two_failures_and_cleans_on_commit() {
        let tmp = std::env::temp_dir().join(format!("murmur_journal_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let journal_path = tmp.join("update_journal.json");
        let target_exe = tmp.join("murmur.exe");
        let backup_exe = tmp.join("murmur.exe.old");
        let db_path = tmp.join("murmur.db");
        let stale_db_bak = tmp.join("murmur.db.pre-v0.1.0.bak");
        let staged = tmp.join("murmur-staged-v0.2.0.exe");

        fs::write(&target_exe, b"new").unwrap();
        fs::write(&backup_exe, b"old").unwrap();
        fs::write(&stale_db_bak, b"dbbak").unwrap();
        fs::write(&staged, b"staged").unwrap();

        let j = UpdateJournal {
            state: JournalState::PendingVerification,
            target_version: Some("0.2.0".into()),
            previous_version: Some("0.1.0".into()),
            target_exe: Some(target_exe.clone()),
            backup_exe: Some(backup_exe.clone()),
            attempt_count: 0,
            ..Default::default()
        };
        j.save_to(&journal_path).unwrap();

        assert_eq!(
            check_and_advance_update_journal_at(&journal_path, "0.2.0"),
            JournalAction::Continue
        );
        assert_eq!(
            check_and_advance_update_journal_at(&journal_path, "0.2.0"),
            JournalAction::Continue
        );
        assert!(matches!(
            check_and_advance_update_journal_at(&journal_path, "0.2.0"),
            JournalAction::RollbackRequired { .. }
        ));

        commit_update_journal_at(&journal_path, &tmp, "0.2.0", Some(&db_path));
        let committed = UpdateJournal::load_from(&journal_path);
        assert_eq!(committed.state, JournalState::Committed);
        assert!(!backup_exe.exists());
        assert!(!stale_db_bak.exists());
        assert!(!staged.exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn atomic_swap_replaces_binary_and_writes_old_backup() {
        let tmp = std::env::temp_dir().join(format!("murmur_swap_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let src = tmp.join("staged.exe");
        let dst = tmp.join("murmur.exe");
        fs::write(&dst, b"old-binary-bytes").unwrap();
        fs::write(&src, b"new-binary-bytes").unwrap();
        let expected = sha256_file(&src).unwrap();

        let old_path = atomic_swap_binary(&src, &dst, Some(&expected)).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"new-binary-bytes");
        assert_eq!(fs::read(&old_path).unwrap(), b"old-binary-bytes");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn find_ready_staged_update_requires_signed_manifest_and_matching_sha256() {
        let tmp = std::env::temp_dir().join(format!("murmur_staged_verify_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let sk = SigningKey::from_bytes(&[9u8; 32]);
        let pk_hex = hex_encode(&sk.verifying_key().to_bytes());
        let journal_path = tmp.join("update_journal.json");

        let valid_bytes = b"verified-staged-exe";
        let valid_sha = format!("{:x}", Sha256::digest(valid_bytes));
        let mut manifest = sample_manifest();
        manifest.assets.exe.sha256 = valid_sha.clone();
        let sig = sk.sign(canonical_signing_payload(&manifest).as_bytes());
        manifest.signature = hex_encode(&sig.to_bytes());

        let staged_exe = tmp.join("murmur-staged-v0.2.0.exe");
        let staged_manifest = tmp.join("murmur-staged-v0.2.0.manifest.json");
        fs::write(&staged_exe, valid_bytes).unwrap();
        write_staged_manifest(&staged_manifest, &manifest).unwrap();

        let found = find_ready_staged_update_in(&tmp, &journal_path, "0.1.0", &pk_hex)
            .expect("valid signed staged binary should be accepted");
        assert_eq!(found.version, "0.2.0");
        assert_eq!(found.sha256, valid_sha);

        // Tamper with staged exe bytes -> must be rejected and cleaned up.
        fs::write(&staged_exe, b"tampered-bytes").unwrap();
        assert!(find_ready_staged_update_in(&tmp, &journal_path, "0.1.0", &pk_hex).is_none());
        assert!(!staged_exe.exists());
        assert!(!staged_manifest.exists());

        // Untrusted staged exe with no manifest -> rejected and cleaned up.
        fs::write(&staged_exe, valid_bytes).unwrap();
        assert!(find_ready_staged_update_in(&tmp, &journal_path, "0.1.0", &pk_hex).is_none());
        assert!(!staged_exe.exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}

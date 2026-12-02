use std::path::{Path, PathBuf};

use moonshine_ffi::MoonshineArch;
use os_bridge::{HotkeyBinding, HotkeyTriggerMode, PasteShortcut};
use serde::{Deserialize, Serialize};

use crate::model_catalog::{
    LlmModelId, is_llm_ready, resolve_speech_model_dir, writable_storage_root,
};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum RamPolicy {
    #[default]
    Hybrid,
    UltraLowRam,
    AlwaysWarm,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum DictationMode {
    #[default]
    Smart,
    Raw,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum RefinerMode {
    #[default]
    RuleBased,
    SmartAuto,
    AlwaysAi,
}

impl RefinerMode {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::RuleBased => "Rule-Based Only (0 MB)",
            Self::SmartAuto => "Smart Auto (Recommended)",
            Self::AlwaysAi => "Always AI",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::RuleBased => "Instant <1 ms cleanup, dictionary & spoken formatting with zero AI RAM.",
            Self::SmartAuto => "Instant Rust cleanup for short speech; auto-swaps to Local AI for complex speech & Command Mode.",
            Self::AlwaysAi => "Runs Local AI on every dictation (best grammar & tone; adds ~300-700 ms pause).",
        }
    }

    pub fn uses_ai(self) -> bool {
        !matches!(self, Self::RuleBased)
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum TonePreset {
    #[default]
    Neutral,
    Casual,
    Formal,
    Technical,
}

impl TonePreset {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::Casual => "Casual",
            Self::Formal => "Formal",
            Self::Technical => "Technical",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Neutral => "Natural capitalization and sentence periods.",
            Self::Casual => "Conversational tone without trailing periods.",
            Self::Formal => "Polished phrasing, expanded contractions, full punctuation.",
            Self::Technical => "Preserves identifiers, code casing, and symbols.",
        }
    }

    pub fn all() -> &'static [Self] {
        &[Self::Neutral, Self::Casual, Self::Formal, Self::Technical]
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum UiTheme {
    #[default]
    System,
    Light,
    Dark,
}

impl UiTheme {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub fn all() -> &'static [Self] {
        &[Self::System, Self::Light, Self::Dark]
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum BarVisibility {
    #[default]
    WhileDictating,
    AlwaysDock,
}

impl BarVisibility {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::WhileDictating => "Only while dictating",
            Self::AlwaysDock => "Dock at screen edge",
        }
    }

    pub fn all() -> &'static [Self] {
        &[Self::WhileDictating, Self::AlwaysDock]
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum BarDockEdge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl BarDockEdge {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Bottom => "Bottom",
            Self::Top => "Top",
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }

    pub fn all() -> &'static [Self] {
        &[Self::Bottom, Self::Top, Self::Left, Self::Right]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstalledModelInfo {
    pub arch: MoonshineArch,
    pub path: PathBuf,
    pub available: bool,
    pub size_mb: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    pub hotkey: HotkeyBinding,
    pub command_hotkey: HotkeyBinding,
    pub mode: DictationMode,
    pub refiner_mode: RefinerMode,
    pub llm_model: Option<LlmModelId>,
    pub enforce_300mb_cap: bool,
    pub ram_policy: RamPolicy,
    pub idle_unload_secs: u64,
    pub selected_mic: Option<String>,
    pub duck_audio: bool,
    pub duck_level: f32,
    pub streaming_preview: bool,
    pub bar_visibility: BarVisibility,
    pub bar_dock_edge: BarDockEdge,
    pub exclude_bar_from_capture: bool,
    pub theme: UiTheme,
    pub launch_at_startup: bool,
    pub hide_tray_icon: bool,
    pub remove_fillers: bool,
    pub resolve_corrections: bool,
    pub smart_boundary_spacing: bool,
    pub auto_capitalize: bool,
    pub default_paste_shortcut: PasteShortcut,
    pub clipboard_restore_delay_ms: u64,
    pub vad_silence_threshold: f32,
    pub moonshine_arch: MoonshineArch,
    pub moonshine_model_dir: Option<PathBuf>,
    pub moonshine_lib_dir: Option<PathBuf>,
    pub auto_check_updates: bool,
    pub auto_download_updates: bool,
    pub last_update_check_unix: Option<u64>,
    pub skipped_update_version: Option<String>,
    pub onboarding_completed: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            hotkey: HotkeyBinding::default(),
            command_hotkey: HotkeyBinding {
                key_vk: 0x20, // Space
                ctrl: false,
                shift: false,
                alt: true,
                right_alt_only: true,
                win: false,
                ptt_hold_threshold_ms: 250,
                trigger_mode: HotkeyTriggerMode::Hybrid,
            },
            mode: DictationMode::Smart,
            refiner_mode: RefinerMode::RuleBased,
            llm_model: None,
            enforce_300mb_cap: true,
            ram_policy: RamPolicy::Hybrid,
            idle_unload_secs: 15,
            selected_mic: None,
            duck_audio: true,
            duck_level: 0.2,
            streaming_preview: true,
            bar_visibility: BarVisibility::WhileDictating,
            bar_dock_edge: BarDockEdge::Bottom,
            exclude_bar_from_capture: false,
            theme: UiTheme::System,
            launch_at_startup: false,
            hide_tray_icon: false,
            remove_fillers: true,
            resolve_corrections: true,
            smart_boundary_spacing: true,
            auto_capitalize: true,
            default_paste_shortcut: PasteShortcut::CtrlV,
            clipboard_restore_delay_ms: 420,
            vad_silence_threshold: 0.012,
            moonshine_arch: MoonshineArch::SmallStreaming,
            moonshine_model_dir: None,
            moonshine_lib_dir: None,
            auto_check_updates: true,
            auto_download_updates: true,
            last_update_check_unix: None,
            skipped_update_version: None,
            onboarding_completed: false,
        }
    }
}

impl AppSettings {
    pub fn resolve_moonshine_model_dir(&self) -> PathBuf {
        if let Some(custom) = &self.moonshine_model_dir {
            let resolved = resolve_relative_to_exe_or_cwd(custom);
            if is_valid_model_dir(&resolved) {
                return resolved;
            }
        }
        if let Some(found) = resolve_speech_model_dir(self.moonshine_arch) {
            return found;
        }
        for &arch in MoonshineArch::all() {
            if let Some(found) = resolve_speech_model_dir(arch) {
                return found;
            }
        }
        writable_storage_root().join(self.moonshine_arch.default_dir_name())
    }

    pub fn scan_installed_models(&self) -> Vec<InstalledModelInfo> {
        let fallback_root = writable_storage_root();
        MoonshineArch::all()
            .iter()
            .map(|&arch| {
                let found = resolve_speech_model_dir(arch);
                let available = found.is_some();
                let path = found.unwrap_or_else(|| fallback_root.join(arch.default_dir_name()));
                let size_mb = if available { dir_size_mb(&path) } else { 0.0 };
                InstalledModelInfo {
                    arch,
                    path,
                    available,
                    size_mb,
                }
            })
            .collect()
    }

    /// Returns the active installed LLM only when both an AI refiner mode and a valid installed LLM are configured.
    pub fn active_ready_llm(&self) -> Option<LlmModelId> {
        if !self.refiner_mode.uses_ai() {
            return None;
        }
        self.llm_model.filter(|&id| is_llm_ready(id))
    }

    /// Ensures selected Speech and Local AI models always point to installed assets (installed-only invariant).
    pub fn validate_installed_models(&mut self) -> bool {
        let mut changed = false;

        if self.moonshine_model_dir.is_none() && resolve_speech_model_dir(self.moonshine_arch).is_none()
            && let Some(&first_installed) = MoonshineArch::all()
                .iter()
                .find(|&&arch| resolve_speech_model_dir(arch).is_some())
        {
            self.moonshine_arch = first_installed;
            changed = true;
        }

        if let Some(id) = self.llm_model
            && !is_llm_ready(id)
        {
            self.llm_model = LlmModelId::all()
                .iter()
                .copied()
                .find(|&other| is_llm_ready(other));
            changed = true;
        }

        if self.llm_model.is_none() && self.refiner_mode.uses_ai() {
            self.refiner_mode = RefinerMode::RuleBased;
            changed = true;
        }

        changed
    }
}

pub fn is_valid_model_dir(dir: &Path) -> bool {
    crate::model_catalog::MOONSHINE_STREAMING_FILES
        .iter()
        .all(|name| {
            let p = dir.join(name);
            p.is_file() && p.metadata().is_ok_and(|m| m.len() > 0)
        })
}

fn dir_size_mb(dir: &Path) -> f64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0.0;
    };
    let bytes: u64 = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum();
    (bytes as f64) / (1024.0 * 1024.0)
}

fn resolve_relative_to_exe_or_cwd(path: &Path) -> PathBuf {
    if path.is_absolute() || path.exists() {
        return path.to_path_buf();
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(5) {
            let candidate = ancestor.join(path);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    path.to_path_buf()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub created_at: String,
    pub app_exe: String,
    pub app_title: String,
    pub language: String,
    pub duration_ms: i64,
    pub raw_text: String,
    pub cleaned_text: String,
    pub latency_ms: i64,
    pub total_ms: i64,
    pub starred: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryStats {
    pub total_dictations: usize,
    pub total_words: usize,
    pub weekly_words: usize,
    pub avg_wpm: usize,
    pub avg_total_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteEntry {
    pub id: i64,
    pub created_at: String,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DictionaryEntry {
    pub id: i64,
    pub term: String,
    pub hint: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnippetEntry {
    pub id: i64,
    pub trigger_phrase: String,
    pub replacement_text: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppRule {
    pub id: i64,
    pub process_pattern: String,
    pub title_pattern: String,
    pub tone_preset: TonePreset,
    pub enabled: bool,
    pub raw_mode: bool,
    pub remove_fillers: bool,
    pub auto_capitalize: bool,
    pub strip_trailing_period: bool,
    pub paste_shortcut: PasteShortcut,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_json_deserializes_with_safe_defaults() {
        let legacy = r#"{
            "hotkey": {"key_vk": 165, "ctrl": false, "shift": false, "alt": false, "win": false, "ptt_hold_threshold_ms": 250},
            "mode": "Smart",
            "ram_policy": "Hybrid",
            "idle_unload_secs": 300,
            "language": "De",
            "show_idle_bar": true,
            "threads": 4
        }"#;
        let parsed: AppSettings = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.bar_visibility, BarVisibility::WhileDictating);
        assert_eq!(parsed.theme, UiTheme::System);
        assert!(parsed.smart_boundary_spacing);
        assert_eq!(parsed.clipboard_restore_delay_ms, 420);
        assert!(parsed.auto_check_updates);
        assert!(parsed.auto_download_updates);
        assert!(!parsed.onboarding_completed);
        assert!(!parsed.hide_tray_icon);
    }

    #[test]
    fn hide_tray_icon_round_trips_through_json() {
        let settings = AppSettings {
            hide_tray_icon: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let decoded: AppSettings = serde_json::from_str(&json).unwrap();
        assert!(decoded.hide_tray_icon);
    }

    #[test]
    fn validate_installed_models_prevents_uninstalled_llm_selection() {
        let mut settings = AppSettings {
            refiner_mode: RefinerMode::SmartAuto,
            llm_model: Some(LlmModelId::Lfm25_350M),
            ..Default::default()
        };
        if !is_llm_ready(LlmModelId::Lfm25_350M) {
            assert!(settings.validate_installed_models());
            assert_eq!(settings.llm_model, None);
            assert_eq!(settings.refiner_mode, RefinerMode::RuleBased);
        }
    }

    #[test]
    fn valid_model_dir_requires_all_streaming_files_non_empty() {
        let dir = std::env::temp_dir().join(format!("murmur_model_check_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        for name in ["encoder.ort", "decoder_kv.ort", "tokenizer.bin"] {
            std::fs::write(dir.join(name), b"ok").unwrap();
        }
        assert!(!is_valid_model_dir(&dir));

        for name in crate::model_catalog::MOONSHINE_STREAMING_FILES {
            std::fs::write(dir.join(name), b"ok").unwrap();
        }
        assert!(is_valid_model_dir(&dir));

        std::fs::write(dir.join("adapter.ort"), b"").unwrap();
        assert!(!is_valid_model_dir(&dir));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

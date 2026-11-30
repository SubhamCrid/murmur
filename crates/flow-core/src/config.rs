use std::path::{Path, PathBuf};

use moonshine_ffi::MoonshineArch;
use os_bridge::{HotkeyBinding, PasteShortcut};
use serde::{Deserialize, Serialize};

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
    pub mode: DictationMode,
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
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            hotkey: HotkeyBinding::default(),
            mode: DictationMode::Smart,
            ram_policy: RamPolicy::Hybrid,
            idle_unload_secs: 300,
            selected_mic: None,
            duck_audio: true,
            duck_level: 0.2,
            streaming_preview: true,
            bar_visibility: BarVisibility::WhileDictating,
            bar_dock_edge: BarDockEdge::Bottom,
            exclude_bar_from_capture: false,
            theme: UiTheme::System,
            launch_at_startup: false,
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
        let primary =
            resolve_relative_to_exe_or_cwd(Path::new(self.moonshine_arch.default_dir_name()));
        if is_valid_model_dir(&primary) {
            return primary;
        }
        for arch in MoonshineArch::all() {
            let candidate = resolve_relative_to_exe_or_cwd(Path::new(arch.default_dir_name()));
            if is_valid_model_dir(&candidate) {
                return candidate;
            }
        }
        primary
    }

    pub fn scan_installed_models(&self) -> Vec<InstalledModelInfo> {
        MoonshineArch::all()
            .iter()
            .map(|&arch| {
                let path = resolve_relative_to_exe_or_cwd(Path::new(arch.default_dir_name()));
                let available = is_valid_model_dir(&path);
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
}

pub fn is_valid_model_dir(dir: &Path) -> bool {
    dir.join("encoder.ort").is_file()
        && dir.join("decoder_kv.ort").is_file()
        && dir.join("tokenizer.bin").is_file()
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
    }
}

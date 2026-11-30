use std::sync::atomic::AtomicBool;

use audio_capture::list_input_devices;
use moonshine_ffi::{MoonshineArch, MoonshineRuntime};

use crate::config::{AppSettings, RefinerMode, is_valid_model_dir};
use crate::model_catalog::{
    CatalogTarget, DownloadProgress, InstallOutcome, LlmModelId, check_disk_space_mb,
    install_catalog_target, is_llm_ready, resolve_speech_model_dir, speech_est_disk_mb,
    writable_storage_root,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SetupPreset {
    #[default]
    FullCapability,
    SpeechOnly,
    UltraLight,
    Custom {
        speech: MoonshineArch,
        include_ai: bool,
    },
    Skip,
}

impl SetupPreset {
    pub fn parse_cli(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "full" | "full-capability" | "recommended" => Some(Self::FullCapability),
            "speech" | "speech-only" | "small" => Some(Self::SpeechOnly),
            "tiny" | "ultra-light" | "ultralight" => Some(Self::UltraLight),
            "none" | "skip" => Some(Self::Skip),
            _ => None,
        }
    }

    pub fn speech_arch(self) -> Option<MoonshineArch> {
        match self {
            Self::FullCapability | Self::SpeechOnly => Some(MoonshineArch::SmallStreaming),
            Self::UltraLight => Some(MoonshineArch::TinyStreaming),
            Self::Custom { speech, .. } => Some(speech),
            Self::Skip => None,
        }
    }

    pub fn includes_ai(self) -> bool {
        match self {
            Self::FullCapability => true,
            Self::SpeechOnly | Self::UltraLight | Self::Skip => false,
            Self::Custom { include_ai, .. } => include_ai,
        }
    }

    pub fn est_download_mb(self) -> u64 {
        let speech_mb = match self.speech_arch() {
            Some(arch) => speech_est_disk_mb(arch).ceil() as u64 + 30,
            None => 0,
        };
        let ai_mb = if self.includes_ai() {
            LlmModelId::Lfm25_350M.est_disk_mb().ceil() as u64 + 24
        } else {
            0
        };
        speech_mb + ai_mb
    }

    pub fn targets(self) -> Vec<CatalogTarget> {
        let mut out = Vec::new();
        if let Some(arch) = self.speech_arch() {
            out.push(CatalogTarget::Speech(arch));
        }
        if self.includes_ai() {
            out.push(CatalogTarget::Llm(LlmModelId::Lfm25_350M));
        }
        out
    }

    pub fn apply_to_settings(self, settings: &mut AppSettings) {
        if let Some(arch) = self.speech_arch()
            && resolve_speech_model_dir(arch).is_some()
        {
            settings.moonshine_arch = arch;
        }
        if self.includes_ai() && is_llm_ready(LlmModelId::Lfm25_350M) {
            settings.llm_model = Some(LlmModelId::Lfm25_350M);
            if settings.refiner_mode == RefinerMode::RuleBased {
                settings.refiner_mode = RefinerMode::SmartAuto;
            }
        }
        settings.validate_installed_models();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityLevel {
    Full,
    SpeechOnly,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityIssueKind {
    DaemonOffline,
    SpeechDllMissing,
    SpeechDllLoadFailed,
    SpeechModelMissing,
    AiUnavailable,
    NoMicrophone,
    HotkeyFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityIssue {
    pub kind: CapabilityIssueKind,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct CapabilityReport {
    pub speech_dlls_present: bool,
    pub speech_dll_load_ok: bool,
    pub speech_dll_error: Option<String>,
    pub speech_model_ready: bool,
    pub llm_ready: bool,
    pub mic_names: Vec<String>,
    pub default_mic: Option<String>,
}

impl CapabilityReport {
    pub fn capability_level(&self) -> CapabilityLevel {
        if !self.speech_dll_load_ok || !self.speech_model_ready || self.mic_names.is_empty() {
            CapabilityLevel::Unavailable
        } else if self.llm_ready {
            CapabilityLevel::Full
        } else {
            CapabilityLevel::SpeechOnly
        }
    }

    pub fn issues(
        &self,
        settings: &AppSettings,
        daemon_connected: bool,
        hotkey_error: Option<&str>,
    ) -> Vec<CapabilityIssue> {
        let mut out = Vec::new();
        if !daemon_connected {
            out.push(CapabilityIssue {
                kind: CapabilityIssueKind::DaemonOffline,
                title: "Background service is offline".into(),
                detail: "Global hotkeys and the floating dictation bar stay inactive until the service is started.".into(),
            });
        }
        if let Some(err) = hotkey_error {
            out.push(CapabilityIssue {
                kind: CapabilityIssueKind::HotkeyFailed,
                title: "Hotkey registration failed".into(),
                detail: format!("Another app may be intercepting the shortcut ({err}). Change it in Settings."),
            });
        }
        if !self.speech_dlls_present {
            out.push(CapabilityIssue {
                kind: CapabilityIssueKind::SpeechDllMissing,
                title: "Offline speech runtime is missing".into(),
                detail: "moonshine.dll and onnxruntime.dll are not installed yet.".into(),
            });
        } else if !self.speech_dll_load_ok {
            out.push(CapabilityIssue {
                kind: CapabilityIssueKind::SpeechDllLoadFailed,
                title: "Speech runtime failed to load".into(),
                detail: self.speech_dll_error.clone().unwrap_or_else(|| {
                    "Check Windows Visual C++ 2015-2022 Redistributable (x64) or reinstall Speech models.".into()
                }),
            });
        }
        if !self.speech_model_ready {
            out.push(CapabilityIssue {
                kind: CapabilityIssueKind::SpeechModelMissing,
                title: "No speech model installed".into(),
                detail: "Install a Moonshine streaming pack (~43-136 MB) to enable 100% local dictation.".into(),
            });
        }
        if !self.llm_ready && (settings.refiner_mode.uses_ai() || !settings.onboarding_completed) {
            let detail = if settings.refiner_mode.uses_ai() {
                "Local AI refiner is selected, but llama-server or LFM2.5 is missing. Install Local AI (~233 MB) for AI cleanup and Command Mode.".into()
            } else {
                "Install Local AI (~233 MB) to unlock AI grammar cleanup, self-corrections, and Command Mode rewrites.".into()
            };
            out.push(CapabilityIssue {
                kind: CapabilityIssueKind::AiUnavailable,
                title: "Local AI Refiner & Command Mode not installed".into(),
                detail,
            });
        }
        if self.mic_names.is_empty() {
            out.push(CapabilityIssue {
                kind: CapabilityIssueKind::NoMicrophone,
                title: "No microphone detected".into(),
                detail: "Connect or enable an audio input device in Windows Sound Settings.".into(),
            });
        }
        out
    }
}

pub fn run_capability_preflight(settings: &AppSettings) -> CapabilityReport {
    let lib_dir = MoonshineRuntime::resolve_library_dir(settings.moonshine_lib_dir.as_deref());
    let speech_dlls_present = lib_dir.is_some();
    let (speech_dll_load_ok, speech_dll_error) = match lib_dir {
        Some(dir) => match MoonshineRuntime::open(&dir) {
            Ok(_rt) => (true, None),
            Err(e) => (false, Some(e.to_string())),
        },
        None => (false, None),
    };

    let active_model_dir = settings.resolve_moonshine_model_dir();
    let speech_model_ready = is_valid_model_dir(&active_model_dir)
        || MoonshineArch::all()
            .iter()
            .any(|&arch| resolve_speech_model_dir(arch).is_some());

    let llm_id = settings.llm_model.unwrap_or(LlmModelId::Lfm25_350M);
    let llm_ready = is_llm_ready(llm_id);

    let devices = list_input_devices();
    let default_mic = devices
        .iter()
        .find(|d| d.is_default)
        .or_else(|| devices.first())
        .map(|d| d.name.clone());
    let mic_names = devices.into_iter().map(|d| d.name).collect();

    CapabilityReport {
        speech_dlls_present,
        speech_dll_load_ok,
        speech_dll_error,
        speech_model_ready,
        llm_ready,
        mic_names,
        default_mic,
    }
}

pub fn install_preset_blocking<F>(
    preset: SetupPreset,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(usize, usize, DownloadProgress),
{
    let targets = preset.targets();
    if targets.is_empty() {
        return Ok(());
    }
    let root = writable_storage_root();
    check_disk_space_mb(&root, preset.est_download_mb() + 150)?;

    let total = targets.len();
    for (idx, target) in targets.into_iter().enumerate() {
        match install_catalog_target(target, cancel, |prog| on_progress(idx + 1, total, prog)) {
            InstallOutcome::Completed(_) => {}
            InstallOutcome::Cancelled(_) => return Err("Installation cancelled.".to_string()),
            InstallOutcome::Failed(_, err) => return Err(err),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_preset_cli_parsing_and_targets_work() {
        assert_eq!(SetupPreset::parse_cli("full"), Some(SetupPreset::FullCapability));
        assert_eq!(SetupPreset::parse_cli("speech"), Some(SetupPreset::SpeechOnly));
        assert_eq!(SetupPreset::parse_cli("tiny"), Some(SetupPreset::UltraLight));
        assert_eq!(SetupPreset::parse_cli("none"), Some(SetupPreset::Skip));
        assert_eq!(SetupPreset::parse_cli("unknown"), None);

        assert_eq!(SetupPreset::FullCapability.targets().len(), 2);
        assert_eq!(SetupPreset::SpeechOnly.targets().len(), 1);
        assert_eq!(SetupPreset::Skip.targets().len(), 0);
    }

    #[test]
    fn capability_report_classifies_levels_and_issues() {
        let settings = AppSettings::default();
        let unavailable = CapabilityReport::default();
        assert_eq!(unavailable.capability_level(), CapabilityLevel::Unavailable);
        let issues = unavailable.issues(&settings, false, Some("hotkey busy"));
        assert!(issues.iter().any(|i| i.kind == CapabilityIssueKind::DaemonOffline));
        assert!(issues.iter().any(|i| i.kind == CapabilityIssueKind::HotkeyFailed));
        assert!(issues.iter().any(|i| i.kind == CapabilityIssueKind::SpeechDllMissing));
        assert!(issues.iter().any(|i| i.kind == CapabilityIssueKind::SpeechModelMissing));
        assert!(issues.iter().any(|i| i.kind == CapabilityIssueKind::NoMicrophone));

        let speech_only = CapabilityReport {
            speech_dlls_present: true,
            speech_dll_load_ok: true,
            speech_dll_error: None,
            speech_model_ready: true,
            llm_ready: false,
            mic_names: vec!["Default Mic".into()],
            default_mic: Some("Default Mic".into()),
        };
        assert_eq!(speech_only.capability_level(), CapabilityLevel::SpeechOnly);

        let full = CapabilityReport {
            llm_ready: true,
            ..speech_only
        };
        assert_eq!(full.capability_level(), CapabilityLevel::Full);
        assert!(full.issues(&settings, true, None).is_empty());
    }
}

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OsError {
    #[error("hotkey hook error: {0}")]
    Hotkey(String),
    #[error("text injection error: {0}")]
    Injection(String),
    #[error("OS context error: {0}")]
    Context(String),
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum HotkeyTriggerMode {
    #[default]
    Hybrid,
    PushToTalk,
    ToggleToTalk,
}

impl HotkeyTriggerMode {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Hybrid => "Hold or Tap (Hybrid)",
            Self::PushToTalk => "Push-to-Talk only",
            Self::ToggleToTalk => "Toggle-to-Talk only",
        }
    }

    pub fn all() -> &'static [Self] {
        &[Self::Hybrid, Self::PushToTalk, Self::ToggleToTalk]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub key_vk: u32,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    #[serde(default)]
    pub right_alt_only: bool,
    pub win: bool,
    pub ptt_hold_threshold_ms: u64,
    #[serde(default)]
    pub trigger_mode: HotkeyTriggerMode,
}

impl Default for HotkeyBinding {
    fn default() -> Self {
        Self {
            key_vk: 0xA5,
            ctrl: false,
            shift: false,
            alt: false,
            right_alt_only: false,
            win: false,
            ptt_hold_threshold_ms: 250,
            trigger_mode: HotkeyTriggerMode::Hybrid,
        }
    }
}

impl HotkeyBinding {
    pub fn display_label(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.alt {
            parts.push(if self.right_alt_only {
                "Right Alt".to_string()
            } else {
                "Alt".to_string()
            });
        }
        if self.win {
            parts.push("Win".to_string());
        }
        parts.push(vk_display_name(self.key_vk));
        parts.join(" + ")
    }
}

pub fn vk_display_name(vk: u32) -> String {
    match vk {
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x13 => "Pause".into(),
        0x14 => "Caps Lock".into(),
        0x20 => "Space".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x5B => "Left Win".into(),
        0x5C => "Right Win".into(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0xA0 => "Left Shift".into(),
        0xA1 => "Right Shift".into(),
        0xA2 => "Left Ctrl".into(),
        0xA3 => "Right Ctrl".into(),
        0xA4 => "Left Alt".into(),
        0xA5 => "Right Alt".into(),
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        _ => format!("VK(0x{vk:02X})"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    StartDictation,
    StopDictation,
    StartCommand,
    StopCommand,
    CancelDictation,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActiveContext {
    pub process_name: String,
    pub window_title: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum PasteShortcut {
    #[default]
    CtrlV,
    CtrlShiftV,
    UnicodeKeystrokes,
}

impl PasteShortcut {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::CtrlV => "Ctrl + V",
            Self::CtrlShiftV => "Ctrl + Shift + V",
            Self::UnicodeKeystrokes => "Unicode Keystrokes",
        }
    }

    pub fn all() -> &'static [Self] {
        &[Self::CtrlV, Self::CtrlShiftV, Self::UnicodeKeystrokes]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrecedingTextProbe {
    StartOfField,
    Chars(String),
    Unknown,
}

pub trait ContextProvider: Send + Sync {
    fn capture_active_context(&self) -> ActiveContext;
    fn read_preceding_text(&self) -> PrecedingTextProbe {
        PrecedingTextProbe::Unknown
    }
    fn read_selected_text(&self) -> Option<String> {
        None
    }
    fn foreground_window_id(&self) -> isize {
        0
    }
}

pub trait TextInjector: Send + Sync {
    fn inject_text(
        &self,
        text: &str,
        shortcut: PasteShortcut,
        restore_delay_ms: u64,
    ) -> Result<(), OsError>;

    fn capture_selection_via_copy(&self) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_names_cover_common_and_extended_keys() {
        assert_eq!(vk_display_name(0xA5), "Right Alt");
        assert_eq!(vk_display_name(0x14), "Caps Lock");
        assert_eq!(vk_display_name(0x5B), "Left Win");
        assert_eq!(vk_display_name(0x78), "F9");
        assert_eq!(vk_display_name(0xC0), "`");
    }
}

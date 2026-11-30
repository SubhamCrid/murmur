pub mod traits;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "windows")]
pub use self::windows::{
    HotkeyRecorder, RecordOutcome, WindowsContextProvider, WindowsHotkeyManager,
    WindowsTextInjector, windows_prefers_dark_theme,
};

pub use traits::{
    ActiveContext, ContextProvider, HotkeyBinding, HotkeyEvent, HotkeyTriggerMode, OsError,
    PasteShortcut, PrecedingTextProbe, TextInjector, vk_display_name,
};

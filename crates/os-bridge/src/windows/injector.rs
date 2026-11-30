use std::ptr;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY,
    VK_C, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
    VK_RWIN, VK_V,
};

use crate::traits::{OsError, PasteShortcut, TextInjector};

const CF_UNICODETEXT: u32 = 13;

#[derive(Default)]
pub struct WindowsTextInjector;

impl TextInjector for WindowsTextInjector {
    fn inject_text(
        &self,
        text: &str,
        shortcut: PasteShortcut,
        restore_delay_ms: u64,
    ) -> Result<(), OsError> {
        if text.is_empty() {
            return Ok(());
        }

        if shortcut == PasteShortcut::UnicodeKeystrokes {
            return send_unicode_string(text);
        }

        match paste_preserving_clipboard(text, shortcut, restore_delay_ms) {
            Ok(()) => Ok(()),
            Err(err) => {
                tracing::warn!(?err, "clipboard paste failed, falling back to Unicode input");
                send_unicode_string(text)
            }
        }
    }

    fn capture_selection_via_copy(&self) -> Option<String> {
        let previous = read_clipboard_unicode_text();
        let seq_before = unsafe { GetClipboardSequenceNumber() };
        release_stuck_modifiers();
        thread::sleep(Duration::from_millis(20));

        if send_combo(&[VK_LCONTROL, VK_C]).is_err() {
            return None;
        }
        thread::sleep(Duration::from_millis(65));
        let seq_after = unsafe { GetClipboardSequenceNumber() };
        if seq_after == seq_before {
            return None;
        }

        let captured = read_clipboard_unicode_text().filter(|s| !s.trim().is_empty());
        if let Some(prev) = previous {
            let _ = write_clipboard_unicode_text(&prev);
        } else {
            unsafe {
                if OpenClipboard(None).is_ok() {
                    let _ = EmptyClipboard();
                    let _ = CloseClipboard();
                }
            }
        }
        captured
    }
}

fn paste_preserving_clipboard(
    text: &str,
    shortcut: PasteShortcut,
    restore_delay_ms: u64,
) -> Result<(), OsError> {
    let previous = read_clipboard_unicode_text();
    release_stuck_modifiers();
    thread::sleep(Duration::from_millis(25));
    write_clipboard_unicode_text(text)?;
    let seq_after_set = unsafe { GetClipboardSequenceNumber() };
    thread::sleep(Duration::from_millis(30));

    let paste_res = match shortcut {
        PasteShortcut::CtrlV => send_combo(&[VK_LCONTROL, VK_V]),
        PasteShortcut::CtrlShiftV => send_combo(&[VK_LCONTROL, VK_LSHIFT, VK_V]),
        PasteShortcut::UnicodeKeystrokes => Ok(()),
    };

    // Delay clipboard restoration so Chromium/Electron completes its async paste read.
    let delay = restore_delay_ms.clamp(100, 1500);
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(delay));
        let current_seq = unsafe { GetClipboardSequenceNumber() };
        if current_seq != seq_after_set {
            return;
        }
        if let Some(prev) = previous {
            let _ = write_clipboard_unicode_text(&prev);
        } else {
            unsafe {
                if OpenClipboard(None).is_ok() {
                    let _ = EmptyClipboard();
                    let _ = CloseClipboard();
                }
            }
        }
    });

    paste_res
}

fn release_stuck_modifiers() {
    let candidates = [
        VK_MENU,
        VK_LMENU,
        VK_RMENU,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LWIN,
        VK_RWIN,
    ];
    let mut ups = Vec::new();
    for vk in candidates {
        let down = unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 };
        if down {
            ups.push(make_vk_input(vk, true));
        }
    }
    if !ups.is_empty() {
        unsafe {
            let _ = SendInput(&ups, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

fn make_vk_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    let mut flags = if key_up {
        KEYEVENTF_KEYUP
    } else {
        Default::default()
    };
    if matches!(vk, VK_RMENU | VK_RCONTROL | VK_LWIN | VK_RWIN) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn read_clipboard_unicode_text() -> Option<String> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = (|| {
            let handle: HANDLE = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let max_u16 = GlobalSize(hglobal) / 2;
            let slice = std::slice::from_raw_parts(ptr, max_u16);
            let nul = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            let s = String::from_utf16_lossy(&slice[..nul]);
            let _ = GlobalUnlock(hglobal);
            Some(s)
        })();
        let _ = CloseClipboard();
        result
    }
}

fn write_clipboard_unicode_text(text: &str) -> Result<(), OsError> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        let mut opened = false;
        for _ in 0..8 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            thread::sleep(Duration::from_millis(12));
        }
        if !opened {
            return Err(OsError::Injection("could not open Windows clipboard".into()));
        }

        let res = (|| -> Result<(), OsError> {
            EmptyClipboard().map_err(|e| OsError::Injection(e.to_string()))?;
            let hglobal = GlobalAlloc(GMEM_MOVEABLE, byte_len)
                .map_err(|e| OsError::Injection(e.to_string()))?;
            let dst = GlobalLock(hglobal) as *mut u16;
            if dst.is_null() {
                return Err(OsError::Injection("GlobalLock returned null".into()));
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            let _ = GlobalUnlock(hglobal);

            SetClipboardData(CF_UNICODETEXT, HANDLE(hglobal.0))
                .map_err(|e| OsError::Injection(e.to_string()))?;
            Ok(())
        })();

        let _ = CloseClipboard();
        res
    }
}

fn send_combo(keys: &[VIRTUAL_KEY]) -> Result<(), OsError> {
    for &vk in keys {
        let inp = [make_vk_input(vk, false)];
        let sent = unsafe { SendInput(&inp, std::mem::size_of::<INPUT>() as i32) };
        if sent != 1 {
            return Err(OsError::Injection("SendInput key-down incomplete".into()));
        }
        thread::sleep(Duration::from_millis(14));
    }
    for &vk in keys.iter().rev() {
        let inp = [make_vk_input(vk, true)];
        let sent = unsafe { SendInput(&inp, std::mem::size_of::<INPUT>() as i32) };
        if sent != 1 {
            return Err(OsError::Injection("SendInput key-up incomplete".into()));
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn send_unicode_string(text: &str) -> Result<(), OsError> {
    let mut inputs = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
    }

    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(OsError::Injection("SendInput Unicode injection failed".into()));
    }
    Ok(())
}

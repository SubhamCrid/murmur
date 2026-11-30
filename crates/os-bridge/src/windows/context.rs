use std::path::Path;

use windows::Win32::Foundation::{BOOL, CloseHandle, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, IUIAutomationTextPattern2,
    IUIAutomationTextRange, IUIAutomationValuePattern, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TextUnit_Character, TextUnit_Paragraph, UIA_TextPattern2Id,
    UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
};
use windows::core::{Interface, w};

use crate::traits::{ActiveContext, ContextProvider, PrecedingTextProbe};

#[derive(Default)]
pub struct WindowsContextProvider;

impl ContextProvider for WindowsContextProvider {
    fn capture_active_context(&self) -> ActiveContext {
        unsafe {
            let hwnd: HWND = GetForegroundWindow();
            if hwnd.0.is_null() {
                return ActiveContext::default();
            }

            let window_title = read_window_title(hwnd);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let process_name = if pid != 0 {
                read_process_name(pid).unwrap_or_default()
            } else {
                String::new()
            };

            ActiveContext {
                process_name,
                window_title,
            }
        }
    }

    fn read_preceding_text(&self) -> PrecedingTextProbe {
        unsafe { read_uia_preceding_text() }
    }

    fn read_selected_text(&self) -> Option<String> {
        unsafe { read_uia_selected_text() }
    }

    fn foreground_window_id(&self) -> isize {
        unsafe { GetForegroundWindow().0 as isize }
    }
}

pub fn windows_prefers_dark_theme() -> bool {
    unsafe {
        let mut value: u32 = 1;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        );
        if status.is_ok() {
            value == 0
        } else {
            false
        }
    }
}

unsafe fn read_window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..copied.max(0) as usize])
}

unsafe fn read_process_name(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    ok.ok()?;
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&full)
        .file_name()
        .and_then(|n| n.to_str())
        .map(ToString::to_string)
}

unsafe fn read_uia_preceding_text() -> PrecedingTextProbe {
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let should_uninit = com_hr.is_ok();

    let result = (|| -> windows::core::Result<PrecedingTextProbe> {
        let uia: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)? };
        let focused = unsafe { uia.GetFocusedElement()? };
        if unsafe { focused.CurrentIsPassword() }.is_ok_and(|b| b.as_bool()) {
            return Ok(PrecedingTextProbe::Unknown);
        }

        if let Some(range) = unsafe { acquire_caret_or_selection_range(&focused) } {
            // Handle contenteditable block starts cleanly without inserting leading spaces.
            if let Ok(para_probe) = unsafe { range.Clone() }
                && unsafe {
                    para_probe.MoveEndpointByRange(
                        TextPatternRangeEndpoint_End,
                        &range,
                        TextPatternRangeEndpoint_Start,
                    )
                }
                .is_ok()
                && unsafe { para_probe.ExpandToEnclosingUnit(TextUnit_Paragraph) }.is_ok()
                && unsafe {
                    para_probe.CompareEndpoints(
                        TextPatternRangeEndpoint_Start,
                        &range,
                        TextPatternRangeEndpoint_Start,
                    )
                } == Ok(0)
            {
                return Ok(PrecedingTextProbe::StartOfField);
            }

            let probe = unsafe { range.Clone()? };
            unsafe {
                probe.MoveEndpointByRange(
                    TextPatternRangeEndpoint_End,
                    &range,
                    TextPatternRangeEndpoint_Start,
                )?;
            }
            let moved = unsafe {
                probe.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -2)?
            };
            if moved == 0 {
                return Ok(PrecedingTextProbe::StartOfField);
            }
            let bstr = unsafe { probe.GetText(-1)? };
            let text = bstr.to_string();
            if text.is_empty() {
                return Ok(PrecedingTextProbe::Unknown);
            }
            return Ok(PrecedingTextProbe::Chars(text));
        }

        if let Ok(val_unk) = unsafe { focused.GetCurrentPattern(UIA_ValuePatternId) }
            && let Ok(val_pat) = val_unk.cast::<IUIAutomationValuePattern>()
            && let Ok(val) = unsafe { val_pat.CurrentValue() }
            && val.is_empty()
        {
            return Ok(PrecedingTextProbe::StartOfField);
        }

        Ok(PrecedingTextProbe::Unknown)
    })();

    if should_uninit {
        unsafe { CoUninitialize() };
    }

    result.unwrap_or(PrecedingTextProbe::Unknown)
}

unsafe fn read_uia_selected_text() -> Option<String> {
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let should_uninit = com_hr.is_ok();

    let result = (|| -> windows::core::Result<Option<String>> {
        let uia: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)? };
        let focused = unsafe { uia.GetFocusedElement()? };
        if unsafe { focused.CurrentIsPassword() }.is_ok_and(|b| b.as_bool()) {
            return Ok(None);
        }

        if let Ok(pattern_unk) = unsafe { focused.GetCurrentPattern(UIA_TextPatternId) }
            && let Ok(text_pattern) = pattern_unk.cast::<IUIAutomationTextPattern>()
            && let Ok(ranges) = unsafe { text_pattern.GetSelection() }
            && unsafe { ranges.Length() }.unwrap_or(0) > 0
            && let Ok(first) = unsafe { ranges.GetElement(0) }
        {
            let bstr = unsafe { first.GetText(-1)? };
            let text = bstr.to_string();
            if !text.trim().is_empty() {
                return Ok(Some(text));
            }
        }
        Ok(None)
    })();

    if should_uninit {
        unsafe { CoUninitialize() };
    }

    result.ok().flatten()
}

unsafe fn acquire_caret_or_selection_range(
    focused: &windows::Win32::UI::Accessibility::IUIAutomationElement,
) -> Option<IUIAutomationTextRange> {
    if let Ok(pattern_unk) = unsafe { focused.GetCurrentPattern(UIA_TextPatternId) }
        && let Ok(text_pattern) = pattern_unk.cast::<IUIAutomationTextPattern>()
        && let Ok(ranges) = unsafe { text_pattern.GetSelection() }
        && unsafe { ranges.Length() }.unwrap_or(0) > 0
        && let Ok(first) = unsafe { ranges.GetElement(0) }
    {
        return Some(first);
    }

    if let Ok(pattern2_unk) = unsafe { focused.GetCurrentPattern(UIA_TextPattern2Id) }
        && let Ok(text_pattern2) = pattern2_unk.cast::<IUIAutomationTextPattern2>()
    {
        let mut is_active = BOOL(0);
        if let Ok(caret_range) = unsafe { text_pattern2.GetCaretRange(&mut is_active) }
            && is_active.as_bool()
        {
            return Some(caret_range);
        }
    }

    None
}

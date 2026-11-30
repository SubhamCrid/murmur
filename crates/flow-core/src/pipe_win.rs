use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    BOOL, CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0,
    WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenMutexW, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, ReleaseMutex, SYNCHRONIZATION_ACCESS_RIGHTS, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, PostMessageW, SW_RESTORE, SW_SHOW,
    SetForegroundWindow, ShowWindow, WM_CLOSE, WS_EX_TOOLWINDOW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::ipc::{IpcRequest, IpcResponse, PIPE_NAME};

pub const DAEMON_LOCK_NAME: &str = r"Local\MurmurDaemonLock";
pub const UI_LOCK_NAME: &str = r"Local\MurmurUiLock";

/// Holds a process-scoped Win32 named mutex until dropped.
pub struct NamedMutexGuard(HANDLE);

unsafe impl Send for NamedMutexGuard {}

impl Drop for NamedMutexGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn try_acquire_named_mutex(name: &str) -> Result<Option<NamedMutexGuard>, String> {
    wait_and_acquire_named_mutex(name, Duration::ZERO)
}

pub fn wait_and_acquire_named_mutex(
    name: &str,
    timeout: Duration,
) -> Result<Option<NamedMutexGuard>, String> {
    let wide = to_wide_null(name);
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }
        .map_err(|e| format!("CreateMutexW({name}) failed: {e}"))?;
    let wait_ms = timeout.as_millis().min(u32::MAX as u128) as u32;
    let status = unsafe { WaitForSingleObject(handle, wait_ms) };
    if status == WAIT_OBJECT_0 || status == WAIT_ABANDONED {
        Ok(Some(NamedMutexGuard(handle)))
    } else {
        unsafe {
            let _ = CloseHandle(handle);
        }
        Ok(None)
    }
}

pub fn is_named_mutex_held(name: &str) -> bool {
    let wide = to_wide_null(name);
    const MUTEX_SYNCHRONIZE: u32 = 0x0010_0000;
    let Ok(handle) = (unsafe {
        OpenMutexW(
            SYNCHRONIZATION_ACCESS_RIGHTS(MUTEX_SYNCHRONIZE),
            false,
            PCWSTR(wide.as_ptr()),
        )
    }) else {
        return false;
    };
    let status = unsafe { WaitForSingleObject(handle, 0) };
    let held = if status == WAIT_OBJECT_0 || status == WAIT_ABANDONED {
        unsafe {
            let _ = ReleaseMutex(handle);
        }
        false
    } else {
        true
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    held
}

pub fn wait_for_daemon_ready(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if matches!(send_ipc_request(&IpcRequest::Ping), Ok(IpcResponse::Ok)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    false
}

/// Restores and brings Murmur's existing Dashboard window to the foreground, if open.
pub fn focus_existing_ui_window() -> bool {
    let windows = find_murmur_dashboard_windows();
    let Some(&hwnd) = windows.first() else {
        return false;
    };
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

/// Requests any open Murmur Dashboard window belonging to this executable to close cleanly.
pub fn close_existing_ui_windows() {
    for hwnd in find_murmur_dashboard_windows() {
        unsafe {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn find_murmur_dashboard_windows() -> Vec<HWND> {
    let expected_exe = std::env::current_exe().ok();
    let mut ctx = EnumCtx {
        expected_exe_name: expected_exe
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| "murmur.exe".into()),
        found: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_dashboard_cb), LPARAM(&mut ctx as *mut EnumCtx as isize));
    }
    ctx.found
}

struct EnumCtx {
    expected_exe_name: String,
    found: Vec<HWND>,
}

unsafe extern "system" fn enum_dashboard_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx) };
    if unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok_and(|owner| !owner.0.is_null()) {
        return BOOL(1);
    }
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len != 6 {
        return BOOL(1);
    }
    let mut title_buf = [0u16; 16];
    let copied = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
    if copied <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&title_buf[..copied as usize]);
    if title != "Murmur" {
        return BOOL(1);
    }

    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return BOOL(1);
    }
    if process_matches_exe_name(pid, &ctx.expected_exe_name) {
        ctx.found.push(hwnd);
    }
    BOOL(1)
}

fn process_matches_exe_name(pid: u32, expected_lower_name: &str) -> bool {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok {
            return false;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(expected_lower_name))
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn send_ipc_request(req: &IpcRequest) -> Result<IpcResponse, String> {
    let wide = to_wide_null(PIPE_NAME);
    let mut handle = INVALID_HANDLE_VALUE;
    for _ in 0..16 {
        let res = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        if let Ok(h) = res {
            handle = h;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    if handle == INVALID_HANDLE_VALUE {
        return Err("Murmur daemon is not running".into());
    }

    let mut file = unsafe { std::fs::File::from_raw_handle(handle.0) };
    let mut payload = serde_json::to_string(req).map_err(|e| e.to_string())?;
    payload.push('\n');
    file.write_all(payload.as_bytes()).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;

    let mut reader = BufReader::new(file);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str::<IpcResponse>(line.trim()).map_err(|e| e.to_string())
}

pub fn serve_ipc_forever<F>(handler: F)
where
    F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
{
    let wide = to_wide_null(PIPE_NAME);
    loop {
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                8,
                65536,
                65536,
                0,
                None,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        let connected = unsafe { ConnectNamedPipe(pipe, None) };
        if connected.is_err() {
            // Note: ConnectNamedPipe returns ERROR_PIPE_CONNECTED if client connected before call.
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(535) {
                unsafe {
                    let _ = CloseHandle(pipe);
                }
                continue;
            }
        }

        let file = unsafe { std::fs::File::from_raw_handle(pipe.0) };
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        if reader.read_line(&mut line).is_ok() && !line.trim().is_empty() {
            let resp = match serde_json::from_str::<IpcRequest>(line.trim()) {
                Ok(req) => handler(req),
                Err(e) => IpcResponse::Err(format!("invalid IPC request: {e}")),
            };
            if let Ok(mut json) = serde_json::to_string(&resp) {
                json.push('\n');
                let mut file = reader.into_inner();
                let _ = file.write_all(json.as_bytes());
                let _ = file.flush();
            }
        }
    }
}

pub fn process_rss_mb(pid: u32) -> f64 {
    unsafe {
        let Ok(handle): windows::core::Result<HANDLE> =
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
        else {
            return 0.0;
        };
        let mut pmc = PROCESS_MEMORY_COUNTERS::default();
        let ok = GetProcessMemoryInfo(
            handle,
            &mut pmc,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        );
        let _ = CloseHandle(handle);
        if ok.is_ok() {
            (pmc.WorkingSetSize as f64) / (1024.0 * 1024.0)
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_mutex_guard_enforces_exclusivity_across_threads_and_releases_on_drop() {
        let name = format!(r"Local\MurmurTestLock_{}", std::process::id());
        assert!(!is_named_mutex_held(&name));

        let (hold_tx, hold_rx) = std::sync::mpsc::channel();
        let (drop_tx, drop_rx) = std::sync::mpsc::channel();
        let name_bg = name.clone();
        let handle = std::thread::spawn(move || {
            let guard = try_acquire_named_mutex(&name_bg).unwrap().expect("initial acquire");
            let _ = hold_tx.send(());
            let _ = drop_rx.recv();
            drop(guard);
        });

        hold_rx.recv().unwrap();
        assert!(is_named_mutex_held(&name));
        assert!(try_acquire_named_mutex(&name).unwrap().is_none());

        let _ = drop_tx.send(());
        handle.join().unwrap();

        assert!(!is_named_mutex_held(&name));
        let reacquired = try_acquire_named_mutex(&name).unwrap();
        assert!(reacquired.is_some());
    }
}

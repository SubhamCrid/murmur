use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::PCWSTR;

use crate::ipc::{IpcRequest, IpcResponse, PIPE_NAME};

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

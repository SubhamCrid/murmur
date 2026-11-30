pub mod sys;

use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Instant;

use libloading::Library;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MoonshineError {
    #[error("failed to load Moonshine library from {path}: {source}")]
    LibraryLoad {
        path: PathBuf,
        #[source]
        source: libloading::Error,
    },
    #[error("failed to resolve symbol `{symbol}` in Moonshine library: {source}")]
    SymbolLookup {
        symbol: &'static str,
        #[source]
        source: libloading::Error,
    },
    #[error("Moonshine engine error ({code}): {message}")]
    Engine { code: i32, message: String },
    #[error("invalid interior NUL byte in FFI string")]
    InteriorNul(#[from] std::ffi::NulError),
    #[error("no active transcriber loaded")]
    NotLoaded,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum MoonshineArch {
    TinyStreaming,
    #[default]
    SmallStreaming,
    MediumStreaming,
}

impl MoonshineArch {
    pub fn to_c_arch(self) -> u32 {
        match self {
            Self::TinyStreaming => sys::MOONSHINE_MODEL_ARCH_TINY_STREAMING,
            Self::SmallStreaming => sys::MOONSHINE_MODEL_ARCH_SMALL_STREAMING,
            Self::MediumStreaming => sys::MOONSHINE_MODEL_ARCH_MEDIUM_STREAMING,
        }
    }

    pub fn default_dir_name(self) -> &'static str {
        match self {
            Self::TinyStreaming => "models/moonshine-tiny-streaming-en",
            Self::SmallStreaming => "models/moonshine-small-streaming-en",
            Self::MediumStreaming => "models/moonshine-medium-streaming-en",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::TinyStreaming => "Moonshine Tiny Streaming (43 MB)",
            Self::SmallStreaming => "Moonshine Small Streaming (136 MB)",
            Self::MediumStreaming => "Moonshine Medium Streaming (257 MB)",
        }
    }

    pub fn all() -> &'static [Self] {
        &[
            Self::TinyStreaming,
            Self::SmallStreaming,
            Self::MediumStreaming,
        ]
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MoonshineLiveState {
    pub committed_text: String,
    pub pending_text: String,
    pub full_live_text: String,
    pub latency_ms: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MoonshineFinalResult {
    pub text: String,
    pub line_count: usize,
    pub latency_ms: u32,
}

struct LoadedSymbols {
    error_to_string: sys::FnErrorToString,
    load_transcriber_from_files: sys::FnLoadTranscriberFromFiles,
    free_transcriber: sys::FnFreeTranscriber,
    set_keyterms: sys::FnSetKeyterms,
    transcribe_without_streaming: sys::FnTranscribeWithoutStreaming,
    create_stream: sys::FnCreateStream,
    free_stream: sys::FnFreeStream,
    start_stream: sys::FnStartStream,
    stop_stream: sys::FnStopStream,
    add_audio_to_stream: sys::FnAddAudioToStream,
    transcribe_stream: sys::FnTranscribeStream,
}

pub struct MoonshineRuntime {
    _ort_lib: Library,
    _lib: Library,
    syms: LoadedSymbols,
    transcriber_handle: Option<i32>,
    active_stream: Option<i32>,
    last_pass_secs: f64,
    stream_audio_secs: f64,
    last_poll_audio_secs: f64,
}

unsafe impl Send for MoonshineRuntime {}

impl Drop for MoonshineRuntime {
    fn drop(&mut self) {
        self.close_stream();
        if let Some(h) = self.transcriber_handle.take() {
            unsafe { (self.syms.free_transcriber)(h) };
        }
    }
}

impl MoonshineRuntime {
    pub fn resolve_library_dir(explicit: Option<&Path>) -> Option<PathBuf> {
        if let Some(p) = explicit
            && p.join("moonshine.dll").is_file()
            && p.join("onnxruntime.dll").is_file()
        {
            return Some(p.to_path_buf());
        }

        let mut candidates = Vec::new();
        let exe_opt = std::env::current_exe().ok();
        let installed_mode = exe_opt.as_ref().is_some_and(|exe| {
            std::env::var_os("LOCALAPPDATA").is_some_and(|local| {
                let programs_murmur = PathBuf::from(local).join("Programs").join("Murmur");
                exe.parent()
                    .is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&programs_murmur.to_string_lossy()))
            })
        });

        if let Some(exe) = &exe_opt
            && let Some(parent) = exe.parent()
        {
            candidates.push(parent.to_path_buf());
            candidates.push(parent.join("vendor").join("moonshine").join("windows-x86_64"));
        }

        if installed_mode {
            push_local_app_data_candidates(&mut candidates);
        }

        if let Some(exe) = &exe_opt {
            for ancestor in exe.ancestors().skip(2).take(4) {
                candidates.push(ancestor.to_path_buf());
                candidates.push(ancestor.join("vendor").join("moonshine").join("windows-x86_64"));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.clone());
            candidates.push(cwd.join("vendor").join("moonshine").join("windows-x86_64"));
        }
        if !installed_mode {
            push_local_app_data_candidates(&mut candidates);
        }

        candidates
            .into_iter()
            .find(|dir| dir.join("moonshine.dll").is_file() && dir.join("onnxruntime.dll").is_file())
    }

    pub fn open(lib_dir: &Path) -> Result<Self, MoonshineError> {
        let abs_dir = std::path::absolute(lib_dir).unwrap_or_else(|_| lib_dir.to_path_buf());
        let ort_path = abs_dir.join("onnxruntime.dll");
        let ms_path = abs_dir.join("moonshine.dll");

        // Load onnxruntime.dll + moonshine.dll pinned to `abs_dir` first so Windows never resolves a
        // conflicting runtime DLL from PATH or an unrelated working directory.
        let ort_lib = load_pinned_library(&ort_path).map_err(|source| {
            MoonshineError::LibraryLoad {
                path: ort_path,
                source,
            }
        })?;
        let lib = load_pinned_library(&ms_path).map_err(|source| {
            MoonshineError::LibraryLoad {
                path: ms_path,
                source,
            }
        })?;

        macro_rules! load_sym {
            ($name:literal, $ty:ty) => {{
                let sym: libloading::Symbol<'_, $ty> =
                    unsafe { lib.get($name) }.map_err(|source| MoonshineError::SymbolLookup {
                        symbol: std::str::from_utf8($name).unwrap_or("?"),
                        source,
                    })?;
                *sym
            }};
        }

        let syms = LoadedSymbols {
            error_to_string: load_sym!(b"moonshine_error_to_string\0", sys::FnErrorToString),
            load_transcriber_from_files: load_sym!(
                b"moonshine_load_transcriber_from_files\0",
                sys::FnLoadTranscriberFromFiles
            ),
            free_transcriber: load_sym!(b"moonshine_free_transcriber\0", sys::FnFreeTranscriber),
            set_keyterms: load_sym!(
                b"moonshine_transcriber_set_keyterms\0",
                sys::FnSetKeyterms
            ),
            transcribe_without_streaming: load_sym!(
                b"moonshine_transcribe_without_streaming\0",
                sys::FnTranscribeWithoutStreaming
            ),
            create_stream: load_sym!(b"moonshine_create_stream\0", sys::FnCreateStream),
            free_stream: load_sym!(b"moonshine_free_stream\0", sys::FnFreeStream),
            start_stream: load_sym!(b"moonshine_start_stream\0", sys::FnStartStream),
            stop_stream: load_sym!(b"moonshine_stop_stream\0", sys::FnStopStream),
            add_audio_to_stream: load_sym!(
                b"moonshine_transcribe_add_audio_to_stream\0",
                sys::FnAddAudioToStream
            ),
            transcribe_stream: load_sym!(
                b"moonshine_transcribe_stream\0",
                sys::FnTranscribeStream
            ),
        };

        Ok(Self {
            _ort_lib: ort_lib,
            _lib: lib,
            syms,
            transcriber_handle: None,
            active_stream: None,
            last_pass_secs: 0.0,
            stream_audio_secs: 0.0,
            last_poll_audio_secs: 0.0,
        })
    }

    fn err_from_code(&self, code: i32) -> MoonshineError {
        let msg = unsafe {
            let ptr = (self.syms.error_to_string)(code);
            if ptr.is_null() {
                "unknown Moonshine error".to_string()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        };
        MoonshineError::Engine { code, message: msg }
    }

    pub fn load_transcriber(
        &mut self,
        model_dir: &Path,
        arch: MoonshineArch,
    ) -> Result<(), MoonshineError> {
        self.close_stream();
        if let Some(old) = self.transcriber_handle.take() {
            unsafe { (self.syms.free_transcriber)(old) };
        }

        let path_c = CString::new(model_dir.to_string_lossy().as_ref())?;
        let opt_name = CString::new("decode_incomplete_lines")?;
        let opt_val = CString::new("true")?;
        let opts = [sys::MoonshineOption {
            name: opt_name.as_ptr(),
            value: opt_val.as_ptr(),
        }];

        let handle = unsafe {
            (self.syms.load_transcriber_from_files)(
                path_c.as_ptr(),
                arch.to_c_arch(),
                opts.as_ptr(),
                opts.len() as u64,
                sys::MOONSHINE_HEADER_VERSION,
            )
        };
        if handle < 0 {
            return Err(self.err_from_code(handle));
        }
        self.transcriber_handle = Some(handle);
        tracing::info!(?model_dir, ?arch, handle, "loaded Moonshine transcriber");
        Ok(())
    }

    pub fn set_keyterms(&mut self, terms: &[String]) -> Result<(), MoonshineError> {
        let h = self.transcriber_handle.ok_or(MoonshineError::NotLoaded)?;
        let cleaned: Vec<String> = terms
            .iter()
            .map(|t| t.replace(',', " ").trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let csv = cleaned.join(",");
        let csv_c = CString::new(csv)?;
        let rc = unsafe { (self.syms.set_keyterms)(h, csv_c.as_ptr()) };
        if rc != sys::MOONSHINE_ERROR_NONE {
            return Err(self.err_from_code(rc));
        }
        Ok(())
    }

    pub fn start_stream(&mut self) -> Result<(), MoonshineError> {
        let h = self.transcriber_handle.ok_or(MoonshineError::NotLoaded)?;
        self.close_stream();

        let sh = unsafe { (self.syms.create_stream)(h, 0) };
        if sh < 0 {
            return Err(self.err_from_code(sh));
        }
        let rc = unsafe { (self.syms.start_stream)(h, sh) };
        if rc != sys::MOONSHINE_ERROR_NONE {
            unsafe {
                let _ = (self.syms.free_stream)(h, sh);
            }
            return Err(self.err_from_code(rc));
        }
        self.active_stream = Some(sh);
        self.last_pass_secs = 0.0;
        self.stream_audio_secs = 0.0;
        self.last_poll_audio_secs = 0.0;
        Ok(())
    }

    pub fn add_audio_and_poll(
        &mut self,
        pcm_16khz: &[f32],
        allow_live_decode: bool,
    ) -> Result<Option<MoonshineLiveState>, MoonshineError> {
        let h = self.transcriber_handle.ok_or(MoonshineError::NotLoaded)?;
        let sh = self.active_stream.ok_or(MoonshineError::NotLoaded)?;

        if !pcm_16khz.is_empty() {
            let rc = unsafe {
                (self.syms.add_audio_to_stream)(
                    h,
                    sh,
                    pcm_16khz.as_ptr(),
                    pcm_16khz.len() as u64,
                    16_000,
                    0,
                )
            };
            if rc != sys::MOONSHINE_ERROR_NONE {
                return Err(self.err_from_code(rc));
            }
            self.stream_audio_secs += (pcm_16khz.len() as f64) / 16_000.0;
        }

        if !allow_live_decode {
            return Ok(None);
        }

        // Match Moonshine's adaptive gating: floor 0.35s, stretched by last decode cost so we never lag behind.
        let needed = self.last_pass_secs.clamp(0.35, 3.5);
        if self.stream_audio_secs - self.last_poll_audio_secs < needed {
            return Ok(None);
        }

        self.last_poll_audio_secs = self.stream_audio_secs;
        let t0 = Instant::now();
        let mut out_ptr: *mut sys::TranscriptC = ptr::null_mut();
        let rc = unsafe { (self.syms.transcribe_stream)(h, sh, 0, &mut out_ptr) };
        self.last_pass_secs = t0.elapsed().as_secs_f64();
        if rc != sys::MOONSHINE_ERROR_NONE {
            return Err(self.err_from_code(rc));
        }

        Ok(Some(extract_live_state(out_ptr)))
    }

    pub fn stop_stream_final(&mut self) -> Result<MoonshineFinalResult, MoonshineError> {
        let h = self.transcriber_handle.ok_or(MoonshineError::NotLoaded)?;
        let Some(sh) = self.active_stream.take() else {
            return Ok(MoonshineFinalResult::default());
        };

        let rc_stop = unsafe { (self.syms.stop_stream)(h, sh) };
        if rc_stop != sys::MOONSHINE_ERROR_NONE {
            unsafe {
                let _ = (self.syms.free_stream)(h, sh);
            }
            return Err(self.err_from_code(rc_stop));
        }

        let t0 = Instant::now();
        let mut out_ptr: *mut sys::TranscriptC = ptr::null_mut();
        let rc_fin = unsafe {
            (self.syms.transcribe_stream)(h, sh, sys::MOONSHINE_FLAG_FORCE_UPDATE, &mut out_ptr)
        };
        let elapsed_ms = t0.elapsed().as_millis() as u32;
        let result = if rc_fin == sys::MOONSHINE_ERROR_NONE {
            Ok(extract_final_result(out_ptr, elapsed_ms))
        } else {
            Err(self.err_from_code(rc_fin))
        };

        unsafe {
            let _ = (self.syms.free_stream)(h, sh);
        }
        result
    }

    pub fn transcribe_offline(
        &mut self,
        pcm_16khz: &[f32],
    ) -> Result<MoonshineFinalResult, MoonshineError> {
        let h = self.transcriber_handle.ok_or(MoonshineError::NotLoaded)?;
        let mut copy = pcm_16khz.to_vec();
        let t0 = Instant::now();
        let mut out_ptr: *mut sys::TranscriptC = ptr::null_mut();
        let rc = unsafe {
            (self.syms.transcribe_without_streaming)(
                h,
                copy.as_mut_ptr(),
                copy.len() as u64,
                16_000,
                0,
                &mut out_ptr,
            )
        };
        let elapsed_ms = t0.elapsed().as_millis() as u32;
        if rc != sys::MOONSHINE_ERROR_NONE {
            return Err(self.err_from_code(rc));
        }
        Ok(extract_final_result(out_ptr, elapsed_ms))
    }

    pub fn close_stream(&mut self) {
        if let (Some(h), Some(sh)) = (self.transcriber_handle, self.active_stream.take()) {
            unsafe {
                let _ = (self.syms.stop_stream)(h, sh);
                let _ = (self.syms.free_stream)(h, sh);
            }
        }
    }
}

fn extract_live_state(out_ptr: *mut sys::TranscriptC) -> MoonshineLiveState {
    if out_ptr.is_null() {
        return MoonshineLiveState::default();
    }
    let t = unsafe { &*out_ptr };
    if t.lines.is_null() || t.line_count == 0 {
        return MoonshineLiveState::default();
    }
    let lines = unsafe { std::slice::from_raw_parts(t.lines, t.line_count as usize) };
    let mut committed = Vec::new();
    let mut pending = Vec::new();
    let mut latency_ms = 0;

    for line in lines {
        latency_ms = line.last_transcription_latency_ms;
        if line.text.is_null() {
            continue;
        }
        let s = unsafe { CStr::from_ptr(line.text) }
            .to_string_lossy()
            .trim()
            .to_string();
        if s.is_empty() {
            continue;
        }
        if line.is_complete != 0 {
            committed.push(s);
        } else {
            pending.push(s);
        }
    }

    let committed_text = committed.join(" ");
    let pending_text = pending.join(" ");
    let full_live_text = match (committed_text.is_empty(), pending_text.is_empty()) {
        (true, true) => String::new(),
        (false, true) => committed_text.clone(),
        (true, false) => pending_text.clone(),
        (false, false) => format!("{committed_text} {pending_text}"),
    };

    MoonshineLiveState {
        committed_text,
        pending_text,
        full_live_text,
        latency_ms,
    }
}

fn extract_final_result(out_ptr: *mut sys::TranscriptC, fallback_ms: u32) -> MoonshineFinalResult {
    if out_ptr.is_null() {
        return MoonshineFinalResult {
            text: String::new(),
            line_count: 0,
            latency_ms: fallback_ms,
        };
    }
    let t = unsafe { &*out_ptr };
    if t.lines.is_null() || t.line_count == 0 {
        return MoonshineFinalResult {
            text: String::new(),
            line_count: 0,
            latency_ms: fallback_ms,
        };
    }
    let lines = unsafe { std::slice::from_raw_parts(t.lines, t.line_count as usize) };
    let mut parts = Vec::new();
    let mut latency_ms = fallback_ms;
    for line in lines {
        if line.last_transcription_latency_ms > 0 {
            latency_ms = line.last_transcription_latency_ms;
        }
        if line.text.is_null() {
            continue;
        }
        let s = unsafe { CStr::from_ptr(line.text) }
            .to_string_lossy()
            .trim()
            .to_string();
        if !s.is_empty() {
            parts.push(s);
        }
    }
    MoonshineFinalResult {
        text: parts.join(" "),
        line_count: lines.len(),
        latency_ms,
    }
}

fn push_local_app_data_candidates(candidates: &mut Vec<PathBuf>) {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local_path = PathBuf::from(local);
        // `directories::ProjectDirs::from("com", "Murmur", "Murmur")` resolves to `Murmur\Murmur\data` on Windows.
        candidates.push(
            local_path
                .join("Murmur")
                .join("Murmur")
                .join("data")
                .join("vendor")
                .join("moonshine")
                .join("windows-x86_64"),
        );
        candidates.push(
            local_path
                .join("Murmur")
                .join("vendor")
                .join("moonshine")
                .join("windows-x86_64"),
        );
    }
}

fn load_pinned_library(path: &Path) -> Result<Library, libloading::Error> {
    #[cfg(target_os = "windows")]
    {
        const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0000_0100;
        const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
        if let Ok(win_lib) = unsafe {
            libloading::os::windows::Library::load_with_flags(
                path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        } {
            return Ok(win_lib.into());
        }
    }
    unsafe { Library::new(path) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_moonshine_tiny_and_small_smoke_test_if_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let lib_dir = root.join("vendor/moonshine/windows-x86_64");
        let Some(resolved) = MoonshineRuntime::resolve_library_dir(Some(&lib_dir)) else {
            return;
        };
        let tiny_dir = root.join("models/moonshine-tiny-streaming-en");
        if !tiny_dir.exists() {
            return;
        }

        let mut rt = MoonshineRuntime::open(&resolved).expect("open moonshine.dll");
        rt.load_transcriber(&tiny_dir, MoonshineArch::TinyStreaming)
            .expect("load tiny-streaming-en");
        rt.set_keyterms(&["Moonshine".into(), "Murmur".into()])
            .expect("set_keyterms");

        rt.start_stream().expect("start_stream");
        let silence = vec![0.0f32; 8000];
        let _ = rt.add_audio_and_poll(&silence, true).expect("poll");
        let final_res = rt.stop_stream_final().expect("stop_stream_final");
        assert!(final_res.text.is_empty());
    }
}

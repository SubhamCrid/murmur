use std::ffi::{c_char, c_int};

pub const MOONSHINE_HEADER_VERSION: i32 = 30000;

pub const MOONSHINE_MODEL_ARCH_TINY: u32 = 0;
pub const MOONSHINE_MODEL_ARCH_BASE: u32 = 1;
pub const MOONSHINE_MODEL_ARCH_TINY_STREAMING: u32 = 2;
pub const MOONSHINE_MODEL_ARCH_BASE_STREAMING: u32 = 3;
pub const MOONSHINE_MODEL_ARCH_SMALL_STREAMING: u32 = 4;
pub const MOONSHINE_MODEL_ARCH_MEDIUM_STREAMING: u32 = 5;

pub const MOONSHINE_ERROR_NONE: i32 = 0;
pub const MOONSHINE_FLAG_FORCE_UPDATE: u32 = 1 << 0;

#[repr(C)]
pub struct MoonshineOption {
    pub name: *const c_char,
    pub value: *const c_char,
}

#[repr(C)]
pub struct TranscriptWordC {
    pub text: *const c_char,
    pub start: f32,
    pub end: f32,
    pub confidence: f32,
}

#[repr(C)]
pub struct SpeakerSpanC {
    pub start_time: f32,
    pub duration: f32,
    pub speaker_id: u64,
    pub speaker_index: u32,
    pub start_char: u64,
    pub end_char: u64,
}

#[repr(C)]
pub struct TranscriptLineC {
    pub text: *const c_char,
    pub audio_data: *const f32,
    pub audio_data_count: usize,
    pub start_time: f32,
    pub duration: f32,
    pub id: u64,
    pub is_complete: i8,
    pub is_updated: i8,
    pub is_new: i8,
    pub has_text_changed: i8,
    pub have_speakers_changed: i8,
    pub speaker_spans: *const SpeakerSpanC,
    pub speaker_span_count: u64,
    pub last_transcription_latency_ms: u32,
    pub words: *const TranscriptWordC,
    pub word_count: u64,
}

#[repr(C)]
pub struct TranscriptC {
    pub lines: *mut TranscriptLineC,
    pub line_count: u64,
}

pub type FnGetVersion = unsafe extern "C" fn() -> i32;
pub type FnErrorToString = unsafe extern "C" fn(error: i32) -> *const c_char;
pub type FnLoadTranscriberFromFiles = unsafe extern "C" fn(
    path: *const c_char,
    model_arch: u32,
    options: *const MoonshineOption,
    options_count: u64,
    moonshine_version: i32,
) -> i32;
pub type FnFreeTranscriber = unsafe extern "C" fn(transcriber_handle: i32);
pub type FnSetKeyterms =
    unsafe extern "C" fn(transcriber_handle: i32, keyterms: *const c_char) -> i32;
pub type FnTranscribeWithoutStreaming = unsafe extern "C" fn(
    transcriber_handle: i32,
    audio_data: *mut f32,
    audio_length: u64,
    sample_rate: i32,
    flags: u32,
    out_transcript: *mut *mut TranscriptC,
) -> i32;
pub type FnCreateStream = unsafe extern "C" fn(transcriber_handle: i32, flags: u32) -> i32;
pub type FnFreeStream =
    unsafe extern "C" fn(transcriber_handle: i32, stream_handle: i32) -> i32;
pub type FnStartStream =
    unsafe extern "C" fn(transcriber_handle: i32, stream_handle: i32) -> i32;
pub type FnStopStream =
    unsafe extern "C" fn(transcriber_handle: i32, stream_handle: i32) -> i32;
pub type FnAddAudioToStream = unsafe extern "C" fn(
    transcriber_handle: i32,
    stream_handle: i32,
    new_audio_data: *const f32,
    audio_length: u64,
    sample_rate: i32,
    flags: u32,
) -> i32;
pub type FnTranscribeStream = unsafe extern "C" fn(
    transcriber_handle: i32,
    stream_handle: i32,
    flags: u32,
    out_transcript: *mut *mut TranscriptC,
) -> c_int;

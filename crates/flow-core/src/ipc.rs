use serde::{Deserialize, Serialize};

use crate::config::{AppRule, AppSettings, DictionaryEntry, HistoryEntry, NoteEntry, SnippetEntry};
use crate::updater::UpdateStateSnapshot;

pub const PIPE_NAME: &str = r"\\.\pipe\murmur_daemon";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub state_label: String,
    pub paused: bool,
    pub worker_running: bool,
    pub llm_worker_running: bool,
    pub daemon_rss_mb: f64,
    pub worker_rss_mb: f64,
    pub llm_rss_mb: f64,
    pub total_dictations: usize,
    pub total_words: usize,
    pub weekly_words: usize,
    pub avg_wpm: usize,
    pub avg_total_ms: i64,
    pub bar_snoozed_secs: Option<u64>,
    pub active_model_ready: bool,
    pub active_llm_ready: bool,
    pub app_version: String,
    pub update_ready_version: Option<String>,
    pub hotkey_error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum IpcRequest {
    GetStatus,
    GetSettings,
    SaveSettings(AppSettings),
    SetPaused(bool),
    ClearBarSnooze,
    WarmWorker,
    UnloadWorker,
    UnloadAllWorkers,
    ListHistory {
        search: String,
        starred_only: bool,
        limit: usize,
    },
    ToggleStarHistory(i64),
    DeleteHistory(i64),
    ClearHistory,
    ListNotes,
    AddNote { title: String, body: String },
    UpdateNote { id: i64, title: String, body: String },
    DeleteNote(i64),
    ListDictionary,
    UpsertDictionary { term: String, hint: String, enabled: bool },
    UpdateDictionary { id: i64, term: String, hint: String, enabled: bool },
    DeleteDictionary(i64),
    ListSnippets,
    UpsertSnippet { trigger_phrase: String, replacement_text: String, enabled: bool },
    UpdateSnippet { id: i64, trigger_phrase: String, replacement_text: String, enabled: bool },
    DeleteSnippet(i64),
    ListAppRules,
    AddAppRule(AppRule),
    UpdateAppRule(AppRule),
    DeleteAppRule(i64),
    GetUpdateState,
    CheckForUpdates,
    DownloadUpdate,
    InstallUpdate { relaunch_ui: bool },
    Ping,
    Shutdown,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum IpcResponse {
    Status(DaemonStatus),
    Settings(AppSettings),
    History(Vec<HistoryEntry>),
    Notes(Vec<NoteEntry>),
    Dictionary(Vec<DictionaryEntry>),
    Snippets(Vec<SnippetEntry>),
    AppRules(Vec<AppRule>),
    UpdateState(UpdateStateSnapshot),
    Ok,
    Err(String),
}

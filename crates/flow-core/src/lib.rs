pub mod config;
pub mod ipc;
#[cfg(target_os = "windows")]
pub mod pipe_win;
pub mod refiner;
pub mod storage;
pub mod worker_proto;

pub use config::{
    AppRule, AppSettings, BarDockEdge, BarVisibility, DictationMode, DictionaryEntry, HistoryEntry,
    HistoryStats, InstalledModelInfo, NoteEntry, RamPolicy, SnippetEntry, TonePreset, UiTheme,
    is_valid_model_dir,
};
pub use ipc::{DaemonStatus, IpcRequest, IpcResponse, PIPE_NAME};
pub use refiner::{ResolvedRule, apply_boundary_spacing, match_app_rule, refine_transcript};
pub use storage::{Storage, StorageError};
pub use worker_proto::{WorkerError, WorkerManager, WorkerRequest, WorkerResponse};

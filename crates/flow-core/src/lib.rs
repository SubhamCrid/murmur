pub mod config;
pub mod ipc;
pub mod llm_worker;
pub mod model_catalog;
#[cfg(target_os = "windows")]
pub mod pipe_win;
pub mod refiner;
pub mod storage;
pub mod worker_proto;

pub use config::{
    AppRule, AppSettings, BarDockEdge, BarVisibility, DictationMode, DictionaryEntry, HistoryEntry,
    HistoryStats, InstalledModelInfo, NoteEntry, RamPolicy, RefinerMode, SnippetEntry, TonePreset,
    UiTheme, is_valid_model_dir,
};
pub use ipc::{DaemonStatus, IpcRequest, IpcResponse, PIPE_NAME};
pub use llm_worker::LlmWorkerManager;
pub use model_catalog::{
    CatalogTarget, DownloadProgress, InstallOutcome, LlmCatalogInfo, LlmModelId, candidate_roots,
    install_catalog_target, is_llm_ready, is_moonshine_runtime_installed,
    resolve_llama_server_path, resolve_llm_model_file, resolve_speech_model_dir, scan_llm_models,
    speech_display_name, speech_est_active_ram_mb, speech_est_disk_mb, speech_fits_300mb_budget,
    speech_tagline, total_local_assets_disk_mb, uninstall_catalog_target, writable_storage_root,
};
pub use refiner::{
    ResolvedRule, apply_boundary_spacing, finalize_ai_output, match_app_rule, needs_ai_refinement,
    prepare_for_ai_refinement, refine_transcript, try_deterministic_command,
};
pub use storage::{Storage, StorageError};
pub use worker_proto::{WorkerError, WorkerManager, WorkerRequest, WorkerResponse};

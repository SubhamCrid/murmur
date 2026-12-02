pub mod config;
pub mod ipc;
pub mod llm_worker;
pub mod logging;
pub mod model_catalog;
#[cfg(target_os = "windows")]
pub mod pipe_win;
pub mod preflight;
pub mod refiner;
pub mod storage;
pub mod updater;
pub mod updater_pubkey;
pub mod worker_proto;

pub use config::{
    AppRule, AppSettings, BarDockEdge, BarVisibility, DictationMode, DictionaryEntry, HistoryEntry,
    HistoryStats, InstalledModelInfo, NoteEntry, RamPolicy, RefinerMode, SnippetEntry, TonePreset,
    UiTheme, is_valid_model_dir,
};
pub use ipc::{DaemonStatus, IpcRequest, IpcResponse, PIPE_NAME};
pub use llm_worker::LlmWorkerManager;
pub use logging::{RotatingLogWriter, install_panic_hook, logs_dir};
pub use model_catalog::{
    CatalogTarget, DownloadProgress, InstallOutcome, LlmCatalogInfo, LlmModelId, candidate_roots,
    check_disk_space_mb, install_catalog_target, is_llm_ready, is_moonshine_runtime_installed,
    resolve_llama_server_path, resolve_llm_model_file, resolve_speech_model_dir, scan_llm_models,
    speech_display_name, speech_est_active_ram_mb, speech_est_disk_mb, speech_fits_300mb_budget,
    speech_tagline, total_local_assets_disk_mb, uninstall_catalog_target, writable_storage_root,
};
pub use preflight::{
    CapabilityIssue, CapabilityIssueKind, CapabilityLevel, CapabilityReport, SetupPreset,
    install_preset_blocking, run_capability_preflight,
};
pub use refiner::{
    ResolvedRule, apply_boundary_spacing, finalize_ai_output, match_app_rule, needs_ai_refinement,
    prepare_for_ai_refinement, refine_transcript, try_deterministic_command,
};
pub use storage::{Storage, StorageError};
pub use updater::{
    InstallMode, JournalAction, JournalState, RelaunchMode, ReleaseAsset, ReleaseAssets,
    ReleaseManifest, SemVer, StagedUpdateInfo, UpdateDownloadProgress, UpdateJournal,
    UpdateStateSnapshot, UpdateStatus, canonical_signing_payload, check_and_advance_update_journal,
    check_target_dir_writable, commit_update_journal, current_version, detect_install_mode,
    download_update_binary, fetch_latest_manifest, find_ready_staged_update, installed_dir,
    is_manifest_critical_for, pending_upgrade_previous_version, run_apply_update_cli,
    run_rollback_update_cli, sha256_file, spawn_apply_update, spawn_rollback_update,
    staged_binary_path, sync_installed_registry_metadata, unix_now_secs, updates_dir,
    verify_manifest_signature,
};
pub use updater_pubkey::RELEASE_SIGNING_PUBKEY_HEX;
pub use worker_proto::{WorkerError, WorkerManager, WorkerRequest, WorkerResponse};

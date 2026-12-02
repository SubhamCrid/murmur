use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use audio_capture::CaptureSession;
use audio_capture::ducking::{MediaDucker, create_platform_ducker};
use audio_capture::vad::VadSegmenter;
use flow_core::pipe_win::{process_rss_mb, send_ipc_request, serve_ipc_forever};
use flow_core::{
    AppSettings, BarVisibility, DaemonStatus, IpcRequest, IpcResponse, JournalAction,
    JournalState, LlmWorkerManager, RefinerMode, RelaunchMode, ReleaseManifest, SemVer, Storage,
    UpdateJournal, UpdateStateSnapshot, UpdateStatus, WorkerManager, WorkerRequest,
    WorkerResponse, apply_boundary_spacing, check_and_advance_update_journal,
    commit_update_journal, current_version, download_update_binary, fetch_latest_manifest,
    finalize_ai_output, find_ready_staged_update, is_manifest_critical_for,
    is_moonshine_runtime_installed, is_valid_model_dir, match_app_rule, needs_ai_refinement, pending_upgrade_previous_version, prepare_for_ai_refinement,
    refine_transcript, spawn_apply_update, spawn_rollback_update, try_deterministic_command,
    unix_now_secs,
};
use moonshine_ffi::MoonshineArch;
use os_bridge::{
    ActiveContext, ContextProvider, HotkeyEvent, PrecedingTextProbe, TextInjector,
    WindowsContextProvider, WindowsHotkeyManager, WindowsTextInjector,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use crate::pill::{FloatingPill, PillAction, PillMode};
use crate::tray::{TrayAction, TrayController, TrayVisualState};

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerControl {
    None,
    Warm,
    Unload,
    UnloadAll,
}

struct UpdateRuntime {
    snapshot: UpdateStateSnapshot,
    latest_manifest: Option<ReleaseManifest>,
    in_flight: bool,
    cancel: Option<Arc<AtomicBool>>,
    next_check_at: Instant,
    backoff_secs: u64,
    tray_dirty: bool,
    pending_apply_relaunch: Option<RelaunchMode>,
}

impl Default for UpdateRuntime {
    fn default() -> Self {
        let mut snapshot = UpdateStateSnapshot::default();
        let journal = UpdateJournal::load();
        if journal.state == JournalState::RolledBack {
            snapshot.status = UpdateStatus::RolledBack;
            snapshot.rolled_back_from = journal.last_rolled_back_version.clone();
            snapshot.error = journal.last_error.clone();
        }
        Self {
            snapshot,
            latest_manifest: None,
            in_flight: false,
            cancel: None,
            next_check_at: Instant::now() + Duration::from_secs(30),
            backoff_secs: 300,
            tray_dirty: false,
            pending_apply_relaunch: None,
        }
    }
}

struct SharedDaemonState {
    storage: Storage,
    settings: AppSettings,
    state_label: String,
    paused: bool,
    paused_dirty: bool,
    worker_running: bool,
    worker_pid: Option<u32>,
    llm_worker_running: bool,
    llm_worker_pid: Option<u32>,
    worker_ctrl: WorkerControl,
    settings_dirty: bool,
    bar_snoozed_until: Option<Instant>,
    quit_requested: bool,
    hotkey_error: Option<String>,
    update_runtime: Arc<Mutex<UpdateRuntime>>,
}

pub fn run_daemon(background_only: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut daemon_lock = flow_core::pipe_win::try_acquire_named_mutex(
        flow_core::pipe_win::DAEMON_LOCK_NAME,
    )?;
    if daemon_lock.is_none() {
        if !background_only && matches!(send_ipc_request(&IpcRequest::Ping), Ok(IpcResponse::Ok)) {
            launch_ui_process();
            return Ok(());
        }
        // Another daemon instance is either shutting down or still initializing.
        daemon_lock = flow_core::pipe_win::wait_and_acquire_named_mutex(
            flow_core::pipe_win::DAEMON_LOCK_NAME,
            Duration::from_secs(4),
        )?;
        if daemon_lock.is_none() {
            if !background_only {
                launch_ui_process();
            }
            return Ok(());
        }
    }
    let _daemon_lock = daemon_lock;

    if crate::maybe_apply_staged_update_on_launch(false) {
        return Ok(());
    }

    match check_and_advance_update_journal() {
        JournalAction::RollbackRequired {
            failed_version,
            previous_version,
            target_exe,
            backup_exe,
        } => {
            tracing::error!(
                failed = %failed_version,
                previous = %previous_version,
                "new version failed startup twice; rolling back"
            );
            let _ = spawn_rollback_update(
                &backup_exe,
                &target_exe,
                &failed_version,
                &previous_version,
            );
            return Ok(());
        }
        JournalAction::Continue => {}
    }

    let db_path = Storage::default_db_path();
    if let Some(prev_ver) = pending_upgrade_previous_version()
        && let Err(e) = Storage::backup_db_before_upgrade(&db_path, &prev_ver)
    {
        tracing::warn!(?e, "pre-upgrade SQLite backup warning");
    }
    let storage = Storage::open(&db_path)?;
    let mut settings = storage.load_settings()?;
    if settings.validate_installed_models() {
        let _ = storage.save_settings(&settings);
    }
    sync_windows_startup(settings.launch_at_startup);

    let (hk_tx, hk_rx) = std::sync::mpsc::channel::<HotkeyEvent>();
    let (hotkey_mgr, hotkey_error) = match WindowsHotkeyManager::start(
        settings.hotkey.clone(),
        Some(settings.command_hotkey.clone()),
        hk_tx,
    ) {
        Ok(mgr) => (Some(mgr), None),
        Err(e) => {
            tracing::warn!(?e, "hotkey manager unavailable");
            (None, Some(e.to_string()))
        }
    };
    let update_runtime = Arc::new(Mutex::new(UpdateRuntime::default()));
    let shared = Arc::new(Mutex::new(SharedDaemonState {
        storage,
        settings: settings.clone(),
        state_label: "Idle".into(),
        paused: false,
        paused_dirty: false,
        worker_running: false,
        worker_pid: None,
        llm_worker_running: false,
        llm_worker_pid: None,
        worker_ctrl: WorkerControl::None,
        settings_dirty: false,
        bar_snoozed_until: None,
        quit_requested: false,
        hotkey_error,
        update_runtime: Arc::clone(&update_runtime),
    }));

    let ipc_shared = Arc::clone(&shared);
    std::thread::Builder::new()
        .name("murmur-ipc".into())
        .spawn(move || {
            serve_ipc_forever(move |req| handle_ipc(&ipc_shared, req));
        })?;
    let mut tray = match TrayController::new(
        settings.mode,
        settings.ram_policy,
        settings.bar_visibility,
        false,
    ) {
        Ok(t) => Some(t),
        Err(e) => {
            tracing::warn!(?e, "tray icon unavailable");
            None
        }
    };
    let mut pill = FloatingPill::new(settings.exclude_bar_from_capture)
        .map_err(|e| format!("pill init failed: {e}"))?;

    // All core subsystems (SQLite, Named Pipe, hotkeys, tray/pill) are healthy -> commit update journal.
    commit_update_journal(Some(&db_path));
    let ctx_provider = WindowsContextProvider;
    let injector = WindowsTextInjector;
    let mut ducker: Box<dyn MediaDucker> = create_platform_ducker();

    let mut worker_mgr = Some(WorkerManager::default());
    let mut llm_mgr = LlmWorkerManager::default();
    if let Some(mgr) = worker_mgr.as_mut()
        && let Err(e) = mgr.warmup_if_needed(&settings)
    {
        tracing::warn!(?e, "initial worker warmup failed");
    }
    update_worker_metrics(&shared, worker_mgr.as_ref(), &llm_mgr, "Idle");

    let mut active_capture: Option<ActiveDictation> = None;
    let mut active_finish: Option<ActiveFinish> = None;
    let mut last_injection: Option<LastInjection> = None;
    let mut notice_until: Option<Instant> = None;
    let mut last_idle_tick = Instant::now();

    let stats_snapshot = {
        let st = lock_unpoisoned(&shared);
        st.storage.get_history_stats().unwrap_or_default()
    };
    let speech_ready = is_valid_model_dir(&settings.resolve_moonshine_model_dir())
        && is_moonshine_runtime_installed(settings.moonshine_lib_dir.as_deref());
    let needs_onboarding = !settings.onboarding_completed
        && stats_snapshot.total_dictations == 0
        && !speech_ready;

    if !background_only && needs_onboarding {
        render_idle_pill(&mut pill, &settings, None);
        launch_ui_process();
    } else if !background_only {
        let ready_hint = format!(
            "Murmur ready — press {} to dictate",
            settings.hotkey.display_label()
        );
        pill.render(PillMode::Notice, &[0.0; 12], &ready_hint, settings.bar_dock_edge);
        notice_until = Some(Instant::now() + Duration::from_secs(3));
    } else {
        render_idle_pill(&mut pill, &settings, None);
    }

    loop {
        pump_win32_messages();

        let (quit, paused, snoozed_until, settings_snap, worker_ctrl, paused_dirty, settings_dirty) = {
            let mut st = lock_unpoisoned(&shared);
            if st
                .bar_snoozed_until
                .is_some_and(|until| Instant::now() >= until)
            {
                st.bar_snoozed_until = None;
            }
            let sd = st.settings_dirty;
            st.settings_dirty = false;
            let pd = st.paused_dirty;
            st.paused_dirty = false;
            let wc = st.worker_ctrl;
            st.worker_ctrl = WorkerControl::None;
            (
                st.quit_requested,
                st.paused,
                st.bar_snoozed_until,
                st.settings.clone(),
                wc,
                pd,
                sd,
            )
        };

        if pill.poll_os_shutdown() {
            shutdown_daemon(
                &mut ducker,
                &mut active_finish,
                &mut worker_mgr,
                &mut llm_mgr,
                None,
            );
            return Ok(());
        }

        let install_relaunch = lock_unpoisoned(&update_runtime)
            .pending_apply_relaunch
            .take();
        if let Some(relaunch) = install_relaunch {
            let staged = find_ready_staged_update_or_snapshot(&update_runtime);
            shutdown_daemon(
                &mut ducker,
                &mut active_finish,
                &mut worker_mgr,
                &mut llm_mgr,
                staged.map(|(s, v, sha)| (s, v, sha, relaunch)),
            );
            return Ok(());
        }

        if quit {
            let staged = find_ready_staged_update_or_snapshot(&update_runtime);
            let apply_args = staged.map(|(s, v, sha)| (s, v, sha, RelaunchMode::None));
            shutdown_daemon(
                &mut ducker,
                &mut active_finish,
                &mut worker_mgr,
                &mut llm_mgr,
                apply_args,
            );
            return Ok(());
        }

        if settings_dirty {
            if let Some(hm) = &hotkey_mgr {
                hm.update_bindings(
                    settings_snap.hotkey.clone(),
                    Some(settings_snap.command_hotkey.clone()),
                );
            }
            if let Some(t) = &tray {
                t.sync_checks(
                    settings_snap.mode,
                    settings_snap.ram_policy,
                    settings_snap.bar_visibility,
                    paused,
                );
            }
            pill.set_capture_exclusion(settings_snap.exclude_bar_from_capture);
            sync_windows_startup(settings_snap.launch_at_startup);
            if let Some(mgr) = worker_mgr.as_mut() {
                let _ = mgr.warmup_if_needed(&settings_snap);
            }
            if active_capture.is_none() && notice_until.is_none() {
                render_idle_pill(&mut pill, &settings_snap, snoozed_until);
            }
        }

        if paused_dirty {
            if let Some(hm) = &hotkey_mgr {
                hm.set_paused(paused);
            }
            if paused && let Some(cap) = active_capture.take() {
                ducker.restore();
                reclaim_warmup(cap, &mut worker_mgr);
                if let Some(mgr) = worker_mgr.as_mut() {
                    let _ = mgr.call(&WorkerRequest::Reset);
                }
                render_idle_pill(&mut pill, &settings_snap, snoozed_until);
            }
            if let Some(t) = &tray {
                t.sync_checks(
                    settings_snap.mode,
                    settings_snap.ram_policy,
                    settings_snap.bar_visibility,
                    paused,
                );
                t.set_visual_state(if paused {
                    TrayVisualState::Paused
                } else {
                    TrayVisualState::Idle
                });
            }
            update_worker_metrics(
                &shared,
                worker_mgr.as_ref(),
                &llm_mgr,
                if paused { "Paused" } else { "Idle" },
            );
        }

        if active_finish.is_none() {
            match worker_ctrl {
                WorkerControl::Warm => {
                    if let Some(mgr) = worker_mgr.as_mut() {
                        let _ = mgr.ensure_started(&settings_snap);
                    }
                    update_worker_metrics(
                        &shared,
                        worker_mgr.as_ref(),
                        &llm_mgr,
                        if paused { "Paused" } else { "Idle" },
                    );
                }
                WorkerControl::Unload => {
                    if let Some(mgr) = worker_mgr.as_mut() {
                        mgr.terminate();
                    }
                    update_worker_metrics(
                        &shared,
                        worker_mgr.as_ref(),
                        &llm_mgr,
                        if paused { "Paused" } else { "Idle" },
                    );
                }
                WorkerControl::UnloadAll => {
                    if let Some(mgr) = worker_mgr.as_mut() {
                        mgr.terminate();
                    }
                    llm_mgr.terminate();
                    update_worker_metrics(
                        &shared,
                        worker_mgr.as_ref(),
                        &llm_mgr,
                        if paused { "Paused" } else { "Idle" },
                    );
                }
                WorkerControl::None => {}
            }
        }

        for action in tray.as_ref().map(|t| t.poll_actions()).unwrap_or_default() {
            match action {
                TrayAction::OpenDashboard => launch_ui_process(),
                TrayAction::SetMode(mode) => {
                    let mut st = lock_unpoisoned(&shared);
                    st.settings.mode = mode;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                TrayAction::SetRamPolicy(ram) => {
                    let mut st = lock_unpoisoned(&shared);
                    st.settings.ram_policy = ram;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                TrayAction::SetBarVisibility(vis) => {
                    let mut st = lock_unpoisoned(&shared);
                    st.settings.bar_visibility = vis;
                    st.bar_snoozed_until = None;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                TrayAction::TogglePause => {
                    let mut st = lock_unpoisoned(&shared);
                    st.paused = !st.paused;
                    st.paused_dirty = true;
                }
                TrayAction::CheckForUpdates => {
                    trigger_background_update_check(&shared, settings_snap.auto_download_updates, true);
                }
                TrayAction::InstallUpdate => {
                    let staged = find_ready_staged_update_or_snapshot(&update_runtime);
                    shutdown_daemon(
                        &mut ducker,
                        &mut active_finish,
                        &mut worker_mgr,
                        &mut llm_mgr,
                        staged.map(|(s, v, sha)| (s, v, sha, RelaunchMode::Daemon)),
                    );
                    return Ok(());
                }
                TrayAction::Quit => {
                    let staged = find_ready_staged_update_or_snapshot(&update_runtime);
                    shutdown_daemon(
                        &mut ducker,
                        &mut active_finish,
                        &mut worker_mgr,
                        &mut llm_mgr,
                        staged.map(|(s, v, sha)| (s, v, sha, RelaunchMode::None)),
                    );
                    return Ok(());
                }
            }
        }

        // Sync tray update menu label when update availability/download changes.
        {
            let mut rt = lock_unpoisoned(&update_runtime);
            if rt.tray_dirty {
                rt.tray_dirty = false;
                if let Some(t) = tray.as_mut() {
                    t.sync_update_state(
                        rt.snapshot.status,
                        rt.snapshot.available_version.as_deref(),
                        rt.snapshot.is_critical,
                    );
                }
            }
        }

        // Chrome-style idle background update check (~30s after startup, then every 6h with exponential backoff).
        if active_capture.is_none()
            && active_finish.is_none()
            && !worker_mgr.as_ref().is_some_and(WorkerManager::is_running)
            && !llm_mgr.is_running()
            && settings_snap.auto_check_updates
        {
            let due = {
                let rt = lock_unpoisoned(&update_runtime);
                !rt.in_flight && Instant::now() >= rt.next_check_at
            };
            if due {
                trigger_background_update_check(
                    &shared,
                    settings_snap.auto_download_updates,
                    false,
                );
            }
        }

        pill.sync_menu_state(
            settings_snap.bar_dock_edge,
            settings_snap.bar_visibility,
            paused,
            active_capture.is_some(),
        );

        let mut pending_events: Vec<HotkeyEvent> = hk_rx.try_iter().collect();
        for p_act in pill.poll_actions() {
            match p_act {
                PillAction::ToggleDictation if !paused => {
                    if active_capture.is_some() {
                        if let Some(hm) = &hotkey_mgr {
                            hm.set_dictating(false, false);
                        }
                        pending_events.push(HotkeyEvent::StopDictation);
                    } else if active_finish.is_some() {
                        if let Some(hm) = &hotkey_mgr {
                            hm.set_dictating(false, false);
                        }
                        pill.render(
                            PillMode::Notice,
                            &[0.0; 12],
                            "Finishing previous dictation...",
                            settings_snap.bar_dock_edge,
                        );
                        notice_until = Some(Instant::now() + Duration::from_millis(1500));
                    } else {
                        if let Some(hm) = &hotkey_mgr {
                            hm.set_dictating(true, true);
                        }
                        pending_events.push(HotkeyEvent::StartDictation);
                    }
                }
                PillAction::CancelDictation => {
                    if let Some(hm) = &hotkey_mgr {
                        hm.set_dictating(false, false);
                    }
                    pending_events.push(HotkeyEvent::CancelDictation);
                }
                PillAction::ConfirmDictation => {
                    if let Some(hm) = &hotkey_mgr {
                        hm.set_dictating(false, false);
                    }
                    pending_events.push(HotkeyEvent::StopDictation);
                }
                PillAction::DraggedToEdge(edge) => {
                    let mut st = lock_unpoisoned(&shared);
                    st.settings.bar_dock_edge = edge;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                PillAction::OpenHub => launch_ui_process(),
                PillAction::SnoozeOneHour => {
                    let mut st = lock_unpoisoned(&shared);
                    st.bar_snoozed_until = Some(Instant::now() + Duration::from_secs(3600));
                    if active_capture.is_none() && active_finish.is_none() {
                        pill.hide();
                    }
                }
                PillAction::SetVisibility(vis) => {
                    let mut st = lock_unpoisoned(&shared);
                    st.settings.bar_visibility = vis;
                    st.bar_snoozed_until = None;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                PillAction::TogglePause => {
                    let mut st = lock_unpoisoned(&shared);
                    st.paused = !st.paused;
                    st.paused_dirty = true;
                }
                PillAction::Quit => {
                    let staged = find_ready_staged_update_or_snapshot(&update_runtime);
                    shutdown_daemon(
                        &mut ducker,
                        &mut active_finish,
                        &mut worker_mgr,
                        &mut llm_mgr,
                        staged.map(|(s, v, sha)| (s, v, sha, RelaunchMode::None)),
                    );
                    return Ok(());
                }
                PillAction::ToggleDictation => {}
            }
        }

        for ev in pending_events {
            match ev {
                HotkeyEvent::StartDictation | HotkeyEvent::StartCommand if paused => {
                    if let Some(hm) = &hotkey_mgr {
                        hm.set_dictating(false, false);
                    }
                }
                HotkeyEvent::StartDictation | HotkeyEvent::StartCommand
                    if active_capture.is_none() && active_finish.is_some() =>
                {
                    if let Some(hm) = &hotkey_mgr {
                        hm.set_dictating(false, false);
                    }
                    pill.render(
                        PillMode::Notice,
                        &[0.0; 12],
                        "Finishing previous dictation...",
                        settings_snap.bar_dock_edge,
                    );
                    notice_until = Some(Instant::now() + Duration::from_millis(1500));
                }
                HotkeyEvent::StartCommand
                    if active_capture
                        .as_ref()
                        .is_some_and(|cap| !cap.is_command) =>
                {
                    if let Some(cap) = active_capture.as_mut() {
                        cap.is_command = true;
                        cap.preview.clear();
                        cap.command_selection = ctx_provider
                            .read_selected_text()
                            .or_else(|| injector.capture_selection_via_copy());
                        let edge = lock_unpoisoned(&shared).settings.bar_dock_edge;
                        update_worker_metrics(&shared, worker_mgr.as_ref(), &llm_mgr, "Command");
                        pill.render(PillMode::CommandListening, &cap.bars, "", edge);
                    }
                }
                HotkeyEvent::StartDictation | HotkeyEvent::StartCommand
                    if active_capture.is_none() =>
                {
                    let is_command = matches!(ev, HotkeyEvent::StartCommand);
                    notice_until = None;
                    let settings_snap = lock_unpoisoned(&shared).settings.clone();
                    let speech_ready = is_valid_model_dir(&settings_snap.resolve_moonshine_model_dir())
                        && is_moonshine_runtime_installed(settings_snap.moonshine_lib_dir.as_deref());
                    if !speech_ready {
                        if let Some(hm) = &hotkey_mgr {
                            hm.set_dictating(false, false);
                        }
                        pill.render(
                            PillMode::Notice,
                            &[0.0; 12],
                            "Setup needed — opening Murmur",
                            settings_snap.bar_dock_edge,
                        );
                        notice_until = Some(Instant::now() + Duration::from_secs(3));
                        launch_ui_process();
                        continue;
                    }
                    let ctx = ctx_provider.capture_active_context();
                    let command_selection = if is_command {
                        ctx_provider
                            .read_selected_text()
                            .or_else(|| injector.capture_selection_via_copy())
                    } else {
                        None
                    };

                    match CaptureSession::start(settings_snap.selected_mic.as_deref()) {
                        Ok(session) => {
                            if settings_snap.duck_audio {
                                ducker.duck(settings_snap.duck_level);
                            }
                            let keywords = load_keywords(&shared);
                            let mut stream_ready = false;
                            let mut warmup_rx = None;

                            if let Some(mgr) = worker_mgr.as_mut() {
                                if mgr.is_running()
                                    && mgr.ensure_started(&settings_snap).is_ok()
                                {
                                    let _ = mgr.call(&WorkerRequest::SetKeyterms {
                                        terms: keywords,
                                    });
                                    if matches!(
                                        mgr.call(&WorkerRequest::StreamStart),
                                        Ok(WorkerResponse::Ok)
                                    ) {
                                        stream_ready = true;
                                    }
                                } else if let Some(mut owned_mgr) = worker_mgr.take() {
                                    // Eco-Async: warm STT worker in background while mic records at 0ms.
                                    let s_clone = settings_snap.clone();
                                    let (tx, rx) = std::sync::mpsc::channel();
                                    std::thread::Builder::new()
                                        .name("murmur-stt-warmup".into())
                                        .spawn(move || {
                                            let res = owned_mgr
                                                .ensure_started(&s_clone)
                                                .map_err(|e| e.to_string())
                                                .and_then(|()| {
                                                    let _ = owned_mgr.call(
                                                        &WorkerRequest::SetKeyterms {
                                                            terms: keywords,
                                                        },
                                                    );
                                                    match owned_mgr
                                                        .call(&WorkerRequest::StreamStart)
                                                    {
                                                        Ok(WorkerResponse::Ok) => Ok(()),
                                                        Ok(WorkerResponse::Err(e)) => Err(e),
                                                        Err(e) => Err(e.to_string()),
                                                        _ => Err("Unexpected warmup reply".into()),
                                                    }
                                                });
                                            let _ = tx.send((owned_mgr, res));
                                        })
                                        .ok();
                                    warmup_rx = Some(rx);
                                }
                            }

                            active_capture = Some(ActiveDictation {
                                session: Some(session),
                                ctx,
                                started_at: Instant::now(),
                                bars: [0.08; 12],
                                preview: String::new(),
                                fallback_pcm: Vec::new(),
                                has_speech: false,
                                stream_ready,
                                warmup_rx,
                                is_command,
                                command_selection,
                            });
                            if let Some(t) = &tray {
                                t.set_visual_state(TrayVisualState::Listening);
                            }
                            update_worker_metrics(
                                &shared,
                                worker_mgr.as_ref(),
                                &llm_mgr,
                                if is_command { "Command" } else { "Listening" },
                            );
                            pill.render(
                                if is_command {
                                    PillMode::CommandListening
                                } else {
                                    PillMode::Listening
                                },
                                &[0.14; 12],
                                "",
                                settings_snap.bar_dock_edge,
                            );
                        }
                        Err(e) => {
                            if let Some(hm) = &hotkey_mgr {
                                hm.set_dictating(false, false);
                            }
                            pill.render(
                                PillMode::Notice,
                                &[0.0; 12],
                                &format!("Mic error: {e}"),
                                settings_snap.bar_dock_edge,
                            );
                            notice_until = Some(Instant::now() + Duration::from_secs(2));
                        }
                    }
                }
                HotkeyEvent::CancelDictation => {
                    if let Some(cap) = active_capture.take() {
                        ducker.restore();
                        reclaim_warmup(cap, &mut worker_mgr);
                        if let Some(mgr) = worker_mgr.as_mut() {
                            let _ = mgr.call(&WorkerRequest::Reset);
                        }
                        let settings_snap = {
                            let st = lock_unpoisoned(&shared);
                            st.settings.clone()
                        };
                        render_idle_pill(&mut pill, &settings_snap, lock_unpoisoned(&shared).bar_snoozed_until);
                        if let Some(t) = &tray {
                            t.set_visual_state(TrayVisualState::Idle);
                        }
                        if let Some(mgr) = worker_mgr.as_mut() {
                            mgr.on_dictation_finished(&settings_snap);
                        }
                        update_worker_metrics(&shared, worker_mgr.as_ref(), &llm_mgr, "Idle");
                    }
                }
                HotkeyEvent::StopDictation | HotkeyEvent::StopCommand => {
                    if let Some(mut cap) = active_capture.take() {
                        let mut final_chunk = Vec::new();
                        if let Some(sess) = cap.session.as_mut() {
                            sess.drain_into(&mut final_chunk);
                        }
                        let mut payload = cap.into_payload();
                        ducker.restore();

                        let settings_snap = lock_unpoisoned(&shared).settings.clone();

                        if let Some(t) = &tray {
                            t.set_visual_state(TrayVisualState::Refining);
                        }
                        pill.render(
                            PillMode::Refining,
                            &payload.bars,
                            "",
                            settings_snap.bar_dock_edge,
                        );
                        update_worker_metrics(&shared, worker_mgr.as_ref(), &llm_mgr, "Refining");

                        let (prog_tx, prog_rx) = std::sync::mpsc::channel();
                        let (done_tx, done_rx) = std::sync::mpsc::channel();
                        let bars = payload.bars;
                        let mut bg_worker_mgr = worker_mgr.take();
                        let mut bg_llm_mgr = std::mem::take(&mut llm_mgr);
                        let mut bg_last_inj = last_injection.take();
                        let bg_shared = Arc::clone(&shared);
                        let bg_settings = settings_snap.clone();
                        let bg_input_seq =
                            hotkey_mgr.as_ref().map_or(0, WindowsHotkeyManager::input_seq);

                        match std::thread::Builder::new()
                            .name("murmur-finish-dictation".into())
                            .spawn(move || {
                                let outcome = finish_dictation(
                                    &mut payload,
                                    final_chunk,
                                    &mut bg_worker_mgr,
                                    &mut bg_llm_mgr,
                                    &bg_shared,
                                    &bg_settings,
                                    &WindowsContextProvider,
                                    &WindowsTextInjector,
                                    &prog_tx,
                                    bg_input_seq,
                                    &mut bg_last_inj,
                                );
                                let _ = done_tx.send(FinishJobResult {
                                    worker_mgr: bg_worker_mgr,
                                    llm_mgr: bg_llm_mgr,
                                    last_injection: bg_last_inj,
                                    outcome,
                                });
                            }) {
                            Ok(_) => {
                                active_finish = Some(ActiveFinish {
                                    rx: done_rx,
                                    prog_rx,
                                    bars,
                                    ai_stage: false,
                                    ready_to_inject: false,
                                });
                            }
                            Err(e) => {
                                tracing::error!(?e, "failed spawning dictation finish worker");
                                pill.render(
                                    PillMode::Notice,
                                    &[0.0; 12],
                                    "Failed finishing dictation",
                                    settings_snap.bar_dock_edge,
                                );
                                notice_until = Some(Instant::now() + Duration::from_secs(3));
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if let Some(af) = active_finish.as_mut() {
            while let Ok(prog) = af.prog_rx.try_recv() {
                match prog {
                    FinishProgress::RefiningAi => {
                        af.ai_stage = true;
                        update_worker_metrics(&shared, None, &llm_mgr, "Refining AI");
                    }
                    FinishProgress::ReadyToInject(ack_tx) => {
                        af.ready_to_inject = true;
                        pill.hide();
                        let _ = ack_tx.send(());
                    }
                }
            }

            if let Ok(res) = af.rx.try_recv() {
                worker_mgr = res.worker_mgr;
                llm_mgr = res.llm_mgr;
                last_injection = res.last_injection;
                active_finish = None;

                let (settings_snap, snooze, is_paused) = {
                    let st = lock_unpoisoned(&shared);
                    (st.settings.clone(), st.bar_snoozed_until, st.paused)
                };

                match res.outcome {
                    Ok(None) | Ok(Some(_)) => {
                        render_idle_pill(&mut pill, &settings_snap, snooze);
                    }
                    Err(e) => {
                        pill.render(
                            PillMode::Notice,
                            &[0.0; 12],
                            &e,
                            settings_snap.bar_dock_edge,
                        );
                        notice_until = Some(Instant::now() + Duration::from_secs(3));
                    }
                }

                if let Some(mgr) = worker_mgr.as_mut() {
                    mgr.on_dictation_finished(&settings_snap);
                }
                if let Some(t) = &tray {
                    t.set_visual_state(if is_paused {
                        TrayVisualState::Paused
                    } else {
                        TrayVisualState::Idle
                    });
                }
                update_worker_metrics(
                    &shared,
                    worker_mgr.as_ref(),
                    &llm_mgr,
                    if is_paused { "Paused" } else { "Idle" },
                );
            } else if !af.ready_to_inject {
                let edge = lock_unpoisoned(&shared).settings.bar_dock_edge;
                pill.render(
                    if af.ai_stage {
                        PillMode::RefiningAi
                    } else {
                        PillMode::Refining
                    },
                    &af.bars,
                    "",
                    edge,
                );
            }
        }

        if let Some(cap) = active_capture.as_mut() {
            let settings_snap = lock_unpoisoned(&shared).settings.clone();

            if let Some(rx) = cap.warmup_rx.as_ref()
                && let Ok((mut mgr, res)) = rx.try_recv()
            {
                cap.warmup_rx = None;
                if res.is_ok() {
                    if !cap.fallback_pcm.is_empty() {
                        let buffered = std::mem::take(&mut cap.fallback_pcm);
                        if let Ok(WorkerResponse::Live(Some(live))) =
                            mgr.call(&WorkerRequest::StreamAudio {
                                pcm_16khz: buffered,
                                allow_live_decode: settings_snap.streaming_preview,
                            })
                            && !live.full_live_text.is_empty()
                        {
                            cap.preview = live.full_live_text;
                        }
                    }
                    cap.stream_ready = true;
                }
                worker_mgr = Some(mgr);
            }

            let mut chunk = Vec::with_capacity(2048);
            if let Some(sess) = cap.session.as_mut() {
                sess.drain_into(&mut chunk);
            }
            if !chunk.is_empty() {
                let rms = VadSegmenter::compute_rms(&chunk);
                if rms >= settings_snap.vad_silence_threshold {
                    cap.has_speech = true;
                }
                cap.bars.rotate_left(1);
                cap.bars[11] = (rms * 5.2).clamp(0.06, 1.0);

                if cap.stream_ready
                    && let Some(mgr) = worker_mgr.as_mut()
                {
                    match mgr.call(&WorkerRequest::StreamAudio {
                        pcm_16khz: chunk,
                        allow_live_decode: settings_snap.streaming_preview,
                    }) {
                        Ok(WorkerResponse::Live(Some(live))) => {
                            if !live.full_live_text.is_empty() {
                                cap.preview = live.full_live_text;
                            }
                        }
                        Ok(WorkerResponse::Err(e)) => {
                            tracing::warn!(?e, "Moonshine stream poll failed");
                        }
                        _ => {}
                    }
                } else {
                    cap.fallback_pcm.extend_from_slice(&chunk);
                }
            }

            let display_text = if settings_snap.streaming_preview {
                cap.preview.as_str()
            } else {
                ""
            };
            pill.render(
                if cap.is_command {
                    PillMode::CommandListening
                } else {
                    PillMode::Listening
                },
                &cap.bars,
                display_text,
                settings_snap.bar_dock_edge,
            );
        } else if active_finish.is_none() {
            if let Some(until) = notice_until
                && Instant::now() >= until
            {
                let (settings_snap, snooze) = {
                    let st = lock_unpoisoned(&shared);
                    (st.settings.clone(), st.bar_snoozed_until)
                };
                render_idle_pill(&mut pill, &settings_snap, snooze);
                notice_until = None;
            }
            if last_idle_tick.elapsed() >= Duration::from_secs(5) {
                last_idle_tick = Instant::now();
                let (settings_snap, is_paused) = {
                    let st = lock_unpoisoned(&shared);
                    (st.settings.clone(), st.paused)
                };
                if let Some(mgr) = worker_mgr.as_mut() {
                    mgr.tick_idle(&settings_snap);
                }
                llm_mgr.tick_idle(settings_snap.idle_unload_secs);
                update_worker_metrics(
                    &shared,
                    worker_mgr.as_ref(),
                    &llm_mgr,
                    if is_paused { "Paused" } else { "Idle" },
                );
            }
        }

        std::thread::sleep(if active_capture.is_some() || active_finish.is_some() {
            Duration::from_millis(24)
        } else {
            Duration::from_millis(45)
        });
    }
}

fn render_idle_pill(
    pill: &mut FloatingPill,
    settings: &AppSettings,
    snoozed_until: Option<Instant>,
) {
    let snoozed = snoozed_until.is_some_and(|u| Instant::now() < u);
    if settings.bar_visibility == BarVisibility::AlwaysDock && !snoozed {
        pill.render(PillMode::IdleDock, &[0.0; 12], "", settings.bar_dock_edge);
    } else {
        pill.hide();
    }
}

struct LastInjection {
    hwnd: isize,
    input_seq: u64,
    tail: String,
}

fn tail_two_chars(s: &str) -> String {
    let mut chars: Vec<char> = s.chars().rev().take(2).collect();
    chars.reverse();
    chars.into_iter().collect()
}

struct ActiveDictation {
    session: Option<CaptureSession>,
    ctx: ActiveContext,
    started_at: Instant,
    bars: [f32; 12],
    preview: String,
    fallback_pcm: Vec<f32>,
    has_speech: bool,
    stream_ready: bool,
    warmup_rx: Option<Receiver<(WorkerManager, Result<(), String>)>>,
    is_command: bool,
    command_selection: Option<String>,
}

struct DictationPayload {
    ctx: ActiveContext,
    started_at: Instant,
    bars: [f32; 12],
    fallback_pcm: Vec<f32>,
    has_speech: bool,
    stream_ready: bool,
    warmup_rx: Option<Receiver<(WorkerManager, Result<(), String>)>>,
    is_command: bool,
    command_selection: Option<String>,
}

impl ActiveDictation {
    fn into_payload(mut self) -> DictationPayload {
        drop(self.session.take());
        DictationPayload {
            ctx: self.ctx,
            started_at: self.started_at,
            bars: self.bars,
            fallback_pcm: self.fallback_pcm,
            has_speech: self.has_speech,
            stream_ready: self.stream_ready,
            warmup_rx: self.warmup_rx,
            is_command: self.is_command,
            command_selection: self.command_selection,
        }
    }
}

fn reclaim_warmup(mut cap: ActiveDictation, worker_mgr: &mut Option<WorkerManager>) {
    if let Some(rx) = cap.warmup_rx.take()
        && let Ok((mgr, _)) = rx.recv()
    {
        *worker_mgr = Some(mgr);
    }
}

enum FinishProgress {
    RefiningAi,
    ReadyToInject(SyncSender<()>),
}

struct FinishJobResult {
    worker_mgr: Option<WorkerManager>,
    llm_mgr: LlmWorkerManager,
    last_injection: Option<LastInjection>,
    outcome: Result<Option<String>, String>,
}

struct ActiveFinish {
    rx: Receiver<FinishJobResult>,
    prog_rx: Receiver<FinishProgress>,
    bars: [f32; 12],
    ai_stage: bool,
    ready_to_inject: bool,
}

fn reclaim_active_finish(
    active_finish: &mut Option<ActiveFinish>,
    worker_mgr: &mut Option<WorkerManager>,
    llm_mgr: &mut LlmWorkerManager,
    last_injection: &mut Option<LastInjection>,
) {
    let Some(af) = active_finish.take() else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        while let Ok(prog) = af.prog_rx.try_recv() {
            if let FinishProgress::ReadyToInject(ack_tx) = prog {
                let _ = ack_tx.send(());
            }
        }
        if let Ok(res) = af.rx.try_recv() {
            *worker_mgr = res.worker_mgr;
            *llm_mgr = res.llm_mgr;
            *last_injection = res.last_injection;
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_dictation(
    cap: &mut DictationPayload,
    final_chunk: Vec<f32>,
    worker_mgr: &mut Option<WorkerManager>,
    llm_mgr: &mut LlmWorkerManager,
    shared: &Arc<Mutex<SharedDaemonState>>,
    settings: &AppSettings,
    ctx_provider: &WindowsContextProvider,
    injector: &WindowsTextInjector,
    prog_tx: &std::sync::mpsc::Sender<FinishProgress>,
    input_seq: u64,
    last_injection: &mut Option<LastInjection>,
) -> Result<Option<String>, String> {
    let total_timer = Instant::now();
    let duration_ms = cap.started_at.elapsed().as_millis() as i64;

    if !final_chunk.is_empty()
        && VadSegmenter::compute_rms(&final_chunk) >= settings.vad_silence_threshold
    {
        cap.has_speech = true;
    }

    if let Some(rx) = cap.warmup_rx.take()
        && let Ok((mut mgr, res)) = rx.recv()
    {
        if res.is_ok() {
            if !cap.fallback_pcm.is_empty() {
                let buffered = std::mem::take(&mut cap.fallback_pcm);
                let _ = mgr.call(&WorkerRequest::StreamAudio {
                    pcm_16khz: buffered,
                    allow_live_decode: false,
                });
            }
            cap.stream_ready = true;
        }
        *worker_mgr = Some(mgr);
    }

    let mgr = worker_mgr
        .as_mut()
        .ok_or_else(|| "STT worker unavailable".to_string())?;

    if !cap.has_speech {
        if cap.stream_ready {
            let _ = mgr.call(&WorkerRequest::Reset);
        }
        return Ok(None);
    }

    mgr.ensure_started(settings).map_err(|e| e.to_string())?;

    let final_res = if cap.stream_ready {
        if !final_chunk.is_empty() {
            let _ = mgr.call(&WorkerRequest::StreamAudio {
                pcm_16khz: final_chunk,
                allow_live_decode: false,
            });
        }
        match mgr.call(&WorkerRequest::StreamStopFinal) {
            Ok(WorkerResponse::Final(res)) => res,
            Ok(WorkerResponse::Err(e)) => return Err(e),
            Err(e) => return Err(e.to_string()),
            _ => return Ok(None),
        }
    } else {
        cap.fallback_pcm.extend(final_chunk);
        if cap.fallback_pcm.is_empty() {
            return Ok(None);
        }
        let keywords = load_keywords(shared);
        let _ = mgr.call(&WorkerRequest::SetKeyterms { terms: keywords });
        match mgr.call(&WorkerRequest::TranscribeOffline {
            pcm_16khz: std::mem::take(&mut cap.fallback_pcm),
        }) {
            Ok(WorkerResponse::Final(res)) => res,
            Ok(WorkerResponse::Err(e)) => return Err(e),
            Err(e) => return Err(e.to_string()),
            _ => return Ok(None),
        }
    };

    let latency_ms = final_res.latency_ms as i64;
    let raw_text = final_res.text.trim().to_string();
    if raw_text.is_empty() {
        return Ok(None);
    }

    let (dict, snippets, rules) = {
        let st = lock_unpoisoned(shared);
        (
            st.storage.list_dictionary().unwrap_or_default(),
            st.storage.list_snippets().unwrap_or_default(),
            st.storage.list_app_rules().unwrap_or_default(),
        )
    };

    let rule = match_app_rule(&cap.ctx, &rules, settings);
    let mut final_text = if cap.is_command {
        if let Some(sel) = cap.command_selection.as_deref()
            && let Some(fast) = try_deterministic_command(sel, &raw_text)
        {
            fast
        } else if let Some(model_id) = settings.active_ready_llm() {
            let _ = prog_tx.send(FinishProgress::RefiningAi);
            if settings.enforce_300mb_cap
                && (settings.moonshine_arch != MoonshineArch::TinyStreaming
                    || !model_id.supports_coresident_with_tiny())
            {
                mgr.terminate();
            }
            llm_mgr.run_command(
                model_id,
                cap.command_selection.as_deref(),
                &raw_text,
                &cap.ctx.process_name,
            )?
        } else if cap.command_selection.is_some() {
            return Err("Install a Local AI model in Settings for Command Mode".into());
        } else {
            let (cleaned, _) = refine_transcript(&raw_text, &dict, &snippets, &rule);
            cleaned
        }
    } else {
        let (ai_input, expanded_snippet) =
            prepare_for_ai_refinement(&raw_text, &dict, &snippets, &rule);
        let run_ai = !expanded_snippet
            && match (settings.active_ready_llm(), settings.refiner_mode) {
                (Some(_), RefinerMode::AlwaysAi) => true,
                (Some(_), RefinerMode::SmartAuto) => needs_ai_refinement(&raw_text, &rule),
                _ => false,
            };
        if run_ai && let Some(model_id) = settings.active_ready_llm() {
            let _ = prog_tx.send(FinishProgress::RefiningAi);
            if settings.enforce_300mb_cap
                && (settings.moonshine_arch != MoonshineArch::TinyStreaming
                    || !model_id.supports_coresident_with_tiny())
            {
                mgr.terminate();
            }
            match llm_mgr.refine_dictation(
                model_id,
                &ai_input,
                rule.tone,
                &cap.ctx.process_name,
                &dict,
            ) {
                Ok(ai_text) => finalize_ai_output(&ai_text, &dict, &rule),
                Err(err) => {
                    tracing::warn!(?err, "Local AI refinement failed; falling back to Rust refiner");
                    let (rule_text, _) = refine_transcript(&raw_text, &dict, &snippets, &rule);
                    rule_text
                }
            }
        } else {
            let (rule_text, _) = refine_transcript(&raw_text, &dict, &snippets, &rule);
            rule_text
        }
    };

    final_text = final_text.trim().to_string();
    if final_text.is_empty() {
        return Ok(None);
    }

    let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(0);
    if prog_tx.send(FinishProgress::ReadyToInject(ack_tx)).is_ok() {
        let _ = ack_rx.recv_timeout(Duration::from_millis(80));
    }
    let hwnd = ctx_provider.foreground_window_id();
    let text_to_inject = if cap.command_selection.is_some() {
        // Replacing highlighted selection directly: do not prepend boundary space.
        final_text.clone()
    } else if settings.smart_boundary_spacing {
        let preceding = match ctx_provider.read_preceding_text() {
            PrecedingTextProbe::StartOfField => Some(String::new()),
            PrecedingTextProbe::Chars(s) => Some(s),
            PrecedingTextProbe::Unknown => last_injection
                .as_ref()
                .filter(|prev| prev.hwnd == hwnd && prev.input_seq == input_seq)
                .map(|prev| prev.tail.clone()),
        };
        apply_boundary_spacing(preceding.as_deref(), &final_text)
    } else {
        final_text.clone()
    };

    injector
        .inject_text(
            &text_to_inject,
            rule.paste_shortcut,
            settings.clipboard_restore_delay_ms,
        )
        .map_err(|e| e.to_string())?;
    *last_injection = Some(LastInjection {
        hwnd,
        input_seq,
        tail: tail_two_chars(&text_to_inject),
    });

    let total_ms = total_timer.elapsed().as_millis() as i64;
    {
        let st = lock_unpoisoned(shared);
        let _ = st.storage.add_history(
            &cap.ctx.process_name,
            &cap.ctx.window_title,
            "en",
            duration_ms,
            &raw_text,
            &final_text,
            latency_ms,
            total_ms,
        );
    }

    Ok(Some(final_text))
}

fn load_keywords(shared: &Arc<Mutex<SharedDaemonState>>) -> Vec<String> {
    let st = lock_unpoisoned(shared);
    st.storage
        .list_dictionary()
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.enabled)
        .map(|d| if d.hint.is_empty() { d.term } else { d.hint })
        .collect()
}

fn update_worker_metrics(
    shared: &Arc<Mutex<SharedDaemonState>>,
    mgr: Option<&WorkerManager>,
    llm: &LlmWorkerManager,
    label: &str,
) {
    let mut st = lock_unpoisoned(shared);
    st.state_label = label.to_string();
    st.worker_running = mgr.is_some_and(WorkerManager::is_running);
    st.worker_pid = mgr.and_then(WorkerManager::worker_pid);
    st.llm_worker_running = llm.is_running();
    st.llm_worker_pid = llm.pid();
}

fn handle_ipc(shared: &Arc<Mutex<SharedDaemonState>>, req: IpcRequest) -> IpcResponse {
    let mut st = lock_unpoisoned(shared);
    match req {
        IpcRequest::Ping => {
            if st.quit_requested {
                IpcResponse::Err("Murmur service is stopping".into())
            } else {
                IpcResponse::Ok
            }
        }
        IpcRequest::Shutdown => {
            st.quit_requested = true;
            IpcResponse::Ok
        }
        IpcRequest::GetStatus => {
            let stats = st.storage.get_history_stats().unwrap_or_default();
            let daemon_rss_mb = process_rss_mb(std::process::id());
            let worker_rss_mb = st.worker_pid.map(process_rss_mb).unwrap_or(0.0);
            let llm_rss_mb = st.llm_worker_pid.map(process_rss_mb).unwrap_or(0.0);
            let snoozed_secs = st
                .bar_snoozed_until
                .and_then(|u| u.checked_duration_since(Instant::now()))
                .map(|d| d.as_secs());
            let active_model_ready = is_valid_model_dir(&st.settings.resolve_moonshine_model_dir());
            let active_llm_ready = st.settings.active_ready_llm().is_some();
            let update_ready_version = {
                let rt = lock_unpoisoned(&st.update_runtime);
                (rt.snapshot.status == UpdateStatus::Downloaded)
                    .then(|| rt.snapshot.available_version.clone())
                    .flatten()
            };
            IpcResponse::Status(DaemonStatus {
                state_label: st.state_label.clone(),
                paused: st.paused,
                worker_running: st.worker_running,
                llm_worker_running: st.llm_worker_running,
                daemon_rss_mb,
                worker_rss_mb,
                llm_rss_mb,
                total_dictations: stats.total_dictations,
                total_words: stats.total_words,
                weekly_words: stats.weekly_words,
                avg_wpm: stats.avg_wpm,
                avg_total_ms: stats.avg_total_ms,
                bar_snoozed_secs: snoozed_secs,
                active_model_ready,
                active_llm_ready,
                app_version: current_version().to_string(),
                update_ready_version,
                hotkey_error: st.hotkey_error.clone(),
            })
        }
        IpcRequest::GetSettings => IpcResponse::Settings(st.settings.clone()),
        IpcRequest::SaveSettings(mut new_settings) => {
            new_settings.validate_installed_models();
            if let Err(e) = st.storage.save_settings(&new_settings) {
                return IpcResponse::Err(e.to_string());
            }
            st.settings = new_settings;
            st.settings_dirty = true;
            IpcResponse::Ok
        }
        IpcRequest::SetPaused(p) => {
            st.paused = p;
            st.paused_dirty = true;
            IpcResponse::Ok
        }
        IpcRequest::ClearBarSnooze => {
            st.bar_snoozed_until = None;
            st.settings_dirty = true;
            IpcResponse::Ok
        }
        IpcRequest::WarmWorker => {
            st.worker_ctrl = WorkerControl::Warm;
            IpcResponse::Ok
        }
        IpcRequest::UnloadWorker => {
            st.worker_ctrl = WorkerControl::Unload;
            IpcResponse::Ok
        }
        IpcRequest::UnloadAllWorkers => {
            st.worker_ctrl = WorkerControl::UnloadAll;
            IpcResponse::Ok
        }
        IpcRequest::ListHistory {
            search,
            starred_only,
            limit,
        } => match st.storage.list_history(&search, starred_only, limit) {
            Ok(list) => IpcResponse::History(list),
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::ToggleStarHistory(id) => match st.storage.toggle_star_history(id) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::DeleteHistory(id) => match st.storage.delete_history_entry(id) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::ClearHistory => match st.storage.clear_history() {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::ListNotes => match st.storage.list_notes() {
            Ok(list) => IpcResponse::Notes(list),
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::AddNote { title, body } => match st.storage.add_note(&title, &body) {
            Ok(_) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::UpdateNote { id, title, body } => match st.storage.update_note(id, &title, &body)
        {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::DeleteNote(id) => match st.storage.delete_note(id) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::ListDictionary => match st.storage.list_dictionary() {
            Ok(list) => IpcResponse::Dictionary(list),
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::UpsertDictionary {
            term,
            hint,
            enabled,
        } => match st.storage.upsert_dictionary(&term, &hint, enabled) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::UpdateDictionary {
            id,
            term,
            hint,
            enabled,
        } => match st.storage.update_dictionary(id, &term, &hint, enabled) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::DeleteDictionary(id) => match st.storage.delete_dictionary(id) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::ListSnippets => match st.storage.list_snippets() {
            Ok(list) => IpcResponse::Snippets(list),
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::UpsertSnippet {
            trigger_phrase,
            replacement_text,
            enabled,
        } => match st
            .storage
            .upsert_snippet(&trigger_phrase, &replacement_text, enabled)
        {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::UpdateSnippet {
            id,
            trigger_phrase,
            replacement_text,
            enabled,
        } => match st
            .storage
            .update_snippet(id, &trigger_phrase, &replacement_text, enabled)
        {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::DeleteSnippet(id) => match st.storage.delete_snippet(id) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::ListAppRules => match st.storage.list_app_rules() {
            Ok(list) => IpcResponse::AppRules(list),
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::AddAppRule(rule) => match st.storage.add_app_rule(&rule) {
            Ok(_) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::UpdateAppRule(rule) => match st.storage.update_app_rule(&rule) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::DeleteAppRule(id) => match st.storage.delete_app_rule(id) {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Err(e.to_string()),
        },
        IpcRequest::GetUpdateState => {
            let snap = lock_unpoisoned(&st.update_runtime).snapshot.clone();
            IpcResponse::UpdateState(snap)
        }
        IpcRequest::CheckForUpdates => {
            let auto_dl = st.settings.auto_download_updates;
            drop(st);
            trigger_background_update_check(shared, auto_dl, true);
            let runtime_arc = Arc::clone(&lock_unpoisoned(shared).update_runtime);
            let snap = lock_unpoisoned(&runtime_arc).snapshot.clone();
            IpcResponse::UpdateState(snap)
        }
        IpcRequest::DownloadUpdate => {
            drop(st);
            trigger_background_update_download(shared);
            let runtime_arc = Arc::clone(&lock_unpoisoned(shared).update_runtime);
            let snap = lock_unpoisoned(&runtime_arc).snapshot.clone();
            IpcResponse::UpdateState(snap)
        }
        IpcRequest::InstallUpdate { relaunch_ui } => {
            let mut rt = lock_unpoisoned(&st.update_runtime);
            rt.pending_apply_relaunch = Some(if relaunch_ui {
                RelaunchMode::DaemonAndUi
            } else {
                RelaunchMode::Daemon
            });
            rt.snapshot.status = UpdateStatus::Installing;
            IpcResponse::UpdateState(rt.snapshot.clone())
        }
    }
}

fn shutdown_daemon(
    ducker: &mut Box<dyn MediaDucker>,
    active_finish: &mut Option<ActiveFinish>,
    worker_mgr: &mut Option<WorkerManager>,
    llm_mgr: &mut LlmWorkerManager,
    apply_update: Option<(PathBuf, String, Option<String>, RelaunchMode)>,
) {
    ducker.restore();
    let mut ignored_inj = None;
    reclaim_active_finish(active_finish, worker_mgr, llm_mgr, &mut ignored_inj);
    if !matches!(apply_update, Some((_, _, _, RelaunchMode::DaemonAndUi))) {
        flow_core::pipe_win::close_existing_ui_windows();
    }
    if let Some(mut mgr) = worker_mgr.take() {
        mgr.terminate();
    }
    llm_mgr.terminate();
    if let Some((staged_exe, new_ver, expected_sha, relaunch)) = apply_update
        && let Ok(target_exe) = std::env::current_exe()
    {
        let _ = spawn_apply_update(
            &staged_exe,
            &target_exe,
            &new_ver,
            expected_sha.as_deref(),
            relaunch,
        );
    }
}

fn find_ready_staged_update_or_snapshot(
    update_runtime: &Arc<Mutex<UpdateRuntime>>,
) -> Option<(PathBuf, String, Option<String>)> {
    let rt = lock_unpoisoned(update_runtime);
    if rt.snapshot.status == UpdateStatus::Downloaded
        && let (Some(staged), Some(ver)) = (&rt.snapshot.staged_path, &rt.snapshot.available_version)
        && staged.is_file()
    {
        let sha = rt
            .snapshot
            .staged_sha256
            .clone()
            .or_else(|| rt.latest_manifest.as_ref().map(|m| m.assets.exe.sha256.clone()));
        if sha.is_some() {
            return Some((staged.clone(), ver.clone(), sha));
        }
    }
    drop(rt);
    find_ready_staged_update(current_version()).map(|info| (info.path, info.version, Some(info.sha256)))
}

fn trigger_background_update_check(
    shared: &Arc<Mutex<SharedDaemonState>>,
    auto_download: bool,
    manual: bool,
) {
    let runtime = {
        let st = lock_unpoisoned(shared);
        Arc::clone(&st.update_runtime)
    };
    {
        let mut rt = lock_unpoisoned(&runtime);
        if rt.in_flight {
            return;
        }
        rt.in_flight = true;
        rt.snapshot.status = UpdateStatus::Checking;
        rt.snapshot.error = None;
    }

    let shared_bg = Arc::clone(shared);
    let _ = std::thread::Builder::new()
        .name("murmur-update-check".into())
        .spawn(move || {
            let checked_at = unix_now_secs();
            let result = fetch_latest_manifest();
            match result {
                Ok(manifest) => {
                    let current = SemVer::parse(current_version()).ok();
                    let remote = SemVer::parse(&manifest.version).ok();
                    let journal = UpdateJournal::load();
                    let skipped = {
                        let mut st = lock_unpoisoned(&shared_bg);
                        st.settings.last_update_check_unix = Some(checked_at);
                        let _ = st.storage.save_settings(&st.settings);
                        st.settings.skipped_update_version.clone()
                    };

                    let effective_critical =
                        is_manifest_critical_for(&manifest, current_version());
                    let is_newer = matches!((current, remote), (Some(c), Some(r)) if r > c)
                        && !journal.is_blacklisted(&manifest.version)
                        && (manual
                            || effective_critical
                            || skipped.as_deref() != Some(manifest.version.as_str()));

                    if !is_newer {
                        let mut rt = lock_unpoisoned(&runtime);
                        rt.in_flight = false;
                        rt.backoff_secs = 300;
                        rt.next_check_at = Instant::now() + Duration::from_secs(6 * 3600);
                        rt.snapshot.status = UpdateStatus::UpToDate;
                        rt.snapshot.last_checked_unix = Some(checked_at);
                        rt.snapshot.available_version = None;
                        rt.snapshot.error = None;
                        return;
                    }

                    let should_download = auto_download;
                    {
                        let mut rt = lock_unpoisoned(&runtime);
                        rt.latest_manifest = Some(manifest.clone());
                        rt.backoff_secs = 300;
                        rt.next_check_at = Instant::now() + Duration::from_secs(6 * 3600);
                        rt.snapshot.last_checked_unix = Some(checked_at);
                        rt.snapshot.available_version = Some(manifest.version.clone());
                        rt.snapshot.changelog = Some(manifest.changelog.clone());
                        rt.snapshot.is_critical = effective_critical;
                        rt.snapshot.total_bytes = manifest.assets.exe.size_bytes;
                        rt.snapshot.release_url = Some(format!(
                            "https://github.com/SubhamCrid/murmur/releases/tag/{}",
                            manifest.tag
                        ));
                        rt.snapshot.status = if should_download {
                            UpdateStatus::Downloading
                        } else {
                            UpdateStatus::Available
                        };
                        if !should_download {
                            rt.in_flight = false;
                            rt.tray_dirty = effective_critical;
                            return;
                        }
                    }

                    run_download_into_runtime(&runtime, &manifest);
                }
                Err(err) => {
                    let mut rt = lock_unpoisoned(&runtime);
                    rt.in_flight = false;
                    let delay = rt.backoff_secs;
                    rt.backoff_secs = (rt.backoff_secs * 2).min(6 * 3600);
                    rt.next_check_at = Instant::now() + Duration::from_secs(delay);
                    rt.snapshot.last_checked_unix = Some(checked_at);
                    if manual {
                        rt.snapshot.status = UpdateStatus::Error;
                        rt.snapshot.error = Some(err);
                    } else {
                        // Keep background check silent on offline errors.
                        tracing::debug!(error = %err, "background update check failed");
                        rt.snapshot.status = UpdateStatus::Idle;
                    }
                }
            }
        });
}

fn trigger_background_update_download(shared: &Arc<Mutex<SharedDaemonState>>) {
    let runtime = {
        let st = lock_unpoisoned(shared);
        Arc::clone(&st.update_runtime)
    };
    let manifest = {
        let mut rt = lock_unpoisoned(&runtime);
        if rt.in_flight {
            return;
        }
        let Some(m) = rt.latest_manifest.clone() else {
            return;
        };
        rt.in_flight = true;
        rt.snapshot.status = UpdateStatus::Downloading;
        rt.snapshot.error = None;
        m
    };
    let _ = std::thread::Builder::new()
        .name("murmur-update-dl".into())
        .spawn(move || {
            run_download_into_runtime(&runtime, &manifest);
        });
}

fn run_download_into_runtime(runtime: &Arc<Mutex<UpdateRuntime>>, manifest: &ReleaseManifest) {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut rt = lock_unpoisoned(runtime);
        rt.cancel = Some(Arc::clone(&cancel));
    }

    let rt_prog = Arc::clone(runtime);
    let outcome = download_update_binary(manifest, &cancel, move |p| {
        let mut rt = lock_unpoisoned(&rt_prog);
        rt.snapshot.status = UpdateStatus::Downloading;
        rt.snapshot.downloaded_bytes = p.downloaded_bytes;
        rt.snapshot.total_bytes = p.total_bytes;
        rt.snapshot.percent = p.percent;
        rt.snapshot.speed_mbps = p.speed_mbps;
    });

    let mut rt = lock_unpoisoned(runtime);
    rt.in_flight = false;
    rt.cancel = None;
    match outcome {
        Ok(path) => {
            rt.snapshot.status = UpdateStatus::Downloaded;
            rt.snapshot.staged_path = Some(path);
            rt.snapshot.staged_sha256 = Some(manifest.assets.exe.sha256.clone());
            rt.snapshot.percent = 100;
            rt.snapshot.downloaded_bytes = manifest.assets.exe.size_bytes;
            rt.snapshot.total_bytes = manifest.assets.exe.size_bytes;
            rt.snapshot.error = None;
            rt.tray_dirty = true;
        }
        Err(err) => {
            rt.snapshot.status = UpdateStatus::Error;
            rt.snapshot.error = Some(err);
        }
    }
}

fn launch_ui_process() {
    if flow_core::pipe_win::focus_existing_ui_window() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg("--ui").spawn();
    }
}

fn pump_win32_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn sync_windows_startup(enabled: bool) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut cmd = Command::new("reg.exe");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if enabled {
        let _ = cmd
            .args([
                "add",
                key,
                "/v",
                "Murmur",
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{}\" --background", exe.display()),
                "/f",
            ])
            .output();
    } else {
        let _ = cmd.args(["delete", key, "/v", "Murmur", "/f"]).output();
    }
}

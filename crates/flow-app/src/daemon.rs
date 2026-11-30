use std::process::Command;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use audio_capture::CaptureSession;
use audio_capture::ducking::{MediaDucker, create_platform_ducker};
use audio_capture::vad::VadSegmenter;
use flow_core::pipe_win::{process_rss_mb, send_ipc_request, serve_ipc_forever};
use flow_core::{
    AppSettings, BarVisibility, DaemonStatus, IpcRequest, IpcResponse, LlmWorkerManager,
    RefinerMode, Storage, WorkerManager, WorkerRequest, WorkerResponse, apply_boundary_spacing,
    finalize_ai_output, is_valid_model_dir, match_app_rule, needs_ai_refinement,
    prepare_for_ai_refinement, refine_transcript, try_deterministic_command,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerControl {
    None,
    Warm,
    Unload,
    UnloadAll,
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
}

pub fn run_daemon() -> Result<(), Box<dyn std::error::Error>> {
    if matches!(send_ipc_request(&IpcRequest::Ping), Ok(IpcResponse::Ok)) {
        launch_ui_process();
        return Ok(());
    }

    let db_path = Storage::default_db_path();
    let storage = Storage::open(&db_path)?;
    let mut settings = storage.load_settings()?;
    if settings.validate_installed_models() {
        let _ = storage.save_settings(&settings);
    }
    sync_windows_startup(settings.launch_at_startup);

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
    }));

    let ipc_shared = Arc::clone(&shared);
    std::thread::Builder::new()
        .name("murmur-ipc".into())
        .spawn(move || {
            serve_ipc_forever(move |req| handle_ipc(&ipc_shared, req));
        })?;

    let (hk_tx, hk_rx) = std::sync::mpsc::channel::<HotkeyEvent>();
    let hotkey_mgr = WindowsHotkeyManager::start(
        settings.hotkey.clone(),
        Some(settings.command_hotkey.clone()),
        hk_tx,
    )?;
    let tray = match TrayController::new(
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
    let mut last_injection: Option<LastInjection> = None;
    let mut notice_until: Option<Instant> = None;
    let mut last_idle_tick = Instant::now();

    render_idle_pill(&mut pill, &settings, None);

    loop {
        pump_win32_messages();

        let (quit, paused, snoozed_until, settings_snap, worker_ctrl, paused_dirty, settings_dirty) = {
            let mut st = shared.lock().unwrap();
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

        if quit {
            ducker.restore();
            if let Some(mut mgr) = worker_mgr.take() {
                mgr.terminate();
            }
            llm_mgr.terminate();
            return Ok(());
        }

        if settings_dirty {
            hotkey_mgr.update_bindings(
                settings_snap.hotkey.clone(),
                Some(settings_snap.command_hotkey.clone()),
            );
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
            hotkey_mgr.set_paused(paused);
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

        for action in tray.as_ref().map(|t| t.poll_actions()).unwrap_or_default() {
            match action {
                TrayAction::OpenDashboard => launch_ui_process(),
                TrayAction::SetMode(mode) => {
                    let mut st = shared.lock().unwrap();
                    st.settings.mode = mode;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                TrayAction::SetRamPolicy(ram) => {
                    let mut st = shared.lock().unwrap();
                    st.settings.ram_policy = ram;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                TrayAction::SetBarVisibility(vis) => {
                    let mut st = shared.lock().unwrap();
                    st.settings.bar_visibility = vis;
                    st.bar_snoozed_until = None;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                TrayAction::TogglePause => {
                    let mut st = shared.lock().unwrap();
                    st.paused = !st.paused;
                    st.paused_dirty = true;
                }
                TrayAction::Quit => {
                    ducker.restore();
                    if let Some(mut mgr) = worker_mgr.take() {
                        mgr.terminate();
                    }
                    llm_mgr.terminate();
                    return Ok(());
                }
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
                        hotkey_mgr.set_dictating(false, false);
                        pending_events.push(HotkeyEvent::StopDictation);
                    } else {
                        hotkey_mgr.set_dictating(true, true);
                        pending_events.push(HotkeyEvent::StartDictation);
                    }
                }
                PillAction::CancelDictation => {
                    hotkey_mgr.set_dictating(false, false);
                    pending_events.push(HotkeyEvent::CancelDictation);
                }
                PillAction::ConfirmDictation => {
                    hotkey_mgr.set_dictating(false, false);
                    pending_events.push(HotkeyEvent::StopDictation);
                }
                PillAction::DraggedToEdge(edge) => {
                    let mut st = shared.lock().unwrap();
                    st.settings.bar_dock_edge = edge;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                PillAction::OpenHub => launch_ui_process(),
                PillAction::SnoozeOneHour => {
                    let mut st = shared.lock().unwrap();
                    st.bar_snoozed_until = Some(Instant::now() + Duration::from_secs(3600));
                    if active_capture.is_none() {
                        pill.hide();
                    }
                }
                PillAction::SetVisibility(vis) => {
                    let mut st = shared.lock().unwrap();
                    st.settings.bar_visibility = vis;
                    st.bar_snoozed_until = None;
                    let _ = st.storage.save_settings(&st.settings);
                    st.settings_dirty = true;
                }
                PillAction::TogglePause => {
                    let mut st = shared.lock().unwrap();
                    st.paused = !st.paused;
                    st.paused_dirty = true;
                }
                PillAction::Quit => {
                    ducker.restore();
                    if let Some(mut mgr) = worker_mgr.take() {
                        mgr.terminate();
                    }
                    llm_mgr.terminate();
                    return Ok(());
                }
                PillAction::ToggleDictation => {}
            }
        }

        for ev in pending_events {
            match ev {
                HotkeyEvent::StartDictation | HotkeyEvent::StartCommand if paused => {
                    hotkey_mgr.set_dictating(false, false);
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
                        let edge = shared.lock().unwrap().settings.bar_dock_edge;
                        update_worker_metrics(&shared, worker_mgr.as_ref(), &llm_mgr, "Command");
                        pill.render(PillMode::CommandListening, &cap.bars, "", edge);
                    }
                }
                HotkeyEvent::StartDictation | HotkeyEvent::StartCommand
                    if active_capture.is_none() =>
                {
                    let is_command = matches!(ev, HotkeyEvent::StartCommand);
                    notice_until = None;
                    let settings_snap = shared.lock().unwrap().settings.clone();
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
                            hotkey_mgr.set_dictating(false, false);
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
                        let (settings_snap, snooze) = {
                            let st = shared.lock().unwrap();
                            (st.settings.clone(), st.bar_snoozed_until)
                        };
                        render_idle_pill(&mut pill, &settings_snap, snooze);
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
                        drop(cap.session.take());
                        ducker.restore();

                        let (settings_snap, snooze) = {
                            let st = shared.lock().unwrap();
                            (st.settings.clone(), st.bar_snoozed_until)
                        };

                        if let Some(t) = &tray {
                            t.set_visual_state(TrayVisualState::Refining);
                        }
                        pill.render(
                            PillMode::Refining,
                            &cap.bars,
                            "",
                            settings_snap.bar_dock_edge,
                        );
                        update_worker_metrics(&shared, worker_mgr.as_ref(), &llm_mgr, "Refining");

                        match finish_dictation(
                            &mut cap,
                            final_chunk,
                            &mut worker_mgr,
                            &mut llm_mgr,
                            &shared,
                            &settings_snap,
                            &ctx_provider,
                            &injector,
                            &mut pill,
                            hotkey_mgr.input_seq(),
                            &mut last_injection,
                        ) {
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
                }
                _ => {}
            }
        }

        if let Some(cap) = active_capture.as_mut() {
            let settings_snap = shared.lock().unwrap().settings.clone();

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
        } else {
            if let Some(until) = notice_until
                && Instant::now() >= until
            {
                let (settings_snap, snooze) = {
                    let st = shared.lock().unwrap();
                    (st.settings.clone(), st.bar_snoozed_until)
                };
                render_idle_pill(&mut pill, &settings_snap, snooze);
                notice_until = None;
            }
            if last_idle_tick.elapsed() >= Duration::from_secs(5) {
                last_idle_tick = Instant::now();
                let (settings_snap, is_paused) = {
                    let st = shared.lock().unwrap();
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

        std::thread::sleep(if active_capture.is_some() {
            Duration::from_millis(28)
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

fn reclaim_warmup(mut cap: ActiveDictation, worker_mgr: &mut Option<WorkerManager>) {
    if let Some(rx) = cap.warmup_rx.take()
        && let Ok((mgr, _)) = rx.recv()
    {
        *worker_mgr = Some(mgr);
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_dictation(
    cap: &mut ActiveDictation,
    final_chunk: Vec<f32>,
    worker_mgr: &mut Option<WorkerManager>,
    llm_mgr: &mut LlmWorkerManager,
    shared: &Arc<Mutex<SharedDaemonState>>,
    settings: &AppSettings,
    ctx_provider: &WindowsContextProvider,
    injector: &WindowsTextInjector,
    pill: &mut FloatingPill,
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
        let st = shared.lock().unwrap();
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
            pill.render(PillMode::RefiningAi, &cap.bars, "", settings.bar_dock_edge);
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
            pill.render(PillMode::RefiningAi, &cap.bars, "", settings.bar_dock_edge);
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

    pill.hide();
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
        let st = shared.lock().unwrap();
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
    let st = shared.lock().unwrap();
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
    let mut st = shared.lock().unwrap();
    st.state_label = label.to_string();
    st.worker_running = mgr.is_some_and(WorkerManager::is_running);
    st.worker_pid = mgr.and_then(WorkerManager::worker_pid);
    st.llm_worker_running = llm.is_running();
    st.llm_worker_pid = llm.pid();
}

fn handle_ipc(shared: &Arc<Mutex<SharedDaemonState>>, req: IpcRequest) -> IpcResponse {
    let mut st = shared.lock().unwrap();
    match req {
        IpcRequest::Ping => IpcResponse::Ok,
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
    }
}

fn launch_ui_process() {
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
                &format!("\"{}\"", exe.display()),
                "/f",
            ])
            .output();
    } else {
        let _ = cmd.args(["delete", key, "/v", "Murmur", "/f"]).output();
    }
}

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use audio_capture::vad::VadSegmenter;
use audio_capture::{CaptureSession, InputDeviceInfo, list_input_devices};
use eframe::egui;
use egui::{Color32, RichText};
use flow_core::pipe_win::send_ipc_request;
use flow_core::{
    AppRule, AppSettings, BarDockEdge, BarVisibility, CapabilityIssueKind, CapabilityReport,
    CatalogTarget, DaemonStatus, DictationMode, DictionaryEntry, DownloadProgress, HistoryEntry,
    HistoryStats, InstallOutcome, IpcRequest, IpcResponse, NoteEntry, RamPolicy, RefinerMode,
    RelaunchMode, SemVer, SnippetEntry, Storage, TonePreset, UiTheme, UpdateStateSnapshot,
    UpdateStatus, current_version, detect_install_mode, download_update_binary,
    fetch_latest_manifest, install_catalog_target, is_manifest_critical_for,
    run_capability_preflight, scan_llm_models, spawn_apply_update, speech_display_name,
    speech_est_active_ram_mb, speech_est_disk_mb, speech_fits_300mb_budget, speech_tagline,
    total_local_assets_disk_mb, uninstall_catalog_target, writable_storage_root,
};
use moonshine_ffi::{MoonshineArch, MoonshineRuntime};
use os_bridge::{HotkeyBinding, HotkeyRecorder, HotkeyTriggerMode, PasteShortcut, RecordOutcome};

use crate::ui::onboarding::{OnboardingState, OnboardingStep};
use crate::ui::theme::{
    NavIcon, Palette, apply_theme, banner_card, card, configure_fonts, divider, editorial_font,
    info_icon, keycap_badge, paint_brand_mark, paint_nav_icon, paint_status_dot, palette,
    pill_badge, primary_button, resolve_is_dark, secondary_button, segmented_tabs, setting_row,
    subtle_button, toggle_switch,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Home,
    Dictionary,
    Snippets,
    Style,
    Notes,
    Settings,
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    General,
    BarAppearance,
    Audio,
    EngineRam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryFilter {
    All,
    Starred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeySlot {
    Dictation,
    Command,
}

enum InstallEvent {
    Progress(DownloadProgress),
    Done(InstallOutcome),
}

struct ActiveInstallJob {
    target: CatalogTarget,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<InstallEvent>,
    progress: Option<DownloadProgress>,
}

pub struct MurmurHub {
    tab: NavTab,
    settings_section: SettingsSection,
    pub(crate) daemon_connected: bool,
    status: DaemonStatus,
    local_stats: HistoryStats,
    pub(crate) settings: AppSettings,
    history: Vec<HistoryEntry>,
    notes: Vec<NoteEntry>,
    dictionary: Vec<DictionaryEntry>,
    snippets: Vec<SnippetEntry>,
    app_rules: Vec<AppRule>,
    pub(crate) devices: Vec<InputDeviceInfo>,

    history_search: String,
    history_filter: HistoryFilter,
    show_raw_diff: bool,
    confirm_clear_history: bool,

    dict_search: String,
    new_dict_term: String,
    new_dict_hint: String,
    edit_dict_id: Option<i64>,
    edit_dict_term: String,
    edit_dict_hint: String,
    edit_dict_enabled: bool,

    snippet_search: String,
    new_snip_trigger: String,
    new_snip_text: String,
    edit_snip_id: Option<i64>,
    edit_snip_trigger: String,
    edit_snip_text: String,
    edit_snip_enabled: bool,

    note_search: String,
    new_note_title: String,
    new_note_body: String,
    edit_note_id: Option<i64>,
    edit_note_title: String,
    edit_note_body: String,

    new_rule_proc: String,
    new_rule_title: String,
    new_rule_tone: TonePreset,
    new_rule_raw: bool,
    new_rule_fillers: bool,
    new_rule_cap: bool,
    new_rule_strip_period: bool,
    new_rule_paste: PasteShortcut,
    edit_rule: Option<AppRule>,

    custom_model_input: String,
    custom_lib_input: String,

    pub(crate) capturing_hotkey: Option<HotkeySlot>,
    pub(crate) hotkey_recorder: HotkeyRecorder,
    active_install: Option<ActiveInstallJob>,
    confirm_uninstall: Option<CatalogTarget>,
    update_state: UpdateStateSnapshot,
    local_update_rx: Option<mpsc::Receiver<UpdateStateSnapshot>>,
    last_update_poll: Instant,
    pub(crate) capability_report: CapabilityReport,
    pub(crate) onboarding_active: bool,
    pub(crate) onboarding: OnboardingState,
    pub(crate) mic_test_session: Option<CaptureSession>,
    pub(crate) mic_test_error: Option<String>,
    pub(crate) mic_test_level: f32,
    auto_start_attempted: Option<Instant>,
    last_refresh: Instant,
    last_resolved_dark: bool,
    toast: Option<(String, Instant)>,
    local_storage: Option<Storage>,
}

impl MurmurHub {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let local_storage = Storage::open(&Storage::default_db_path()).ok();
        let devices = list_input_devices();
        let mut app = Self {
            tab: NavTab::Home,
            settings_section: SettingsSection::General,
            daemon_connected: false,
            status: DaemonStatus::default(),
            local_stats: HistoryStats::default(),
            settings: AppSettings::default(),
            history: Vec::new(),
            notes: Vec::new(),
            dictionary: Vec::new(),
            snippets: Vec::new(),
            app_rules: Vec::new(),
            devices,
            history_search: String::new(),
            history_filter: HistoryFilter::All,
            show_raw_diff: false,
            confirm_clear_history: false,
            dict_search: String::new(),
            new_dict_term: String::new(),
            new_dict_hint: String::new(),
            edit_dict_id: None,
            edit_dict_term: String::new(),
            edit_dict_hint: String::new(),
            edit_dict_enabled: true,
            snippet_search: String::new(),
            new_snip_trigger: String::new(),
            new_snip_text: String::new(),
            edit_snip_id: None,
            edit_snip_trigger: String::new(),
            edit_snip_text: String::new(),
            edit_snip_enabled: true,
            note_search: String::new(),
            new_note_title: String::new(),
            new_note_body: String::new(),
            edit_note_id: None,
            edit_note_title: String::new(),
            edit_note_body: String::new(),
            new_rule_proc: String::new(),
            new_rule_title: String::new(),
            new_rule_tone: TonePreset::Neutral,
            new_rule_raw: false,
            new_rule_fillers: true,
            new_rule_cap: true,
            new_rule_strip_period: false,
            new_rule_paste: PasteShortcut::CtrlV,
            edit_rule: None,
            custom_model_input: String::new(),
            custom_lib_input: String::new(),
            capturing_hotkey: None,
            hotkey_recorder: HotkeyRecorder::default(),
            active_install: None,
            confirm_uninstall: None,
            update_state: UpdateStateSnapshot::default(),
            local_update_rx: None,
            last_update_poll: Instant::now() - Duration::from_secs(10),
            capability_report: CapabilityReport::default(),
            onboarding_active: false,
            onboarding: OnboardingState::default(),
            mic_test_session: None,
            mic_test_error: None,
            mic_test_level: 0.0,
            auto_start_attempted: None,
            last_refresh: Instant::now() - Duration::from_secs(10),
            last_resolved_dark: false,
            toast: None,
            local_storage,
        };
        configure_fonts(&cc.egui_ctx);
        app.refresh_all();
        if !app.daemon_connected {
            app.ensure_daemon_running_bg();
        }
        let any_dictations = app.status.total_dictations > 0 || app.local_stats.total_dictations > 0;
        app.onboarding_active = !app.settings.onboarding_completed
            && !any_dictations
            && !app.capability_report.speech_model_ready;
        app.last_resolved_dark = resolve_is_dark(app.settings.theme);
        apply_theme(&cc.egui_ctx, app.settings.theme);
        cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        app
    }

    fn ipc_call(&mut self, req: IpcRequest) -> Option<IpcResponse> {
        match send_ipc_request(&req) {
            Ok(resp) => {
                self.daemon_connected = true;
                Some(resp)
            }
            Err(_) => {
                self.daemon_connected = false;
                None
            }
        }
    }

    fn refresh_all(&mut self) {
        self.last_refresh = Instant::now();
        if let Some(IpcResponse::Status(s)) = self.ipc_call(IpcRequest::GetStatus) {
            self.status = s;
        } else if let Some(db) = &self.local_storage
            && let Ok(stats) = db.get_history_stats()
        {
            self.local_stats = stats;
        }

        if let Some(IpcResponse::Settings(s)) = self.ipc_call(IpcRequest::GetSettings) {
            self.settings = s;
        } else if let Some(db) = &self.local_storage
            && let Ok(s) = db.load_settings()
        {
            self.settings = s;
        }
        self.custom_model_input = self
            .settings
            .moonshine_model_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.custom_lib_input = self
            .settings
            .moonshine_lib_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.refresh_lists();
        self.refresh_capability_report();
    }

    fn refresh_lists(&mut self) {
        let q = self.history_search.clone();
        let starred_only = self.history_filter == HistoryFilter::Starred;
        if let Some(IpcResponse::History(h)) = self.ipc_call(IpcRequest::ListHistory {
            search: q.clone(),
            starred_only,
            limit: 300,
        }) {
            self.history = h;
        } else if let Some(db) = &self.local_storage {
            self.history = db.list_history(&q, starred_only, 300).unwrap_or_default();
            if let Ok(stats) = db.get_history_stats() {
                self.local_stats = stats;
            }
        }

        if let Some(IpcResponse::Notes(n)) = self.ipc_call(IpcRequest::ListNotes) {
            self.notes = n;
        } else if let Some(db) = &self.local_storage {
            self.notes = db.list_notes().unwrap_or_default();
        }

        if let Some(IpcResponse::Dictionary(d)) = self.ipc_call(IpcRequest::ListDictionary) {
            self.dictionary = d;
        } else if let Some(db) = &self.local_storage {
            self.dictionary = db.list_dictionary().unwrap_or_default();
        }

        if let Some(IpcResponse::Snippets(s)) = self.ipc_call(IpcRequest::ListSnippets) {
            self.snippets = s;
        } else if let Some(db) = &self.local_storage {
            self.snippets = db.list_snippets().unwrap_or_default();
        }

        if let Some(IpcResponse::AppRules(r)) = self.ipc_call(IpcRequest::ListAppRules) {
            self.app_rules = r;
        } else if let Some(db) = &self.local_storage {
            self.app_rules = db.list_app_rules().unwrap_or_default();
        }
    }

    pub(crate) fn save_settings(&mut self, ctx: &egui::Context) {
        self.settings.validate_installed_models();
        self.last_resolved_dark = resolve_is_dark(self.settings.theme);
        apply_theme(ctx, self.settings.theme);
        if self
            .ipc_call(IpcRequest::SaveSettings(self.settings.clone()))
            .is_none()
            && let Some(db) = &self.local_storage
        {
            let _ = db.save_settings(&self.settings);
        }
        self.set_toast("Saved");
    }

    pub(crate) fn refresh_capability_report(&mut self) {
        self.capability_report = run_capability_preflight(&self.settings);
        self.devices = list_input_devices();
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_secs(2)));
    }

    fn is_starting_daemon(&self) -> bool {
        !self.daemon_connected
            && self
                .auto_start_attempted
                .is_some_and(|t| t.elapsed() < Duration::from_secs(4))
    }

    fn ensure_daemon_running_bg(&mut self) {
        if self.daemon_connected || self.is_starting_daemon() {
            return;
        }
        if let Ok(exe) = std::env::current_exe() {
            let mut cmd = Command::new(exe);
            cmd.arg("--background");
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0000_0008);
            }
            if cmd.spawn().is_ok() {
                self.auto_start_attempted = Some(Instant::now());
                self.last_refresh = Instant::now() - Duration::from_secs(2);
            }
        }
    }

    pub(crate) fn start_daemon_process(&mut self) {
        self.auto_start_attempted = None;
        self.ensure_daemon_running_bg();
        if self.auto_start_attempted.is_some() {
            self.set_toast("Starting background service...");
        }
    }

    fn start_install(&mut self, target: CatalogTarget) {
        if self.active_install.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("murmur-model-install".into())
            .spawn(move || {
                let outcome = install_catalog_target(target, &cancel_bg, |prog| {
                    let _ = tx.send(InstallEvent::Progress(prog));
                });
                let _ = tx.send(InstallEvent::Done(outcome));
            })
            .ok();
        self.active_install = Some(ActiveInstallJob {
            target,
            cancel,
            rx,
            progress: None,
        });
    }

    fn poll_install(&mut self, ctx: &egui::Context) {
        let mut finished: Option<InstallOutcome> = None;
        if let Some(job) = self.active_install.as_mut() {
            while let Ok(ev) = job.rx.try_recv() {
                match ev {
                    InstallEvent::Progress(p) => job.progress = Some(p),
                    InstallEvent::Done(outcome) => finished = Some(outcome),
                }
            }
        }
        if let Some(outcome) = finished {
            self.active_install = None;
            match outcome {
                InstallOutcome::Completed(target) => {
                    match target {
                        CatalogTarget::Speech(arch) => {
                            self.settings.moonshine_arch = arch;
                        }
                        CatalogTarget::Llm(id) => {
                            self.settings.llm_model = Some(id);
                            if self.settings.refiner_mode == RefinerMode::RuleBased {
                                self.settings.refiner_mode = RefinerMode::SmartAuto;
                            }
                        }
                    }
                    self.save_settings(ctx);
                    self.refresh_capability_report();
                    self.set_toast(format!("Installed {}", target.display_name()));
                }
                InstallOutcome::Cancelled(_) => {
                    self.set_toast("Download cancelled");
                }
                InstallOutcome::Failed(_, err) => {
                    self.set_toast(format!("Install failed: {err}"));
                }
            }
        }
    }

    fn uninstall_target(&mut self, target: CatalogTarget, ctx: &egui::Context) {
        let _ = self.ipc_call(IpcRequest::UnloadAllWorkers);
        std::thread::sleep(Duration::from_millis(80));
        match uninstall_catalog_target(target, true) {
            Ok(()) => {
                self.settings.validate_installed_models();
                self.save_settings(ctx);
                self.refresh_capability_report();
                self.set_toast(format!("Uninstalled {}", target.display_name()));
            }
            Err(e) => {
                self.set_toast(format!("Uninstall failed: {e}"));
            }
        }
        self.confirm_uninstall = None;
    }
}

impl eframe::App for MurmurHub {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_install(ctx);
        self.poll_onboarding_install(ctx);
        self.poll_update_state();

        let refresh_interval = if self.is_starting_daemon() {
            Duration::from_millis(200)
        } else {
            Duration::from_secs(2)
        };
        if self.last_refresh.elapsed() >= refresh_interval {
            let now_dark = resolve_is_dark(self.settings.theme);
            if now_dark != self.last_resolved_dark {
                self.last_resolved_dark = now_dark;
                apply_theme(ctx, self.settings.theme);
            }
            if let Some(IpcResponse::Status(s)) = self.ipc_call(IpcRequest::GetStatus) {
                let dictations_changed = s.total_dictations != self.status.total_dictations;
                self.status = s;
                self.auto_start_attempted = None;
                if dictations_changed {
                    self.refresh_lists();
                }
            } else if let Some(db) = &self.local_storage
                && let Ok(stats) = db.get_history_stats()
            {
                self.local_stats = stats;
            }
            self.last_refresh = Instant::now();
        }

        if let Some(slot) = self.capturing_hotkey {
            let current = match slot {
                HotkeySlot::Dictation => &self.settings.hotkey,
                HotkeySlot::Command => &self.settings.command_hotkey,
            };
            match self.hotkey_recorder.poll(current) {
                RecordOutcome::Cancelled => {
                    self.capturing_hotkey = None;
                }
                RecordOutcome::Captured(new_binding) => {
                    match slot {
                        HotkeySlot::Dictation => self.settings.hotkey = new_binding,
                        HotkeySlot::Command => self.settings.command_hotkey = new_binding,
                    }
                    self.capturing_hotkey = None;
                    self.save_settings(ctx);
                }
                RecordOutcome::Pending => {}
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.active_install.is_some() || self.onboarding.is_installing() {
            ctx.request_repaint_after(Duration::from_millis(60));
        } else if let Some(sess) = self.mic_test_session.as_mut() {
            let mut buf = Vec::with_capacity(1024);
            sess.drain_into(&mut buf);
            if !buf.is_empty() {
                let rms = VadSegmenter::compute_rms(&buf);
                self.mic_test_level = (self.mic_test_level * 0.6) + (rms * 4.5).min(1.0) * 0.4;
            }
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if self.is_starting_daemon() {
            ctx.request_repaint_after(Duration::from_millis(120));
        } else {
            ctx.request_repaint_after(Duration::from_secs(1));
        }

        if self.onboarding_active {
            self.render_onboarding(ctx);
            return;
        }

        let p = palette(self.settings.theme);

        egui::SidePanel::left("hub_sidebar")
            .exact_width(216.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(p.bg_sidebar)
                    .stroke(egui::Stroke::new(1.0_f32, p.border))
                    .inner_margin(egui::Margin::symmetric(14.0, 20.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    paint_brand_mark(ui, p.accent, p.text_primary);
                    ui.label(
                        RichText::new("Murmur")
                            .size(17.5)
                            .strong()
                            .color(p.text_primary),
                    );
                });
                ui.add_space(20.0);

                for (tab, icon, label) in [
                    (NavTab::Home, NavIcon::Home, "Home"),
                    (NavTab::Dictionary, NavIcon::Dictionary, "Dictionary"),
                    (NavTab::Snippets, NavIcon::Snippets, "Snippets"),
                    (NavTab::Style, NavIcon::Style, "Style"),
                    (NavTab::Notes, NavIcon::Notes, "Notes"),
                ] {
                    nav_button(ui, &p, self.tab == tab, icon, label, || {
                        self.tab = tab;
                        self.refresh_lists();
                    });
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("v{}", current_version()))
                                .size(11.0)
                                .color(p.text_muted),
                        );
                        if let Some(ver) = &self.update_state.available_version {
                            let label = if self.update_state.is_critical {
                                format!("Important v{ver}")
                            } else if self.update_state.status == UpdateStatus::Downloaded {
                                format!("Restart v{ver}")
                            } else {
                                format!("Update v{ver}")
                            };
                            if subtle_button(ui, &label, &p, self.update_state.is_critical).clicked() {
                                self.tab = NavTab::Settings;
                                self.settings_section = SettingsSection::General;
                            }
                        }
                    });
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        let (dot_col, status_text) = if self.is_starting_daemon() {
                            (p.text_muted, "Starting service...".to_string())
                        } else if !self.daemon_connected {
                            (p.danger, "Service offline".to_string())
                        } else if self.status.paused {
                            (p.text_muted, "Paused".to_string())
                        } else {
                            (
                                p.mint,
                                format!(
                                    "{} · {:.0} MB",
                                    self.status.state_label,
                                    self.status.daemon_rss_mb + self.status.worker_rss_mb
                                ),
                            )
                        };
                        paint_status_dot(ui, dot_col);
                        ui.label(RichText::new(status_text).size(11.5).color(dot_col));

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !self.daemon_connected && !self.is_starting_daemon() {
                                if subtle_button(ui, "Start", &p, false).clicked() {
                                    self.start_daemon_process();
                                }
                            } else if self.daemon_connected {
                                let lbl = if self.status.paused { "Resume" } else { "Pause" };
                                if subtle_button(ui, lbl, &p, false).clicked() {
                                    let next = !self.status.paused;
                                    let _ = self.ipc_call(IpcRequest::SetPaused(next));
                                    self.status.paused = next;
                                }
                            }
                        });
                    });

                    divider(ui, &p);

                    nav_button(
                        ui,
                        &p,
                        self.tab == NavTab::Help,
                        NavIcon::Help,
                        "Shortcuts & Help",
                        || self.tab = NavTab::Help,
                    );
                    nav_button(
                        ui,
                        &p,
                        self.tab == NavTab::Settings,
                        NavIcon::Settings,
                        "Settings",
                        || {
                            self.tab = NavTab::Settings;
                            self.devices = list_input_devices();
                        },
                    );
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(p.bg_canvas).inner_margin(egui::Margin::same(30.0)))
            .show(ctx, |ui| {
                if let Some((msg, until)) = &self.toast {
                    if Instant::now() < *until {
                        ui.horizontal(|ui| {
                            pill_badge(ui, msg, p.mint_soft, p.mint);
                        });
                        ui.add_space(6.0);
                    } else {
                        self.toast = None;
                    }
                }

                egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                    NavTab::Home => self.render_home(ui, ctx, &p),
                    NavTab::Dictionary => self.render_dictionary(ui, &p),
                    NavTab::Snippets => self.render_snippets(ui, ctx, &p),
                    NavTab::Style => self.render_style(ui, ctx, &p),
                    NavTab::Notes => self.render_notes(ui, ctx, &p),
                    NavTab::Settings => self.render_settings(ui, ctx, &p),
                    NavTab::Help => self.render_help(ui, &p),
                });
            });
    }
}

fn nav_button(
    ui: &mut egui::Ui,
    p: &Palette,
    selected: bool,
    icon: NavIcon,
    label: &str,
    on_click: impl FnOnce(),
) {
    let text_col = if selected { p.text_primary } else { p.text_muted };
    let desired_size = egui::vec2(ui.available_width(), 34.0);
    let (rect, resp) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    let fill = if selected {
        p.bg_card
    } else if resp.hovered() {
        p.bg_subtle
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        egui::Stroke::new(1.0_f32, p.border)
    } else {
        egui::Stroke::NONE
    };
    ui.painter()
        .rect(rect, egui::Rounding::same(8.0), fill, stroke);

    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 12.0, rect.center().y - 8.0),
        egui::vec2(16.0, 16.0),
    );
    paint_nav_icon(
        ui.painter(),
        icon_rect,
        icon,
        if selected { p.text_primary } else { p.text_muted },
    );

    ui.painter().text(
        egui::pos2(rect.left() + 36.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.5),
        text_col,
    );

    if resp.clicked() {
        on_click();
    }
}

impl MurmurHub {
    fn render_home(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("Welcome back")
                        .font(editorial_font(26.0))
                        .color(p.text_primary),
                );
                ui.label(
                    RichText::new("On-device voice dictation, completely private.")
                        .size(13.0)
                        .color(p.text_muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_button(ui, "Refresh", p).clicked() {
                    self.refresh_all();
                }
                keycap_badge(ui, &self.settings.hotkey.display_label(), p);
            });
        });

        if !self.daemon_connected && !self.is_starting_daemon() {
            ui.add_space(12.0);
            banner_card(ui, p, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Background service is not running — global hotkey dictation is inactive.")
                            .size(13.0)
                            .color(p.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if primary_button(ui, "Start Service", p).clicked() {
                            self.start_daemon_process();
                        }
                    });
                });
            });
        }

        let issues = self.capability_report.issues(
            &self.settings,
            self.daemon_connected,
            self.status.hotkey_error.as_deref(),
        );
        let non_daemon_issues: Vec<_> = issues
            .into_iter()
            .filter(|i| i.kind != CapabilityIssueKind::DaemonOffline)
            .collect();

        if !non_daemon_issues.is_empty() {
            ui.add_space(10.0);
            banner_card(ui, p, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Setup & Capability Check").size(14.0).strong());
                    info_icon(
                        ui,
                        "Murmur checks speech models, local AI, microphone, and hotkeys on launch so nothing quietly limits dictation.",
                        p,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if subtle_button(ui, "Re-check", p, false).clicked() {
                            self.refresh_capability_report();
                        }
                        if subtle_button(ui, "Open Setup Guide", p, false).clicked() {
                            self.onboarding.step = OnboardingStep::Capability;
                            self.onboarding_active = true;
                        }
                    });
                });
                ui.add_space(6.0);
                for issue in &non_daemon_issues {
                    ui.horizontal_wrapped(|ui| {
                        paint_status_dot(ui, p.danger);
                        ui.label(RichText::new(&issue.title).size(12.5).strong().color(p.text_primary));
                        info_icon(ui, &issue.detail, p);
                    });
                }
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let busy = self.active_install.is_some() || self.onboarding.is_installing();
                    let missing_speech = non_daemon_issues.iter().any(|i| {
                        matches!(
                            i.kind,
                            CapabilityIssueKind::SpeechDllMissing
                                | CapabilityIssueKind::SpeechDllLoadFailed
                                | CapabilityIssueKind::SpeechModelMissing
                        )
                    });
                    let missing_ai = non_daemon_issues
                        .iter()
                        .any(|i| i.kind == CapabilityIssueKind::AiUnavailable);
                    let hotkey_err = non_daemon_issues
                        .iter()
                        .any(|i| i.kind == CapabilityIssueKind::HotkeyFailed);

                    if !busy && missing_speech {
                        if primary_button(ui, "Run Guided Setup", p).clicked() {
                            self.onboarding.step = OnboardingStep::Capability;
                            self.onboarding_active = true;
                        }
                        if secondary_button(ui, "Install Speech Only (~136 MB)", p).clicked() {
                            self.start_install(CatalogTarget::Speech(MoonshineArch::SmallStreaming));
                        }
                    } else if !busy
                        && missing_ai
                        && primary_button(ui, "Install Local AI (~233 MB)", p).clicked()
                    {
                        self.start_install(CatalogTarget::Llm(flow_core::LlmModelId::Lfm25_350M));
                    }
                    if hotkey_err && secondary_button(ui, "Fix Shortcut", p).clicked() {
                        self.tab = NavTab::Settings;
                        self.settings_section = SettingsSection::General;
                    }
                });
            });
        }

        ui.add_space(16.0);

        let (total_words, weekly_words, total_dictations, avg_wpm, avg_total_ms) =
            if self.daemon_connected {
                (
                    self.status.total_words,
                    self.status.weekly_words,
                    self.status.total_dictations,
                    self.status.avg_wpm,
                    self.status.avg_total_ms,
                )
            } else {
                (
                    self.local_stats.total_words,
                    self.local_stats.weekly_words,
                    self.local_stats.total_dictations,
                    self.local_stats.avg_wpm,
                    self.local_stats.avg_total_ms,
                )
            };
        let saved_mins = ((total_words as f64) / 40.0 - (total_words as f64) / 140.0).max(0.0);

        ui.columns(3, |cols| {
            card(&mut cols[0], p, |ui| {
                ui.label(RichText::new("Weekly words").size(12.0).color(p.text_muted));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("{weekly_words}"))
                        .size(26.0)
                        .strong()
                        .color(p.text_primary),
                );
                ui.label(
                    RichText::new(format!("{total_words} all-time · {total_dictations} sessions"))
                        .size(11.5)
                        .color(p.text_muted),
                );
            });

            card(&mut cols[1], p, |ui| {
                ui.label(RichText::new("Average speed").size(12.0).color(p.text_muted));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("{avg_wpm} WPM"))
                        .size(26.0)
                        .strong()
                        .color(p.text_primary),
                );
                ui.label(
                    RichText::new(format!("~{avg_total_ms} ms finalize"))
                        .size(11.5)
                        .color(p.text_muted),
                );
            });

            card(&mut cols[2], p, |ui| {
                ui.label(RichText::new("Time saved").size(12.0).color(p.text_muted));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("{saved_mins:.1} min"))
                        .size(26.0)
                        .strong()
                        .color(p.mint),
                );
                ui.label(
                    RichText::new("vs. 40 WPM typing")
                        .size(11.5)
                        .color(p.text_muted),
                );
            });
        });

        ui.add_space(12.0);

        banner_card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Hold {} to dictate anywhere, or quick-tap for hands-free mode.",
                            self.settings.hotkey.display_label()
                        ))
                        .size(13.0)
                        .strong()
                        .color(p.text_primary),
                    );
                    ui.label(
                        RichText::new("Say \"scratch that\" or \"wait no ...\" to self-correct mid-sentence.")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut mode = self.settings.mode;
                    if segmented_tabs(
                        ui,
                        &mut mode,
                        &[(DictationMode::Smart, "Smart"), (DictationMode::Raw, "Raw")],
                        p,
                    ) {
                        self.settings.mode = mode;
                        self.save_settings(ctx);
                    }
                });
            });
        });

        ui.add_space(20.0);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Recent activity")
                    .size(16.0)
                    .strong()
                    .color(p.text_primary),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.history.is_empty() {
                    if self.confirm_clear_history {
                        if subtle_button(ui, "Confirm clear", p, true).clicked() {
                            if self.ipc_call(IpcRequest::ClearHistory).is_none()
                                && let Some(db) = &self.local_storage
                            {
                                let _ = db.clear_history();
                            }
                            self.confirm_clear_history = false;
                            self.refresh_lists();
                        }
                        if subtle_button(ui, "Cancel", p, false).clicked() {
                            self.confirm_clear_history = false;
                        }
                    } else if subtle_button(ui, "Clear all", p, false).clicked() {
                        self.confirm_clear_history = true;
                    }
                }
                ui.checkbox(&mut self.show_raw_diff, "Show raw");
                let mut filter = self.history_filter;
                if segmented_tabs(
                    ui,
                    &mut filter,
                    &[(HistoryFilter::All, "All"), (HistoryFilter::Starred, "Starred")],
                    p,
                ) {
                    self.history_filter = filter;
                    self.refresh_lists();
                }
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.history_search)
                        .hint_text("Search transcripts...")
                        .desired_width(190.0),
                );
                if resp.changed() {
                    self.refresh_lists();
                }
            });
        });
        ui.add_space(10.0);

        if self.history.is_empty() {
            card(ui, p, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    ui.label(RichText::new("No transcripts yet").size(15.0).strong());
                    ui.label(
                        RichText::new(format!(
                            "Click inside any app, hold {}, and start speaking.",
                            self.settings.hotkey.display_label()
                        ))
                        .size(12.5)
                        .color(p.text_muted),
                    );
                    ui.add_space(16.0);
                });
            });
        } else {
            let today_prefix = self
                .local_storage
                .as_ref()
                .map(Storage::local_today)
                .unwrap_or_default();
            let yesterday_prefix = self
                .local_storage
                .as_ref()
                .map(Storage::local_yesterday)
                .unwrap_or_default();
            let mut last_group = String::new();

            for entry in self.history.clone() {
                let date_part = entry.created_at.split(' ').next().unwrap_or("");
                let group = if !today_prefix.is_empty() && date_part == today_prefix {
                    "Today".to_string()
                } else if !yesterday_prefix.is_empty() && date_part == yesterday_prefix {
                    "Yesterday".to_string()
                } else {
                    date_part.to_string()
                };
                if group != last_group {
                    if !last_group.is_empty() {
                        ui.add_space(8.0);
                    }
                    ui.label(RichText::new(&group).size(12.0).strong().color(p.text_muted));
                    ui.add_space(2.0);
                    last_group = group;
                }

                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        let time_str = entry.created_at.split(' ').nth(1).unwrap_or(&entry.created_at);
                        ui.label(RichText::new(time_str).size(11.5).color(p.text_muted));
                        let app_label = entry.app_exe.strip_suffix(".exe").unwrap_or(&entry.app_exe);
                        if !app_label.is_empty() {
                            pill_badge(ui, app_label, p.bg_subtle, p.text_secondary);
                        }
                        ui.label(
                            RichText::new(format!("{} ms", entry.total_ms))
                                .size(11.0)
                                .color(p.text_muted),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if subtle_button(ui, "Delete", p, true).clicked() {
                                if self.ipc_call(IpcRequest::DeleteHistory(entry.id)).is_none()
                                    && let Some(db) = &self.local_storage
                                {
                                    let _ = db.delete_history_entry(entry.id);
                                }
                                self.refresh_lists();
                            }
                            if subtle_button(ui, "Copy", p, false).clicked() {
                                ctx.copy_text(entry.cleaned_text.clone());
                                self.set_toast("Copied");
                            }
                            if self.show_raw_diff
                                && entry.raw_text != entry.cleaned_text
                                && subtle_button(ui, "Copy raw", p, false).clicked()
                            {
                                ctx.copy_text(entry.raw_text.clone());
                                self.set_toast("Copied raw text");
                            }
                            let star_label = if entry.starred { "★" } else { "☆" };
                            if subtle_button(ui, star_label, p, false).clicked() {
                                if self.ipc_call(IpcRequest::ToggleStarHistory(entry.id)).is_none()
                                    && let Some(db) = &self.local_storage
                                {
                                    let _ = db.toggle_star_history(entry.id);
                                }
                                self.refresh_lists();
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(&entry.cleaned_text)
                            .size(14.0)
                            .color(p.text_primary),
                    );
                    if self.show_raw_diff && entry.raw_text != entry.cleaned_text {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("Raw: {}", entry.raw_text))
                                .size(12.0)
                                .color(p.text_muted),
                        );
                    }
                });
                ui.add_space(6.0);
            }
        }
    }

    fn render_dictionary(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.label(
            RichText::new("Dictionary")
                .font(editorial_font(24.0))
                .color(p.text_primary),
        );
        ui.label(
            RichText::new("Custom names, acronyms, and technical terms bias recognition and enforce exact spelling.")
                .size(13.0)
                .color(p.text_muted),
        );
        ui.add_space(14.0);

        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_dict_term)
                        .hint_text("Word or phrase (e.g. Kubernetes)")
                        .desired_width(240.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_dict_hint)
                        .hint_text("Optional spoken hint")
                        .desired_width(200.0),
                );
                if primary_button(ui, "+ Add word", p).clicked()
                    && !self.new_dict_term.trim().is_empty()
                {
                    let term = self.new_dict_term.trim().to_string();
                    let hint = self.new_dict_hint.trim().to_string();
                    if self
                        .ipc_call(IpcRequest::UpsertDictionary {
                            term: term.clone(),
                            hint: hint.clone(),
                            enabled: true,
                        })
                        .is_none()
                        && let Some(db) = &self.local_storage
                    {
                        let _ = db.upsert_dictionary(&term, &hint, true);
                    }
                    self.new_dict_term.clear();
                    self.new_dict_hint.clear();
                    self.refresh_lists();
                    self.set_toast("Word added");
                }
            });
        });

        ui.add_space(12.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.dict_search)
                .hint_text("Filter dictionary...")
                .desired_width(240.0),
        );
        ui.add_space(8.0);

        let filter = self.dict_search.trim().to_lowercase();
        for d in self.dictionary.clone() {
            if !filter.is_empty()
                && !d.term.to_lowercase().contains(&filter)
                && !d.hint.to_lowercase().contains(&filter)
            {
                continue;
            }
            card(ui, p, |ui| {
                if self.edit_dict_id == Some(d.id) {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_dict_term)
                                .desired_width(200.0),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_dict_hint)
                                .hint_text("Spoken hint")
                                .desired_width(180.0),
                        );
                        if primary_button(ui, "Save", p).clicked()
                            && !self.edit_dict_term.trim().is_empty()
                        {
                            let term = self.edit_dict_term.trim().to_string();
                            let hint = self.edit_dict_hint.trim().to_string();
                            let enabled = self.edit_dict_enabled;
                            if self
                                .ipc_call(IpcRequest::UpdateDictionary {
                                    id: d.id,
                                    term: term.clone(),
                                    hint: hint.clone(),
                                    enabled,
                                })
                                .is_none()
                                && let Some(db) = &self.local_storage
                            {
                                let _ = db.update_dictionary(d.id, &term, &hint, enabled);
                            }
                            self.edit_dict_id = None;
                            self.refresh_lists();
                            self.set_toast("Updated");
                        }
                        if secondary_button(ui, "Cancel", p).clicked() {
                            self.edit_dict_id = None;
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        let mut enabled = d.enabled;
                        if toggle_switch(ui, &mut enabled, p).changed() {
                            if self
                                .ipc_call(IpcRequest::UpdateDictionary {
                                    id: d.id,
                                    term: d.term.clone(),
                                    hint: d.hint.clone(),
                                    enabled,
                                })
                                .is_none()
                                && let Some(db) = &self.local_storage
                            {
                                let _ = db.update_dictionary(d.id, &d.term, &d.hint, enabled);
                            }
                            self.refresh_lists();
                        }
                        ui.label(RichText::new(&d.term).strong().size(14.0));
                        if !d.hint.is_empty() {
                            ui.label(RichText::new(format!("· {}", d.hint)).color(p.text_muted));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if subtle_button(ui, "Delete", p, true).clicked() {
                                if self.ipc_call(IpcRequest::DeleteDictionary(d.id)).is_none()
                                    && let Some(db) = &self.local_storage
                                {
                                    let _ = db.delete_dictionary(d.id);
                                }
                                self.refresh_lists();
                            }
                            if subtle_button(ui, "Edit", p, false).clicked() {
                                self.edit_dict_id = Some(d.id);
                                self.edit_dict_term = d.term.clone();
                                self.edit_dict_hint = d.hint.clone();
                                self.edit_dict_enabled = d.enabled;
                            }
                        });
                    });
                }
            });
            ui.add_space(6.0);
        }
    }

    fn render_snippets(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        ui.label(
            RichText::new("Snippets")
                .font(editorial_font(24.0))
                .color(p.text_primary),
        );
        ui.label(
            RichText::new("Say the spoken cue (or \"insert <cue>\") to expand links, signatures, or reusable templates.")
                .size(13.0)
                .color(p.text_muted),
        );
        ui.add_space(14.0);

        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_snip_trigger)
                        .hint_text("Spoken cue (e.g. my calendly)")
                        .desired_width(200.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_snip_text)
                        .hint_text("Expanded text...")
                        .desired_width(340.0),
                );
                if primary_button(ui, "+ Add snippet", p).clicked()
                    && !self.new_snip_trigger.trim().is_empty()
                    && !self.new_snip_text.is_empty()
                {
                    let trig = self.new_snip_trigger.trim().to_string();
                    let repl = self.new_snip_text.clone();
                    if self
                        .ipc_call(IpcRequest::UpsertSnippet {
                            trigger_phrase: trig.clone(),
                            replacement_text: repl.clone(),
                            enabled: true,
                        })
                        .is_none()
                        && let Some(db) = &self.local_storage
                    {
                        let _ = db.upsert_snippet(&trig, &repl, true);
                    }
                    self.new_snip_trigger.clear();
                    self.new_snip_text.clear();
                    self.refresh_lists();
                    self.set_toast("Snippet added");
                }
            });
        });

        ui.add_space(12.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.snippet_search)
                .hint_text("Filter snippets...")
                .desired_width(240.0),
        );
        ui.add_space(8.0);

        let filter = self.snippet_search.trim().to_lowercase();
        for s in self.snippets.clone() {
            if !filter.is_empty()
                && !s.trigger_phrase.to_lowercase().contains(&filter)
                && !s.replacement_text.to_lowercase().contains(&filter)
            {
                continue;
            }
            card(ui, p, |ui| {
                if self.edit_snip_id == Some(s.id) {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_snip_trigger)
                                .desired_width(180.0),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut self.edit_snip_text)
                                .desired_width(300.0),
                        );
                        if primary_button(ui, "Save", p).clicked()
                            && !self.edit_snip_trigger.trim().is_empty()
                            && !self.edit_snip_text.is_empty()
                        {
                            let trig = self.edit_snip_trigger.trim().to_string();
                            let repl = self.edit_snip_text.clone();
                            let enabled = self.edit_snip_enabled;
                            if self
                                .ipc_call(IpcRequest::UpdateSnippet {
                                    id: s.id,
                                    trigger_phrase: trig.clone(),
                                    replacement_text: repl.clone(),
                                    enabled,
                                })
                                .is_none()
                                && let Some(db) = &self.local_storage
                            {
                                let _ = db.update_snippet(s.id, &trig, &repl, enabled);
                            }
                            self.edit_snip_id = None;
                            self.refresh_lists();
                            self.set_toast("Snippet updated");
                        }
                        if secondary_button(ui, "Cancel", p).clicked() {
                            self.edit_snip_id = None;
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        let mut enabled = s.enabled;
                        if toggle_switch(ui, &mut enabled, p).changed() {
                            if self
                                .ipc_call(IpcRequest::UpdateSnippet {
                                    id: s.id,
                                    trigger_phrase: s.trigger_phrase.clone(),
                                    replacement_text: s.replacement_text.clone(),
                                    enabled,
                                })
                                .is_none()
                                && let Some(db) = &self.local_storage
                            {
                                let _ = db.update_snippet(
                                    s.id,
                                    &s.trigger_phrase,
                                    &s.replacement_text,
                                    enabled,
                                );
                            }
                            self.refresh_lists();
                        }
                        pill_badge(ui, &s.trigger_phrase, p.accent_soft, p.accent);
                        ui.label(RichText::new("→").color(p.text_muted));
                        ui.label(RichText::new(&s.replacement_text).size(13.5).color(p.text_primary));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if subtle_button(ui, "Delete", p, true).clicked() {
                                if self.ipc_call(IpcRequest::DeleteSnippet(s.id)).is_none()
                                    && let Some(db) = &self.local_storage
                                {
                                    let _ = db.delete_snippet(s.id);
                                }
                                self.refresh_lists();
                            }
                            if subtle_button(ui, "Edit", p, false).clicked() {
                                self.edit_snip_id = Some(s.id);
                                self.edit_snip_trigger = s.trigger_phrase.clone();
                                self.edit_snip_text = s.replacement_text.clone();
                                self.edit_snip_enabled = s.enabled;
                            }
                            if subtle_button(ui, "Copy", p, false).clicked() {
                                ctx.copy_text(s.replacement_text.clone());
                                self.set_toast("Copied");
                            }
                        });
                    });
                }
            });
            ui.add_space(6.0);
        }
    }

    fn render_style(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        ui.label(
            RichText::new("Style & Formatting")
                .font(editorial_font(24.0))
                .color(p.text_primary),
        );
        ui.label(
            RichText::new("Control cleanup rules globally and tailor tone or paste behavior per app.")
                .size(13.0)
                .color(p.text_muted),
        );
        ui.add_space(14.0);

        card(ui, p, |ui| {
            ui.label(RichText::new("Global Formatting").size(14.5).strong());
            ui.add_space(8.0);
            setting_row(
                ui,
                "Remove filler words",
                "Strips spoken fillers like \"um\", \"uh\", \"erm\" automatically",
                p,
                |ui| {
                    if toggle_switch(ui, &mut self.settings.remove_fillers, p).changed() {
                        self.save_settings(ctx);
                    }
                },
            );
            divider(ui, p);
            setting_row(
                ui,
                "Resolve inline self-corrections",
                "Handles \"scratch that\" and \"wait no ...\" before pasting",
                p,
                |ui| {
                    if toggle_switch(ui, &mut self.settings.resolve_corrections, p).changed() {
                        self.save_settings(ctx);
                    }
                },
            );
            divider(ui, p);
            setting_row(
                ui,
                "Auto-capitalize sentences",
                "Capitalizes sentence starts while preserving code identifiers",
                p,
                |ui| {
                    if toggle_switch(ui, &mut self.settings.auto_capitalize, p).changed() {
                        self.save_settings(ctx);
                    }
                },
            );
            divider(ui, p);
            setting_row(
                ui,
                "Smart boundary spacing",
                "Checks preceding characters via UI Automation so appended dictation never collides",
                p,
                |ui| {
                    if toggle_switch(ui, &mut self.settings.smart_boundary_spacing, p).changed() {
                        self.save_settings(ctx);
                    }
                },
            );
            divider(ui, p);
            setting_row(
                ui,
                "Default paste method",
                "Used for apps without a custom rule below",
                p,
                |ui| {
                    egui::ComboBox::from_id_salt("default_paste")
                        .selected_text(self.settings.default_paste_shortcut.display_name())
                        .show_ui(ui, |ui| {
                            for &ps in PasteShortcut::all() {
                                if ui
                                    .selectable_value(
                                        &mut self.settings.default_paste_shortcut,
                                        ps,
                                        ps.display_name(),
                                    )
                                    .changed()
                                {
                                    self.save_settings(ctx);
                                }
                            }
                        });
                },
            );
            divider(ui, p);
            setting_row(
                ui,
                "Clipboard restore delay",
                "Time before restoring your previous clipboard after pasting",
                p,
                |ui| {
                    if ui
                        .add(
                            egui::Slider::new(
                                &mut self.settings.clipboard_restore_delay_ms,
                                120..=1200,
                            )
                            .suffix(" ms"),
                        )
                        .drag_stopped()
                    {
                        self.save_settings(ctx);
                    }
                },
            );
        });

        ui.add_space(12.0);
        card(ui, p, |ui| {
            ui.label(RichText::new("Add Per-App Rule").size(14.5).strong());
            ui.add_space(6.0);

            let recent_apps: BTreeSet<String> = self
                .history
                .iter()
                .map(|h| h.app_exe.clone())
                .filter(|s| !s.is_empty())
                .take(6)
                .collect();
            if !recent_apps.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Recent apps:").size(11.5).color(p.text_muted));
                    for exe in recent_apps {
                        if secondary_button(ui, &exe, p).clicked() {
                            self.new_rule_proc = exe;
                        }
                    }
                });
                ui.add_space(4.0);
            }

            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_rule_proc)
                        .hint_text("Process (e.g. Code.exe)")
                        .desired_width(170.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_rule_title)
                        .hint_text("Window title match (optional)")
                        .desired_width(170.0),
                );
                egui::ComboBox::from_id_salt("new_tone")
                    .selected_text(self.new_rule_tone.display_name())
                    .show_ui(ui, |ui| {
                        for &t in TonePreset::all() {
                            ui.selectable_value(&mut self.new_rule_tone, t, t.display_name())
                                .on_hover_text(t.description());
                        }
                    });
                egui::ComboBox::from_id_salt("new_paste")
                    .selected_text(self.new_rule_paste.display_name())
                    .show_ui(ui, |ui| {
                        for &ps in PasteShortcut::all() {
                            ui.selectable_value(&mut self.new_rule_paste, ps, ps.display_name());
                        }
                    });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.new_rule_fillers, "Remove fillers");
                ui.checkbox(&mut self.new_rule_cap, "Auto-capitalize");
                ui.checkbox(&mut self.new_rule_strip_period, "No trailing period");
                ui.checkbox(&mut self.new_rule_raw, "Raw mode");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, "+ Add rule", p).clicked()
                        && !self.new_rule_proc.trim().is_empty()
                    {
                        let rule = AppRule {
                            id: 0,
                            process_pattern: self.new_rule_proc.trim().to_string(),
                            title_pattern: self.new_rule_title.trim().to_string(),
                            tone_preset: self.new_rule_tone,
                            enabled: true,
                            raw_mode: self.new_rule_raw,
                            remove_fillers: self.new_rule_fillers,
                            auto_capitalize: self.new_rule_cap,
                            strip_trailing_period: self.new_rule_strip_period,
                            paste_shortcut: self.new_rule_paste,
                        };
                        if self.ipc_call(IpcRequest::AddAppRule(rule.clone())).is_none()
                            && let Some(db) = &self.local_storage
                        {
                            let _ = db.add_app_rule(&rule);
                        }
                        self.new_rule_proc.clear();
                        self.new_rule_title.clear();
                        self.refresh_lists();
                        self.set_toast("Rule added");
                    }
                });
            });
        });

        ui.add_space(12.0);
        for r in self.app_rules.clone() {
            card(ui, p, |ui| {
                if self.edit_rule.as_ref().is_some_and(|er| er.id == r.id) {
                    let mut er = self.edit_rule.clone().unwrap();
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut er.process_pattern)
                                .desired_width(160.0),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut er.title_pattern)
                                .hint_text("Title match")
                                .desired_width(150.0),
                        );
                        egui::ComboBox::from_id_salt(("edit_tone", er.id))
                            .selected_text(er.tone_preset.display_name())
                            .show_ui(ui, |ui| {
                                for &t in TonePreset::all() {
                                    ui.selectable_value(&mut er.tone_preset, t, t.display_name());
                                }
                            });
                        egui::ComboBox::from_id_salt(("edit_paste", er.id))
                            .selected_text(er.paste_shortcut.display_name())
                            .show_ui(ui, |ui| {
                                for &ps in PasteShortcut::all() {
                                    ui.selectable_value(
                                        &mut er.paste_shortcut,
                                        ps,
                                        ps.display_name(),
                                    );
                                }
                            });
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut er.remove_fillers, "Remove fillers");
                        ui.checkbox(&mut er.auto_capitalize, "Auto-capitalize");
                        ui.checkbox(&mut er.strip_trailing_period, "No trailing period");
                        ui.checkbox(&mut er.raw_mode, "Raw mode");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if secondary_button(ui, "Cancel", p).clicked() {
                                self.edit_rule = None;
                            } else if primary_button(ui, "Save", p).clicked() {
                                if self.ipc_call(IpcRequest::UpdateAppRule(er.clone())).is_none()
                                    && let Some(db) = &self.local_storage
                                {
                                    let _ = db.update_app_rule(&er);
                                }
                                self.edit_rule = None;
                                self.refresh_lists();
                                self.set_toast("Rule updated");
                            } else {
                                self.edit_rule = Some(er);
                            }
                        });
                    });
                } else {
                    ui.horizontal(|ui| {
                        let mut updated = r.clone();
                        if toggle_switch(ui, &mut updated.enabled, p).changed() {
                            if self
                                .ipc_call(IpcRequest::UpdateAppRule(updated.clone()))
                                .is_none()
                                && let Some(db) = &self.local_storage
                            {
                                let _ = db.update_app_rule(&updated);
                            }
                            self.refresh_lists();
                        }
                        pill_badge(ui, &r.process_pattern, p.bg_subtle, p.text_primary);
                        if !r.title_pattern.is_empty() {
                            ui.label(RichText::new(&r.title_pattern).size(12.5).color(p.text_muted));
                        }
                        pill_badge(ui, r.tone_preset.display_name(), p.accent_soft, p.accent);
                        ui.label(
                            RichText::new(r.paste_shortcut.display_name())
                                .size(12.0)
                                .color(p.text_muted),
                        );
                        if r.raw_mode {
                            pill_badge(ui, "Raw", p.mint_soft, p.mint);
                        }
                        if r.strip_trailing_period {
                            pill_badge(ui, "No period", p.bg_subtle, p.text_muted);
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if subtle_button(ui, "Delete", p, true).clicked() {
                                if self.ipc_call(IpcRequest::DeleteAppRule(r.id)).is_none()
                                    && let Some(db) = &self.local_storage
                                {
                                    let _ = db.delete_app_rule(r.id);
                                }
                                self.refresh_lists();
                            }
                            if subtle_button(ui, "Edit", p, false).clicked() {
                                self.edit_rule = Some(r);
                            }
                        });
                    });
                }
            });
            ui.add_space(6.0);
        }
    }

    fn render_notes(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        ui.label(
            RichText::new("Notes")
                .font(editorial_font(24.0))
                .color(p.text_primary),
        );
        ui.label(
            RichText::new("Capture quick on-device notes — click inside the editor and hold your hotkey to dictate.")
                .size(13.0)
                .color(p.text_muted),
        );
        ui.add_space(14.0);

        card(ui, p, |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.new_note_title)
                    .hint_text("Note title (optional)")
                    .desired_width(ui.available_width()),
            );
            ui.add(
                egui::TextEdit::multiline(&mut self.new_note_body)
                    .hint_text("Dictate or type your note...")
                    .desired_rows(3)
                    .desired_width(ui.available_width()),
            );
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, "Save note", p).clicked()
                        && !self.new_note_body.trim().is_empty()
                    {
                        let title = if self.new_note_title.trim().is_empty() {
                            "Untitled Note".to_string()
                        } else {
                            self.new_note_title.trim().to_string()
                        };
                        let body = self.new_note_body.trim().to_string();
                        if self
                            .ipc_call(IpcRequest::AddNote {
                                title: title.clone(),
                                body: body.clone(),
                            })
                            .is_none()
                            && let Some(db) = &self.local_storage
                        {
                            let _ = db.add_note(&title, &body);
                        }
                        self.new_note_title.clear();
                        self.new_note_body.clear();
                        self.refresh_lists();
                        self.set_toast("Note saved");
                    }
                });
            });
        });

        ui.add_space(12.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.note_search)
                .hint_text("Search notes...")
                .desired_width(240.0),
        );
        ui.add_space(8.0);

        let filter = self.note_search.trim().to_lowercase();
        for n in self.notes.clone() {
            if !filter.is_empty()
                && !n.title.to_lowercase().contains(&filter)
                && !n.body.to_lowercase().contains(&filter)
            {
                continue;
            }
            card(ui, p, |ui| {
                if self.edit_note_id == Some(n.id) {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.edit_note_title)
                            .desired_width(ui.available_width()),
                    );
                    ui.add(
                        egui::TextEdit::multiline(&mut self.edit_note_body)
                            .desired_rows(3)
                            .desired_width(ui.available_width()),
                    );
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if secondary_button(ui, "Cancel", p).clicked() {
                                self.edit_note_id = None;
                            }
                            if primary_button(ui, "Save", p).clicked()
                                && !self.edit_note_body.trim().is_empty()
                            {
                                let title = if self.edit_note_title.trim().is_empty() {
                                    "Untitled Note".to_string()
                                } else {
                                    self.edit_note_title.trim().to_string()
                                };
                                let body = self.edit_note_body.trim().to_string();
                                if self
                                    .ipc_call(IpcRequest::UpdateNote {
                                        id: n.id,
                                        title: title.clone(),
                                        body: body.clone(),
                                    })
                                    .is_none()
                                    && let Some(db) = &self.local_storage
                                {
                                    let _ = db.update_note(n.id, &title, &body);
                                }
                                self.edit_note_id = None;
                                self.refresh_lists();
                                self.set_toast("Note updated");
                            }
                        });
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&n.title).size(15.0).strong().color(p.text_primary));
                        ui.label(RichText::new(&n.created_at).size(11.5).color(p.text_muted));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if subtle_button(ui, "Delete", p, true).clicked() {
                                if self.ipc_call(IpcRequest::DeleteNote(n.id)).is_none()
                                    && let Some(db) = &self.local_storage
                                {
                                    let _ = db.delete_note(n.id);
                                }
                                self.refresh_lists();
                            }
                            if subtle_button(ui, "Edit", p, false).clicked() {
                                self.edit_note_id = Some(n.id);
                                self.edit_note_title = n.title.clone();
                                self.edit_note_body = n.body.clone();
                            }
                            if subtle_button(ui, "Copy", p, false).clicked() {
                                ctx.copy_text(n.body.clone());
                                self.set_toast("Copied");
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new(&n.body).size(13.5).color(p.text_primary));
                }
            });
            ui.add_space(6.0);
        }
    }

    fn render_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        ui.label(
            RichText::new("Settings")
                .font(editorial_font(24.0))
                .color(p.text_primary),
        );
        ui.add_space(10.0);

        segmented_tabs(
            ui,
            &mut self.settings_section,
            &[
                (SettingsSection::General, "General"),
                (SettingsSection::BarAppearance, "Floating Bar & Theme"),
                (SettingsSection::Audio, "Audio"),
                (SettingsSection::EngineRam, "Models & Memory"),
            ],
            p,
        );
        ui.add_space(14.0);

        match self.settings_section {
            SettingsSection::General => {
                card(ui, p, |ui| {
                    ui.label(RichText::new("Dictation Hotkey").size(15.0).strong());
                    ui.label(
                        RichText::new("Supports single modifier keys (Right Alt, Caps Lock, Left Ctrl) or multi-key combos.")
                            .size(12.5)
                            .color(p.text_muted),
                    );
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        keycap_badge(ui, &self.settings.hotkey.display_label(), p);
                        let capturing_dict = self.capturing_hotkey == Some(HotkeySlot::Dictation);
                        let lbl = if capturing_dict {
                            "Press shortcut (Esc cancels)..."
                        } else {
                            "Record shortcut"
                        };
                        if primary_button(ui, lbl, p).clicked() {
                            self.capturing_hotkey = if capturing_dict {
                                None
                            } else {
                                self.hotkey_recorder.reset();
                                Some(HotkeySlot::Dictation)
                            };
                        }
                        if secondary_button(ui, "Right Alt", p).clicked() {
                            self.set_preset_hotkey(HotkeySlot::Dictation, 0xA5, false, false, false, false, false, ctx);
                        }
                        if secondary_button(ui, "Left Alt", p).clicked() {
                            self.set_preset_hotkey(HotkeySlot::Dictation, 0xA4, false, false, false, false, false, ctx);
                        }
                        if secondary_button(ui, "Ctrl + Win", p).clicked() {
                            self.set_preset_hotkey(HotkeySlot::Dictation, 0x5B, true, false, false, false, false, ctx);
                        }
                        if secondary_button(ui, "Caps Lock", p).clicked() {
                            self.set_preset_hotkey(HotkeySlot::Dictation, 0x14, false, false, false, false, false, ctx);
                        }
                        if secondary_button(ui, "F9", p).clicked() {
                            self.set_preset_hotkey(HotkeySlot::Dictation, 0x78, false, false, false, false, false, ctx);
                        }
                    });

                    divider(ui, p);
                    ui.label(RichText::new("Command Mode Hotkey").size(15.0).strong());
                    ui.label(
                        RichText::new("Transforms highlighted text in-place (or writes from a prompt when nothing is selected).")
                            .size(12.5)
                            .color(p.text_muted),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        keycap_badge(ui, &self.settings.command_hotkey.display_label(), p);
                        let capturing_cmd = self.capturing_hotkey == Some(HotkeySlot::Command);
                        let lbl = if capturing_cmd {
                            "Press shortcut (Esc cancels)..."
                        } else {
                            "Record command shortcut"
                        };
                        if secondary_button(ui, lbl, p).clicked() {
                            self.capturing_hotkey = if capturing_cmd {
                                None
                            } else {
                                self.hotkey_recorder.reset();
                                Some(HotkeySlot::Command)
                            };
                        }
                        if subtle_button(ui, "Right Alt + Space", p, false).clicked() {
                            self.set_preset_hotkey(HotkeySlot::Command, 0x20, false, false, true, true, false, ctx);
                        }
                        if subtle_button(ui, "Ctrl + Alt + Space", p, false).clicked() {
                            self.set_preset_hotkey(HotkeySlot::Command, 0x20, true, false, true, false, false, ctx);
                        }
                        if subtle_button(ui, "Right Ctrl", p, false).clicked() {
                            self.set_preset_hotkey(HotkeySlot::Command, 0xA3, false, false, false, false, false, ctx);
                        }
                        if subtle_button(ui, "F10", p, false).clicked() {
                            self.set_preset_hotkey(HotkeySlot::Command, 0x79, false, false, false, false, false, ctx);
                        }
                    });

                    divider(ui, p);
                    setting_row(
                        ui,
                        "Trigger mode",
                        "Choose Hold-to-Talk, Toggle-to-Talk, or Hybrid",
                        p,
                        |ui| {
                            egui::ComboBox::from_id_salt("hotkey_trigger_mode")
                                .selected_text(self.settings.hotkey.trigger_mode.display_name())
                                .show_ui(ui, |ui| {
                                    for &mode in HotkeyTriggerMode::all() {
                                        if ui
                                            .selectable_value(
                                                &mut self.settings.hotkey.trigger_mode,
                                                mode,
                                                mode.display_name(),
                                            )
                                            .changed()
                                        {
                                            self.save_settings(ctx);
                                        }
                                    }
                                });
                        },
                    );

                    if self.settings.hotkey.trigger_mode == HotkeyTriggerMode::Hybrid {
                        divider(ui, p);
                        setting_row(
                            ui,
                            "Hold vs. tap threshold",
                            "Presses shorter than this lock hands-free mode",
                            p,
                            |ui| {
                                if ui
                                    .add(
                                        egui::Slider::new(
                                            &mut self.settings.hotkey.ptt_hold_threshold_ms,
                                            120..=600,
                                        )
                                        .suffix(" ms"),
                                    )
                                    .drag_stopped()
                                {
                                    self.save_settings(ctx);
                                }
                            },
                        );
                    }
                });

                ui.add_space(12.0);
                card(ui, p, |ui| {
                    let startup_desc = if self.settings.hide_tray_icon {
                        "Starts the background service silently in the background"
                    } else {
                        "Starts the background service silently in the system tray"
                    };
                    setting_row(
                        ui,
                        "Launch at Windows sign-in",
                        startup_desc,
                        p,
                        |ui| {
                            if toggle_switch(ui, &mut self.settings.launch_at_startup, p).changed() {
                                self.save_settings(ctx);
                            }
                        },
                    );
                    divider(ui, p);
                    setting_row(
                        ui,
                        "Hide from system tray",
                        "Runs quietly with no tray icon. Reopen Murmur anytime from the Start Menu or Desktop shortcut.",
                        p,
                        |ui| {
                            if toggle_switch(ui, &mut self.settings.hide_tray_icon, p).changed() {
                                self.save_settings(ctx);
                            }
                        },
                    );
                    divider(ui, p);
                    let (svc_desc, show_quit) = if self.daemon_connected {
                        (
                            "Running — quit to stop global hotkeys and background capture",
                            true,
                        )
                    } else if self.is_starting_daemon() {
                        ("Starting background service...", false)
                    } else {
                        ("Offline — global hotkey dictation is inactive", false)
                    };
                    setting_row(ui, "Background service", svc_desc, p, |ui| {
                        if show_quit {
                            if subtle_button(ui, "Quit Murmur", p, true).clicked() {
                                let _ = self.ipc_call(IpcRequest::Shutdown);
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        } else if !self.is_starting_daemon()
                            && secondary_button(ui, "Start Service", p).clicked()
                        {
                            self.start_daemon_process();
                        }
                    });
                });

                ui.add_space(12.0);
                self.render_updates_card(ui, ctx, p);
            }

            SettingsSection::BarAppearance => {
                card(ui, p, |ui| {
                    setting_row(
                        ui,
                        "Appearance",
                        "Follows your Windows Light/Dark preference by default",
                        p,
                        |ui| {
                            let mut theme = self.settings.theme;
                            if segmented_tabs(
                                ui,
                                &mut theme,
                                &[
                                    (UiTheme::System, "System"),
                                    (UiTheme::Light, "Light"),
                                    (UiTheme::Dark, "Dark"),
                                ],
                                p,
                            ) {
                                self.settings.theme = theme;
                                self.save_settings(ctx);
                            }
                        },
                    );
                });

                ui.add_space(12.0);
                card(ui, p, |ui| {
                    ui.label(RichText::new("Floating Bar").size(15.0).strong());
                    ui.add_space(8.0);
                    setting_row(
                        ui,
                        "Bar visibility",
                        "Choose whether the capsule stays hidden until you dictate or docks quietly",
                        p,
                        |ui| {
                            let mut vis = self.settings.bar_visibility;
                            if segmented_tabs(
                                ui,
                                &mut vis,
                                &[
                                    (BarVisibility::WhileDictating, "While dictating"),
                                    (BarVisibility::AlwaysDock, "Dock at edge"),
                                ],
                                p,
                            ) {
                                self.settings.bar_visibility = vis;
                                self.save_settings(ctx);
                            }
                        },
                    );
                    divider(ui, p);
                    setting_row(
                        ui,
                        "Screen edge position",
                        "Choose which screen edge the Floating Bar anchors to",
                        p,
                        |ui| {
                            let mut edge = self.settings.bar_dock_edge;
                            if segmented_tabs(
                                ui,
                                &mut edge,
                                &[
                                    (BarDockEdge::Bottom, "Bottom"),
                                    (BarDockEdge::Top, "Top"),
                                    (BarDockEdge::Left, "Left"),
                                    (BarDockEdge::Right, "Right"),
                                ],
                                p,
                            ) {
                                self.settings.bar_dock_edge = edge;
                                self.save_settings(ctx);
                            }
                        },
                    );
                    divider(ui, p);
                    setting_row(
                        ui,
                        "Hide from screen capture",
                        "Excludes the Floating Bar from screenshots and screen sharing",
                        p,
                        |ui| {
                            if toggle_switch(ui, &mut self.settings.exclude_bar_from_capture, p)
                                .changed()
                            {
                                self.save_settings(ctx);
                            }
                        },
                    );
                });
            }

            SettingsSection::Audio => {
                card(ui, p, |ui| {
                    ui.label(RichText::new("Microphone").size(15.0).strong());
                    ui.add_space(6.0);
                    let current_mic = self
                        .settings
                        .selected_mic
                        .clone()
                        .unwrap_or_else(|| "System Default".into());

                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("mic_select")
                            .selected_text(&current_mic)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        self.settings.selected_mic.is_none(),
                                        "System Default",
                                    )
                                    .clicked()
                                {
                                    self.settings.selected_mic = None;
                                    self.save_settings(ctx);
                                }
                                for dev in self.devices.clone() {
                                    let selected =
                                        self.settings.selected_mic.as_deref() == Some(&dev.name);
                                    if ui.selectable_label(selected, &dev.name).clicked() {
                                        self.settings.selected_mic = Some(dev.name);
                                        self.save_settings(ctx);
                                    }
                                }
                            });

                        let testing = self.mic_test_session.is_some();
                        if secondary_button(ui, if testing { "Stop Test" } else { "Test Mic" }, p)
                            .clicked()
                        {
                            if testing {
                                self.mic_test_session = None;
                                self.mic_test_level = 0.0;
                                self.mic_test_error = None;
                            } else {
                                match CaptureSession::start(self.settings.selected_mic.as_deref()) {
                                    Ok(sess) => {
                                        self.mic_test_session = Some(sess);
                                        self.mic_test_error = None;
                                    }
                                    Err(e) => {
                                        self.mic_test_error = Some(e.to_string());
                                    }
                                }
                            }
                        }

                        if subtle_button(ui, "Refresh devices", p, false).clicked() {
                            self.devices = list_input_devices();
                        }
                    });

                    if let Some(err) = &self.mic_test_error {
                        ui.add_space(6.0);
                        ui.label(RichText::new(err).size(12.0).color(p.danger));
                    }
                    if self.mic_test_session.is_some() {
                        ui.add_space(6.0);
                        ui.add(egui::ProgressBar::new(self.mic_test_level).text("Input level"));
                    }

                    divider(ui, p);
                    setting_row(
                        ui,
                        "Voice detection sensitivity",
                        "Lower detects quieter speech; raise if background noise triggers empty pastes",
                        p,
                        |ui| {
                            if ui
                                .add(egui::Slider::new(
                                    &mut self.settings.vad_silence_threshold,
                                    0.002..=0.050,
                                ))
                                .drag_stopped()
                            {
                                self.save_settings(ctx);
                            }
                        },
                    );
                    divider(ui, p);
                    setting_row(
                        ui,
                        "Live streaming preview",
                        "Display real-time words inside the Floating Bar while speaking",
                        p,
                        |ui| {
                            if toggle_switch(ui, &mut self.settings.streaming_preview, p).changed()
                            {
                                self.save_settings(ctx);
                            }
                        },
                    );
                    divider(ui, p);
                    setting_row(
                        ui,
                        "Lower media volume while dictating",
                        "Automatically ducks music and video playback during speech",
                        p,
                        |ui| {
                            if toggle_switch(ui, &mut self.settings.duck_audio, p).changed() {
                                self.save_settings(ctx);
                            }
                        },
                    );
                    if self.settings.duck_audio {
                        ui.add_space(6.0);
                        setting_row(ui, "Duck target level", "0% mutes other apps", p, |ui| {
                            if ui
                                .add(egui::Slider::new(&mut self.settings.duck_level, 0.0..=0.8))
                                .drag_stopped()
                            {
                                self.save_settings(ctx);
                            }
                        });
                    }
                });
            }

            SettingsSection::EngineRam => {
                let total_rss =
                    self.status.daemon_rss_mb + self.status.worker_rss_mb + self.status.llm_rss_mb;
                let disk_mb = total_local_assets_disk_mb();

                // 1. Live Memory Budget & Storage Overview
                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Live Memory Budget").size(15.0).strong());
                            ui.label(
                                RichText::new("Targets: < 100 MB at idle · < 300 MB under active use · 100% local (gitignored).")
                                    .size(12.0)
                                    .color(p.text_muted),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let budget_ok = total_rss <= 300.0;
                            let idle_ok = !self.status.worker_running
                                && !self.status.llm_worker_running
                                && total_rss <= 100.0;
                            if idle_ok {
                                pill_badge(ui, "Idle < 100 MB ✓", p.mint_soft, p.mint);
                            } else if budget_ok {
                                pill_badge(ui, "Active < 300 MB ✓", p.mint_soft, p.mint);
                            } else {
                                pill_badge(ui, "Over 300 MB", p.danger_soft, p.danger);
                            }
                        });
                    });
                    ui.add_space(8.0);
                    let frac = (total_rss / 300.0).clamp(0.0, 1.0) as f32;
                    ui.add(
                        egui::ProgressBar::new(frac).text(format!(
                            "Total: {:.1} / 300 MB (Daemon {:.1} · Speech {:.1} · AI {:.1})",
                            total_rss,
                            self.status.daemon_rss_mb,
                            self.status.worker_rss_mb,
                            self.status.llm_rss_mb
                        )),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Disk used: {disk_mb:.0} MB · Folder: {}",
                                writable_storage_root().join("models").display()
                            ))
                            .size(12.0)
                            .color(p.text_muted),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if self.status.worker_running || self.status.llm_worker_running {
                                if secondary_button(ui, "Unload All Workers", p).clicked() {
                                    let _ = self.ipc_call(IpcRequest::UnloadAllWorkers);
                                }
                            } else if secondary_button(ui, "Warm Speech Worker", p).clicked() {
                                let _ = self.ipc_call(IpcRequest::WarmWorker);
                            }
                            if subtle_button(ui, "Open models folder", p, false).clicked() {
                                let dir = writable_storage_root().join("models");
                                let _ = std::fs::create_dir_all(&dir);
                                let _ = Command::new("explorer.exe").arg(dir).spawn();
                            }
                        });
                    });
                });

                ui.add_space(12.0);

                // 2. Speech Recognition Models (Installed-only selection + Install/Uninstall)
                card(ui, p, |ui| {
                    ui.label(RichText::new("Speech Recognition Models (Required)").size(15.0).strong());
                    ui.label(
                        RichText::new("Only installed models can be selected. Speech runs 100% locally via Moonshine.")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                    ui.add_space(8.0);

                    let speech_models = self.settings.scan_installed_models();
                    for info in speech_models {
                        let target = CatalogTarget::Speech(info.arch);
                        let is_selected = info.available && self.settings.moonshine_arch == info.arch;
                        let fits_budget = speech_fits_300mb_budget(info.arch);

                        ui.horizontal_wrapped(|ui| {
                            ui.add_enabled_ui(info.available, |ui| {
                                if ui
                                    .radio(is_selected, speech_display_name(info.arch))
                                    .clicked()
                                    && info.available
                                {
                                    self.settings.moonshine_arch = info.arch;
                                    self.save_settings(ctx);
                                }
                            });

                            if info.available {
                                pill_badge(
                                    ui,
                                    &format!("Installed · {:.0} MB", info.size_mb),
                                    p.mint_soft,
                                    p.mint,
                                );
                            } else {
                                pill_badge(
                                    ui,
                                    &format!("Not installed · ~{:.0} MB", speech_est_disk_mb(info.arch)),
                                    p.bg_subtle,
                                    p.text_muted,
                                );
                            }

                            if !fits_budget {
                                pill_badge(ui, ">300 MB RAM", p.danger_soft, p.danger);
                            } else {
                                pill_badge(
                                    ui,
                                    &format!("~{} MB RAM", speech_est_active_ram_mb(info.arch)),
                                    p.bg_subtle,
                                    p.text_secondary,
                                );
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                self.render_catalog_actions(ui, target, info.available, ctx, p);
                            });
                        });
                        ui.label(
                            RichText::new(format!("   {}", speech_tagline(info.arch)))
                                .size(11.8)
                                .color(p.text_muted),
                        );
                        self.render_target_progress(ui, target);
                        ui.add_space(6.0);
                    }
                });

                ui.add_space(12.0);

                // 3. Local AI Refiner & Command Mode Models
                card(ui, p, |ui| {
                    ui.label(RichText::new("Local AI Refiner & Command Mode (Optional)").size(15.0).strong());
                    ui.label(
                        RichText::new("Polishes grammar, formats spoken lists, and powers AI Command Mode rewrites. Installing an AI model also provisions the local llama.cpp CPU engine (~24 MB).")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                    ui.add_space(8.0);

                    let llm_models = scan_llm_models();
                    let any_llm_ready = llm_models
                        .iter()
                        .any(|m| m.available && m.runtime_available);

                    for mode in [
                        RefinerMode::RuleBased,
                        RefinerMode::SmartAuto,
                        RefinerMode::AlwaysAi,
                    ] {
                        let enabled = mode == RefinerMode::RuleBased || any_llm_ready;
                        ui.add_enabled_ui(enabled, |ui| {
                            if ui
                                .radio_value(
                                    &mut self.settings.refiner_mode,
                                    mode,
                                    format!("{} — {}", mode.display_name(), mode.description()),
                                )
                                .changed()
                            {
                                self.save_settings(ctx);
                            }
                        });
                    }

                    if !any_llm_ready {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Install a Local AI model below to unlock Smart Auto, Always AI, and AI Command Mode.")
                                .size(12.0)
                                .color(p.accent),
                        );
                    } else {
                        ui.add_space(6.0);
                        setting_row(
                            ui,
                            "Enforce 300 MB active RAM cap",
                            "Auto-unloads Moonshine Small before running AI so peak RAM stays under 300 MB",
                            p,
                            |ui| {
                                if toggle_switch(ui, &mut self.settings.enforce_300mb_cap, p)
                                    .changed()
                                {
                                    self.save_settings(ctx);
                                }
                            },
                        );
                    }

                    divider(ui, p);
                    for info in llm_models {
                        let target = CatalogTarget::Llm(info.id);
                        let ready = info.available && info.runtime_available;
                        let is_selected = ready && self.settings.llm_model == Some(info.id);

                        ui.horizontal_wrapped(|ui| {
                            ui.add_enabled_ui(ready, |ui| {
                                if ui
                                    .radio(is_selected, info.id.display_name())
                                    .clicked()
                                    && ready
                                {
                                    self.settings.llm_model = Some(info.id);
                                    if self.settings.refiner_mode == RefinerMode::RuleBased {
                                        self.settings.refiner_mode = RefinerMode::SmartAuto;
                                    }
                                    self.save_settings(ctx);
                                }
                            });

                            if ready {
                                pill_badge(
                                    ui,
                                    &format!("Installed · {:.0} MB", info.size_mb),
                                    p.mint_soft,
                                    p.mint,
                                );
                            } else if info.available && !info.runtime_available {
                                pill_badge(ui, "Engine missing (reinstall)", p.danger_soft, p.danger);
                            } else {
                                pill_badge(
                                    ui,
                                    &format!("Not installed · ~{:.0} MB", info.id.est_disk_mb()),
                                    p.bg_subtle,
                                    p.text_muted,
                                );
                            }

                            pill_badge(
                                ui,
                                &format!("~{} MB RAM", info.id.est_active_ram_mb()),
                                p.bg_subtle,
                                p.text_secondary,
                            );
                            if info.id.supports_coresident_with_tiny() {
                                pill_badge(ui, "Co-exists w/ Tiny", p.mint_soft, p.mint);
                            } else {
                                pill_badge(ui, "Auto-swaps (<300 MB)", p.bg_subtle, p.text_secondary);
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                self.render_catalog_actions(ui, target, info.available, ctx, p);
                            });
                        });
                        ui.label(
                            RichText::new(format!("   {}", info.id.tagline()))
                                .size(11.8)
                                .color(p.text_muted),
                        );
                        self.render_target_progress(ui, target);
                        ui.add_space(6.0);
                    }
                });

                ui.add_space(12.0);

                // 4. Memory Policy & Custom Overrides
                card(ui, p, |ui| {
                    ui.label(RichText::new("Memory & Speed Policy").size(15.0).strong());
                    ui.add_space(6.0);
                    for (policy, title, desc) in [
                        (
                            RamPolicy::Hybrid,
                            "Eco-Async (Recommended)",
                            "Unloads after idle cooldown (<30 MB idle); warms Moonshine in background while you speak.",
                        ),
                        (
                            RamPolicy::UltraLowRam,
                            "Immediate Unload",
                            "Frees STT & AI workers immediately after every paste (<30 MB idle).",
                        ),
                        (
                            RamPolicy::AlwaysWarm,
                            "Always Warm",
                            "Keeps STT loaded continuously for zero cold start (uses >100 MB idle with Small).",
                        ),
                    ] {
                        if ui
                            .radio_value(
                                &mut self.settings.ram_policy,
                                policy,
                                format!("{title} — {desc}"),
                            )
                            .changed()
                        {
                            self.save_settings(ctx);
                        }
                    }

                    if self.settings.ram_policy == RamPolicy::Hybrid
                        && ui
                            .add(
                                egui::Slider::new(&mut self.settings.idle_unload_secs, 10..=300)
                                    .text("Idle unload cooldown (sec)"),
                            )
                            .drag_stopped()
                    {
                        self.save_settings(ctx);
                    }

                    divider(ui, p);
                    ui.label(RichText::new("Custom Paths (Optional Override)").size(13.5).strong());
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Speech dir:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.custom_model_input)
                                .hint_text("Auto-detected from models/")
                                .desired_width(320.0),
                        );
                        if secondary_button(ui, "Apply", p).clicked() {
                            let trimmed = self.custom_model_input.trim();
                            self.settings.moonshine_model_dir = if trimmed.is_empty() {
                                None
                            } else {
                                Some(PathBuf::from(trimmed))
                            };
                            self.save_settings(ctx);
                        }
                        if self.settings.moonshine_model_dir.is_some()
                            && subtle_button(ui, "Reset", p, false).clicked()
                        {
                            self.custom_model_input.clear();
                            self.settings.moonshine_model_dir = None;
                            self.save_settings(ctx);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("DLL dir:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.custom_lib_input)
                                .hint_text("Auto-detected from vendor/")
                                .desired_width(320.0),
                        );
                        if secondary_button(ui, "Apply", p).clicked() {
                            let trimmed = self.custom_lib_input.trim();
                            self.settings.moonshine_lib_dir = if trimmed.is_empty() {
                                None
                            } else {
                                Some(PathBuf::from(trimmed))
                            };
                            self.save_settings(ctx);
                        }
                        if self.settings.moonshine_lib_dir.is_some()
                            && subtle_button(ui, "Reset", p, false).clicked()
                        {
                            self.custom_lib_input.clear();
                            self.settings.moonshine_lib_dir = None;
                            self.save_settings(ctx);
                        }
                    });
                });
            }
        }
    }

    fn render_help(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.label(
            RichText::new("Shortcuts & Help")
                .font(editorial_font(24.0))
                .color(p.text_primary),
        );
        ui.add_space(12.0);

        card(ui, p, |ui| {
            ui.label(RichText::new("Controls & Voice Commands").size(15.0).strong());
            ui.add_space(10.0);
            let hk = self.settings.hotkey.display_label();
            let cmd_hk = self.settings.command_hotkey.display_label();
            let controls = [
                (format!("Hold {hk}"), "Push-to-Talk: speak while holding, release to paste"),
                (format!("Tap {hk}"), "Hands-free Toggle: tap once to start, tap again to stop"),
                (format!("Hold/Tap {cmd_hk}"), "Command Mode: transform highlighted text (or generate at cursor)"),
                ("Esc (while listening)".into(), "Cancel dictation cleanly and restore audio"),
                ("\"scratch that\" / \"wait no ...\"".into(), "Resolve spoken self-corrections before pasting"),
                ("\"new line\" / \"bullet point\"".into(), "Insert formatting directly while speaking"),
                ("\"insert <cue>\"".into(), "Expand a saved snippet directly into the active field"),
            ];
            for (k, desc) in controls {
                ui.horizontal(|ui| {
                    keycap_badge(ui, &k, p);
                    ui.label(RichText::new(desc).size(13.0).color(p.text_secondary));
                });
                ui.add_space(4.0);
            }
        });

        ui.add_space(12.0);
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Local Runtime Diagnostics").size(15.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if secondary_button(ui, "Run Setup Guide", p).clicked() {
                        self.onboarding.step = OnboardingStep::Capability;
                        self.onboarding_active = true;
                    }
                    if subtle_button(ui, "Refresh", p, false).clicked() {
                        self.refresh_capability_report();
                    }
                });
            });
            ui.add_space(8.0);
            let model_dir = self.settings.resolve_moonshine_model_dir();
            let dll_dir =
                MoonshineRuntime::resolve_library_dir(self.settings.moonshine_lib_dir.as_deref());
            let rep = &self.capability_report;

            for (label, value, ok, tip) in [
                (
                    "Background service",
                    if self.daemon_connected {
                        let tray_note = if self.status.tray_hidden {
                            " · Tray hidden"
                        } else {
                            ""
                        };
                        format!("Running ({}{tray_note})", self.status.state_label)
                    } else {
                        "Offline".into()
                    },
                    self.daemon_connected,
                    "Handles global hotkeys, audio capture, and the floating bar.",
                ),
                (
                    "Speech DLLs",
                    if rep.speech_dll_load_ok {
                        dll_dir
                            .map(|d| d.display().to_string())
                            .unwrap_or_else(|| "Loaded".into())
                    } else if let Some(err) = &rep.speech_dll_error {
                        format!("Failed to load: {err}")
                    } else {
                        "Missing — run Setup Guide to install".into()
                    },
                    rep.speech_dll_load_ok,
                    "Requires moonshine.dll, onnxruntime.dll, and Windows x64 VC++ runtime.",
                ),
                (
                    "Speech model",
                    if rep.speech_model_ready {
                        model_dir.display().to_string()
                    } else {
                        "Not installed".into()
                    },
                    rep.speech_model_ready,
                    "Moonshine streaming ONNX weights for 100% local dictation.",
                ),
                (
                    "Local AI & Command Mode",
                    if rep.llm_ready {
                        "Ready (LFM2.5 350M + llama.cpp)".into()
                    } else {
                        "Not installed (Rule-Based cleanup active)".into()
                    },
                    rep.llm_ready,
                    "Optional local SLM for AI grammar cleanup and Command Mode rewrites.",
                ),
                (
                    "Microphone",
                    rep.default_mic
                        .clone()
                        .unwrap_or_else(|| "No input device detected".into()),
                    !rep.mic_names.is_empty(),
                    "Audio input device used during dictation.",
                ),
                (
                    "Hotkeys",
                    self.status
                        .hotkey_error
                        .clone()
                        .unwrap_or_else(|| {
                            format!(
                                "{} / {}",
                                self.settings.hotkey.display_label(),
                                self.settings.command_hotkey.display_label()
                            )
                        }),
                    self.status.hotkey_error.is_none(),
                    "Global shortcuts for Dictation and Command Mode.",
                ),
                (
                    "Database",
                    Storage::default_db_path().display().to_string(),
                    true,
                    "Local SQLite WAL database storing history, notes, dictionary, and settings.",
                ),
            ] {
                ui.horizontal(|ui| {
                    paint_status_dot(ui, if ok { p.mint } else { p.danger });
                    ui.label(RichText::new(format!("{label}:")).size(12.5).strong());
                    info_icon(ui, tip, p);
                    ui.label(RichText::new(value).size(12.5).color(p.text_muted));
                });
                ui.add_space(2.0);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn set_preset_hotkey(
        &mut self,
        slot: HotkeySlot,
        vk: u32,
        ctrl: bool,
        shift: bool,
        alt: bool,
        right_alt_only: bool,
        win: bool,
        ctx: &egui::Context,
    ) {
        let current = match slot {
            HotkeySlot::Dictation => &self.settings.hotkey,
            HotkeySlot::Command => &self.settings.command_hotkey,
        };
        let next = HotkeyBinding {
            key_vk: vk,
            ctrl,
            shift,
            alt,
            right_alt_only,
            win,
            ptt_hold_threshold_ms: current.ptt_hold_threshold_ms,
            trigger_mode: current.trigger_mode,
        };
        match slot {
            HotkeySlot::Dictation => self.settings.hotkey = next,
            HotkeySlot::Command => self.settings.command_hotkey = next,
        }
        self.capturing_hotkey = None;
        self.save_settings(ctx);
    }

    fn render_catalog_actions(
        &mut self,
        ui: &mut egui::Ui,
        target: CatalogTarget,
        installed: bool,
        ctx: &egui::Context,
        p: &Palette,
    ) {
        let is_this_installing = self
            .active_install
            .as_ref()
            .is_some_and(|j| j.target == target);
        let any_installing = self.active_install.is_some();

        if is_this_installing {
            if subtle_button(ui, "Cancel", p, true).clicked()
                && let Some(job) = &self.active_install
            {
                job.cancel.store(true, Ordering::Relaxed);
            }
            return;
        }

        if installed {
            if self.confirm_uninstall == Some(target) {
                if subtle_button(ui, "Keep", p, false).clicked() {
                    self.confirm_uninstall = None;
                }
                if subtle_button(ui, "Confirm Remove", p, true).clicked() {
                    self.uninstall_target(target, ctx);
                }
            } else if subtle_button(ui, "Uninstall", p, true).clicked() {
                self.confirm_uninstall = Some(target);
            }
        } else {
            ui.add_enabled_ui(!any_installing, |ui| {
                if secondary_button(ui, "Install", p).clicked() {
                    self.start_install(target);
                }
            });
        }
    }

    fn render_target_progress(&self, ui: &mut egui::Ui, target: CatalogTarget) {
        let Some(job) = &self.active_install else {
            return;
        };
        if job.target != target {
            return;
        }
        let (frac, label) = match &job.progress {
            Some(prog) if prog.total_bytes > 0 => {
                let f = (prog.downloaded_bytes as f32 / prog.total_bytes as f32).clamp(0.0, 1.0);
                let dl_mb = prog.downloaded_bytes as f64 / (1024.0 * 1024.0);
                let tot_mb = prog.total_bytes as f64 / (1024.0 * 1024.0);
                (
                    f,
                    format!(
                        "{} · {dl_mb:.1} / {tot_mb:.1} MB ({:.1} MB/s)",
                        prog.stage, prog.speed_mbps
                    ),
                )
            }
            Some(prog) => (0.25, prog.stage.clone()),
            None => (0.1, "Connecting...".to_string()),
        };
        ui.add_space(4.0);
        ui.add(egui::ProgressBar::new(frac).text(label));
    }

    fn poll_update_state(&mut self) {
        if let Some(rx) = &self.local_update_rx {
            let mut disconnected = false;
            loop {
                match rx.try_recv() {
                    Ok(snap) => self.update_state = snap,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                self.local_update_rx = None;
            }
        }

        let poll_interval = if matches!(
            self.update_state.status,
            UpdateStatus::Checking | UpdateStatus::Downloading
        ) {
            Duration::from_millis(180)
        } else {
            Duration::from_secs(2)
        };

        if self.daemon_connected && self.last_update_poll.elapsed() >= poll_interval {
            if let Some(IpcResponse::UpdateState(snap)) = self.ipc_call(IpcRequest::GetUpdateState) {
                self.update_state = snap;
            }
            self.last_update_poll = Instant::now();
        }
    }

    fn trigger_ui_update_check(&mut self) {
        if self.daemon_connected {
            if let Some(IpcResponse::UpdateState(snap)) = self.ipc_call(IpcRequest::CheckForUpdates) {
                self.update_state = snap;
            }
            return;
        }
        if self.local_update_rx.is_some() {
            return;
        }
        let auto_dl = self.settings.auto_download_updates;
        let (tx, rx) = mpsc::channel();
        self.local_update_rx = Some(rx);
        self.update_state.status = UpdateStatus::Checking;
        self.update_state.error = None;
        let _ = std::thread::Builder::new()
            .name("murmur-ui-update".into())
            .spawn(move || {
                let mut snap = UpdateStateSnapshot {
                    status: UpdateStatus::Checking,
                    ..Default::default()
                };
                match fetch_latest_manifest() {
                    Ok(manifest) => {
                        let cur = SemVer::parse(current_version()).ok();
                        let rem = SemVer::parse(&manifest.version).ok();
                        if matches!((cur, rem), (Some(c), Some(r)) if r > c) {
                            snap.available_version = Some(manifest.version.clone());
                            snap.changelog = Some(manifest.changelog.clone());
                            snap.is_critical = is_manifest_critical_for(&manifest, current_version());
                            snap.total_bytes = manifest.assets.exe.size_bytes;
                            if auto_dl {
                                snap.status = UpdateStatus::Downloading;
                                let _ = tx.send(snap.clone());
                                let cancel = AtomicBool::new(false);
                                match download_update_binary(&manifest, &cancel, |p| {
                                    let mut prog = snap.clone();
                                    prog.downloaded_bytes = p.downloaded_bytes;
                                    prog.total_bytes = p.total_bytes;
                                    prog.percent = p.percent;
                                    prog.speed_mbps = p.speed_mbps;
                                    let _ = tx.send(prog);
                                }) {
                                    Ok(staged) => {
                                        snap.status = UpdateStatus::Downloaded;
                                        snap.staged_path = Some(staged);
                                        snap.staged_sha256 = Some(manifest.assets.exe.sha256.clone());
                                        snap.percent = 100;
                                    }
                                    Err(e) => {
                                        snap.status = UpdateStatus::Error;
                                        snap.error = Some(e);
                                    }
                                }
                            } else {
                                snap.status = UpdateStatus::Available;
                            }
                        } else {
                            snap.status = UpdateStatus::UpToDate;
                        }
                    }
                    Err(e) => {
                        snap.status = UpdateStatus::Error;
                        snap.error = Some(e);
                    }
                }
                let _ = tx.send(snap);
            });
    }

    fn trigger_ui_install_update(&mut self, ctx: &egui::Context) {
        if self.daemon_connected {
            let _ = self.ipc_call(IpcRequest::InstallUpdate { relaunch_ui: true });
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let Ok(target_exe) = std::env::current_exe() else {
            return;
        };
        if let Some(verified) = flow_core::find_ready_staged_update(current_version()) {
            if spawn_apply_update(
                &verified.path,
                &target_exe,
                &verified.version,
                Some(&verified.sha256),
                RelaunchMode::DaemonAndUi,
            )
            .is_ok()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        if let (Some(staged), Some(ver), Some(sha)) = (
            self.update_state.staged_path.as_ref(),
            self.update_state.available_version.as_ref(),
            self.update_state.staged_sha256.as_ref(),
        ) && spawn_apply_update(staged, &target_exe, ver, Some(sha), RelaunchMode::DaemonAndUi)
            .is_ok()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn render_updates_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        card(ui, p, |ui| {
            let sha = option_env!("MURMUR_GIT_SHA").unwrap_or("dev");
            let date = option_env!("MURMUR_BUILD_DATE").unwrap_or("unknown");
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Updates & About").size(15.0).strong());
                    ui.label(
                        RichText::new(format!(
                            "Murmur v{} ({sha} · {date}) · {}",
                            current_version(),
                            detect_install_mode().display_name()
                        ))
                        .size(12.5)
                        .color(p.text_muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match self.update_state.status {
                        UpdateStatus::Downloaded => {
                            if primary_button(ui, "Restart to Update", p).clicked() {
                                self.trigger_ui_install_update(ctx);
                            }
                        }
                        UpdateStatus::Available => {
                            if primary_button(ui, "Download Update", p).clicked() {
                                if self.daemon_connected {
                                    if let Some(IpcResponse::UpdateState(s)) =
                                        self.ipc_call(IpcRequest::DownloadUpdate)
                                    {
                                        self.update_state = s;
                                    }
                                } else {
                                    self.settings.auto_download_updates = true;
                                    self.trigger_ui_update_check();
                                }
                            }
                        }
                        UpdateStatus::Checking | UpdateStatus::Downloading | UpdateStatus::Installing => {
                            ui.add_enabled(false, egui::Button::new("Working..."));
                        }
                        _ => {
                            if secondary_button(ui, "Check for Updates", p).clicked() {
                                self.trigger_ui_update_check();
                            }
                        }
                    }
                });
            });

            ui.add_space(6.0);
            let status_line = match self.update_state.status {
                UpdateStatus::Idle => "Updates download silently when idle and apply on next launch.".to_string(),
                UpdateStatus::Checking => "Checking for updates...".to_string(),
                UpdateStatus::UpToDate => "Murmur is up to date.".to_string(),
                UpdateStatus::Available => format!(
                    "Update v{} is available{}.",
                    self.update_state.available_version.as_deref().unwrap_or(""),
                    if self.update_state.is_critical { " (Important)" } else { "" }
                ),
                UpdateStatus::Downloading => format!(
                    "Downloading v{} · {}% ({:.1} MB/s)",
                    self.update_state.available_version.as_deref().unwrap_or(""),
                    self.update_state.percent,
                    self.update_state.speed_mbps
                ),
                UpdateStatus::Downloaded => {
                    let ver = self.update_state.available_version.as_deref().unwrap_or("");
                    if self.update_state.is_critical {
                        format!(
                            "Important update v{ver} is ready — restart when convenient, or it will apply on next launch."
                        )
                    } else {
                        format!("v{ver} is ready and will apply automatically on next launch.")
                    }
                }
                UpdateStatus::Installing => "Applying update and restarting...".to_string(),
                UpdateStatus::RolledBack => format!(
                    "Automatically rolled back from broken v{} to keep Murmur stable.",
                    self.update_state.rolled_back_from.as_deref().unwrap_or("unknown")
                ),
                UpdateStatus::Error => format!(
                    "Update check error: {}",
                    self.update_state.error.as_deref().unwrap_or("unknown error")
                ),
            };
            let status_col = match self.update_state.status {
                UpdateStatus::Available | UpdateStatus::Downloaded
                    if self.update_state.is_critical =>
                {
                    p.accent
                }
                UpdateStatus::Downloaded | UpdateStatus::UpToDate => p.mint,
                UpdateStatus::Error | UpdateStatus::RolledBack => p.danger,
                _ => p.text_secondary,
            };
            ui.label(RichText::new(status_line).size(12.5).color(status_col));

            if self.update_state.status == UpdateStatus::Downloading {
                ui.add_space(4.0);
                let frac = (self.update_state.percent as f32 / 100.0).clamp(0.05, 1.0);
                ui.add(egui::ProgressBar::new(frac));
            }

            if let Some(notes) = &self.update_state.changelog
                && !notes.trim().is_empty()
                && matches!(
                    self.update_state.status,
                    UpdateStatus::Available | UpdateStatus::Downloading | UpdateStatus::Downloaded
                )
            {
                ui.add_space(6.0);
                ui.label(RichText::new(notes.trim()).size(12.0).color(p.text_muted));
            }

            divider(ui, p);
            let mut auto_enabled = self.settings.auto_check_updates && self.settings.auto_download_updates;
            setting_row(
                ui,
                "Automatic updates",
                "Silently checks and stages updates when idle, applying on next launch",
                p,
                |ui| {
                    if toggle_switch(ui, &mut auto_enabled, p).changed() {
                        self.settings.auto_check_updates = auto_enabled;
                        self.settings.auto_download_updates = auto_enabled;
                        self.save_settings(ctx);
                    }
                },
            );
        });
    }
}

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use audio_capture::vad::VadSegmenter;
use audio_capture::{CaptureSession, InputDeviceInfo, list_input_devices};
use eframe::egui;
use egui::{Color32, RichText};
use flow_core::pipe_win::send_ipc_request;
use flow_core::{
    AppRule, AppSettings, BarDockEdge, BarVisibility, DaemonStatus, DictationMode, DictionaryEntry,
    HistoryEntry, HistoryStats, IpcRequest, IpcResponse, NoteEntry, RamPolicy, SnippetEntry,
    Storage, TonePreset, UiTheme, is_valid_model_dir,
};
use moonshine_ffi::MoonshineRuntime;
use os_bridge::{HotkeyBinding, HotkeyRecorder, HotkeyTriggerMode, PasteShortcut, RecordOutcome};

use crate::ui::theme::{
    NavIcon, Palette, apply_theme, banner_card, card, configure_fonts, divider, editorial_font,
    keycap_badge, paint_brand_mark, paint_nav_icon, paint_status_dot, palette, pill_badge,
    primary_button, resolve_is_dark, secondary_button, segmented_tabs, setting_row, subtle_button,
    toggle_switch,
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

pub struct MurmurHub {
    tab: NavTab,
    settings_section: SettingsSection,
    daemon_connected: bool,
    status: DaemonStatus,
    local_stats: HistoryStats,
    settings: AppSettings,
    history: Vec<HistoryEntry>,
    notes: Vec<NoteEntry>,
    dictionary: Vec<DictionaryEntry>,
    snippets: Vec<SnippetEntry>,
    app_rules: Vec<AppRule>,
    devices: Vec<InputDeviceInfo>,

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

    capturing_hotkey: bool,
    hotkey_recorder: HotkeyRecorder,
    mic_test_session: Option<CaptureSession>,
    mic_test_error: Option<String>,
    mic_test_level: f32,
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
            capturing_hotkey: false,
            hotkey_recorder: HotkeyRecorder::default(),
            mic_test_session: None,
            mic_test_error: None,
            mic_test_level: 0.0,
            last_refresh: Instant::now() - Duration::from_secs(10),
            last_resolved_dark: false,
            toast: None,
            local_storage,
        };
        configure_fonts(&cc.egui_ctx);
        app.refresh_all();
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

    fn save_settings(&mut self, ctx: &egui::Context) {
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

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_secs(2)));
    }

    fn start_daemon_process(&mut self) {
        if let Ok(exe) = std::env::current_exe()
            && Command::new(exe).spawn().is_ok()
        {
            self.set_toast("Starting background service...");
            self.last_refresh = Instant::now() - Duration::from_secs(2);
        }
    }
}

impl eframe::App for MurmurHub {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.last_refresh.elapsed() >= Duration::from_secs(2) {
            let now_dark = resolve_is_dark(self.settings.theme);
            if now_dark != self.last_resolved_dark {
                self.last_resolved_dark = now_dark;
                apply_theme(ctx, self.settings.theme);
            }
            if let Some(IpcResponse::Status(s)) = self.ipc_call(IpcRequest::GetStatus) {
                let dictations_changed = s.total_dictations != self.status.total_dictations;
                self.status = s;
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

        if self.capturing_hotkey {
            match self.hotkey_recorder.poll(&self.settings.hotkey) {
                RecordOutcome::Cancelled => {
                    self.capturing_hotkey = false;
                }
                RecordOutcome::Captured(new_binding) => {
                    self.settings.hotkey = new_binding;
                    self.capturing_hotkey = false;
                    self.save_settings(ctx);
                }
                RecordOutcome::Pending => {}
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if let Some(sess) = self.mic_test_session.as_mut() {
            let mut buf = Vec::with_capacity(1024);
            sess.drain_into(&mut buf);
            if !buf.is_empty() {
                let rms = VadSegmenter::compute_rms(&buf);
                self.mic_test_level = (self.mic_test_level * 0.6) + (rms * 4.5).min(1.0) * 0.4;
            }
            ctx.request_repaint_after(Duration::from_millis(33));
        } else {
            ctx.request_repaint_after(Duration::from_secs(1));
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
                        let (dot_col, status_text) = if !self.daemon_connected {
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
                            if !self.daemon_connected {
                                if subtle_button(ui, "Start", &p, false).clicked() {
                                    self.start_daemon_process();
                                }
                            } else {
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

        if !self.daemon_connected {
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
                (SettingsSection::EngineRam, "Engine & Memory"),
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
                        let lbl = if self.capturing_hotkey {
                            "Press shortcut (Esc cancels)..."
                        } else {
                            "Record shortcut"
                        };
                        if primary_button(ui, lbl, p).clicked() {
                            self.capturing_hotkey = !self.capturing_hotkey;
                            if self.capturing_hotkey {
                                self.hotkey_recorder.reset();
                            }
                        }
                        if secondary_button(ui, "Right Alt", p).clicked() {
                            self.set_preset_hotkey(0xA5, false, false, false, false, ctx);
                        }
                        if secondary_button(ui, "Left Alt", p).clicked() {
                            self.set_preset_hotkey(0xA4, false, false, false, false, ctx);
                        }
                        if secondary_button(ui, "Ctrl + Win", p).clicked() {
                            self.set_preset_hotkey(0x5B, true, false, false, false, ctx);
                        }
                        if secondary_button(ui, "Caps Lock", p).clicked() {
                            self.set_preset_hotkey(0x14, false, false, false, false, ctx);
                        }
                        if secondary_button(ui, "F9", p).clicked() {
                            self.set_preset_hotkey(0x78, false, false, false, false, ctx);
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
                    setting_row(
                        ui,
                        "Launch at Windows sign-in",
                        "Starts the background service silently in the system tray",
                        p,
                        |ui| {
                            if toggle_switch(ui, &mut self.settings.launch_at_startup, p).changed() {
                                self.save_settings(ctx);
                            }
                        },
                    );
                });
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
                        "You can also drag the bar to snap it to any edge",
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

                    if let Some(secs) = self.status.bar_snoozed_secs {
                        divider(ui, p);
                        setting_row(
                            ui,
                            "Docked bar snoozed",
                            &format!("Hidden for another {} min", (secs / 60).max(1)),
                            p,
                            |ui| {
                                if secondary_button(ui, "Resume now", p).clicked() {
                                    let _ = self.ipc_call(IpcRequest::ClearBarSnooze);
                                    self.status.bar_snoozed_secs = None;
                                }
                            },
                        );
                    }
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
                card(ui, p, |ui| {
                    ui.label(RichText::new("Installed Speech Models (English)").size(15.0).strong());
                    ui.label(
                        RichText::new("Detected locally on disk — zero cloud uploads.")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                    ui.add_space(8.0);

                    for info in self.settings.scan_installed_models() {
                        let is_selected = self.settings.moonshine_arch == info.arch;
                        ui.horizontal(|ui| {
                            if ui
                                .radio(is_selected, info.arch.display_name())
                                .clicked()
                                && info.available
                            {
                                self.settings.moonshine_arch = info.arch;
                                self.save_settings(ctx);
                            }
                            if info.available {
                                pill_badge(
                                    ui,
                                    &format!("Installed · {:.0} MB", info.size_mb),
                                    p.mint_soft,
                                    p.mint,
                                );
                            } else {
                                pill_badge(ui, "Not downloaded", p.danger_soft, p.danger);
                            }
                        });
                    }

                    divider(ui, p);
                    ui.label(RichText::new("Custom Paths (Optional)").size(13.5).strong());
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Model dir:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.custom_model_input)
                                .hint_text("Auto-detected from models/")
                                .desired_width(340.0),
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
                                .desired_width(340.0),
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

                ui.add_space(12.0);
                card(ui, p, |ui| {
                    ui.label(RichText::new("Memory Policy").size(15.0).strong());
                    ui.add_space(6.0);
                    for (policy, title, desc) in [
                        (
                            RamPolicy::Hybrid,
                            "Hybrid (Recommended)",
                            "Keeps worker warm for instant start; unloads after idle timeout.",
                        ),
                        (
                            RamPolicy::UltraLowRam,
                            "Ultra-Low RAM",
                            "Unloads worker immediately after every paste (~14 MB idle).",
                        ),
                        (
                            RamPolicy::AlwaysWarm,
                            "Always Warm",
                            "Keeps worker loaded continuously with zero idle unload.",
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
                                egui::Slider::new(&mut self.settings.idle_unload_secs, 30..=1800)
                                    .text("Idle unload (sec)"),
                            )
                            .drag_stopped()
                    {
                        self.save_settings(ctx);
                    }

                    divider(ui, p);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Live footprint: Daemon {:.1} MB · Worker {:.1} MB ({})",
                                self.status.daemon_rss_mb,
                                self.status.worker_rss_mb,
                                if self.status.worker_running {
                                    "warm"
                                } else {
                                    "unloaded"
                                }
                            ))
                            .size(12.5)
                            .color(p.text_muted),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if self.status.worker_running {
                                if secondary_button(ui, "Unload worker", p).clicked() {
                                    let _ = self.ipc_call(IpcRequest::UnloadWorker);
                                }
                            } else if secondary_button(ui, "Warm up worker", p).clicked() {
                                let _ = self.ipc_call(IpcRequest::WarmWorker);
                            }
                        });
                    });
                });
            }
        }
    }

    fn render_help(&self, ui: &mut egui::Ui, p: &Palette) {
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
            let controls = [
                (format!("Hold {hk}"), "Push-to-Talk: speak while holding, release to paste"),
                (format!("Tap {hk}"), "Hands-free Toggle: tap once to start, tap again to stop"),
                ("Esc (while listening)".into(), "Cancel dictation cleanly and restore audio"),
                ("Click × or ✓ on Bar".into(), "Cancel or confirm active dictation directly"),
                ("Drag Floating Bar".into(), "Drag to Bottom, Top, Left, or Right screen edge"),
                ("Right-click Bar".into(), "Snooze for 1 hour, switch dock mode, pause, or quit"),
                ("\"scratch that\" / \"wait no ...\"".into(), "Resolve spoken self-corrections before pasting"),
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
            ui.label(RichText::new("Local Runtime Diagnostics").size(15.0).strong());
            ui.add_space(8.0);
            let model_dir = self.settings.resolve_moonshine_model_dir();
            let model_ok = is_valid_model_dir(&model_dir);
            let dll_dir =
                MoonshineRuntime::resolve_library_dir(self.settings.moonshine_lib_dir.as_deref());

            for (label, value, ok) in [
                (
                    "Database",
                    Storage::default_db_path().display().to_string(),
                    true,
                ),
                (
                    "Active model",
                    model_dir.display().to_string(),
                    model_ok,
                ),
                (
                    "Inference DLLs",
                    dll_dir
                        .map(|d| d.display().to_string())
                        .unwrap_or_else(|| "Not found (run scripts/fetch-models.ps1)".into()),
                    dll_dir_present(&self.settings),
                ),
            ] {
                ui.horizontal(|ui| {
                    paint_status_dot(ui, if ok { p.mint } else { p.danger });
                    ui.label(RichText::new(format!("{label}:")).size(12.5).strong());
                    ui.label(RichText::new(value).size(12.5).color(p.text_muted));
                });
                ui.add_space(2.0);
            }
        });
    }

    fn set_preset_hotkey(
        &mut self,
        vk: u32,
        ctrl: bool,
        shift: bool,
        alt: bool,
        win: bool,
        ctx: &egui::Context,
    ) {
        self.settings.hotkey = HotkeyBinding {
            key_vk: vk,
            ctrl,
            shift,
            alt,
            win,
            ptt_hold_threshold_ms: self.settings.hotkey.ptt_hold_threshold_ms,
            trigger_mode: self.settings.hotkey.trigger_mode,
        };
        self.capturing_hotkey = false;
        self.save_settings(ctx);
    }
}

fn dll_dir_present(settings: &AppSettings) -> bool {
    MoonshineRuntime::resolve_library_dir(settings.moonshine_lib_dir.as_deref()).is_some()
}

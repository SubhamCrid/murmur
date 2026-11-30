use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use audio_capture::{CaptureSession, list_input_devices};
use eframe::egui;
use egui::RichText;
use flow_core::{
    DownloadProgress, LlmModelId, RefinerMode, SetupPreset, install_preset_blocking, is_llm_ready,
    resolve_speech_model_dir, speech_est_active_ram_mb, speech_est_disk_mb,
    speech_fits_300mb_budget,
};
use moonshine_ffi::MoonshineArch;
use os_bridge::HotkeyTriggerMode;

use crate::ui::app::{HotkeySlot, MurmurHub};
use crate::ui::theme::{
    Palette, card, divider, editorial_font, info_icon, keycap_badge, paint_brand_mark,
    paint_status_dot, palette, pill_badge, primary_button, secondary_button, segmented_tabs,
    subtle_button, toggle_switch,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    Capability,
    MicAndShortcuts,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetChoice {
    Full,
    SpeechOnly,
    UltraLight,
    Custom,
}

pub enum PresetJobEvent {
    Progress {
        step: usize,
        total: usize,
        prog: DownloadProgress,
    },
    Done(Result<(), String>),
}

pub struct OnboardingState {
    pub step: OnboardingStep,
    pub preset_choice: PresetChoice,
    pub custom_arch: MoonshineArch,
    pub custom_include_ai: bool,
    pub show_custom: bool,
    pub launch_at_startup: bool,
    pub practice_text: String,
    pub install_cancel: Option<Arc<AtomicBool>>,
    pub install_rx: Option<mpsc::Receiver<PresetJobEvent>>,
    pub install_progress: Option<(usize, usize, DownloadProgress)>,
    pub install_error: Option<String>,
}

impl Default for OnboardingState {
    fn default() -> Self {
        Self {
            step: OnboardingStep::Capability,
            preset_choice: PresetChoice::Full,
            custom_arch: MoonshineArch::SmallStreaming,
            custom_include_ai: true,
            show_custom: false,
            launch_at_startup: true,
            practice_text: String::new(),
            install_cancel: None,
            install_rx: None,
            install_progress: None,
            install_error: None,
        }
    }
}

impl OnboardingState {
    pub fn selected_preset(&self) -> SetupPreset {
        match self.preset_choice {
            PresetChoice::Full => SetupPreset::FullCapability,
            PresetChoice::SpeechOnly => SetupPreset::SpeechOnly,
            PresetChoice::UltraLight => SetupPreset::UltraLight,
            PresetChoice::Custom => SetupPreset::Custom {
                speech: self.custom_arch,
                include_ai: self.custom_include_ai,
            },
        }
    }

    pub fn is_installing(&self) -> bool {
        self.install_rx.is_some()
    }
}

impl MurmurHub {
    pub fn poll_onboarding_install(&mut self, ctx: &egui::Context) {
        let mut finished: Option<Result<(), String>> = None;
        if let Some(rx) = &self.onboarding.install_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    PresetJobEvent::Progress { step, total, prog } => {
                        self.onboarding.install_progress = Some((step, total, prog));
                    }
                    PresetJobEvent::Done(res) => finished = Some(res),
                }
            }
        }
        if let Some(res) = finished {
            self.onboarding.install_rx = None;
            self.onboarding.install_cancel = None;
            match res {
                Ok(()) => {
                    let preset = self.onboarding.selected_preset();
                    preset.apply_to_settings(&mut self.settings);
                    self.save_settings(ctx);
                    self.refresh_capability_report();
                    self.onboarding.install_error = None;
                    self.onboarding.install_progress = None;
                    self.onboarding.step = OnboardingStep::MicAndShortcuts;
                }
                Err(err) => {
                    self.onboarding.install_error = Some(err);
                }
            }
        }
    }

    pub fn start_onboarding_preset_install(&mut self, preset: SetupPreset) {
        if self.onboarding.is_installing() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        self.onboarding.install_cancel = Some(cancel);
        self.onboarding.install_rx = Some(rx);
        self.onboarding.install_progress = None;
        self.onboarding.install_error = None;

        std::thread::Builder::new()
            .name("murmur-onboarding-install".into())
            .spawn(move || {
                let res = install_preset_blocking(preset, &cancel_bg, |step, total, prog| {
                    let _ = tx.send(PresetJobEvent::Progress { step, total, prog });
                });
                let _ = tx.send(PresetJobEvent::Done(res));
            })
            .ok();
    }

    pub fn render_onboarding(&mut self, ctx: &egui::Context) {
        let p = palette(self.settings.theme);

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(p.bg_canvas).inner_margin(egui::Margin::same(32.0)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.set_max_width(580.0);
                        ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                            self.render_onboarding_header(ui, &p);
                            ui.add_space(18.0);
                            match self.onboarding.step {
                                OnboardingStep::Capability => {
                                    self.render_onboarding_step_capability(ui, ctx, &p);
                                }
                                OnboardingStep::MicAndShortcuts => {
                                    self.render_onboarding_step_mic_shortcuts(ui, ctx, &p);
                                }
                                OnboardingStep::Ready => {
                                    self.render_onboarding_step_ready(ui, ctx, &p);
                                }
                            }
                        });
                    });
                });
            });
    }

    fn render_onboarding_header(&self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal(|ui| {
            paint_brand_mark(ui, p.accent, p.text_primary);
            ui.label(
                RichText::new("Murmur Setup")
                    .font(editorial_font(22.0))
                    .color(p.text_primary),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (step, label) in [
                    (OnboardingStep::Ready, "3 · Ready"),
                    (OnboardingStep::MicAndShortcuts, "2 · Mic & Keys"),
                    (OnboardingStep::Capability, "1 · Models"),
                ] {
                    let active = self.onboarding.step == step;
                    pill_badge(
                        ui,
                        label,
                        if active { p.accent_soft } else { p.bg_subtle },
                        if active { p.accent } else { p.text_muted },
                    );
                }
            });
        });
    }

    fn render_onboarding_step_capability(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &Palette,
    ) {
        ui.label(
            RichText::new("Choose your offline voice capability")
                .size(16.0)
                .strong()
                .color(p.text_primary),
        );
        ui.label(
            RichText::new("Everything runs locally on your PC—nothing is ever sent to the cloud.")
                .size(12.5)
                .color(p.text_muted),
        );
        ui.add_space(12.0);

        let installing = self.onboarding.is_installing();

        ui.add_enabled_ui(!installing, |ui| {
            self.preset_option_card(
                ui,
                p,
                PresetChoice::Full,
                "Full Capability",
                Some("Recommended"),
                "Moonshine Small + Local AI (~370 MB) · Best accuracy, grammar polish & AI Command Mode",
                "Downloads Moonshine Small (~136 MB) plus Liquid LFM2.5 350M & llama.cpp (~233 MB). Workers auto-swap sequentially so active RAM stays under 300 MB.",
            );
            ui.add_space(8.0);
            self.preset_option_card(
                ui,
                p,
                PresetChoice::SpeechOnly,
                "Speech Only",
                None,
                "Moonshine Small (~136 MB) · High-accuracy dictation with instant rule-based cleanup",
                "Uses <1 ms deterministic Rust cleanup (fillers, spoken formatting, dictionary, snippets) with zero AI RAM.",
            );
            ui.add_space(8.0);
            self.preset_option_card(
                ui,
                p,
                PresetChoice::UltraLight,
                "Ultra-Light",
                None,
                "Moonshine Tiny (~43 MB) · Fastest startup & ~100 MB RAM for older laptops",
                "Ideal if you want minimal disk and memory footprint.",
            );
        });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let lbl = if self.onboarding.show_custom {
                "Hide custom options"
            } else {
                "Customize models..."
            };
            if !installing && subtle_button(ui, lbl, p, false).clicked() {
                self.onboarding.show_custom = !self.onboarding.show_custom;
                if self.onboarding.show_custom {
                    self.onboarding.preset_choice = PresetChoice::Custom;
                }
            }
            info_icon(
                ui,
                "Lets you pick Tiny, Small, or Medium speech models and toggle Local AI individually.",
                p,
            );
        });

        if self.onboarding.show_custom {
            ui.add_space(8.0);
            card(ui, p, |ui| {
                ui.add_enabled_ui(!installing, |ui| {
                    ui.label(RichText::new("Speech Model").size(13.0).strong());
                    for &arch in MoonshineArch::all() {
                        ui.horizontal(|ui| {
                            if ui
                                .radio(
                                    self.onboarding.preset_choice == PresetChoice::Custom
                                        && self.onboarding.custom_arch == arch,
                                    format!(
                                        "{} (~{:.0} MB disk · ~{} MB RAM)",
                                        arch.display_name(),
                                        speech_est_disk_mb(arch),
                                        speech_est_active_ram_mb(arch)
                                    ),
                                )
                                .clicked()
                            {
                                self.onboarding.preset_choice = PresetChoice::Custom;
                                self.onboarding.custom_arch = arch;
                            }
                            if !speech_fits_300mb_budget(arch) {
                                info_icon(
                                    ui,
                                    "Medium Streaming uses ~360 MB RAM while dictating, exceeding the 300 MB budget.",
                                    p,
                                );
                            }
                        });
                    }
                    divider(ui, p);
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(
                                &mut self.onboarding.custom_include_ai,
                                "Include Local AI Refiner & Command Mode (~233 MB)",
                            )
                            .changed()
                        {
                            self.onboarding.preset_choice = PresetChoice::Custom;
                        }
                        info_icon(
                            ui,
                            "Installs LFM2.5 350M + llama.cpp CPU engine for AI self-corrections and text rewriting.",
                            p,
                        );
                    });
                });
            });
        }

        if let Some((step, total, prog)) = &self.onboarding.install_progress {
            ui.add_space(12.0);
            card(ui, p, |ui| {
                let frac = if prog.total_bytes > 0 {
                    (prog.downloaded_bytes as f32 / prog.total_bytes as f32).clamp(0.03, 1.0)
                } else {
                    0.15
                };
                let dl_mb = prog.downloaded_bytes as f64 / (1024.0 * 1024.0);
                let tot_mb = prog.total_bytes as f64 / (1024.0 * 1024.0);
                let label = if prog.total_bytes > 0 {
                    format!(
                        "[{step}/{total}] {} · {dl_mb:.1} / {tot_mb:.1} MB ({:.1} MB/s)",
                        prog.stage, prog.speed_mbps
                    )
                } else {
                    format!("[{step}/{total}] {}", prog.stage)
                };
                ui.add(egui::ProgressBar::new(frac).text(label));
            });
        } else if installing {
            ui.add_space(12.0);
            ui.add(egui::ProgressBar::new(0.08).text("Preparing download & verifying disk space..."));
        }

        if let Some(err) = &self.onboarding.install_error {
            ui.add_space(10.0);
            card(ui, p, |ui| {
                ui.label(
                    RichText::new(format!("Download paused: {err}"))
                        .size(12.5)
                        .color(p.danger),
                );
                ui.label(
                    RichText::new("Partial files are kept—clicking Retry resumes where it stopped.")
                        .size(11.5)
                        .color(p.text_muted),
                );
            });
        }

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if installing {
                if subtle_button(ui, "Cancel", p, true).clicked()
                    && let Some(c) = &self.onboarding.install_cancel
                {
                    c.store(true, Ordering::Relaxed);
                }
            } else if subtle_button(ui, "Skip for now", p, false).clicked() {
                self.onboarding.step = OnboardingStep::MicAndShortcuts;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let preset = self.onboarding.selected_preset();
                let speech_done = preset
                    .speech_arch()
                    .is_some_and(|a| resolve_speech_model_dir(a).is_some())
                    && self.capability_report.speech_dll_load_ok;
                let ai_done = !preset.includes_ai() || is_llm_ready(LlmModelId::Lfm25_350M);

                if !installing && speech_done && ai_done {
                    if primary_button(ui, "Continue", p).clicked() {
                        preset.apply_to_settings(&mut self.settings);
                        self.save_settings(ctx);
                        self.onboarding.step = OnboardingStep::MicAndShortcuts;
                    }
                } else if !installing {
                    let btn_label = if self.onboarding.install_error.is_some() {
                        "Retry Download"
                    } else {
                        "Install & Continue"
                    };
                    if primary_button(ui, btn_label, p).clicked() {
                        self.start_onboarding_preset_install(preset);
                    }
                }
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn preset_option_card(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        choice: PresetChoice,
        title: &str,
        badge: Option<&str>,
        subtitle: &str,
        tooltip: &str,
    ) {
        let selected = self.onboarding.preset_choice == choice;
        let frame = egui::Frame::none()
            .fill(p.bg_card)
            .stroke(egui::Stroke::new(
                if selected { 1.5_f32 } else { 1.0_f32 },
                if selected { p.accent } else { p.border },
            ))
            .rounding(egui::Rounding::same(10.0))
            .inner_margin(egui::Margin::same(14.0));

        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.radio(selected, RichText::new(title).size(14.0).strong()).clicked() {
                    self.onboarding.preset_choice = choice;
                }
                if let Some(b) = badge {
                    pill_badge(ui, b, p.accent_soft, p.accent);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    info_icon(ui, tooltip, p);
                });
            });
            ui.label(
                RichText::new(format!("   {subtitle}"))
                    .size(12.0)
                    .color(p.text_muted),
            );
        });
    }

    fn render_onboarding_step_mic_shortcuts(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &Palette,
    ) {
        ui.label(
            RichText::new("Check your microphone & shortcuts")
                .size(16.0)
                .strong()
                .color(p.text_primary),
        );
        ui.label(
            RichText::new("Verify input audio and customize your hotkeys before starting.")
                .size(12.5)
                .color(p.text_muted),
        );
        ui.add_space(12.0);

        // 1. Microphone card
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Microphone").size(14.0).strong());
                info_icon(
                    ui,
                    "Select which microphone Murmur listens to. Audio stays in RAM and is discarded right after transcription.",
                    p,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.mic_test_session.is_some() {
                        if secondary_button(ui, "Stop Test", p).clicked() {
                            self.mic_test_session = None;
                            self.mic_test_level = 0.0;
                        }
                    } else if secondary_button(ui, "Test Mic", p).clicked() {
                        self.devices = list_input_devices();
                        match CaptureSession::start(self.settings.selected_mic.as_deref()) {
                            Ok(sess) => {
                                self.mic_test_session = Some(sess);
                                self.mic_test_error = None;
                            }
                            Err(e) => self.mic_test_error = Some(e.to_string()),
                        }
                    }
                });
            });
            ui.add_space(6.0);
            let current_label = self
                .settings
                .selected_mic
                .clone()
                .unwrap_or_else(|| "System Default Microphone".to_string());
            egui::ComboBox::from_id_salt("onboarding_mic")
                .selected_text(current_label)
                .width(ui.available_width().min(420.0))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.settings.selected_mic.is_none(), "System Default")
                        .clicked()
                    {
                        self.settings.selected_mic = None;
                        self.save_settings(ctx);
                    }
                    for dev in self.devices.clone() {
                        let lbl = if dev.is_default {
                            format!("{} (Default)", dev.name)
                        } else {
                            dev.name.clone()
                        };
                        if ui
                            .selectable_label(
                                self.settings.selected_mic.as_deref() == Some(dev.name.as_str()),
                                lbl,
                            )
                            .clicked()
                        {
                            self.settings.selected_mic = Some(dev.name);
                            self.save_settings(ctx);
                        }
                    }
                });

            if self.mic_test_session.is_some() {
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(self.mic_test_level).text("Speak to test input level"));
            } else if let Some(err) = &self.mic_test_error {
                ui.add_space(4.0);
                ui.label(RichText::new(err).size(12.0).color(p.danger));
            } else if self.devices.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new("No microphone found—connect a mic in Windows Sound Settings.")
                        .size(12.0)
                        .color(p.danger),
                );
            }
        });

        ui.add_space(10.0);

        // 2. Shortcuts card
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Shortcuts").size(14.0).strong());
                info_icon(
                    ui,
                    "Hybrid mode lets you hold for quick phrases or tap once to talk hands-free.",
                    p,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut mode = self.settings.hotkey.trigger_mode;
                    if segmented_tabs(
                        ui,
                        &mut mode,
                        &[
                            (HotkeyTriggerMode::Hybrid, "Hybrid"),
                            (HotkeyTriggerMode::PushToTalk, "Hold"),
                            (HotkeyTriggerMode::ToggleToTalk, "Tap"),
                        ],
                        p,
                    ) {
                        self.settings.hotkey.trigger_mode = mode;
                        self.save_settings(ctx);
                    }
                });
            });
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Dictation").size(13.0).color(p.text_secondary));
                info_icon(ui, "Press or hold anywhere to dictate into the active app.", p);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let capturing = self.capturing_hotkey == Some(HotkeySlot::Dictation);
                    let lbl = if capturing { "Press key (Esc cancels)..." } else { "Change" };
                    if subtle_button(ui, lbl, p, capturing).clicked() {
                        self.capturing_hotkey = if capturing {
                            None
                        } else {
                            self.hotkey_recorder.reset();
                            Some(HotkeySlot::Dictation)
                        };
                    }
                    keycap_badge(ui, &self.settings.hotkey.display_label(), p);
                });
            });

            divider(ui, p);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Command Mode").size(13.0).color(p.text_secondary));
                info_icon(
                    ui,
                    "Highlight text and press this shortcut to rewrite it by voice, or use with nothing selected to write from a prompt.",
                    p,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let capturing = self.capturing_hotkey == Some(HotkeySlot::Command);
                    let lbl = if capturing { "Press key (Esc cancels)..." } else { "Change" };
                    if subtle_button(ui, lbl, p, capturing).clicked() {
                        self.capturing_hotkey = if capturing {
                            None
                        } else {
                            self.hotkey_recorder.reset();
                            Some(HotkeySlot::Command)
                        };
                    }
                    keycap_badge(ui, &self.settings.command_hotkey.display_label(), p);
                });
            });
        });

        ui.add_space(10.0);

        // 3. Try It Live practice box
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Try it right here").size(13.5).strong());
                info_icon(
                    ui,
                    "Click inside the box, hold or tap your Dictation shortcut, and speak. Try saying: \"Hello world, new line bullet point first item\".",
                    p,
                );
                if !self.daemon_connected {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if subtle_button(ui, "Start Service", p, false).clicked() {
                            self.start_daemon_process();
                        }
                    });
                }
            });
            ui.add_space(6.0);
            ui.add(
                egui::TextEdit::multiline(&mut self.onboarding.practice_text)
                    .hint_text(format!(
                        "Click here and press {} to test live dictation...",
                        self.settings.hotkey.display_label()
                    ))
                    .desired_rows(3)
                    .desired_width(ui.available_width()),
            );
        });

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if secondary_button(ui, "Back", p).clicked() {
                self.mic_test_session = None;
                self.onboarding.step = OnboardingStep::Capability;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_button(ui, "Next", p).clicked() {
                    self.mic_test_session = None;
                    self.onboarding.step = OnboardingStep::Ready;
                }
            });
        });
    }

    fn render_onboarding_step_ready(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        p: &Palette,
    ) {
        ui.label(
            RichText::new("You're all set")
                .size(16.0)
                .strong()
                .color(p.text_primary),
        );
        ui.label(
            RichText::new("Three quick tips to get the most out of Murmur:")
                .size(12.5)
                .color(p.text_muted),
        );
        ui.add_space(12.0);

        card(ui, p, |ui| {
            let hk = self.settings.hotkey.display_label();
            let cmd = self.settings.command_hotkey.display_label();
            for (k, desc) in [
                (hk, "Hold to talk or tap once for hands-free dictation (Esc cancels)"),
                (cmd, "Select text to rewrite it, or speak at an empty cursor to generate"),
                ("\"scratch that\" · \"new line\"".into(), "Self-correct or add formatting mid-sentence"),
            ] {
                ui.horizontal(|ui| {
                    keycap_badge(ui, &k, p);
                    ui.label(RichText::new(desc).size(12.5).color(p.text_secondary));
                });
                ui.add_space(4.0);
            }
        });

        ui.add_space(10.0);
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                paint_status_dot(
                    ui,
                    if self.capability_report.speech_model_ready {
                        p.mint
                    } else {
                        p.danger
                    },
                );
                let cap_summary = if self.capability_report.llm_ready && self.capability_report.speech_model_ready {
                    "Full Capability ready (Speech + Local AI)"
                } else if self.capability_report.speech_model_ready {
                    "Speech ready (Rule-Based cleanup)"
                } else {
                    "Speech models skipped — you can install them anytime from Home"
                };
                ui.label(RichText::new(cap_summary).size(12.5).color(p.text_primary));
            });

            divider(ui, p);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Launch at Windows sign-in").size(13.5).strong());
                info_icon(
                    ui,
                    "Runs quietly in your system tray (~25 MB RAM idle) so your hotkey works immediately after signing in.",
                    p,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    toggle_switch(ui, &mut self.onboarding.launch_at_startup, p);
                });
            });
        });

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if secondary_button(ui, "Back", p).clicked() {
                self.onboarding.step = OnboardingStep::MicAndShortcuts;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_button(ui, "Start Using Murmur", p).clicked() {
                    self.settings.launch_at_startup = self.onboarding.launch_at_startup;
                    self.settings.onboarding_completed = true;
                    if self.capability_report.llm_ready
                        && self.settings.refiner_mode == RefinerMode::RuleBased
                    {
                        self.settings.llm_model = Some(LlmModelId::Lfm25_350M);
                        self.settings.refiner_mode = RefinerMode::SmartAuto;
                    }
                    self.save_settings(ctx);
                    self.onboarding_active = false;
                    self.refresh_capability_report();
                    if !self.daemon_connected {
                        self.start_daemon_process();
                    }
                }
            });
        });
    }
}

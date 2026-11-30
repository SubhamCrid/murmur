#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use eframe::egui;
use egui::{Color32, RichText};
use flow_core::pipe_win::send_ipc_request;
use flow_core::updater::{
    acquire_update_mutex, atomic_swap_binary, wait_for_target_processes_exit,
};
use flow_core::{IpcRequest, Storage, current_version, installed_dir};

#[cfg(has_embedded_payload)]
const PAYLOAD_EXE: &[u8] = include_bytes!(env!("MURMUR_EMBED_EXE_PATH"));
#[cfg(not(has_embedded_payload))]
const PAYLOAD_EXE: &[u8] = &[];

const README_TEXT: &str = include_str!("../../../README.md");
const LICENSE_TEXT: &str = include_str!("../../../LICENSE");

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let silent = args.iter().any(|a| a == "--silent" || a == "/S");
    let no_launch = args.iter().any(|a| a == "--no-launch");
    let no_startup = args.iter().any(|a| a == "--no-startup");
    let desktop_shortcut = args.iter().any(|a| a == "--desktop-shortcut");
    let silent_preset = arg_value(&args, "--preset").unwrap_or_else(|| "full".to_string());

    if silent {
        if let Err(e) = perform_install(
            desktop_shortcut,
            !no_startup,
            !no_launch,
            Some(&silent_preset),
            |_| {},
        ) {
            eprintln!("Murmur Setup failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("Murmur Setup v{}", current_version()))
            .with_inner_size([440.0, 310.0])
            .with_resizable(false),
        ..Default::default()
    };

    let _ = eframe::run_native(
        "Murmur Setup",
        options,
        Box::new(|_cc| Ok(Box::new(SetupApp::new()))),
    );
}

#[derive(Clone)]
enum InstallMessage {
    Progress(String),
    Done(Result<PathBuf, String>),
}

struct SetupApp {
    desktop_shortcut: bool,
    launch_at_startup: bool,
    launch_after: bool,
    installing: bool,
    status_text: String,
    finished_ok: Option<PathBuf>,
    error_text: Option<String>,
    rx: Option<mpsc::Receiver<InstallMessage>>,
}

impl SetupApp {
    fn new() -> Self {
        Self {
            desktop_shortcut: false,
            launch_at_startup: true,
            launch_after: true,
            installing: false,
            status_text: format!(
                "Installs Murmur v{} to {}",
                current_version(),
                installed_dir().display()
            ),
            finished_ok: None,
            error_text: None,
            rx: None,
        }
    }

    fn start_install(&mut self) {
        if self.installing {
            return;
        }
        self.installing = true;
        self.error_text = None;
        self.status_text = "Preparing installation...".to_string();
        let desktop_shortcut = self.desktop_shortcut;
        let launch_at_startup = self.launch_at_startup;
        let launch_after = self.launch_after;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);

        std::thread::spawn(move || {
            let res = perform_install(desktop_shortcut, launch_at_startup, launch_after, None, |msg| {
                let _ = tx.send(InstallMessage::Progress(msg.to_string()));
            });
            let _ = tx.send(InstallMessage::Done(res));
        });
    }
}

impl eframe::App for SetupApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(rx) = &self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    InstallMessage::Progress(s) => self.status_text = s,
                    InstallMessage::Done(Ok(path)) => {
                        self.installing = false;
                        self.finished_ok = Some(path);
                        self.status_text = "Murmur installed successfully.".to_string();
                        if self.launch_after {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    InstallMessage::Done(Err(e)) => {
                        self.installing = false;
                        self.error_text = Some(e);
                    }
                }
            }
            if self.installing {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(24, 24, 28))
                    .inner_margin(egui::Margin::same(24.0)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("Murmur v{}", current_version()))
                        .size(22.0)
                        .strong()
                        .color(Color32::from_rgb(244, 244, 245)),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("100% local voice dictation for Windows")
                        .size(13.0)
                        .color(Color32::from_rgb(161, 161, 170)),
                );
                ui.add_space(16.0);

                ui.label(
                    RichText::new(&self.status_text)
                        .size(12.5)
                        .color(Color32::from_rgb(212, 212, 216)),
                );

                if let Some(err) = &self.error_text {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(err)
                            .size(12.5)
                            .color(Color32::from_rgb(248, 113, 113)),
                    );
                }

                if self.finished_ok.is_none() {
                    ui.add_space(12.0);
                    ui.add_enabled_ui(!self.installing, |ui| {
                        ui.checkbox(&mut self.launch_at_startup, "Launch Murmur at Windows sign-in");
                        ui.checkbox(&mut self.desktop_shortcut, "Create Desktop shortcut");
                        ui.checkbox(&mut self.launch_after, "Open Murmur when finished");
                    });
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::RIGHT), |ui| {
                    ui.horizontal(|ui| {
                        if self.finished_ok.is_some() {
                            if ui.button("Close").clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        } else if self.installing {
                            ui.add_enabled(false, egui::Button::new("Installing..."));
                        } else {
                            if ui.button("Install").clicked() {
                                self.start_install();
                            }
                            if ui.button("Cancel").clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                    });
                });
            });
    }
}

fn perform_install<F>(
    desktop_shortcut: bool,
    launch_at_startup: bool,
    launch_after: bool,
    silent_preset: Option<&str>,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(&str),
{
    if PAYLOAD_EXE.is_empty() {
        return Err(
            "Setup binary was built without an embedded murmur.exe payload. Use `cargo build-release`."
                .to_string(),
        );
    }

    let install_dir = installed_dir();
    let target_exe = install_dir.join("murmur.exe");

    on_progress("Acquiring installer lock...");
    let _mutex = acquire_update_mutex(Duration::from_secs(10))?;

    on_progress("Stopping any running Murmur service...");
    let _ = send_ipc_request(&IpcRequest::Shutdown);
    wait_for_target_processes_exit(&target_exe, std::process::id(), Duration::from_secs(12));

    on_progress("Extracting Murmur binary...");
    fs::create_dir_all(&install_dir)
        .map_err(|e| format!("failed to create '{}': {e}", install_dir.display()))?;

    let staged_payload = std::env::temp_dir().join(format!(
        "murmur-setup-payload-{}.exe",
        std::process::id()
    ));
    fs::write(&staged_payload, PAYLOAD_EXE)
        .map_err(|e| format!("failed to stage payload: {e}"))?;

    let swap_res = atomic_swap_binary(&staged_payload, &target_exe, None);
    let _ = fs::remove_file(&staged_payload);
    let old_backup = swap_res?;
    let _ = fs::remove_file(old_backup);

    let _ = fs::write(install_dir.join("README.md"), README_TEXT);
    let _ = fs::write(install_dir.join("LICENSE"), LICENSE_TEXT);

    on_progress("Creating Start Menu shortcut & uninstall entry...");
    if let Ok(appdata) = std::env::var("APPDATA") {
        let start_lnk = PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Murmur.lnk");
        let _ = create_windows_shortcut(&target_exe, &install_dir, &start_lnk);
    }

    if desktop_shortcut && let Ok(userprofile) = std::env::var("USERPROFILE") {
        let desktop_lnk = PathBuf::from(userprofile).join("Desktop").join("Murmur.lnk");
        let _ = create_windows_shortcut(&target_exe, &install_dir, &desktop_lnk);
    }

    register_uninstall_entry(&install_dir, &target_exe, current_version(), PAYLOAD_EXE.len());
    sync_startup_registry(&target_exe, launch_at_startup);

    if let Ok(db) = Storage::open(&Storage::default_db_path()) {
        let mut settings = db.load_settings().unwrap_or_default();
        settings.launch_at_startup = launch_at_startup;
        let _ = db.save_settings(&settings);
    }

    if let Some(preset) = silent_preset
        && !preset.eq_ignore_ascii_case("none")
        && !preset.eq_ignore_ascii_case("skip")
    {
        on_progress(&format!("Installing '{preset}' model bundle..."));
        let mut cmd = Command::new(&target_exe);
        cmd.arg("--install-preset").arg(preset);
        if !launch_at_startup {
            cmd.arg("--no-startup");
        }
        let status = cmd
            .status()
            .map_err(|e| format!("failed to run preset installer: {e}"))?;
        if !status.success() {
            return Err(format!(
                "model preset '{preset}' installation exited with status {status}"
            ));
        }
    }

    if launch_after {
        on_progress("Launching Murmur...");
        launch_installed_murmur(&target_exe);
    }

    Ok(target_exe)
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    if let Some(eq) = args.iter().find_map(|a| a.strip_prefix(&format!("{flag}="))) {
        return Some(eq.to_string());
    }
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

#[cfg(target_os = "windows")]
fn sync_startup_registry(target_exe: &Path, enabled: bool) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    if enabled {
        let _ = Command::new("reg.exe")
            .args([
                "add",
                key,
                "/v",
                "Murmur",
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{}\" --background", target_exe.display()),
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    } else {
        let _ = Command::new("reg.exe")
            .args(["delete", key, "/v", "Murmur", "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
}

#[cfg(not(target_os = "windows"))]
fn sync_startup_registry(_target_exe: &Path, _enabled: bool) {}

fn launch_installed_murmur(target_exe: &Path) {
    let mut daemon_cmd = Command::new(target_exe);
    daemon_cmd.arg("--background");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        daemon_cmd.creation_flags(0x0000_0008);
    }
    let _ = daemon_cmd.spawn();

    let _ = flow_core::pipe_win::wait_for_daemon_ready(Duration::from_millis(800));

    let mut ui_cmd = Command::new(target_exe);
    ui_cmd.arg("--ui");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        ui_cmd.creation_flags(0x0000_0008);
    }
    let _ = ui_cmd.spawn();
}

#[cfg(target_os = "windows")]
fn register_uninstall_entry(
    install_dir: &Path,
    target_exe: &Path,
    version: &str,
    exe_bytes: usize,
) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Murmur";
    let estimated_kb = ((exe_bytes / 1024).max(1)).to_string();
    let uninstall_cmd = format!("\"{}\" --uninstall", target_exe.display());

    for (name, ty, val) in [
        ("DisplayName", "REG_SZ", "Murmur".to_string()),
        ("DisplayVersion", "REG_SZ", version.to_string()),
        ("Publisher", "REG_SZ", "Murmur".to_string()),
        ("DisplayIcon", "REG_SZ", target_exe.display().to_string()),
        ("InstallLocation", "REG_SZ", install_dir.display().to_string()),
        ("UninstallString", "REG_SZ", uninstall_cmd),
        ("NoModify", "REG_DWORD", "1".to_string()),
        ("NoRepair", "REG_DWORD", "1".to_string()),
        ("EstimatedSize", "REG_DWORD", estimated_kb),
    ] {
        let _ = Command::new("reg.exe")
            .args(["add", key, "/v", name, "/t", ty, "/d", &val, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
}

#[cfg(not(target_os = "windows"))]
fn register_uninstall_entry(
    _install_dir: &Path,
    _target_exe: &Path,
    _version: &str,
    _exe_bytes: usize,
) {
}

#[cfg(target_os = "windows")]
fn create_windows_shortcut(target_exe: &Path, work_dir: &Path, lnk_path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IPersistFile,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{Interface, PCWSTR};

    if let Some(parent) = lnk_path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let to_wide = |s: &Path| -> Vec<u16> {
        s.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let desc_w: Vec<u16> = "Murmur — Local Voice-to-Text"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let hr_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = (|| -> Result<(), String> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("CoCreateInstance(ShellLink) failed: {e}"))?;
            link.SetPath(PCWSTR(to_wide(target_exe).as_ptr()))
                .map_err(|e| format!("SetPath failed: {e}"))?;
            link.SetWorkingDirectory(PCWSTR(to_wide(work_dir).as_ptr()))
                .map_err(|e| format!("SetWorkingDirectory failed: {e}"))?;
            link.SetDescription(PCWSTR(desc_w.as_ptr()))
                .map_err(|e| format!("SetDescription failed: {e}"))?;
            link.SetIconLocation(PCWSTR(to_wide(target_exe).as_ptr()), 0)
                .map_err(|e| format!("SetIconLocation failed: {e}"))?;
            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("IPersistFile cast failed: {e}"))?;
            persist
                .Save(PCWSTR(to_wide(lnk_path).as_ptr()), true)
                .map_err(|e| format!("IPersistFile::Save failed: {e}"))?;
            Ok(())
        })();
        if hr_init.is_ok() {
            CoUninitialize();
        }
        res
    }
}

#[cfg(not(target_os = "windows"))]
fn create_windows_shortcut(_target_exe: &Path, _work_dir: &Path, _lnk_path: &Path) -> Result<(), String> {
    Ok(())
}

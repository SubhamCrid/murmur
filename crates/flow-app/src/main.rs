#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod daemon;
mod pill;
mod tray;
mod ui;
mod worker;

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--apply-update") {
        if let Err(e) = flow_core::run_apply_update_cli(&args) {
            eprintln!("Update apply failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|a| a == "--rollback-update") {
        if let Err(e) = flow_core::run_rollback_update_cli(&args) {
            eprintln!("Update rollback failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|a| a == "--worker") {
        init_component_logging("worker", true);
        if let Err(e) = worker::run_worker() {
            tracing::error!(?e, "worker exited with error");
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--help"
                | "-h"
                | "--version"
                | "-V"
                | "--status"
                | "--quit"
                | "--show-tray"
                | "--hide-tray"
                | "--check-update"
                | "--update"
                | "--uninstall"
                | "--install-preset"
        )
    }) {
        attach_parent_console();
        if handle_cli_command(&args) {
            return;
        }
    }

    let is_ui = args.iter().any(|a| a == "--ui");
    init_component_logging(if is_ui { "ui" } else { "daemon" }, cfg!(debug_assertions));

    if is_ui {
        if flow_core::pipe_win::focus_existing_ui_window() {
            return;
        }
        let Some(_ui_lock) =
            flow_core::pipe_win::try_acquire_named_mutex(flow_core::pipe_win::UI_LOCK_NAME)
                .ok()
                .flatten()
        else {
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(80));
                if flow_core::pipe_win::focus_existing_ui_window() {
                    break;
                }
            }
            return;
        };
        let daemon_running =
            flow_core::pipe_win::is_named_mutex_held(flow_core::pipe_win::DAEMON_LOCK_NAME)
                && matches!(
                    flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::Ping),
                    Ok(flow_core::IpcResponse::Ok)
                );
        if !daemon_running && maybe_apply_staged_update_on_launch(true) {
            return;
        }
        if let Err(e) = ui::run_ui() {
            tracing::error!(?e, "UI exited with error");
            std::process::exit(1);
        }
        return;
    }

    let background_only = args.iter().any(|a| a == "--background");
    if let Err(e) = daemon::run_daemon(background_only) {
        tracing::error!(?e, "daemon exited with error");
        std::process::exit(1);
    }
}

pub fn maybe_apply_staged_update_on_launch(relaunch_ui: bool) -> bool {
    let Some(staged) = flow_core::find_ready_staged_update(flow_core::current_version()) else {
        return false;
    };
    let Ok(target_exe) = std::env::current_exe() else {
        return false;
    };
    let relaunch = if relaunch_ui {
        flow_core::RelaunchMode::DaemonAndUi
    } else {
        flow_core::RelaunchMode::Daemon
    };
    match flow_core::spawn_apply_update(
        &staged.path,
        &target_exe,
        &staged.version,
        Some(&staged.sha256),
        relaunch,
    ) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(?e, "failed to launch staged update on startup");
            false
        }
    }
}

fn handle_cli_command(args: &[String]) -> bool {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Murmur v{} — 100% Local Voice-to-Text",
            flow_core::current_version()
        );
        println!(
            "Usage: murmur.exe [--background | --ui | --status | --quit | --show-tray | --hide-tray | --version | --check-update | --update | --install-preset <full|speech|tiny|none> | --uninstall]"
        );
        return true;
    }

    if args.iter().any(|a| a == "--version" || a == "-V") {
        let sha = option_env!("MURMUR_GIT_SHA").unwrap_or("dev");
        let date = option_env!("MURMUR_BUILD_DATE").unwrap_or("unknown");
        println!(
            "murmur v{} ({sha}, {date})",
            flow_core::current_version()
        );
        return true;
    }

    if args.iter().any(|a| a == "--status") {
        match flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::GetStatus) {
            Ok(flow_core::IpcResponse::Status(s)) => {
                println!(
                    "Murmur v{} Daemon: {} | STT: {} | AI: {} | Tray: {} | RAM: {:.1} MB (Daemon {:.1} + STT {:.1} + AI {:.1})",
                    s.app_version,
                    s.state_label,
                    if s.worker_running { "warm" } else { "unloaded" },
                    if s.llm_worker_running { "warm" } else { "unloaded" },
                    if s.tray_hidden { "hidden" } else { "visible" },
                    s.daemon_rss_mb + s.worker_rss_mb + s.llm_rss_mb,
                    s.daemon_rss_mb,
                    s.worker_rss_mb,
                    s.llm_rss_mb,
                );
                if let Some(upd) = s.update_ready_version {
                    println!("Update staged: v{upd} (applies on next launch or --update)");
                }
            }
            _ => println!("Murmur daemon is not running."),
        }
        return true;
    }

    if let Some(flag) = args
        .iter()
        .rev()
        .find(|a| *a == "--show-tray" || *a == "--hide-tray")
    {
        let hide = flag == "--hide-tray";
        if let Err(e) = set_tray_hidden_cli(hide) {
            eprintln!("Failed to update tray visibility: {e}");
            std::process::exit(1);
        }
        return true;
    }

    if args.iter().any(|a| a == "--quit") {
        match flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::Shutdown) {
            Ok(_) => println!("Murmur daemon stopped."),
            Err(_) => println!("Murmur daemon is not running."),
        }
        return true;
    }

    if args.iter().any(|a| a == "--check-update") {
        println!("Checking for updates (current v{})...", flow_core::current_version());
        match flow_core::fetch_latest_manifest() {
            Ok(manifest) => {
                let current = flow_core::SemVer::parse(flow_core::current_version())
                    .expect("valid CARGO_PKG_VERSION");
                let remote = flow_core::SemVer::parse(&manifest.version)
                    .expect("verified manifest version");
                if remote > current {
                    let important = flow_core::is_manifest_critical_for(&manifest, flow_core::current_version());
                    println!(
                        "Update available: v{} -> v{} ({:.1} MB){}",
                        current,
                        remote,
                        manifest.assets.exe.size_bytes as f64 / (1024.0 * 1024.0),
                        if important { " [IMPORTANT]" } else { "" }
                    );
                    if !manifest.changelog.trim().is_empty() {
                        println!("\n{}", manifest.changelog.trim());
                    }
                } else {
                    println!("Murmur v{} is up to date.", flow_core::current_version());
                }
            }
            Err(e) => {
                eprintln!("Update check failed: {e}");
                std::process::exit(1);
            }
        }
        return true;
    }

    if args.iter().any(|a| a == "--update") {
        run_cli_update();
        return true;
    }

    if args.iter().any(|a| a == "--uninstall") {
        let purge_data = args.iter().any(|a| a == "--purge-data");
        if let Err(e) = run_uninstall(args, purge_data) {
            eprintln!("Uninstall failed: {e}");
            std::process::exit(1);
        }
        return true;
    }

    if let Some(pos) = args.iter().position(|a| a == "--install-preset") {
        let preset_name = args.get(pos + 1).map(String::as_str).unwrap_or("full");
        let startup_disabled = args.iter().any(|a| a == "--no-startup");
        let Some(preset) = flow_core::SetupPreset::parse_cli(preset_name) else {
            eprintln!("Unknown preset '{preset_name}'. Expected: full, speech, tiny, or none.");
            std::process::exit(1);
        };
        println!("Provisioning Murmur preset '{preset_name}'...");
        let cancel = AtomicBool::new(false);
        if let Err(e) = flow_core::install_preset_blocking(preset, &cancel, |step, total, prog| {
            let mb = prog.downloaded_bytes as f64 / (1024.0 * 1024.0);
            let tot = prog.total_bytes as f64 / (1024.0 * 1024.0);
            if prog.total_bytes > 0 {
                print!(
                    "\r  [{step}/{total}] {} · {mb:.1}/{tot:.1} MB ({:.1} MB/s)   ",
                    prog.stage, prog.speed_mbps
                );
            } else {
                print!("\r  [{step}/{total}] {}   ", prog.stage);
            }
            let _ = std::io::Write::flush(&mut std::io::stdout());
        }) {
            eprintln!("\nPreset install failed: {e}");
            std::process::exit(1);
        }
        println!("\nFinalizing initial settings...");
        if let Ok(db) = flow_core::Storage::open(&flow_core::Storage::default_db_path()) {
            let mut settings = db.load_settings().unwrap_or_default();
            preset.apply_to_settings(&mut settings);
            settings.launch_at_startup = !startup_disabled;
            settings.onboarding_completed = true;
            let _ = db.save_settings(&settings);
        }
        println!("Murmur preset '{preset_name}' is ready.");
        return true;
    }

    false
}

fn run_cli_update() {
    let current_str = flow_core::current_version();
    println!("Checking for updates (current v{current_str})...");
    let manifest = match flow_core::fetch_latest_manifest() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("Update check failed: {e}");
            std::process::exit(1);
        }
    };

    let current = flow_core::SemVer::parse(current_str).expect("valid package version");
    let remote = flow_core::SemVer::parse(&manifest.version).expect("valid remote version");
    if remote <= current {
        println!("Murmur v{current_str} is already up to date.");
        return;
    }

    println!(
        "Downloading Murmur v{} ({:.1} MB)...",
        manifest.version,
        manifest.assets.exe.size_bytes as f64 / (1024.0 * 1024.0)
    );
    let cancel = AtomicBool::new(false);
    let staged = match flow_core::download_update_binary(&manifest, &cancel, |p| {
        print!("\r  {}% ({:.1} MB/s)   ", p.percent, p.speed_mbps);
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }) {
        Ok(p) => {
            println!("\nVerified SHA-256 checksum.");
            p
        }
        Err(e) => {
            eprintln!("\nDownload failed: {e}");
            std::process::exit(1);
        }
    };

    let daemon_running = matches!(
        flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::Ping),
        Ok(flow_core::IpcResponse::Ok)
    );
    if daemon_running {
        println!("Stopping running Murmur daemon...");
        let _ = flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::Shutdown);
        std::thread::sleep(Duration::from_millis(350));
    }

    let Ok(target_exe) = std::env::current_exe() else {
        eprintln!("Could not determine current executable path.");
        std::process::exit(1);
    };

    println!("Applying update v{}...", manifest.version);
    if let Err(e) = flow_core::spawn_apply_update(
        &staged,
        &target_exe,
        &manifest.version,
        Some(&manifest.assets.exe.sha256),
        if daemon_running {
            flow_core::RelaunchMode::Daemon
        } else {
            flow_core::RelaunchMode::None
        },
    ) {
        eprintln!("Failed to apply update: {e}");
        std::process::exit(1);
    }
    println!("Update scheduled. Murmur v{} is ready.", manifest.version);
}

fn set_tray_hidden_cli(hide: bool) -> Result<(), String> {
    let verb = if hide { "hidden" } else { "shown" };
    if let Ok(flow_core::IpcResponse::Settings(mut settings)) =
        flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::GetSettings)
    {
        settings.hide_tray_icon = hide;
        match flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::SaveSettings(settings)) {
            Ok(flow_core::IpcResponse::Ok) => {
                println!("Murmur system tray icon {verb}.");
                return Ok(());
            }
            Ok(flow_core::IpcResponse::Err(e)) => return Err(e),
            Ok(_) => return Err("unexpected IPC response".into()),
            Err(e) => return Err(e),
        }
    }

    let db = flow_core::Storage::open(&flow_core::Storage::default_db_path())
        .map_err(|e| e.to_string())?;
    let mut settings = db.load_settings().map_err(|e| e.to_string())?;
    settings.hide_tray_icon = hide;
    db.save_settings(&settings).map_err(|e| e.to_string())?;
    println!("Murmur system tray icon {verb} (will apply on next launch).");
    Ok(())
}

fn run_uninstall(args: &[String], purge_data: bool) -> Result<(), String> {
    let self_exe =
        std::env::current_exe().map_err(|e| format!("cannot resolve exe path: {e}"))?;
    let install_dir = flow_core::installed_dir();

    // If launched directly from the install directory, copy to %TEMP% first so Windows lets us delete the install folder.
    let in_install_dir = self_exe
        .parent()
        .is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&install_dir.to_string_lossy()));
    if in_install_dir && !args.iter().any(|a| a == "--uninstall-worker") {
        let tmp_uninstaller = std::env::temp_dir().join("murmur-uninstaller.exe");
        std::fs::copy(&self_exe, &tmp_uninstaller)
            .map_err(|e| format!("failed to stage uninstaller: {e}"))?;
        let mut cmd = Command::new(&tmp_uninstaller);
        cmd.arg("--uninstall").arg("--uninstall-worker");
        if purge_data {
            cmd.arg("--purge-data");
        }
        cmd.spawn()
            .map_err(|e| format!("failed to launch staged uninstaller: {e}"))?;
        return Ok(());
    }

    println!("Stopping Murmur...");
    let _ = flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::Shutdown);
    let target_installed_exe = install_dir.join("murmur.exe");
    flow_core::updater::wait_for_target_processes_exit(
        &target_installed_exe,
        std::process::id(),
        Duration::from_secs(10),
    );

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("reg.exe")
            .args([
                "delete",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "Murmur",
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let _ = Command::new("reg.exe")
            .args([
                "delete",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Murmur",
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }

    if let Ok(appdata) = std::env::var("APPDATA") {
        let start_lnk = PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Murmur.lnk");
        let _ = std::fs::remove_file(start_lnk);
    }
    if let Ok(userprofile) = std::env::var("USERPROFILE") {
        let desktop_lnk = PathBuf::from(userprofile).join("Desktop").join("Murmur.lnk");
        let _ = std::fs::remove_file(desktop_lnk);
    }

    if install_dir.exists() {
        let _ = std::fs::remove_dir_all(&install_dir);
    }

    if purge_data {
        if let Some(root) = flow_core::model_catalog::local_app_data_root()
            && let Some(app_dir) = root.parent()
        {
            let _ = std::fs::remove_dir_all(app_dir);
            if let Some(org_dir) = app_dir.parent()
                && org_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("Murmur"))
            {
                let _ = std::fs::remove_dir(org_dir);
            }
        }
    } else {
        println!("Preserved local history, dictionary, and models in %LOCALAPPDATA%\\Murmur.");
    }

    println!("Murmur uninstalled cleanly.");
    Ok(())
}

fn init_component_logging(component: &'static str, mirror_stderr: bool) {
    flow_core::install_panic_hook(component);
    let writer = flow_core::RotatingLogWriter::for_component(component, mirror_stderr);
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,wgpu=warn,eframe=warn,egui=warn"));
    let _ = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(mirror_stderr)
        .with_env_filter(filter)
        .try_init();
}

#[cfg(target_os = "windows")]
fn attach_parent_console() {
    unsafe {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(target_os = "windows"))]
fn attach_parent_console() {}

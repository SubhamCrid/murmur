#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod daemon;
mod pill;
mod tray;
mod ui;
mod worker;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--worker") {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .init();
        if let Err(e) = worker::run_worker() {
            tracing::error!(?e, "worker exited with error");
            std::process::exit(1);
        }
        return;
    }

    if args.iter().any(|a| a == "--help" || a == "-h" || a == "--status" || a == "--quit") {
        attach_parent_console();
        if args.iter().any(|a| a == "--help" || a == "-h") {
            println!("Murmur — 100% Local Voice-to-Text");
            println!("Usage: murmur.exe [--ui | --status | --quit]");
            return;
        }
        if args.iter().any(|a| a == "--status") {
            match flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::GetStatus) {
                Ok(flow_core::IpcResponse::Status(s)) => {
                    println!(
                        "Murmur Daemon: {} | STT: {} | AI: {} | RAM: {:.1} MB (Daemon {:.1} + STT {:.1} + AI {:.1})",
                        s.state_label,
                        if s.worker_running { "warm" } else { "unloaded" },
                        if s.llm_worker_running { "warm" } else { "unloaded" },
                        s.daemon_rss_mb + s.worker_rss_mb + s.llm_rss_mb,
                        s.daemon_rss_mb,
                        s.worker_rss_mb,
                        s.llm_rss_mb,
                    );
                }
                _ => println!("Murmur daemon is not running."),
            }
            return;
        }
        if args.iter().any(|a| a == "--quit") {
            match flow_core::pipe_win::send_ipc_request(&flow_core::IpcRequest::Shutdown) {
                Ok(_) => println!("Murmur daemon stopped."),
                Err(_) => println!("Murmur daemon is not running."),
            }
            return;
        }
    }

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    if args.iter().any(|a| a == "--ui") {
        if let Err(e) = ui::run_ui() {
            tracing::error!(?e, "UI exited with error");
            std::process::exit(1);
        }
        return;
    }

    if let Err(e) = daemon::run_daemon() {
        tracing::error!(?e, "daemon exited with error");
        std::process::exit(1);
    }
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

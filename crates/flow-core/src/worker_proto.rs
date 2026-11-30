use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use moonshine_ffi::{MoonshineArch, MoonshineFinalResult, MoonshineLiveState};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::{AppSettings, RamPolicy};

#[derive(Debug, Error)]
pub enum WorkerError {
    #[error("failed to spawn inference worker: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("worker protocol error: {0}")]
    Protocol(String),
    #[error("worker returned error: {0}")]
    Remote(String),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum WorkerRequest {
    Init {
        moonshine_model_dir: PathBuf,
        moonshine_arch: MoonshineArch,
        moonshine_lib_dir: Option<PathBuf>,
    },
    SetKeyterms {
        terms: Vec<String>,
    },
    StreamStart,
    StreamAudio {
        pcm_16khz: Vec<f32>,
        allow_live_decode: bool,
    },
    StreamStopFinal,
    TranscribeOffline {
        pcm_16khz: Vec<f32>,
    },
    Reset,
    Shutdown,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum WorkerResponse {
    Ready,
    Live(Option<MoonshineLiveState>),
    Final(MoonshineFinalResult),
    Ok,
    Err(String),
}

struct ActiveWorker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    loaded_arch: MoonshineArch,
    loaded_model_dir: PathBuf,
    loaded_lib_dir: Option<PathBuf>,
}

#[derive(Default)]
pub struct WorkerManager {
    worker: Option<ActiveWorker>,
    last_used: Option<Instant>,
}

impl WorkerManager {
    pub fn is_running(&self) -> bool {
        self.worker.is_some()
    }

    pub fn worker_pid(&self) -> Option<u32> {
        self.worker.as_ref().map(|w| w.child.id())
    }

    pub fn warmup_if_needed(&mut self, settings: &AppSettings) -> Result<(), WorkerError> {
        match settings.ram_policy {
            RamPolicy::UltraLowRam => Ok(()),
            RamPolicy::Hybrid | RamPolicy::AlwaysWarm => self.ensure_started(settings),
        }
    }

    pub fn ensure_started(&mut self, settings: &AppSettings) -> Result<(), WorkerError> {
        let model_dir = settings.resolve_moonshine_model_dir();
        if let Some(w) = self.worker.as_mut() {
            if w.loaded_arch != settings.moonshine_arch
                || w.loaded_model_dir != model_dir
                || w.loaded_lib_dir != settings.moonshine_lib_dir
            {
                self.terminate();
            } else {
                self.last_used = Some(Instant::now());
                return Ok(());
            }
        }

        let exe = std::env::current_exe()?;
        let mut cmd = Command::new(exe);
        cmd.arg("--worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| WorkerError::Protocol("missing worker stdin".into()))?;
        let stdout_raw = child
            .stdout
            .take()
            .ok_or_else(|| WorkerError::Protocol("missing worker stdout".into()))?;
        let mut stdout = BufReader::new(stdout_raw);

        let resp = send_request(
            &mut stdin,
            &mut stdout,
            &WorkerRequest::Init {
                moonshine_model_dir: model_dir.clone(),
                moonshine_arch: settings.moonshine_arch,
                moonshine_lib_dir: settings.moonshine_lib_dir.clone(),
            },
        )?;

        match resp {
            WorkerResponse::Ready => {
                self.worker = Some(ActiveWorker {
                    child,
                    stdin,
                    stdout,
                    loaded_arch: settings.moonshine_arch,
                    loaded_model_dir: model_dir,
                    loaded_lib_dir: settings.moonshine_lib_dir.clone(),
                });
                self.last_used = Some(Instant::now());
                Ok(())
            }
            WorkerResponse::Err(e) => {
                let _ = child.kill();
                Err(WorkerError::Remote(e))
            }
            other => {
                let _ = child.kill();
                Err(WorkerError::Protocol(format!(
                    "unexpected init response: {other:?}"
                )))
            }
        }
    }

    pub fn call(&mut self, req: &WorkerRequest) -> Result<WorkerResponse, WorkerError> {
        let w = self
            .worker
            .as_mut()
            .ok_or_else(|| WorkerError::Protocol("worker not running".into()))?;
        let resp = send_request(&mut w.stdin, &mut w.stdout, req);
        if resp.is_err() {
            self.terminate();
        } else {
            self.last_used = Some(Instant::now());
        }
        resp
    }

    pub fn on_dictation_finished(&mut self, settings: &AppSettings) {
        self.last_used = Some(Instant::now());
        if settings.ram_policy == RamPolicy::UltraLowRam {
            self.terminate();
        }
    }

    pub fn tick_idle(&mut self, settings: &AppSettings) {
        let Some(last) = self.last_used else {
            return;
        };
        if !self.is_running() {
            return;
        }
        let hybrid_expired = settings.ram_policy == RamPolicy::Hybrid
            && last.elapsed() >= Duration::from_secs(settings.idle_unload_secs.max(10));
        if hybrid_expired || settings.ram_policy == RamPolicy::UltraLowRam {
            self.terminate();
        }
    }

    pub fn terminate(&mut self) {
        if let Some(mut w) = self.worker.take() {
            let _ = send_request(&mut w.stdin, &mut w.stdout, &WorkerRequest::Shutdown);
            let _ = w.child.kill();
            let _ = w.child.wait();
        }
    }
}

impl Drop for WorkerManager {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn send_request(
    stdin: &mut ChildStdin,
    stdout: &mut BufReader<ChildStdout>,
    req: &WorkerRequest,
) -> Result<WorkerResponse, WorkerError> {
    let mut line = serde_json::to_string(req).map_err(|e| WorkerError::Protocol(e.to_string()))?;
    line.push('\n');
    stdin.write_all(line.as_bytes())?;
    stdin.flush()?;

    let mut resp_line = String::new();
    let n = stdout.read_line(&mut resp_line)?;
    if n == 0 {
        return Err(WorkerError::Protocol(
            "worker closed stdout unexpectedly".into(),
        ));
    }
    serde_json::from_str::<WorkerResponse>(resp_line.trim())
        .map_err(|e| WorkerError::Protocol(format!("invalid worker JSON: {e}")))
}

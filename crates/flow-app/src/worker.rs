use std::io::{BufRead, BufReader, Write};

use flow_core::{WorkerRequest, WorkerResponse};
use moonshine_ffi::MoonshineRuntime;

pub fn run_worker() -> Result<(), Box<dyn std::error::Error>> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();

    let mut runtime: Option<MoonshineRuntime> = None;
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: WorkerRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                write_resp(&mut writer, &WorkerResponse::Err(format!("bad request: {e}")))?;
                continue;
            }
        };

        let should_exit = matches!(req, WorkerRequest::Shutdown);
        let resp = handle_request(&mut runtime, req);
        write_resp(&mut writer, &resp)?;

        if should_exit {
            break;
        }
    }

    Ok(())
}

fn handle_request(runtime: &mut Option<MoonshineRuntime>, req: WorkerRequest) -> WorkerResponse {
    match req {
        WorkerRequest::Init {
            moonshine_model_dir,
            moonshine_arch,
            moonshine_lib_dir,
        } => {
            let Some(lib_dir) = MoonshineRuntime::resolve_library_dir(moonshine_lib_dir.as_deref())
            else {
                return WorkerResponse::Err(
                    "Offline speech runtime (moonshine.dll / onnxruntime.dll) is missing. Open Murmur to repair Setup."
                        .into(),
                );
            };
            let mut ms = match MoonshineRuntime::open(&lib_dir) {
                Ok(ms) => ms,
                Err(e) => return WorkerResponse::Err(e.to_string()),
            };
            if let Err(e) = ms.load_transcriber(&moonshine_model_dir, moonshine_arch) {
                return WorkerResponse::Err(format!(
                    "failed loading Moonshine from {}: {e}",
                    moonshine_model_dir.display()
                ));
            }
            *runtime = Some(ms);
            WorkerResponse::Ready
        }
        WorkerRequest::SetKeyterms { terms } => {
            let Some(ms) = runtime.as_mut() else {
                return WorkerResponse::Err("Moonshine runtime not initialized".into());
            };
            match ms.set_keyterms(&terms) {
                Ok(()) => WorkerResponse::Ok,
                Err(e) => WorkerResponse::Err(e.to_string()),
            }
        }
        WorkerRequest::StreamStart => {
            let Some(ms) = runtime.as_mut() else {
                return WorkerResponse::Err("Moonshine runtime not initialized".into());
            };
            match ms.start_stream() {
                Ok(()) => WorkerResponse::Ok,
                Err(e) => WorkerResponse::Err(e.to_string()),
            }
        }
        WorkerRequest::StreamAudio {
            pcm_16khz,
            allow_live_decode,
        } => {
            let Some(ms) = runtime.as_mut() else {
                return WorkerResponse::Err("Moonshine runtime not initialized".into());
            };
            match ms.add_audio_and_poll(&pcm_16khz, allow_live_decode) {
                Ok(live) => WorkerResponse::Live(live),
                Err(e) => WorkerResponse::Err(e.to_string()),
            }
        }
        WorkerRequest::StreamStopFinal => {
            let Some(ms) = runtime.as_mut() else {
                return WorkerResponse::Err("Moonshine runtime not initialized".into());
            };
            match ms.stop_stream_final() {
                Ok(res) => WorkerResponse::Final(res),
                Err(e) => WorkerResponse::Err(e.to_string()),
            }
        }
        WorkerRequest::TranscribeOffline { pcm_16khz } => {
            let Some(ms) = runtime.as_mut() else {
                return WorkerResponse::Err("Moonshine runtime not initialized".into());
            };
            match ms.transcribe_offline(&pcm_16khz) {
                Ok(res) => WorkerResponse::Final(res),
                Err(e) => WorkerResponse::Err(e.to_string()),
            }
        }
        WorkerRequest::Reset => {
            if let Some(ms) = runtime.as_mut() {
                ms.close_stream();
            }
            WorkerResponse::Ok
        }
        WorkerRequest::Shutdown => WorkerResponse::Ok,
    }
}

fn write_resp(writer: &mut impl Write, resp: &WorkerResponse) -> std::io::Result<()> {
    let mut s = serde_json::to_string(resp)?;
    s.push('\n');
    writer.write_all(s.as_bytes())?;
    writer.flush()
}

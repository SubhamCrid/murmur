use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::model_catalog::local_app_data_root;
use crate::updater::{current_version, unix_now_secs};

const DEFAULT_MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const CRASH_LOG_MAX_BYTES: u64 = 512 * 1024;

pub fn logs_dir() -> PathBuf {
    local_app_data_root()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("logs")
}

struct RotatingFileState {
    path: PathBuf,
    backup_path: PathBuf,
    max_bytes: u64,
    current_bytes: u64,
    file: Option<File>,
}

impl RotatingFileState {
    fn new(path: PathBuf, max_bytes: u64) -> Self {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let backup_path = PathBuf::from(format!("{}.1", path.display()));
        let current_bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let file = OpenOptions::new().create(true).append(true).open(&path).ok();
        Self {
            path,
            backup_path,
            max_bytes: max_bytes.max(1024),
            current_bytes,
            file,
        }
    }

    fn write_bytes(&mut self, buf: &[u8]) {
        if buf.is_empty() {
            return;
        }
        if self.current_bytes.saturating_add(buf.len() as u64) > self.max_bytes {
            self.rotate();
        }
        if self.file.is_none() {
            self.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .ok();
            self.current_bytes = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        }
        if let Some(f) = self.file.as_mut()
            && f.write_all(buf).is_ok()
        {
            self.current_bytes = self.current_bytes.saturating_add(buf.len() as u64);
        }
    }

    fn flush(&mut self) {
        if let Some(f) = self.file.as_mut() {
            let _ = f.flush();
        }
    }

    fn rotate(&mut self) {
        self.flush();
        self.file = None;
        if self.backup_path.exists() {
            let _ = fs::remove_file(&self.backup_path);
        }
        if self.path.exists() {
            let _ = fs::rename(&self.path, &self.backup_path);
        }
        self.current_bytes = 0;
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)
            .ok();
    }
}

/// Thread-safe rotating file writer that can optionally mirror output to `stderr`.
#[derive(Clone)]
pub struct RotatingLogWriter {
    state: Arc<Mutex<RotatingFileState>>,
    mirror_stderr: bool,
}

impl RotatingLogWriter {
    pub fn open_in(dir: &Path, file_name: &str, max_bytes: u64, mirror_stderr: bool) -> Self {
        let path = dir.join(file_name);
        Self {
            state: Arc::new(Mutex::new(RotatingFileState::new(path, max_bytes))),
            mirror_stderr,
        }
    }

    pub fn for_component(component: &str, mirror_stderr: bool) -> Self {
        Self::open_in(
            &logs_dir(),
            &format!("murmur-{component}.log"),
            DEFAULT_MAX_LOG_BYTES,
            mirror_stderr,
        )
    }
}

impl Write for RotatingLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.write_bytes(buf);
        if self.mirror_stderr {
            let _ = io::stderr().write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.flush();
        if self.mirror_stderr {
            let _ = io::stderr().flush();
        }
        Ok(())
    }
}

/// Installs a panic hook that appends panic diagnostics to `murmur-crash.log` before aborting.
pub fn install_panic_hook(component: &'static str) {
    let crash_dir = logs_dir();
    install_panic_hook_in(crash_dir, component);
}

fn install_panic_hook_in(crash_dir: PathBuf, component: &'static str) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_crash_record(&crash_dir, component, info);
        prev(info);
    }));
}

fn write_crash_record(crash_dir: &Path, component: &str, info: &std::panic::PanicHookInfo<'_>) {
    let location = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "unknown".to_string());
    let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    };

    let entry = format!(
        "[unix={}] version=v{} component={} pid={} location={} panic={}\n",
        unix_now_secs(),
        current_version(),
        component,
        std::process::id(),
        location,
        payload
    );

    let mut state = RotatingFileState::new(crash_dir.join("murmur-crash.log"), CRASH_LOG_MAX_BYTES);
    state.write_bytes(entry.as_bytes());
    state.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotating_log_writer_rotates_above_size_cap() {
        let dir = std::env::temp_dir().join(format!("murmur_log_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut writer = RotatingLogWriter::open_in(&dir, "test.log", 1024, false);
        let line = vec![b'a'; 600];
        writer.write_all(&line).unwrap();
        writer.write_all(&line).unwrap();
        writer.flush().unwrap();

        let active = dir.join("test.log");
        let backup = dir.join("test.log.1");
        assert!(active.is_file());
        assert!(backup.is_file());
        assert_eq!(fs::metadata(&active).unwrap().len(), 600);
        assert_eq!(fs::metadata(&backup).unwrap().len(), 600);

        let _ = fs::remove_dir_all(&dir);
    }
}

pub trait MediaDucker: Send {
    fn duck(&mut self, target_ratio: f32);
    fn restore(&mut self);
}

#[cfg(target_os = "windows")]
mod imp {
    use super::MediaDucker;
    use windows::Win32::Media::Audio::{
        EDataFlow, IAudioSessionControl2, IAudioSessionEnumerator, IAudioSessionManager2,
        IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eConsole,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::core::Interface;

    struct SavedSession {
        pid: u32,
        original_level: f32,
    }

    pub struct WindowsMediaDucker {
        saved: Vec<SavedSession>,
        self_pid: u32,
    }

    impl Default for WindowsMediaDucker {
        fn default() -> Self {
            Self {
                saved: Vec::new(),
                self_pid: std::process::id(),
            }
        }
    }

    impl Drop for WindowsMediaDucker {
        fn drop(&mut self) {
            self.restore();
        }
    }

    fn with_audio_sessions(mut f: impl FnMut(u32, &ISimpleAudioVolume)) {
        unsafe {
            let com_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let should_uninit = com_hr.is_ok();

            let result = (|| -> windows::core::Result<()> {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let device = enumerator.GetDefaultAudioEndpoint(EDataFlow(0), eConsole)?;
                let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
                let sessions: IAudioSessionEnumerator = manager.GetSessionEnumerator()?;
                let count = sessions.GetCount()?;

                for i in 0..count {
                    let Ok(ctrl) = sessions.GetSession(i) else {
                        continue;
                    };
                    let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                        continue;
                    };
                    let pid = ctrl2.GetProcessId().unwrap_or(0);
                    let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() else {
                        continue;
                    };
                    f(pid, &vol);
                }
                Ok(())
            })();

            if let Err(err) = result {
                tracing::debug!(?err, "WASAPI audio ducking skipped");
            }
            if should_uninit {
                CoUninitialize();
            }
        }
    }

    impl MediaDucker for WindowsMediaDucker {
        fn duck(&mut self, target_ratio: f32) {
            if !self.saved.is_empty() {
                return;
            }
            let ratio = target_ratio.clamp(0.0, 1.0);
            let self_pid = self.self_pid;
            let saved = &mut self.saved;

            with_audio_sessions(|pid, vol| {
                if pid == 0 || pid == self_pid {
                    return;
                }
                let Ok(orig) = (unsafe { vol.GetMasterVolume() }) else {
                    return;
                };
                let new_level = (orig * ratio).clamp(0.0, 1.0);
                if new_level < orig
                    && unsafe { vol.SetMasterVolume(new_level, std::ptr::null()) }.is_ok()
                {
                    saved.push(SavedSession {
                        pid,
                        original_level: orig,
                    });
                }
            });
        }

        fn restore(&mut self) {
            if self.saved.is_empty() {
                return;
            }
            let to_restore = std::mem::take(&mut self.saved);
            with_audio_sessions(|pid, vol| {
                if let Some(entry) = to_restore.iter().find(|s| s.pid == pid) {
                    unsafe {
                        let _ = vol.SetMasterVolume(entry.original_level, std::ptr::null());
                    }
                }
            });
        }
    }

    pub fn create_platform_ducker() -> Box<dyn MediaDucker> {
        Box::new(WindowsMediaDucker::default())
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::MediaDucker;

    pub struct NoopDucker;
    impl MediaDucker for NoopDucker {
        fn duck(&mut self, _target_ratio: f32) {}
        fn restore(&mut self) {}
    }

    pub fn create_platform_ducker() -> Box<dyn MediaDucker> {
        Box::new(NoopDucker)
    }
}

pub use imp::create_platform_ducker;

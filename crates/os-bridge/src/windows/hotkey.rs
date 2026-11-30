use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, MSG, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::traits::{HotkeyBinding, HotkeyEvent, HotkeyTriggerMode, OsError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyDecision {
    event: Option<HotkeyEvent>,
    swallow: bool,
}

#[derive(Debug)]
struct HookStateMachine {
    binding: HotkeyBinding,
    paused: bool,
    dictating: bool,
    is_key_held: bool,
    key_down_at: Option<Instant>,
    toggled_active: bool,
}

impl HookStateMachine {
    fn new(binding: HotkeyBinding) -> Self {
        Self {
            binding,
            paused: false,
            dictating: false,
            is_key_held: false,
            key_down_at: None,
            toggled_active: false,
        }
    }

    fn set_paused(&mut self, paused: bool) -> Option<HotkeyEvent> {
        self.paused = paused;
        if paused {
            self.is_key_held = false;
            self.key_down_at = None;
            self.toggled_active = false;
            if self.dictating {
                self.dictating = false;
                return Some(HotkeyEvent::CancelDictation);
            }
        }
        None
    }

    fn set_dictating(&mut self, active: bool, toggled: bool) {
        self.dictating = active;
        self.toggled_active = active && toggled;
        if !active {
            self.is_key_held = false;
            self.key_down_at = None;
        }
    }

    fn update_binding(&mut self, binding: HotkeyBinding) -> Option<HotkeyEvent> {
        if self.binding == binding {
            return None;
        }
        self.binding = binding;
        self.is_key_held = false;
        self.key_down_at = None;
        self.toggled_active = false;
        if self.dictating {
            self.dictating = false;
            return Some(HotkeyEvent::CancelDictation);
        }
        None
    }

    fn handle_key(
        &mut self,
        vk: u32,
        is_down: bool,
        is_up: bool,
        modifiers_ok: bool,
        now: Instant,
    ) -> (KeyDecision, bool) {
        if self.paused {
            return (
                KeyDecision {
                    event: None,
                    swallow: false,
                },
                is_down,
            );
        }

        if is_down && vk == VK_ESCAPE.0 as u32 && self.dictating {
            self.set_dictating(false, false);
            return (
                KeyDecision {
                    event: Some(HotkeyEvent::CancelDictation),
                    swallow: true,
                },
                false,
            );
        }

        if vk == self.binding.key_vk {
            let swallow = should_swallow_standalone_trigger(&self.binding);
            if is_down && modifiers_ok {
                if !self.is_key_held {
                    self.is_key_held = true;
                    self.key_down_at = Some(now);
                    match self.binding.trigger_mode {
                        HotkeyTriggerMode::PushToTalk => {
                            if self.toggled_active {
                                self.toggled_active = false;
                                self.dictating = false;
                                return (
                                    KeyDecision {
                                        event: Some(HotkeyEvent::StopDictation),
                                        swallow,
                                    },
                                    false,
                                );
                            } else if !self.dictating {
                                self.dictating = true;
                                self.toggled_active = false;
                                return (
                                    KeyDecision {
                                        event: Some(HotkeyEvent::StartDictation),
                                        swallow,
                                    },
                                    false,
                                );
                            }
                        }
                        HotkeyTriggerMode::ToggleToTalk | HotkeyTriggerMode::Hybrid => {
                            if self.toggled_active
                                || (self.binding.trigger_mode == HotkeyTriggerMode::ToggleToTalk
                                    && self.dictating)
                            {
                                self.toggled_active = false;
                                self.dictating = false;
                                return (
                                    KeyDecision {
                                        event: Some(HotkeyEvent::StopDictation),
                                        swallow,
                                    },
                                    false,
                                );
                            } else if !self.dictating {
                                self.dictating = true;
                                self.toggled_active =
                                    self.binding.trigger_mode == HotkeyTriggerMode::ToggleToTalk;
                                return (
                                    KeyDecision {
                                        event: Some(HotkeyEvent::StartDictation),
                                        swallow,
                                    },
                                    false,
                                );
                            }
                        }
                    }
                }
                return (
                    KeyDecision {
                        event: None,
                        swallow,
                    },
                    false,
                );
            } else if is_up && self.is_key_held {
                self.is_key_held = false;
                let held_ms = self
                    .key_down_at
                    .take()
                    .map(|t| now.saturating_duration_since(t).as_millis() as u64);

                if self.dictating {
                    match self.binding.trigger_mode {
                        HotkeyTriggerMode::PushToTalk => {
                            self.dictating = false;
                            self.toggled_active = false;
                            return (
                                KeyDecision {
                                    event: Some(HotkeyEvent::StopDictation),
                                    swallow,
                                },
                                false,
                            );
                        }
                        HotkeyTriggerMode::ToggleToTalk => {
                            self.toggled_active = true;
                        }
                        HotkeyTriggerMode::Hybrid => {
                            if !self.toggled_active {
                                // An orphan key-up (`held_ms == None`) must never lock Toggle ON.
                                if held_ms.is_none_or(|ms| ms >= self.binding.ptt_hold_threshold_ms)
                                {
                                    self.dictating = false;
                                    return (
                                        KeyDecision {
                                            event: Some(HotkeyEvent::StopDictation),
                                            swallow,
                                        },
                                        false,
                                    );
                                } else {
                                    self.toggled_active = true;
                                }
                            }
                        }
                    }
                }
                return (
                    KeyDecision {
                        event: None,
                        swallow,
                    },
                    false,
                );
            } else if is_up
                && self.dictating
                && self.binding.trigger_mode == HotkeyTriggerMode::PushToTalk
            {
                self.set_dictating(false, false);
                return (
                    KeyDecision {
                        event: Some(HotkeyEvent::StopDictation),
                        swallow,
                    },
                    false,
                );
            } else if is_down && !modifiers_ok {
                return (
                    KeyDecision {
                        event: None,
                        swallow: false,
                    },
                    true,
                );
            }
            return (
                KeyDecision {
                    event: None,
                    swallow: false,
                },
                false,
            );
        }

        (
            KeyDecision {
                event: None,
                swallow: false,
            },
            is_down,
        )
    }
}

struct HookRuntime {
    state: Mutex<HookStateMachine>,
    tx: Sender<HotkeyEvent>,
    input_seq: AtomicU64,
}

static HOOK_STATE: OnceLock<Arc<HookRuntime>> = OnceLock::new();

pub struct WindowsHotkeyManager {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
    runtime: Arc<HookRuntime>,
}

impl WindowsHotkeyManager {
    pub fn start(initial_binding: HotkeyBinding, tx: Sender<HotkeyEvent>) -> Result<Self, OsError> {
        let runtime = Arc::new(HookRuntime {
            state: Mutex::new(HookStateMachine::new(initial_binding.clone())),
            tx,
            input_seq: AtomicU64::new(0),
        });
        if HOOK_STATE.set(Arc::clone(&runtime)).is_err()
            && let Some(existing) = HOOK_STATE.get()
        {
            existing.state.lock().unwrap().update_binding(initial_binding);
        }

        let (tid_tx, tid_rx) = std::sync::mpsc::channel::<Result<u32, String>>();
        let join = thread::Builder::new()
            .name("murmur-hotkey-hook".into())
            .spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                let hook: HHOOK = match SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(low_level_keyboard_proc),
                    HINSTANCE::default(),
                    0,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = tid_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                let _ = tid_tx.send(Ok(tid));

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWindowsHookEx(hook);
            })
            .map_err(|e| OsError::Hotkey(e.to_string()))?;

        let thread_id = tid_rx
            .recv()
            .map_err(|e| OsError::Hotkey(e.to_string()))?
            .map_err(OsError::Hotkey)?;

        Ok(Self {
            thread_id,
            join: Some(join),
            runtime,
        })
    }

    pub fn update_binding(&self, binding: HotkeyBinding) {
        let rt = HOOK_STATE.get().unwrap_or(&self.runtime);
        let ev = rt.state.lock().unwrap().update_binding(binding);
        if let Some(e) = ev {
            let _ = rt.tx.send(e);
        }
    }

    pub fn set_dictating(&self, active: bool, toggled: bool) {
        let rt = HOOK_STATE.get().unwrap_or(&self.runtime);
        rt.state.lock().unwrap().set_dictating(active, toggled);
    }

    pub fn set_paused(&self, paused: bool) {
        let rt = HOOK_STATE.get().unwrap_or(&self.runtime);
        let ev = rt.state.lock().unwrap().set_paused(paused);
        if let Some(e) = ev {
            let _ = rt.tx.send(e);
        }
    }

    pub fn is_toggled(&self) -> bool {
        let rt = HOOK_STATE.get().unwrap_or(&self.runtime);
        rt.state.lock().unwrap().toggled_active
    }

    pub fn input_seq(&self) -> u64 {
        let rt = HOOK_STATE.get().unwrap_or(&self.runtime);
        rt.input_seq.load(Ordering::SeqCst)
    }
}

impl Drop for WindowsHotkeyManager {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

pub struct HotkeyRecorder {
    candidate_mod_vk: Option<u32>,
    had_other_key: bool,
    was_down: [bool; 256],
}

impl Default for HotkeyRecorder {
    fn default() -> Self {
        Self {
            candidate_mod_vk: None,
            had_other_key: false,
            was_down: [false; 256],
        }
    }
}

pub enum RecordOutcome {
    Pending,
    Cancelled,
    Captured(HotkeyBinding),
}

impl HotkeyRecorder {
    pub fn reset(&mut self) {
        self.candidate_mod_vk = None;
        self.had_other_key = false;
        for vk in 1..255 {
            self.was_down[vk] = is_vk_down(vk as i32);
        }
    }

    pub fn poll(&mut self, current: &HotkeyBinding) -> RecordOutcome {
        if is_vk_down(VK_ESCAPE.0 as i32) {
            return RecordOutcome::Cancelled;
        }

        let mod_vks = [0xA0u32, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C];

        for vk in 0x08u32..=0xFE {
            if matches!(vk, 0x10..=0x12 | 0x1B | 0x01..=0x06) {
                continue;
            }
            let down = is_vk_down(vk as i32);
            let prev = self.was_down[vk as usize];
            self.was_down[vk as usize] = down;

            if down && !prev {
                if mod_vks.contains(&vk) {
                    if self.candidate_mod_vk.is_none() {
                        self.candidate_mod_vk = Some(vk);
                    } else {
                        self.had_other_key = true;
                    }
                } else {
                    self.had_other_key = true;
                    return RecordOutcome::Captured(HotkeyBinding {
                        key_vk: vk,
                        ctrl: is_vk_down(VK_CONTROL.0 as i32)
                            || is_vk_down(VK_LCONTROL.0 as i32)
                            || is_vk_down(VK_RCONTROL.0 as i32),
                        shift: is_vk_down(VK_SHIFT.0 as i32)
                            || is_vk_down(VK_LSHIFT.0 as i32)
                            || is_vk_down(VK_RSHIFT.0 as i32),
                        alt: is_vk_down(VK_MENU.0 as i32)
                            || is_vk_down(VK_LMENU.0 as i32)
                            || is_vk_down(VK_RMENU.0 as i32),
                        win: is_vk_down(VK_LWIN.0 as i32) || is_vk_down(VK_RWIN.0 as i32),
                        ptt_hold_threshold_ms: current.ptt_hold_threshold_ms,
                        trigger_mode: current.trigger_mode,
                    });
                }
            } else if !down && prev && mod_vks.contains(&vk) {
                if !self.had_other_key && self.candidate_mod_vk == Some(vk) {
                    return RecordOutcome::Captured(HotkeyBinding {
                        key_vk: vk,
                        ctrl: false,
                        shift: false,
                        alt: false,
                        win: false,
                        ptt_hold_threshold_ms: current.ptt_hold_threshold_ms,
                        trigger_mode: current.trigger_mode,
                    });
                }
                if self.candidate_mod_vk == Some(vk) {
                    self.candidate_mod_vk = None;
                }
            }
        }

        RecordOutcome::Pending
    }
}

fn is_vk_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

fn modifiers_match(b: &HotkeyBinding) -> bool {
    let ctrl_ok = !b.ctrl
        || is_vk_down(VK_CONTROL.0 as i32)
        || is_vk_down(VK_LCONTROL.0 as i32)
        || is_vk_down(VK_RCONTROL.0 as i32);
    let shift_ok = !b.shift
        || is_vk_down(VK_SHIFT.0 as i32)
        || is_vk_down(VK_LSHIFT.0 as i32)
        || is_vk_down(VK_RSHIFT.0 as i32);
    let alt_ok = !b.alt
        || is_vk_down(VK_MENU.0 as i32)
        || is_vk_down(VK_LMENU.0 as i32)
        || is_vk_down(VK_RMENU.0 as i32);
    let win_ok = !b.win || is_vk_down(VK_LWIN.0 as i32) || is_vk_down(VK_RWIN.0 as i32);
    ctrl_ok && shift_ok && alt_ok && win_ok
}

fn should_swallow_standalone_trigger(b: &HotkeyBinding) -> bool {
    !b.ctrl
        && !b.shift
        && !b.alt
        && !b.win
        && matches!(
            b.key_vk as u16,
            0xA4 | 0xA5 | 0xA0 | 0xA1 | 0xA2 | 0xA3 | 0x14 | 0x5B | 0x5C
        )
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0
        && let Some(rt) = HOOK_STATE.get()
    {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        // Ignore our own SendInput events (LLKHF_INJECTED = 0x10) so paste never re-triggers.
        if (kb.flags.0 & 0x10) != 0 {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        let (decision, bump_input_seq) = {
            let mut sm = rt.state.lock().unwrap();
            let mods_ok = if is_down && kb.vkCode == sm.binding.key_vk {
                modifiers_match(&sm.binding)
            } else {
                true
            };
            sm.handle_key(kb.vkCode, is_down, is_up, mods_ok, Instant::now())
        };

        if bump_input_seq {
            rt.input_seq.fetch_add(1, Ordering::SeqCst);
        }
        if let Some(ev) = decision.event {
            let _ = rt.tx.send(ev);
        }
        if decision.swallow {
            return LRESULT(1);
        }
    }

    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn hybrid_hold_stops_on_release_and_quick_tap_toggles() {
        let mut sm = HookStateMachine::new(HotkeyBinding::default());
        let t0 = Instant::now();

        let (d1, _) = sm.handle_key(0xA5, true, false, true, t0);
        assert_eq!(d1.event, Some(HotkeyEvent::StartDictation));
        assert!(d1.swallow);
        let (d2, _) = sm.handle_key(0xA5, false, true, true, t0 + Duration::from_millis(300));
        assert_eq!(d2.event, Some(HotkeyEvent::StopDictation));
        assert!(!sm.dictating);
        assert!(!sm.toggled_active);

        let t1 = t0 + Duration::from_secs(1);
        let (d3, _) = sm.handle_key(0xA5, true, false, true, t1);
        assert_eq!(d3.event, Some(HotkeyEvent::StartDictation));
        let (d4, _) = sm.handle_key(0xA5, false, true, true, t1 + Duration::from_millis(80));
        assert_eq!(d4.event, None);
        assert!(sm.toggled_active);

        let (d5, _) = sm.handle_key(0xA5, true, false, true, t1 + Duration::from_millis(500));
        assert_eq!(d5.event, Some(HotkeyEvent::StopDictation));
        assert!(!sm.dictating);
        assert!(!sm.toggled_active);
    }

    #[test]
    fn push_to_talk_only_never_enters_toggle_on_short_press() {
        let binding = HotkeyBinding {
            trigger_mode: HotkeyTriggerMode::PushToTalk,
            ..Default::default()
        };
        let mut sm = HookStateMachine::new(binding);
        let t0 = Instant::now();

        let (d1, _) = sm.handle_key(0xA5, true, false, true, t0);
        assert_eq!(d1.event, Some(HotkeyEvent::StartDictation));
        let (d2, _) = sm.handle_key(0xA5, false, true, true, t0 + Duration::from_millis(50));
        assert_eq!(d2.event, Some(HotkeyEvent::StopDictation));
        assert!(!sm.dictating);
        assert!(!sm.toggled_active);
    }

    #[test]
    fn toggle_only_mode_toggles_on_press() {
        let binding = HotkeyBinding {
            trigger_mode: HotkeyTriggerMode::ToggleToTalk,
            ..Default::default()
        };
        let mut sm = HookStateMachine::new(binding);
        let t0 = Instant::now();

        let (d1, _) = sm.handle_key(0xA5, true, false, true, t0);
        assert_eq!(d1.event, Some(HotkeyEvent::StartDictation));
        let (d2, _) = sm.handle_key(0xA5, false, true, true, t0 + Duration::from_millis(400));
        assert_eq!(d2.event, None);
        assert!(sm.dictating);

        let (d3, _) = sm.handle_key(0xA5, true, false, true, t0 + Duration::from_secs(1));
        assert_eq!(d3.event, Some(HotkeyEvent::StopDictation));
        assert!(!sm.dictating);
    }

    #[test]
    fn pill_click_sync_allows_single_hotkey_tap_to_stop() {
        let mut sm = HookStateMachine::new(HotkeyBinding::default());
        sm.set_dictating(true, true);

        let (d1, _) = sm.handle_key(0xA5, true, false, true, Instant::now());
        assert_eq!(d1.event, Some(HotkeyEvent::StopDictation));
        assert!(!sm.dictating);
        assert!(!sm.toggled_active);
    }

    #[test]
    fn orphan_keyup_never_locks_toggle_and_paused_ignores_keys() {
        let mut sm = HookStateMachine::new(HotkeyBinding::default());
        sm.dictating = true;
        sm.is_key_held = true;
        sm.key_down_at = None;

        let (d1, _) = sm.handle_key(0xA5, false, true, true, Instant::now());
        assert_eq!(d1.event, Some(HotkeyEvent::StopDictation));
        assert!(!sm.toggled_active);

        sm.set_paused(true);
        let (d2, bump) = sm.handle_key(0xA5, true, false, true, Instant::now());
        assert_eq!(d2.event, None);
        assert!(!d2.swallow);
        assert!(!sm.dictating);
        assert!(bump);
    }

    #[test]
    fn update_binding_clears_active_state() {
        let mut sm = HookStateMachine::new(HotkeyBinding::default());
        let t0 = Instant::now();
        let _ = sm.handle_key(0xA5, true, false, true, t0);
        assert!(sm.dictating);

        let new_binding = HotkeyBinding {
            key_vk: 0x78,
            ..Default::default()
        };
        assert_eq!(sm.update_binding(new_binding), Some(HotkeyEvent::CancelDictation));
        assert!(!sm.dictating);
        assert!(!sm.is_key_held);
        assert!(!sm.toggled_active);
    }
}

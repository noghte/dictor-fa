use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use objc2_core_foundation::{
    CFMachPort, CFRunLoop, kCFRunLoopCommonModes, kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};

use crate::hotkey::binding::{
    HotkeyBinding, TriggerMode, VK_CAPITAL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, macos_keycode_to_vk, vk_to_macos_keycode,
};
use crate::hotkey::state::{DictationPhase, HotkeyCommand, HotkeyStateMachine, KeyInputEvent};
use crate::storage::logger::{LogLevel, log_event};

/// Тег пользовательских данных для CGEvent, посылаемых модулем вставки, чтобы tap игнорировал их.
pub const DICTOR_INJECTED_TAG: i64 = 0x4449_4354_4F52; // "DICTOR"

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

/// Проверяет наличие разрешения «Универсальный доступ» (Accessibility) в macOS без модальных диалогов.
pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Открывает раздел «Универсальный доступ» в Системных настройках macOS.
pub fn open_accessibility_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

static HOOK_STATE: Mutex<Option<HookShared>> = Mutex::new(None);
static ACTIVE_TAP_PORT: Mutex<Option<usize>> = Mutex::new(None);
static AX_TRUSTED: AtomicBool = AtomicBool::new(false);
static TAP_NEEDS_RESET: AtomicBool = AtomicBool::new(false);
static TIMEOUT_STREAK: AtomicU32 = AtomicU32::new(0);

struct HookShared {
    sm: HotkeyStateMachine,
    tx: Sender<HotkeyCommand>,
    t0: Instant,
    capture_tx: Option<Sender<(u32, bool)>>,
}

/// Глобальный перехватчик клавиатуры на macOS через `CGEventTap` с авто-подключением после выдачи прав.
pub struct MacosEventTap {
    stop_flag: Arc<AtomicBool>,
    tap_thread: Option<JoinHandle<()>>,
    tick_thread: Option<JoinHandle<()>>,
}

impl MacosEventTap {
    pub fn install(
        binding: HotkeyBinding,
        mode: TriggerMode,
        hold_threshold_ms: u32,
        cmd_tx: Sender<HotkeyCommand>,
    ) -> Result<Self, String> {
        {
            let mut guard = HOOK_STATE.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(HookShared {
                sm: HotkeyStateMachine::new(binding, mode, hold_threshold_ms),
                tx: cmd_tx,
                t0: Instant::now(),
                capture_tx: None,
            });
        }

        let _ = Self::refresh_trust();
        TAP_NEEDS_RESET.store(false, Ordering::Release);
        TIMEOUT_STREAK.store(0, Ordering::Release);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let tap_stop = stop_flag.clone();
        let tap_thread = thread::Builder::new()
            .name("macos-event-tap".into())
            .spawn(move || run_event_tap_loop(tap_stop))
            .map_err(|e| format!("دریافت کلید میانبر آغاز نشد: {e}"))?;

        let tick_stop = stop_flag.clone();
        let tick_thread = thread::Builder::new()
            .name("hotkey-tick".into())
            .spawn(move || run_tick_loop(tick_stop))
            .map_err(|e| format!("زمان‌سنج کلید میانبر آغاز نشد: {e}"))?;

        Ok(Self {
            stop_flag,
            tap_thread: Some(tap_thread),
            tick_thread: Some(tick_thread),
        })
    }

    /// Возвращает последнее известное состояние доверия Accessibility без лишних IPC в `tccd`.
    pub fn is_trusted_cached() -> bool {
        AX_TRUSTED.load(Ordering::Acquire)
    }

    /// Обновляет и возвращает состояние доверия Accessibility.
    pub fn refresh_trust() -> bool {
        let trusted = is_accessibility_trusted();
        AX_TRUSTED.store(trusted, Ordering::Release);
        trusted
    }

    pub fn update_config(binding: HotkeyBinding, mode: TriggerMode, hold_threshold_ms: u32) {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.set_config(binding, mode, hold_threshold_ms);
        }
    }

    pub fn set_paused(paused: bool) {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.set_paused(paused);
            if paused {
                shared.sm.reset_pressed_keys();
            }
        }
    }

    pub fn set_capture_channel(tx: Option<Sender<(u32, bool)>>) {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.set_capturing(tx.is_some());
            shared.sm.reset_pressed_keys();
            shared.capture_tx = tx;
        }
    }

    pub fn abort_recording() {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.abort_recording();
        }
    }

    pub fn hold_finalization() {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.hold_finalization();
        }
    }

    pub fn mark_finalization_done() {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.mark_finalization_done();
        }
    }

    pub fn is_hands_free() -> bool {
        HOOK_STATE.lock().ok().is_some_and(|guard| {
            guard
                .as_ref()
                .is_some_and(|s| matches!(s.sm.phase(), DictationPhase::RecordingHandsFree { .. }))
        })
    }
}

impl Drop for MacosEventTap {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        TAP_NEEDS_RESET.store(true, Ordering::Release);
        if let Ok(mut guard) = HOOK_STATE.lock() {
            *guard = None;
        }
        if let Some(j) = self.tick_thread.take() {
            let _ = j.join();
        }
        if let Some(j) = self.tap_thread.take() {
            let _ = j.join();
        }
    }
}

fn sleep_interruptible(stop: &AtomicBool, total: Duration) {
    let mut waited = Duration::ZERO;
    let step = Duration::from_millis(250);
    while waited < total && !stop.load(Ordering::Acquire) {
        let chunk = (total - waited).min(step);
        thread::sleep(chunk);
        waited += chunk;
    }
}

fn run_tick_loop(stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(30));
        if let Ok(mut guard) = HOOK_STATE.try_lock()
            && let Some(shared) = guard.as_mut()
        {
            let now_ms = shared.t0.elapsed().as_millis() as u64;
            if let Some(cmd) = shared.sm.on_tick(now_ms) {
                let _ = shared.tx.send(cmd);
            }
            shared.sm.sync_stale_idle_keys(|vk| {
                vk_to_macos_keycode(vk).is_some_and(|kc| {
                    CGEventSource::key_state(CGEventSourceStateID::CombinedSessionState, kc)
                })
            });
        }
    }
}

fn run_event_tap_loop(stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Acquire) {
        if !AX_TRUSTED.load(Ordering::Acquire) {
            sleep_interruptible(&stop, Duration::from_millis(1500));
            if stop.load(Ordering::Acquire) {
                break;
            }
            if !MacosEventTap::refresh_trust() {
                continue;
            }
        }

        TAP_NEEDS_RESET.store(false, Ordering::Release);
        TIMEOUT_STREAK.store(0, Ordering::Release);

        let mask: CGEventMask = (1_u64 << CGEventType::KeyDown.0)
            | (1_u64 << CGEventType::KeyUp.0)
            | (1_u64 << CGEventType::FlagsChanged.0);

        let port = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(cg_event_tap_callback),
                std::ptr::null_mut(),
            )
        };

        let Some(port) = port else {
            AX_TRUSTED.store(false, Ordering::Release);
            log_event(
                LogLevel::Warn,
                "hotkey",
                "CGEventTapCreate returned null; waiting for Accessibility trust",
            );
            sleep_interruptible(&stop, Duration::from_millis(1000));
            continue;
        };

        let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
            log_event(LogLevel::Error, "hotkey", "CFMachPortCreateRunLoopSource failed");
            CFMachPort::invalidate(&port);
            sleep_interruptible(&stop, Duration::from_millis(500));
            continue;
        };
        let Some(rl) = CFRunLoop::current() else {
            CFMachPort::invalidate(&port);
            sleep_interruptible(&stop, Duration::from_millis(500));
            continue;
        };

        if let Ok(mut slot) = ACTIVE_TAP_PORT.lock() {
            *slot = Some((&*port as *const CFMachPort) as usize);
        }

        rl.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        CGEvent::tap_enable(&port, true);

        // Активный цикл не опрашивает tccd на каждом тике; при отзыве прав
        // macOS пришлёт TapDisabledByUserInput и выставит TAP_NEEDS_RESET.
        while !stop.load(Ordering::Acquire) && !TAP_NEEDS_RESET.load(Ordering::Acquire) {
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.5, false);
        }

        if let Ok(mut slot) = ACTIVE_TAP_PORT.lock() {
            *slot = None;
        }
        CGEvent::tap_enable(&port, false);
        rl.remove_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        CFMachPort::invalidate(&port);

        if TAP_NEEDS_RESET.swap(false, Ordering::AcqRel) && !stop.load(Ordering::Acquire) {
            let _ = MacosEventTap::refresh_trust();
            sleep_interruptible(&stop, Duration::from_millis(250));
        }
    }
}

/// Определяет нажатие/отпускание модификатора на macOS по device-dependent и общим битам `CGEventFlags`.
pub fn modifier_is_down_from_flags(vk: u32, raw_flags: u64) -> Option<bool> {
    // Биты IOKit NX_DEVICEL*KEYMASK / NX_DEVICER*KEYMASK в младших 16 битах CGEventFlags.
    let (dev_bit, other_bit, generic_bit) = match vk {
        VK_LCONTROL => (0x0000_0001_u64, 0x0000_2000_u64, CGEventFlags::MaskControl.0),
        VK_RCONTROL => (0x0000_2000_u64, 0x0000_0001_u64, CGEventFlags::MaskControl.0),
        VK_LSHIFT => (0x0000_0002_u64, 0x0000_0004_u64, CGEventFlags::MaskShift.0),
        VK_RSHIFT => (0x0000_0004_u64, 0x0000_0002_u64, CGEventFlags::MaskShift.0),
        VK_LWIN => (0x0000_0008_u64, 0x0000_0010_u64, CGEventFlags::MaskCommand.0),
        VK_RWIN => (0x0000_0010_u64, 0x0000_0008_u64, CGEventFlags::MaskCommand.0),
        VK_LMENU => (0x0000_0020_u64, 0x0000_0040_u64, CGEventFlags::MaskAlternate.0),
        VK_RMENU => (0x0000_0040_u64, 0x0000_0020_u64, CGEventFlags::MaskAlternate.0),
        VK_CAPITAL => {
            return Some((raw_flags & CGEventFlags::MaskAlphaShift.0) != 0);
        }
        _ => return None,
    };

    if (raw_flags & dev_bit) != 0 {
        Some(true)
    } else if (raw_flags & generic_bit) != 0 && (raw_flags & other_bit) == 0 {
        // Запасная ветка для виртуальных клавиатур без device-dependent флагов.
        Some(true)
    } else {
        Some(false)
    }
}

unsafe extern "C-unwind" fn cg_event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    _user_info: *mut c_void,
) -> *mut CGEvent {
    let ev_ref = unsafe { event.as_ref() };

    if event_type == CGEventType::TapDisabledByUserInput {
        if let Ok(mut guard) = HOOK_STATE.try_lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.reset_pressed_keys();
        }
        TAP_NEEDS_RESET.store(true, Ordering::Release);
        return event.as_ptr();
    }

    if event_type == CGEventType::TapDisabledByTimeout {
        if let Ok(mut guard) = HOOK_STATE.try_lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.reset_pressed_keys();
        }
        let streak = TIMEOUT_STREAK.fetch_add(1, Ordering::AcqRel) + 1;
        if streak <= 3 {
            if let Ok(slot) = ACTIVE_TAP_PORT.try_lock()
                && let Some(addr) = *slot
            {
                let port = unsafe { &*(addr as *const CFMachPort) };
                CGEvent::tap_enable(port, true);
            }
        } else {
            TAP_NEEDS_RESET.store(true, Ordering::Release);
        }
        return event.as_ptr();
    }

    TIMEOUT_STREAK.store(0, Ordering::Release);

    let user_data = CGEvent::integer_value_field(Some(ev_ref), CGEventField::EventSourceUserData);
    let is_injected = user_data == DICTOR_INJECTED_TAG;
    if is_injected {
        return event.as_ptr();
    }

    let keycode =
        CGEvent::integer_value_field(Some(ev_ref), CGEventField::KeyboardEventKeycode) as u16;
    let Some(vk) = macos_keycode_to_vk(keycode) else {
        return event.as_ptr();
    };

    let is_flags_changed = event_type == CGEventType::FlagsChanged;
    let is_down = match event_type {
        CGEventType::KeyDown => true,
        CGEventType::KeyUp => false,
        CGEventType::FlagsChanged => {
            let flags = CGEvent::flags(Some(ev_ref)).0;
            let Some(down) = modifier_is_down_from_flags(vk, flags) else {
                return event.as_ptr();
            };
            down
        }
        _ => return event.as_ptr(),
    };

    let mut suppress = false;
    if let Ok(mut guard) = HOOK_STATE.try_lock()
        && let Some(shared) = guard.as_mut()
    {
        if let Some(cap_tx) = &shared.capture_tx {
            let _ = cap_tx.send((vk, is_down));
            if !is_flags_changed {
                suppress = true;
            }
        } else {
            let now_ms = shared.t0.elapsed().as_millis() as u64;
            let outcome = shared.sm.handle(KeyInputEvent {
                vk,
                is_down,
                is_injected: false,
                now_ms,
            });
            if let Some(cmd) = outcome.command {
                let _ = shared.tx.send(cmd);
            }
            // На macOS подавляем только обычные клавиши (Esc при отмене, Space/F-клавиши и т.д.);
            // события FlagsChanged всегда пропускаем дальше, чтобы не нарушить состояние модификаторов ОС.
            if !is_flags_changed {
                suppress = outcome.suppress_key;
            }
        }
    }

    if suppress {
        std::ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_left_and_right_modifiers_from_device_flags() {
        assert_eq!(
            modifier_is_down_from_flags(VK_LMENU, CGEventFlags::MaskAlternate.0 | 0x20),
            Some(true)
        );
        assert_eq!(
            modifier_is_down_from_flags(VK_RMENU, CGEventFlags::MaskAlternate.0 | 0x20),
            Some(false)
        );
        assert_eq!(
            modifier_is_down_from_flags(VK_LWIN, CGEventFlags::MaskCommand.0 | 0x08),
            Some(true)
        );
        assert_eq!(
            modifier_is_down_from_flags(VK_LWIN, 0),
            Some(false)
        );
    }
}

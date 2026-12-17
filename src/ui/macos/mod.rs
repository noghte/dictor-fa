pub mod import;
pub mod overlay;
pub mod settings;
pub mod tray;
pub mod widgets;

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString, NSTimer};

use crate::app::coordinator::AppCoordinator;
use crate::app::single_instance::SingleInstanceGuard;
use crate::asr::engine::AsrEngine;

#[derive(Clone, Copy)]
pub struct WakeHandle;

impl WakeHandle {
    pub fn post(self) {
        DispatchQueue::main().exec_async(|| {
            COORDINATOR.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut()
                    && let Some(app) = guard.as_mut()
                {
                    app.drain_and_sync();
                }
            });
        });
    }
}

thread_local! {
    static COORDINATOR: RefCell<Option<Box<AppCoordinator>>> = const { RefCell::new(None) };
    static DOCK_REGULAR: Cell<bool> = const { Cell::new(false) };
    static SHOULD_QUIT: Cell<bool> = const { Cell::new(false) };
}

/// Динамически переключает отображение в Dock:
/// `Regular`, пока открыты Настройки или Импорт; `Accessory` (только строка меню) в фоне.
pub fn sync_dock_visibility(any_window_visible: bool, mtm: MainThreadMarker) {
    DOCK_REGULAR.with(|cell| {
        if cell.get() == any_window_visible {
            return;
        }
        let app = NSApplication::sharedApplication(mtm);
        let policy = if any_window_visible {
            NSApplicationActivationPolicy::Regular
        } else {
            NSApplicationActivationPolicy::Accessory
        };
        if app.setActivationPolicy(policy) {
            cell.set(any_window_visible);
            if any_window_visible {
                app.activate();
            }
        }
    });
}

struct TimerDriverIvars {
    ax_ticks: Cell<u32>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TimerDriverIvars]
    struct TimerDriver;

    unsafe impl NSObjectProtocol for TimerDriver {}

    impl TimerDriver {
        #[unsafe(method(onTick:))]
        fn on_tick(&self, timer: &NSTimer) {
            if SHOULD_QUIT.with(|q| q.get()) {
                timer.invalidate();
                COORDINATOR.with(|slot| {
                    *slot.borrow_mut() = None;
                });
                let mtm = MainThreadMarker::from(self);
                NSApplication::sharedApplication(mtm).terminate(None);
                return;
            }
            let count = self.ivars().ax_ticks.get().wrapping_add(1);
            self.ivars().ax_ticks.set(count);
            let check_ax = count.is_multiple_of(30);
            COORDINATOR.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut()
                    && let Some(app) = guard.as_mut()
                {
                    app.on_tick_macos(check_ax);
                }
            });
        }
    }
);

impl TimerDriver {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TimerDriverIvars {
            ax_ticks: Cell::new(0),
        });
        unsafe { msg_send![super(this), init] }
    }
}

pub fn show_about(hotkey: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("دیکتور"));
    alert.setInformativeText(&NSString::from_str(&format!(
        "نسخهٔ {}\nتبدیل گفتار فارسی به متن، کاملاً آفلاین.\nبرای دیکته، {hotkey} را بزنید.\nبرنامهٔ اصلی: Mikhail Sokolskii و TinyASR Desktop (sefga)\nسازگارسازی فارسی: Nassami1\nموتور گفتار: dkaraush/tinyasr\nنسخهٔ مک فارسی: payman21\nمجوز: GPL-3.0-or-later\n{}",
        crate::update::current_version(),
        crate::update::REPO_URL
    )));
    alert.addButtonWithTitle(&NSString::from_str("باشه"));
    NSApplication::sharedApplication(mtm).activate();
    alert.runModal();
}

pub fn request_quit() {
    SHOULD_QUIT.with(|q| q.set(true));
    WakeHandle.post();
}

pub fn run_macos_application(
    engine: AsrEngine,
    instance_guard: &SingleInstanceGuard,
) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("NSApplication must start on the main thread")?;
    let ns_app = NSApplication::sharedApplication(mtm);
    ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let mut coordinator = AppCoordinator::new_macos(engine, mtm)?;
    coordinator.on_startup();
    coordinator.sync_macos_dock();

    COORDINATOR.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(coordinator));
    });

    instance_guard.set_show_settings_handler(Arc::new(|| {
        DispatchQueue::main().exec_async(|| {
            COORDINATOR.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut()
                    && let Some(app) = guard.as_mut()
                {
                    app.show_settings_from_ipc();
                }
            });
        });
    }));

    let driver = TimerDriver::new(mtm);
    let _timer = unsafe {
        NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
            0.033,
            &driver as &AnyObject,
            sel!(onTick:),
            None,
            true,
        )
    };

    ns_app.run();
    COORDINATOR.with(|slot| {
        *slot.borrow_mut() = None;
    });
    Ok(())
}

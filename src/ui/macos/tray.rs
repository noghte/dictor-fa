use std::cell::RefCell;
use std::rc::Rc;

use crossbeam_channel::Sender;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSControlStateValueOff, NSControlStateValueOn, NSImage, NSMenu, NSMenuDelegate, NSMenuItem,
    NSStatusBar, NSStatusItem, NSUserInterfaceLayoutDirection, NSVariableStatusItemLength,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

use crate::clipboard::paste::copy_text_to_clipboard;
use crate::storage::history::HistoryItem;
use crate::ui::icon::{IconState, create_macos_status_image, create_macos_status_image_with_badge};
use crate::update::UpdateStatus;

const CMD_OPEN_SETTINGS: isize = 1001;
const CMD_TOGGLE_PAUSE: isize = 1002;
const CMD_EXIT: isize = 1003;
const CMD_OPEN_RECORDINGS: isize = 1004;
const CMD_RECOVER_RECORDING: isize = 1005;
const CMD_IMPORT_AUDIO: isize = 1006;
const CMD_TRIGGER_UPDATE: isize = 1007;
const CMD_PILL_TEST: isize = 1008;
const CMD_ABOUT: isize = 1009;
const CMD_HISTORY_BASE: isize = 2000;

pub enum TrayAction {
    OpenSettings,
    TogglePause,
    CopyHistory(usize),
    OpenRecordings,
    RecoverRecording,
    ImportAudio,
    TriggerUpdate,
    ShowPillTest,
    About,
    Exit,
}

struct TrayShared {
    paused: bool,
    history: Vec<HistoryItem>,
    update_status: UpdateStatus,
    action_tx: Sender<TrayAction>,
    wake: crate::ui::macos::WakeHandle,
}

struct MenuTargetIvars {
    shared: Rc<RefCell<TrayShared>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = MenuTargetIvars]
    struct DictorMenuTarget;

    unsafe impl NSObjectProtocol for DictorMenuTarget {}

    unsafe impl NSMenuDelegate for DictorMenuTarget {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            let mtm = MainThreadMarker::from(self);
            rebuild_menu(menu, self, &self.ivars().shared.borrow(), mtm);
        }
    }

    impl DictorMenuTarget {
        #[unsafe(method(onMenuItem:))]
        fn on_menu_item(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            let shared = self.ivars().shared.borrow();
            let action = match tag {
                CMD_TRIGGER_UPDATE => Some(TrayAction::TriggerUpdate),
                CMD_OPEN_SETTINGS => Some(TrayAction::OpenSettings),
                CMD_IMPORT_AUDIO => Some(TrayAction::ImportAudio),
                CMD_OPEN_RECORDINGS => Some(TrayAction::OpenRecordings),
                CMD_RECOVER_RECORDING => Some(TrayAction::RecoverRecording),
                CMD_TOGGLE_PAUSE => Some(TrayAction::TogglePause),
                CMD_EXIT => Some(TrayAction::Exit),
                CMD_PILL_TEST => Some(TrayAction::ShowPillTest),
                CMD_ABOUT => Some(TrayAction::About),
                t if t >= CMD_HISTORY_BASE => {
                    let idx = (t - CMD_HISTORY_BASE) as usize;
                    if let Some(item) = shared.history.get(idx) {
                        let _ = copy_text_to_clipboard(&item.text);
                    }
                    Some(TrayAction::CopyHistory(idx))
                }
                _ => None,
            };
            if let Some(act) = action {
                let _ = shared.action_tx.send(act);
                shared.wake.post();
            }
        }
    }
);

impl DictorMenuTarget {
    fn new(shared: Rc<RefCell<TrayShared>>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(MenuTargetIvars { shared });
        unsafe { msg_send![super(this), init] }
    }
}

fn truncate_preview(s: &str, max_chars: usize) -> String {
    let clean = s.replace(['\r', '\n'], " ");
    let mut chars = clean.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}

fn add_item(
    menu: &NSMenu,
    title: &str,
    tag: isize,
    target: &DictorMenuTarget,
    enabled: bool,
    checked: bool,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    let ns_title = NSString::from_str(title);
    let empty = NSString::from_str("");
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &ns_title,
            Some(sel!(onMenuItem:)),
            &empty,
        )
    };
    unsafe { item.setTarget(Some(target)) };
    item.setTag(tag);
    item.setEnabled(enabled);
    item.setState(if checked {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
    menu.addItem(&item);
    item
}

fn rebuild_menu(
    menu: &NSMenu,
    target: &DictorMenuTarget,
    shared: &TrayShared,
    mtm: MainThreadMarker,
) {
    menu.removeAllItems();
    menu.setUserInterfaceLayoutDirection(NSUserInterfaceLayoutDirection::RightToLeft);

    if let Some(update_label) = shared.update_status.tray_menu_label() {
        add_item(
            menu,
            &update_label,
            CMD_TRIGGER_UPDATE,
            target,
            true,
            false,
            mtm,
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }

    add_item(
        menu,
        "تنظیمات…",
        CMD_OPEN_SETTINGS,
        target,
        true,
        false,
        mtm,
    );
    add_item(
        menu,
        "رونویسی فایل صوتی…",
        CMD_IMPORT_AUDIO,
        target,
        true,
        false,
        mtm,
    );

    let sub_title = NSString::from_str("عبارت‌های اخیر (برای کپی)");
    let empty = NSString::from_str("");
    let history_root = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &sub_title,
            None,
            &empty,
        )
    };
    let sub_menu = NSMenu::new(mtm);
    sub_menu.setAutoenablesItems(false);
    sub_menu.setUserInterfaceLayoutDirection(NSUserInterfaceLayoutDirection::RightToLeft);
    if shared.history.is_empty() {
        let placeholder_title = NSString::from_str("(هنوز خالی است)");
        let placeholder = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &placeholder_title,
                None,
                &empty,
            )
        };
        placeholder.setEnabled(false);
        sub_menu.addItem(&placeholder);
    } else {
        for (idx, entry) in shared.history.iter().enumerate().take(10) {
            let preview = truncate_preview(&entry.text, 52);
            add_item(
                &sub_menu,
                &preview,
                CMD_HISTORY_BASE + idx as isize,
                target,
                true,
                false,
                mtm,
            );
        }
    }
    history_root.setSubmenu(Some(&sub_menu));
    menu.addItem(&history_root);

    add_item(
        menu,
        "باز کردن پوشهٔ ضبط‌ها",
        CMD_OPEN_RECORDINGS,
        target,
        true,
        false,
        mtm,
    );
    add_item(
        menu,
        "رونویسی آخرین ضبط ناتمام",
        CMD_RECOVER_RECORDING,
        target,
        true,
        false,
        mtm,
    );
    add_item(
        menu,
        "توقف موقت کلید میانبر",
        CMD_TOGGLE_PAUSE,
        target,
        true,
        shared.paused,
        mtm,
    );
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(menu, "آزمایش نشانگر شناور", CMD_PILL_TEST, target, true, false, mtm);
    add_item(menu, "دربارهٔ دیکتور", CMD_ABOUT, target, true, false, mtm);
    add_item(menu, "خروج", CMD_EXIT, target, true, false, mtm);
}

pub struct TrayController {
    status_item: Retained<NSStatusItem>,
    _menu: Retained<NSMenu>,
    _target: Retained<DictorMenuTarget>,
    shared: Rc<RefCell<TrayShared>>,
    current_state: IconState,
    icon_idle: Retained<NSImage>,
    icon_idle_update: Retained<NSImage>,
    icon_listening: Retained<NSImage>,
    icon_paused: Retained<NSImage>,
    mtm: MainThreadMarker,
}

impl TrayController {
    pub fn install(
        action_tx: Sender<TrayAction>,
        wake: crate::ui::macos::WakeHandle,
        mtm: MainThreadMarker,
    ) -> Result<Self, String> {
        let icon_idle = create_macos_status_image(IconState::Idle)?;
        let icon_idle_update = create_macos_status_image_with_badge(IconState::Idle, true)?;
        let icon_listening = create_macos_status_image(IconState::Listening)?;
        let icon_paused = create_macos_status_image(IconState::Paused)?;

        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = status_item.button(mtm) {
            button.setImage(Some(&icon_idle));
            let tip = NSString::from_str("دیکتور — آمادهٔ دیکته");
            button.setToolTip(Some(&tip));
        }

        let shared = Rc::new(RefCell::new(TrayShared {
            paused: false,
            history: Vec::new(),
            update_status: UpdateStatus::Idle,
            action_tx,
            wake,
        }));
        let target = DictorMenuTarget::new(shared.clone(), mtm);
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        rebuild_menu(&menu, &target, &shared.borrow(), mtm);
        status_item.setMenu(Some(&menu));

        Ok(Self {
            status_item,
            _menu: menu,
            _target: target,
            shared,
            current_state: IconState::Idle,
            icon_idle,
            icon_idle_update,
            icon_listening,
            icon_paused,
            mtm,
        })
    }

    pub fn set_state(&mut self, state: IconState, hotkey_label: &str) {
        self.current_state = state;
        let paused = state == IconState::Paused;
        let has_badge = {
            let mut sh = self.shared.borrow_mut();
            sh.paused = paused;
            sh.update_status.has_tray_badge()
        };
        let (image, tip) = match state {
            IconState::Idle => {
                if has_badge {
                    let tip = match self.shared.borrow().update_status.available_target() {
                        Some(target) => format!("دیکتور — نسخهٔ جدید {}", target.tag),
                        None => "دیکتور — در حال به‌روزرسانی…".to_string(),
                    };
                    (&self.icon_idle_update, tip)
                } else {
                    (&self.icon_idle, format!("دیکتور — {hotkey_label} را بزنید"))
                }
            }
            IconState::Listening => (&self.icon_listening, "دیکتور — در حال ضبط…".to_string()),
            IconState::Paused => (&self.icon_paused, "دیکتور — متوقف".to_string()),
        };
        if let Some(button) = self.status_item.button(self.mtm) {
            button.setImage(Some(image));
            let tip_ns = NSString::from_str(&tip);
            button.setToolTip(Some(&tip_ns));
        }
    }

    pub fn set_update_status(&mut self, status: &UpdateStatus, hotkey_label: &str) {
        self.shared.borrow_mut().update_status = status.clone();
        self.set_state(self.current_state, hotkey_label);
    }

    pub fn set_history(&mut self, items: &[HistoryItem]) {
        self.shared.borrow_mut().history = items.to_vec();
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.status_item);
    }
}

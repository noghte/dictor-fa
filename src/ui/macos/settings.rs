use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use crossbeam_channel::Sender;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSColor, NSControlStateValueOff, NSControlStateValueOn,
    NSBorderType, NSFont, NSMenu, NSMenuItem, NSScrollView, NSTextAlignment, NSTextField, NSTextView,
    NSUserInterfaceLayoutDirection, NSWindow, NSWindowDelegate, NSWindowStyleMask, NSWritingDirection,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSString};

use crate::audio::capture::{AudioInputDeviceInfo, list_input_devices};
use crate::storage::config::{UserConfig};
use crate::ui::macos::widgets::{
    DictorBadgeView, DictorButtonView, DictorCardView, DictorDropView,
    DictorMeterView, DictorProgressView, DictorSelectorView, DictorSwitchView,
    DictorTextBoxBgView, mirror_subviews,
    MacButtonStyle, MacIconKind, add_label, add_styled_label, current_palette, rect,
    style_window_chrome,
};
use crate::ui::theme::{
    SettingsLayoutMetrics, smooth_level,
};
use crate::update::UpdateStatus;


#[derive(Clone, Debug)]
pub enum SettingsAction {
    ConfigUpdated(UserConfig),
    ToggleMicTest(bool),
    MinimizedToTray,
    ExitRequested,
    OpenImport,
    DroppedAudio(Result<PathBuf, String>),
    CheckUpdates,
    InstallUpdate,
    OpenReleaseNotes,
    DictateHold(bool),
    DictateCopy,
}

struct SettingsState {
    config: UserConfig,
    devices: Vec<AudioInputDeviceInfo>,
    mic_testing: bool,
    mic_level_smooth: f32,
    update_status: UpdateStatus,
    action_tx: Sender<SettingsAction>,
    wake: crate::ui::macos::WakeHandle,
    mtm: MainThreadMarker,

    window: Retained<NSWindow>,
    lbl_banner: Retained<NSTextField>,
    lbl_dictate_status: Retained<NSTextField>,
    dictate_view: Retained<NSTextView>,
    sel_mic: Retained<DictorSelectorView>,
    meter_mic: Retained<DictorMeterView>,
    btn_mic_test: Retained<DictorButtonView>,
    sw_live: Retained<DictorSwitchView>,
    sw_sound: Retained<DictorSwitchView>,
    sw_autostart: Retained<DictorSwitchView>,
    sw_auto_updates: Retained<DictorSwitchView>,
    lbl_update_status: Retained<NSTextField>,
    progress_update: Retained<DictorProgressView>,
    btn_update: Retained<DictorButtonView>,
    btn_release_notes: Retained<DictorButtonView>,
}

struct SettingsTargetIvars {
    state: RefCell<Option<Rc<RefCell<SettingsState>>>>,
}

type SharedSettingsState = Rc<RefCell<Option<Rc<RefCell<SettingsState>>>>>;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SettingsTargetIvars]
    struct SettingsTarget;

    unsafe impl NSObjectProtocol for SettingsTarget {}

    unsafe impl NSWindowDelegate for SettingsTarget {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            if let Some(st_rc) = self.ivars().state.borrow().as_ref() {
                let st = st_rc.borrow();
                let _ = st.action_tx.send(SettingsAction::MinimizedToTray);
                st.wake.post();
            }
            false
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            if let Some(st_rc) = self.ivars().state.borrow().as_ref()
                && let Ok(st) = st_rc.try_borrow()
            {
                let palette = current_palette(st.mtm);
                style_window_chrome(&st.window, &palette);
            }
        }

    }

    impl SettingsTarget {
        #[unsafe(method(onSelectMic:))]
        fn on_select_mic(&self, sender: &NSMenuItem) {
            let Some(st_rc) = self.ivars().state.borrow().as_ref().cloned() else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            let tag = sender.tag();
            st.config.input_device_id = if tag <= 0 {
                None
            } else {
                st.devices.get((tag - 1) as usize).map(|d| d.id.clone())
            };
            let mic_label = selected_mic_label(&st);
            st.sel_mic.set_title(&mic_label);
            emit_config_update(&st);
        }
    }
);

impl SettingsTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SettingsTargetIvars {
            state: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }
}

pub struct SettingsWindow {
    window: Retained<NSWindow>,
    _target: Retained<SettingsTarget>,
    state: Rc<RefCell<SettingsState>>,
    state_slot: SharedSettingsState,
    mtm: MainThreadMarker,
}

impl SettingsWindow {
    pub fn create(
        initial_config: UserConfig,
        action_tx: Sender<SettingsAction>,
        wake: crate::ui::macos::WakeHandle,
        mtm: MainThreadMarker,
    ) -> Result<Self, String> {
        let w = SettingsLayoutMetrics::WIDTH as f64; // 460
        let h = 646.0_f64;
        let pad = SettingsLayoutMetrics::PAD_X as f64;
        let cw = w - pad * 2.0; // 428
        let r_card = SettingsLayoutMetrics::CARD_RADIUS as f64;

        let style =
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.0, 0.0, w, h),
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        window.setTitle(&NSString::from_str("دیکتور — تنظیمات"));
        unsafe { window.setReleasedWhenClosed(false) };
        window.center();
        style_window_chrome(&window, &current_palette(mtm));

        let target = SettingsTarget::new(mtm);
        window.setDelegate(Some(ProtocolObject::from_ref(&*target)));

        let drop_tx = action_tx.clone();
        let drop_wake = wake;
        let content = DictorDropView::new(
            rect(0.0, 0.0, w, h),
            Some(Box::new(move |res| {
                let _ = drop_tx.send(SettingsAction::DroppedAudio(res));
                drop_wake.post();
            })),
            mtm,
        );
        window.setContentView(Some(&content));

        let state_slot: SharedSettingsState = Rc::new(RefCell::new(None));

        let badge = DictorBadgeView::new(rect(pad, 12.0, 32.0, 32.0), mtm);
        content.addSubview(&badge);
        add_styled_label(&content, "دیکتور", rect(pad + 42.0, 9.0, 200.0, 20.0), 15.5, true, false, false, mtm);
        let lbl_banner = add_styled_label(&content, "", rect(pad + 42.0, 29.0, cw - 42.0, 16.0), 11.5, false, true, false, mtm);

        add_styled_label(&content, "صدا و تاریخچهٔ دیکته در فایل ذخیره نمی‌شوند.", rect(pad, 50.0, cw, 26.0), 12.0, false, true, true, mtm);
        // Карточка 1: Диктовка
        let card1 = DictorCardView::new(rect(pad, 82.0, cw, 110.0), r_card, mtm);
        content.addSubview(&card1);
        add_styled_label(&card1, "دیکته", rect(12.0, 8.0, 200.0, 16.0), 11.0, true, true, false, mtm);

        add_styled_label(&card1, "از منوی دیکتور «شروع دیکته» را انتخاب کنید.", rect(12.0, 32.0, cw - 24.0, 24.0), 13.0, false, true, false, mtm);
        add_styled_label(&card1, "با پایان دیکته متن کپی می‌شود. با ⌘V آن را بچسبانید.", rect(12.0, 65.0, cw - 24.0, 24.0), 13.0, false, true, false, mtm);

        // Карточка 2: Микрофон
        let card2 = DictorCardView::new(rect(pad, 202.0, cw, 96.0), r_card, mtm);
        content.addSubview(&card2);
        add_styled_label(&card2, "میکروفون", rect(12.0, 8.0, 200.0, 16.0), 11.0, true, true, false, mtm);

        let slot_mic = state_slot.clone();
        let target_mic = target.clone();
        let sel_mic = DictorSelectorView::new(
            rect(12.0, 28.0, cw - 24.0, 30.0),
            "پیش‌فرض سیستم",
            Box::new(move |view, event| {
                if let Some(st_rc) = slot_mic.borrow().as_ref() {
                    // The popup synchronously calls on_select_mic, which mutably borrows state.
                    let menu = {
                        let st = st_rc.borrow();
                        build_mic_menu(&st, &target_mic, st.mtm)
                    };
                    NSMenu::popUpContextMenu_withEvent_forView(&menu, event, view);
                }
            }),
            mtm,
        );
        card2.addSubview(&sel_mic);

        add_styled_label(&card2, "صدا", rect(12.0, 64.0, 56.0, 22.0), 13.0, false, true, false, mtm);
        let meter_mic = DictorMeterView::new(rect(72.0, 70.0, cw - 186.0, 10.0), mtm);
        card2.addSubview(&meter_mic);

        let slot_test = state_slot.clone();
        let btn_mic_test = DictorButtonView::new(
            rect(cw - 108.0, 62.0, 96.0, 26.0),
            "آزمایش",
            MacButtonStyle::Secondary,
            None,
            Box::new(move || {
                if let Some(st_rc) = slot_test.borrow().as_ref() {
                    let mut st = st_rc.borrow_mut();
                    st.mic_testing = !st.mic_testing;
                    st.btn_mic_test.set_title(if st.mic_testing { "توقف" } else { "آزمایش" });
                    st.btn_mic_test.set_style(if st.mic_testing {
                        MacButtonStyle::Primary
                    } else {
                        MacButtonStyle::Secondary
                    });
                    if !st.mic_testing {
                        st.mic_level_smooth = 0.0;
                        st.meter_mic.set_level(0.0, false);
                    }
                    let _ = st.action_tx.send(SettingsAction::ToggleMicTest(st.mic_testing));
                    st.wake.post();
                }
            }),
            mtm,
        );
        card2.addSubview(&btn_mic_test);

        // Dictate inside the app: hold the button, speak, release.
        let card_dict = DictorCardView::new(rect(pad, 308.0, cw, 170.0), r_card, mtm);
        content.addSubview(&card_dict);
        add_styled_label(&card_dict, "دیکته در همین پنجره", rect(12.0, 8.0, 200.0, 16.0), 11.0, true, true, false, mtm);
        let lbl_dictate_status = add_styled_label(&card_dict, "", rect(12.0, 140.0, cw - 24.0, 18.0), 11.5, false, true, false, mtm);
        let text_bg = DictorTextBoxBgView::new(rect(12.0, 30.0, cw - 24.0, 68.0), mtm);
        card_dict.addSubview(&text_bg);
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(8.0, 4.0, cw - 40.0, 60.0));
        scroll.setHasVerticalScroller(true);
        scroll.setBorderType(NSBorderType::NoBorder);
        scroll.setDrawsBackground(false);
        let dictate_view = NSTextView::initWithFrame(NSTextView::alloc(mtm), rect(0.0, 0.0, cw - 40.0, 60.0));
        dictate_view.setEditable(false);
        dictate_view.setSelectable(true);
        dictate_view.setDrawsBackground(false);
        dictate_view.setTextColor(Some(&NSColor::labelColor()));
        dictate_view.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        dictate_view.setAlignment(NSTextAlignment::Right);
        dictate_view.setBaseWritingDirection(NSWritingDirection::RightToLeft);
        scroll.setDocumentView(Some(&dictate_view));
        text_bg.addSubview(&scroll);

        let btn_hold = DictorButtonView::new(
            rect(12.0, 106.0, 190.0, 30.0),
            "نگه دارید و صحبت کنید",
            MacButtonStyle::Primary,
            Some(MacIconKind::Mic),
            Box::new(|| {}),
            mtm,
        );
        let slot_hold = state_slot.clone();
        btn_hold.set_hold_handler(Box::new(move |down| {
            if let Some(st_rc) = slot_hold.borrow().as_ref() {
                let st = st_rc.borrow();
                let _ = st.action_tx.send(SettingsAction::DictateHold(down));
                st.wake.post();
            }
        }));
        card_dict.addSubview(&btn_hold);
        let slot_copy = state_slot.clone();
        let btn_copy = DictorButtonView::new(
            rect(cw - 108.0, 106.0, 96.0, 30.0),
            "کپی",
            MacButtonStyle::Secondary,
            Some(MacIconKind::Copy),
            Box::new(move || {
                if let Some(st_rc) = slot_copy.borrow().as_ref() {
                    let st = st_rc.borrow();
                    let _ = st.action_tx.send(SettingsAction::DictateCopy);
                    st.wake.post();
                }
            }),
            mtm,
        );
        card_dict.addSubview(&btn_copy);

        // Карточка 3: Система и обновления
        let card3 = DictorCardView::new(rect(pad, 488.0, cw, 104.0), r_card, mtm);
        content.addSubview(&card3);
        add_styled_label(&card3, "سیستم", rect(12.0, 8.0, 240.0, 16.0), 11.0, true, true, false, mtm);

        let make_switch = |y: f64, label: &str, on: bool, cb: Box<dyn Fn(bool)>| -> Retained<DictorSwitchView> {
            add_label(&card3, label, rect(12.0, y + 1.0, cw - 70.0, 20.0), false, mtm);
            let sw = DictorSwitchView::new(rect(cw - 50.0, y, 38.0, 20.0), on, cb, mtm);
            card3.addSubview(&sw);
            sw
        };

        let slot1 = state_slot.clone();
        let sw_live = make_switch(
            29.0,
            "نمایش زندهٔ متن در نشانگر شناور",
            initial_config.show_live_text,
            Box::new(move |on| {
                if let Some(rc) = slot1.borrow().as_ref() {
                    let mut st = rc.borrow_mut();
                    st.config.show_live_text = on;
                    emit_config_update(&st);
                }
            }),
        );
        let slot2 = state_slot.clone();
        let sw_sound = make_switch(
            54.0,
            "صدای شروع و پایان ضبط",
            initial_config.sound_cues,
            Box::new(move |on| {
                if let Some(rc) = slot2.borrow().as_ref() {
                    let mut st = rc.borrow_mut();
                    st.config.sound_cues = on;
                    emit_config_update(&st);
                }
            }),
        );
        let slot3 = state_slot.clone();
        let sw_autostart = make_switch(
            79.0,
            "اجرا هنگام ورود به مک",
            initial_config.autostart,
            Box::new(move |on| {
                if let Some(rc) = slot3.borrow().as_ref() {
                    let mut st = rc.borrow_mut();
                    st.config.autostart = on;
                    emit_config_update(&st);
                }
            }),
        );
        let slot4 = state_slot.clone();
        let sw_auto_updates = DictorSwitchView::new(
            rect(cw - 50.0, 104.0, 38.0, 20.0),
            initial_config.auto_check_updates,
            Box::new(move |on: bool| {
                if let Some(rc) = slot4.borrow().as_ref() {
                    let mut st = rc.borrow_mut();
                    st.config.auto_check_updates = on;
                    emit_config_update(&st);
                }
            }),
            mtm,
        );
        card3.addSubview(&sw_auto_updates);

        let lbl_update_status = add_styled_label(&card3, "", rect(12.0, 134.0, 224.0, 18.0), 11.5, false, true, false, mtm);
        let progress_update = DictorProgressView::new(rect(12.0, 155.0, 224.0, 4.0), mtm);
        progress_update.setHidden(true);
        card3.addSubview(&progress_update);

        let slot_upd = state_slot.clone();
        let btn_update = DictorButtonView::new(
            rect(cw - 184.0, 132.0, 90.0, 22.0),
            "آزمایش",
            MacButtonStyle::Subtle,
            None,
            Box::new(move || {
                if let Some(st_rc) = slot_upd.borrow().as_ref() {
                    let st = st_rc.borrow();
                    if !st.update_status.is_busy() {
                        let act = if st.update_status.available_target().is_some() {
                            SettingsAction::InstallUpdate
                        } else {
                            SettingsAction::CheckUpdates
                        };
                        let _ = st.action_tx.send(act);
                        st.wake.post();
                    }
                }
            }),
            mtm,
        );
        card3.addSubview(&btn_update);

        let slot_rn = state_slot.clone();
        let btn_release_notes = DictorButtonView::new(
            rect(cw - 90.0, 132.0, 78.0, 22.0),
            "تازه‌ها",
            MacButtonStyle::Subtle,
            None,
            Box::new(move || {
                if let Some(st_rc) = slot_rn.borrow().as_ref() {
                    let st = st_rc.borrow();
                    let _ = st.action_tx.send(SettingsAction::OpenReleaseNotes);
                    st.wake.post();
                }
            }),
            mtm,
        );
        card3.addSubview(&btn_release_notes);
        // No Mac releases are published for this fork, so updating stays hidden.
        sw_auto_updates.setHidden(true);
        lbl_update_status.setHidden(true);
        btn_update.setHidden(true);
        btn_release_notes.setHidden(true);

        // Футер
        let slot_imp = state_slot.clone();
        let btn_import = DictorButtonView::new(
            rect(pad, 602.0, 168.0, 32.0),
            "رونویسی فایل…",
            MacButtonStyle::Secondary,
            Some(MacIconKind::AudioFile),
            Box::new(move || {
                if let Some(st_rc) = slot_imp.borrow().as_ref() {
                    let st = st_rc.borrow();
                    let _ = st.action_tx.send(SettingsAction::OpenImport);
                    st.wake.post();
                }
            }),
            mtm,
        );
        content.addSubview(&btn_import);

        let slot_exit = state_slot.clone();
        let btn_exit = DictorButtonView::new(
            rect(w - pad - 208.0, 602.0, 92.0, 32.0),
            "خروج",
            MacButtonStyle::GhostDanger,
            None,
            Box::new(move || {
                if let Some(st_rc) = slot_exit.borrow().as_ref() {
                    let st = st_rc.borrow();
                    let _ = st.action_tx.send(SettingsAction::ExitRequested);
                    st.wake.post();
                }
            }),
            mtm,
        );
        content.addSubview(&btn_exit);

        let slot_min = state_slot.clone();
        let btn_minimize = DictorButtonView::new(
            rect(w - pad - 108.0, 602.0, 108.0, 32.0),
            "پنهان کردن",
            MacButtonStyle::Primary,
            None,
            Box::new(move || {
                if let Some(st_rc) = slot_min.borrow().as_ref() {
                    let st = st_rc.borrow();
                    let _ = st.action_tx.send(SettingsAction::MinimizedToTray);
                    st.wake.post();
                }
            }),
            mtm,
        );
        content.addSubview(&btn_minimize);

        let state = Rc::new(RefCell::new(SettingsState {
            config: initial_config,
            devices: list_input_devices(),
            mic_testing: false,
            mic_level_smooth: 0.0,
            update_status: UpdateStatus::Idle,
            action_tx,
            wake,
            mtm,
            window: window.clone(),
            lbl_banner,
            lbl_dictate_status,
            dictate_view,
            sel_mic,
            meter_mic,
            btn_mic_test,
            sw_live,
            sw_sound,
            sw_autostart,
            sw_auto_updates,
            lbl_update_status,
            progress_update,
            btn_update,
            btn_release_notes,
        }));
        mirror_subviews(&content);
        *state_slot.borrow_mut() = Some(state.clone());
        *target.ivars().state.borrow_mut() = Some(state.clone());
        {
            let mut st = state.borrow_mut();
            sync_controls_from_state(&mut st);
        }

        Ok(Self {
            window,
            _target: target,
            state,
            state_slot,
            mtm,
        })
    }

    pub fn is_visible(&self) -> bool {
        self.window.isVisible()
    }

    pub fn show(&self, config: &UserConfig) {
        style_window_chrome(&self.window, &current_palette(self.mtm));
        {
            let mut st = self.state.borrow_mut();
            st.config = config.clone();
            st.devices = list_input_devices();
            sync_controls_from_state(&mut st);
        }
        crate::ui::macos::sync_dock_visibility(true, self.mtm);
        self.window.makeKeyAndOrderFront(None);
        self.window.orderFrontRegardless();
        NSApplication::sharedApplication(self.mtm).activate();
    }

    pub fn hide(&self) {
        self.stop_mic_test();
        self.window.orderOut(None);
    }


    pub fn set_mic_level(&self, level: f32) {
        let mut st = self.state.borrow_mut();
        st.mic_level_smooth = smooth_level(st.mic_level_smooth, level);
        st.meter_mic.set_level(st.mic_level_smooth, true);
    }

    pub fn set_mic_test_stopped(&self) {
        let mut st = self.state.borrow_mut();
        st.mic_testing = false;
        st.mic_level_smooth = 0.0;
        st.btn_mic_test.set_title("آزمایش");
        st.btn_mic_test.set_style(MacButtonStyle::Secondary);
        st.meter_mic.set_level(0.0, false);
    }

    pub fn set_dictate_partial(&self, text: &str) {
        self.state.borrow().dictate_view.setString(&NSString::from_str(text));
    }

    pub fn set_dictate_final(&self, text: &str) {
        self.set_dictate_partial(text);
        self.set_dictate_status("آماده است");
    }

    pub fn set_dictate_status(&self, status: &str) {
        self.state.borrow().lbl_dictate_status.setStringValue(&NSString::from_str(status));
    }

    pub fn dictate_text(&self) -> String {
        self.state.borrow().dictate_view.string().to_string()
    }

    pub fn set_update_status(&self, status: &UpdateStatus) {
        let mut st = self.state.borrow_mut();
        st.update_status = status.clone();
        sync_update_controls(&st);
    }

    fn stop_mic_test(&self) {
        let mut st = self.state.borrow_mut();
        if st.mic_testing {
            st.mic_testing = false;
            st.mic_level_smooth = 0.0;
            let _ = st.action_tx.send(SettingsAction::ToggleMicTest(false));
            st.btn_mic_test.set_title("آزمایش");
            st.btn_mic_test.set_style(MacButtonStyle::Secondary);
            st.meter_mic.set_level(0.0, false);
        }
    }

}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        *self.state_slot.borrow_mut() = None;
        self.window.setDelegate(None);
        self.window.orderOut(None);
    }
}

fn build_mic_menu(
    st: &SettingsState,
    target: &SettingsTarget,
    mtm: MainThreadMarker,
) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    menu.setUserInterfaceLayoutDirection(NSUserInterfaceLayoutDirection::RightToLeft);
    let make_item = |title: &str, tag: isize, checked: bool| -> Retained<NSMenuItem> {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(sel!(onSelectMic:)),
                &NSString::from_str(""),
            )
        };
        item.setTag(tag);
        item.setState(if checked {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        unsafe {
            item.setTarget(Some(target as &AnyObject));
        }
        item
    };

    let def_item = make_item("پیش‌فرض سیستم", 0, st.config.input_device_id.is_none());
    menu.addItem(&def_item);
    for (i, dev) in st.devices.iter().enumerate() {
        let checked = st.config.input_device_id.as_deref() == Some(dev.id.as_str());
        let item = make_item(&dev.name, (i + 1) as isize, checked);
        menu.addItem(&item);
    }
    menu
}

fn selected_mic_label(st: &SettingsState) -> String {
    if let Some(id) = st.config.input_device_id.as_deref()
        && let Some(dev) = st.devices.iter().find(|d| d.id == id)
    {
        return dev.name.clone();
    }
    "پیش‌فرض سیستم".to_string()
}

fn emit_config_update(st: &SettingsState) {
    let _ = st
        .action_tx
        .send(SettingsAction::ConfigUpdated(st.config.clone()));
    st.wake.post();
}

fn sync_controls_from_state(st: &mut SettingsState) {
    st.lbl_banner.setStringValue(&NSString::from_str("دیکتهٔ آفلاین با میکروفون"));
    st.sel_mic.set_title(&selected_mic_label(st));

    st.sw_live.set_checked(st.config.show_live_text);
    st.sw_sound.set_checked(st.config.sound_cues);
    st.sw_autostart.set_checked(st.config.autostart);
    st.sw_auto_updates.set_checked(st.config.auto_check_updates);
    sync_update_controls(st);
}

fn sync_update_controls(st: &SettingsState) {
    st.lbl_update_status
        .setStringValue(&NSString::from_str(&st.update_status.settings_status_text()));
    if let Some(pct) = st.update_status.download_percent() {
        st.progress_update.setHidden(false);
        st.progress_update.set_percent(pct);
    } else {
        st.progress_update.setHidden(true);
        st.progress_update.set_percent(0);
    }
    let (btn_text, btn_enabled) = match &st.update_status {
        UpdateStatus::Available(target) => (format!("به‌روزرسانی {}", target.tag), true),
        UpdateStatus::Checking { .. } => ("در حال بررسی…".to_string(), false),
        UpdateStatus::Downloading { .. } => ("در حال دریافت…".to_string(), false),
        UpdateStatus::WaitingForIdle(_) => ("در انتظار…".to_string(), false),
        UpdateStatus::Applying { .. } => ("راه‌اندازی دوباره…".to_string(), false),
        _ => ("بررسی".to_string(), true),
    };
    st.btn_update.set_title(&btn_text);
    st.btn_update.set_enabled(btn_enabled);
    st.btn_update.set_style(if st.update_status.available_target().is_some() {
        MacButtonStyle::Primary
    } else {
        MacButtonStyle::Subtle
    });
    let _ = &st.btn_release_notes;
}

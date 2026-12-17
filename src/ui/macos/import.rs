use std::cell::RefCell;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use crossbeam_channel::Sender;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSTextAlignment, NSWritingDirection,
    NSApplication, NSBackingStoreType, NSBorderType, NSColor, NSFont, NSModalResponseOK,
    NSOpenPanel, NSSavePanel, NSScrollView, NSTextField, NSTextView, NSWindow, NSWindowDelegate,
    NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

use crate::storage::config::LanguageMode;
use crate::ui::macos::widgets::{
    mirror_subviews,
    DictorButtonView, DictorCardView, DictorDropView, DictorDropZoneView, DictorProgressView,
    DictorTextBoxBgView, MacButtonStyle, MacIconKind, add_styled_label,
    current_palette, rect, style_window_chrome,
};
use crate::ui::theme::{ImportLayoutMetrics};

pub enum ImportAction {
    Choose,
    Drop(Result<PathBuf, String>),
    Cancel,
    Copy,
    Save,
    VisibilityChanged,
}

struct ImportTargetIvars {
    tx: Sender<ImportAction>,
    wake: crate::ui::macos::WakeHandle,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ImportTargetIvars]
    struct ImportTarget;

    unsafe impl NSObjectProtocol for ImportTarget {}

    unsafe impl NSWindowDelegate for ImportTarget {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, sender: &NSWindow) -> bool {
            sender.orderOut(None);
            let _ = self.ivars().tx.send(ImportAction::VisibilityChanged);
            self.ivars().wake.post();
            false
        }
    }
);

impl ImportTarget {
    fn new(
        tx: Sender<ImportAction>,
        wake: crate::ui::macos::WakeHandle,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ImportTargetIvars { tx, wake });
        unsafe { msg_send![super(this), init] }
    }
}

pub struct ImportWindow {
    window: Retained<NSWindow>,
    _target: Retained<ImportTarget>,
    status_label: Retained<NSTextField>,
    progress_bar: Retained<DictorProgressView>,
    text_view: Retained<NSTextView>,
    choose_btn: Retained<DictorButtonView>,
    cancel_btn: Retained<DictorButtonView>,
    copy_btn: Retained<DictorButtonView>,
    save_btn: Retained<DictorButtonView>,
    text: RefCell<String>,
    busy: RefCell<bool>,
    mtm: MainThreadMarker,
}

impl ImportWindow {
    pub fn create(
        actions: Sender<ImportAction>,
        wake: crate::ui::macos::WakeHandle,
        mtm: MainThreadMarker,
    ) -> Result<Self, String> {
        let w = ImportLayoutMetrics::WIDTH as f64; // 590
        let h = ImportLayoutMetrics::HEIGHT as f64; // 456
        let pad = ImportLayoutMetrics::PAD_X as f64; // 16
        let cw = w - pad * 2.0; // 558
        let r_card = ImportLayoutMetrics::CARD_RADIUS as f64;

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
        window.setTitle(&NSString::from_str("دیکتور — رونویسی فایل"));
        unsafe { window.setReleasedWhenClosed(false) };
        window.center();
        style_window_chrome(&window, &current_palette(mtm));

        let target = ImportTarget::new(actions.clone(), wake, mtm);
        window.setDelegate(Some(ProtocolObject::from_ref(&*target)));

        let card_top = DictorCardView::new(rect(pad, 14.0, cw, 154.0), r_card, mtm);
        let drop_inner = DictorDropZoneView::new(rect(12.0, 12.0, cw - 24.0, 60.0), mtm);
        let drop_zone_ref = drop_inner.clone();

        let drop_tx = actions.clone();
        let drop_wake = wake;
        let content = DictorDropView::new_with_hover(
            rect(0.0, 0.0, w, h),
            Some(Box::new(move |res| {
                let _ = drop_tx.send(ImportAction::Drop(res));
                drop_wake.post();
            })),
            Some(Box::new(move |hover| {
                drop_zone_ref.set_drag_hover(hover);
            })),
            mtm,
        );
        window.setContentView(Some(&content));

        // Верхняя карточка (Drop-зона + язык + прогресс)
        content.addSubview(&card_top);
        card_top.addSubview(&drop_inner);

        add_styled_label(
            &drop_inner,
            "فایل صوتی را اینجا بکشید",
            rect(48.0, 10.0, 326.0, 20.0),
            13.0,
            true,
            false,
            false,
            mtm,
        );
        add_styled_label(
            &drop_inner,
            "فرمت‌ها: WAV، MP3، M4A، OGG، FLAC، OPUS، WEBM",
            rect(48.0, 31.0, 326.0, 18.0),
            11.5,
            false,
            true,
            false,
            mtm,
        );
        let choose_tx = actions.clone();
        let choose_btn = DictorButtonView::new(
            rect(cw - 166.0, 14.0, 130.0, 32.0),
            "انتخاب فایل…",
            MacButtonStyle::Primary,
            None,
            Box::new(move || {
                let _ = choose_tx.send(ImportAction::Choose);
                wake.post();
            }),
            mtm,
        );
        drop_inner.addSubview(&choose_btn);

        let cancel_tx = actions.clone();
        let cancel_btn = DictorButtonView::new(
            rect(cw - 122.0, 82.0, 110.0, 30.0),
            "لغو",
            MacButtonStyle::Secondary,
            None,
            Box::new(move || {
                let _ = cancel_tx.send(ImportAction::Cancel);
                wake.post();
            }),
            mtm,
        );
        card_top.addSubview(&cancel_btn);

        let progress_bar = DictorProgressView::new(rect(12.0, 120.0, cw - 24.0, 4.0), mtm);
        card_top.addSubview(&progress_bar);
        let status_label = add_styled_label(
            &card_top,
            "در انتظار فایل صوتی",
            rect(12.0, 128.0, cw - 24.0, 18.0),
            11.5,
            false,
            true,
            false,
            mtm,
        );

        // Нижняя карточка (Результат + действия)
        let card_bottom = DictorCardView::new(rect(pad, 180.0, cw, 262.0), r_card, mtm);
        content.addSubview(&card_bottom);
        add_styled_label(
            &card_bottom,
            "متن رونویسی‌شده",
            rect(12.0, 10.0, 250.0, 16.0),
            11.0,
            true,
            true,
            false,
            mtm,
        );

        let text_bg = DictorTextBoxBgView::new(rect(12.0, 30.0, cw - 24.0, 176.0), mtm);
        card_bottom.addSubview(&text_bg);

        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(mtm),
            rect(8.0, 6.0, cw - 40.0, 164.0),
        );
        scroll.setHasVerticalScroller(true);
        scroll.setBorderType(NSBorderType::NoBorder);
        scroll.setDrawsBackground(false);

        let tv_frame = CGRect::new(CGPoint::ZERO, CGSize::new(cw - 56.0, 164.0));
        let text_view = NSTextView::initWithFrame(NSTextView::alloc(mtm), tv_frame);
        text_view.setEditable(false);
        text_view.setSelectable(true);
        text_view.setDrawsBackground(false);
        text_view.setTextColor(Some(&NSColor::labelColor()));
        text_view.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        text_view.setAlignment(NSTextAlignment::Right);
        text_view.setBaseWritingDirection(NSWritingDirection::RightToLeft);
        scroll.setDocumentView(Some(&text_view));
        text_bg.addSubview(&scroll);

        let copy_tx = actions.clone();
        let copy_btn = DictorButtonView::new(
            rect(cw - 286.0, 218.0, 126.0, 32.0),
            "کپی",
            MacButtonStyle::Secondary,
            Some(MacIconKind::Copy),
            Box::new(move || {
                let _ = copy_tx.send(ImportAction::Copy);
                wake.post();
            }),
            mtm,
        );
        card_bottom.addSubview(&copy_btn);

        let save_tx = actions;
        let save_btn = DictorButtonView::new(
            rect(cw - 152.0, 218.0, 140.0, 32.0),
            "ذخیرهٔ متن…",
            MacButtonStyle::Primary,
            Some(MacIconKind::Save),
            Box::new(move || {
                let _ = save_tx.send(ImportAction::Save);
                wake.post();
            }),
            mtm,
        );
        card_bottom.addSubview(&save_btn);

        mirror_subviews(&content);

        let mut view = Self {
            window,
            _target: target,
            status_label,
            progress_bar,
            text_view,
            choose_btn,
            cancel_btn,
            copy_btn,
            save_btn,
            text: RefCell::new(String::new()),
            busy: RefCell::new(false),
            mtm,
        };
        view.set_busy(false);
        Ok(view)
    }

    pub fn is_visible(&self) -> bool {
        self.window.isVisible()
    }

    pub fn show(&self, _language: LanguageMode) {
        style_window_chrome(&self.window, &current_palette(self.mtm));
        crate::ui::macos::sync_dock_visibility(true, self.mtm);
        self.window.makeKeyAndOrderFront(None);
        self.window.orderFrontRegardless();
        NSApplication::sharedApplication(self.mtm).activate();
    }

    pub fn language(&self) -> LanguageMode {
        LanguageMode::Fa
    }

    pub fn set_busy(&mut self, busy: bool) {
        *self.busy.borrow_mut() = busy;
        let has_text = !self.text.borrow().is_empty();
        self.choose_btn.set_enabled(!busy);
        self.cancel_btn.set_enabled(busy);
        self.copy_btn.set_enabled(has_text);
        self.save_btn.set_enabled(has_text);
    }

    pub fn report(&self, text: &str) {
        self.status_label.setStringValue(&NSString::from_str(text));
    }

    pub fn progress(&self, percent: u32) {
        self.progress_bar.set_percent(percent.min(100) as u8);
    }

    pub fn finish(&mut self, result: Result<Option<String>, String>) {
        match result {
            Ok(Some(text)) if !text.trim().is_empty() => {
                *self.text.borrow_mut() = text.clone();
                self.text_view.setString(&NSString::from_str(&text));
                self.progress(100);
                self.report("آماده است. می‌توانید متن را کپی یا ذخیره کنید.");
            }
            Ok(Some(_)) => {
                self.progress(100);
                self.report("در این فایل گفتاری پیدا نشد.");
            }
            Ok(None) => {
                self.progress(0);
                self.report("رونویسی لغو شد.");
            }
            Err(error) => {
                self.progress(0);
                self.report(&error);
            }
        }
        self.set_busy(false);
    }

    pub fn choose(&self) -> Result<Option<PathBuf>, String> {
        let panel = NSOpenPanel::openPanel(self.mtm);
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        if panel.runModal() == NSModalResponseOK {
            return Ok(panel
                .URL()
                .and_then(|u| u.path())
                .map(|p| PathBuf::from(p.to_string())));
        }
        Ok(None)
    }

    pub fn copy(&self) -> Result<(), String> {
        let text = self.text.borrow();
        if text.is_empty() {
            return Ok(());
        }
        crate::clipboard::paste::copy_text_to_clipboard(&text)
    }

    pub fn save(&self) -> Result<bool, String> {
        let text = self.text.borrow().clone();
        if text.is_empty() {
            return Ok(false);
        }
        let panel = NSSavePanel::savePanel(self.mtm);
        panel.setNameFieldStringValue(&NSString::from_str("رونویسی.txt"));
        if panel.runModal() == NSModalResponseOK
            && let Some(url) = panel.URL()
            && let Some(path_ns) = url.path()
        {
            let path = PathBuf::from(path_ns.to_string());
            save_transcript(&path, &text)?;
            return Ok(true);
        }
        Ok(false)
    }
}

impl Drop for ImportWindow {
    fn drop(&mut self) {
        self.window.setDelegate(None);
        self.window.orderOut(None);
    }
}

fn save_transcript(path: &Path, text: &str) -> Result<(), String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
    {
        return Err("نامی با پسوند txt. انتخاب کنید.".into());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                "این فایل وجود دارد. نام دیگری انتخاب کنید.".into()
            } else {
                format!("فایل متن ساخته نشد: {error}")
            }
        })?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("فایل متن نوشته نشد: {error}"))
}

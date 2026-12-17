#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    EmptySkipped,
    PastedRestored,
    ClipboardLocked(String),
}

#[cfg(target_os = "windows")]
mod imp {
    use std::mem::size_of;
    use std::thread;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{
        ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, SetLastError,
    };
    use windows::Win32::Graphics::Gdi::{DeleteEnhMetaFile, DeleteObject, HENHMETAFILE, HGDIOBJ};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
        GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{CF_UNICODETEXT, CLIPBOARD_FORMAT, OleDuplicateData};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU,
        VK_RWIN, VK_SHIFT, VK_V,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetForegroundWindow, HWND_MESSAGE, WS_POPUP,
    };
    use windows::core::w;

    use super::PasteOutcome;

    pub type WindowTarget = isize;

    pub fn current_target() -> Option<WindowTarget> {
        let hwnd = unsafe { GetForegroundWindow() };
        (!hwnd.is_invalid()).then_some(hwnd.0 as isize)
    }

    struct ClipboardOwner(HWND);

    impl ClipboardOwner {
        fn new() -> Result<Self, String> {
            unsafe {
                CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
            }
            .map(Self)
            .map_err(|error| error.to_string())
        }

        fn open(&self) -> Result<OpenClipboardGuard, String> {
            self.open_for(Duration::from_millis(95))
        }

        fn open_for(&self, timeout: Duration) -> Result<OpenClipboardGuard, String> {
            let deadline = Instant::now() + timeout;
            loop {
                if unsafe { OpenClipboard(Some(self.0)) }.is_ok() {
                    return Ok(OpenClipboardGuard);
                }
                if Instant::now() >= deadline {
                    return Err("کلیپ‌بورد در اختیار برنامهٔ دیگری است".into());
                }
                thread::sleep(Duration::from_millis(12));
            }
        }
    }

    impl Drop for ClipboardOwner {
        fn drop(&mut self) {
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    struct OpenClipboardGuard;

    impl Drop for OpenClipboardGuard {
        fn drop(&mut self) {
            let _ = unsafe { CloseClipboard() };
        }
    }

    struct ClipboardData {
        format: u32,
        handle: HANDLE,
    }

    impl ClipboardData {
        fn bytes(format: u32, bytes: &[u8]) -> Result<Self, String> {
            let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
                .map_err(|error| error.to_string())?;
            let data = Self {
                format,
                handle: HANDLE(memory.0),
            };
            let locked = unsafe { GlobalLock(memory) };
            if locked.is_null() {
                return Err("کلیپ‌بورد آماده نشد".into());
            }
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), locked as *mut u8, bytes.len());
                let _ = GlobalUnlock(memory);
            }
            Ok(data)
        }

        fn text(text: &str) -> Result<Self, String> {
            let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    utf16.as_ptr() as *const u8,
                    utf16.len() * size_of::<u16>(),
                )
            };
            Self::bytes(CF_UNICODETEXT.0 as u32, bytes)
        }

        fn publish(mut self) -> Result<(), String> {
            unsafe { SetClipboardData(self.format, Some(self.handle)) }
                .map_err(|error| error.to_string())?;
            self.handle = HANDLE::default();
            Ok(())
        }
    }

    impl Drop for ClipboardData {
        fn drop(&mut self) {
            if self.handle.is_invalid() {
                return;
            }
            unsafe {
                match self.format {
                    2 | 9 => {
                        let _ = DeleteObject(HGDIOBJ(self.handle.0));
                    }
                    14 => {
                        let _ = DeleteEnhMetaFile(Some(HENHMETAFILE(self.handle.0)));
                    }
                    _ => {
                        let _ = GlobalFree(Some(HGLOBAL(self.handle.0)));
                    }
                }
            }
        }
    }

    impl OpenClipboardGuard {
        fn snapshot(&self) -> Result<Vec<ClipboardData>, String> {
            let mut contents = Vec::new();
            let mut format = 0;
            loop {
                unsafe { SetLastError(ERROR_SUCCESS) };
                format = unsafe { EnumClipboardFormats(format) };
                if format == 0 {
                    let error = unsafe { GetLastError() };
                    if error == ERROR_SUCCESS {
                        return Ok(contents);
                    }
                    return Err("Could not read the clipboard".into());
                }
                // Сохраняем стандартные переносимые форматы и зарегистрированные HGLOBAL-форматы (RTF, HTML и т.д.).
                if !matches!(format, 1..=2 | 4..=17 | 0xC000..=0xFFFF) {
                    return Err(
                        "Clipboard format cannot be preserved. The phrase is in the tray history.".into(),
                    );
                }
                let source =
                    unsafe { GetClipboardData(format) }.map_err(|error| error.to_string())?;
                let handle = unsafe {
                    OleDuplicateData(source, CLIPBOARD_FORMAT(format as u16), GMEM_MOVEABLE)
                };
                if handle.is_invalid() {
                    return Err("Could not save clipboard contents".into());
                }
                contents.push(ClipboardData { format, handle });
            }
        }

        fn replace(&self, contents: Vec<ClipboardData>) -> Result<(), String> {
            unsafe { EmptyClipboard() }.map_err(|error| error.to_string())?;
            let mut result = Ok(());
            for data in contents {
                if let Err(error) = data.publish() {
                    result = Err(error);
                }
            }
            result
        }
    }

    pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
        let owner = ClipboardOwner::new()?;
        let data = ClipboardData::text(text)?;
        owner.open()?.replace(vec![data])
    }

    fn wait_for_modifiers() -> Result<(), String> {
        let modifiers = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN];
        let deadline = Instant::now() + Duration::from_millis(750);
        while modifiers
            .iter()
            .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
        {
            if Instant::now() >= deadline {
                return Err("Keys not released. The phrase is in the tray history.".into());
            }
            thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    }

    fn make_key_input(key: VIRTUAL_KEY, key_up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    wScan: unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VK_TO_VSC) } as u16,
                    dwFlags: if key_up {
                        KEYEVENTF_KEYUP
                    } else {
                        Default::default()
                    },
                    ..Default::default()
                },
            },
        }
    }

    fn send_ctrl_v(target: HWND) -> Result<(), String> {
        if unsafe { GetForegroundWindow() } != target {
            return Err("Active window changed. The phrase is in the tray history.".into());
        }
        let inputs = [
            make_key_input(VK_CONTROL, false),
            make_key_input(VK_V, false),
            make_key_input(VK_V, true),
            make_key_input(VK_CONTROL, true),
        ];
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) } as usize;
        if sent == inputs.len() {
            return Ok(());
        }
        if sent > 0 {
            let _ = unsafe { SendInput(&inputs[sent.max(2)..], size_of::<INPUT>() as i32) };
        }
        Err("Windows rejected the paste command. The phrase is in the tray history.".into())
    }

    fn paste(text: &str, target: HWND) -> Result<(), String> {
        if target.is_invalid() {
            return Err("No active window. The phrase is in the tray history.".into());
        }
        wait_for_modifiers()?;
        if unsafe { GetForegroundWindow() } != target {
            return Err("Active window changed. The phrase is in the tray history.".into());
        }
        let owner = ClipboardOwner::new()?;
        let data = ClipboardData::text(text)?;

        let exclude =
            unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
        if exclude == 0 {
            return Err("کلیپ‌بورد آماده نشد".into());
        }
        let marker = ClipboardData::bytes(exclude, &[0])?;

        let clipboard = owner.open()?;
        let previous = clipboard.snapshot()?;
        if let Err(error) = clipboard.replace(vec![marker, data]) {
            let _ = clipboard.replace(previous);
            return Err(error);
        }
        let sequence = unsafe { GetClipboardSequenceNumber() };
        drop(clipboard);

        let result = send_ctrl_v(target);
        if result.is_ok() {
            thread::sleep(Duration::from_millis(200));
        }

        if unsafe { GetClipboardSequenceNumber() } != sequence {
            return result;
        }
        let clipboard = owner.open_for(Duration::from_secs(2))?;
        if unsafe { GetClipboardSequenceNumber() } == sequence {
            clipboard.replace(previous)?;
        }
        result
    }

    pub fn paste_text_and_restore(text: &str, target: WindowTarget) -> PasteOutcome {
        if text.trim().is_empty() {
            return PasteOutcome::EmptySkipped;
        }
        match paste(text, HWND(target as *mut _)) {
            Ok(()) => PasteOutcome::PastedRestored,
            Err(error) => PasteOutcome::ClipboardLocked(error),
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::thread;
    use std::time::{Duration, Instant};

    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSPasteboard, NSPasteboardAccessBehavior, NSPasteboardItem, NSPasteboardTypeString,
        NSPasteboardWriting, NSWorkspace,
    };
    use objc2_core_graphics::{
        CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID,
        CGEventTapLocation,
    };
    use objc2_foundation::{NSArray, NSData, NSString};

    use super::PasteOutcome;
    use crate::hotkey::macos_tap::{DICTOR_INJECTED_TAG, is_accessibility_trusted};

    pub type WindowTarget = i32;

    const TRANSIENT_TYPE: &str = "org.nspasteboard.TransientType";
    const AUTO_GENERATED_TYPE: &str = "org.nspasteboard.AutoGeneratedType";
    const KVK_COMMAND: u16 = 0x37;
    const KVK_ANSI_V: u16 = 0x09;

    pub fn current_target() -> Option<WindowTarget> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let pid = app.processIdentifier();
        (pid > 0).then_some(pid)
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct SavedItem {
        entries: Vec<(String, Vec<u8>)>,
    }

    fn is_restorable_uti(uti: &str) -> bool {
        !uti.is_empty()
            && uti != TRANSIENT_TYPE
            && uti != AUTO_GENERATED_TYPE
            && !uti.starts_with("com.apple.pasteboard.promised-file")
    }

    fn snapshot_pasteboard(pb: &NSPasteboard) -> Vec<SavedItem> {
        let Some(items) = pb.pasteboardItems() else {
            return Vec::new();
        };
        let mut saved = Vec::with_capacity(items.len());
        for item in items {
            let types = item.types();
            let mut entries = Vec::new();
            for ty in types {
                let uti = ty.to_string();
                if !is_restorable_uti(&uti) {
                    continue;
                }
                if let Some(data) = item.dataForType(&ty) {
                    entries.push((uti, data.to_vec()));
                }
            }
            if !entries.is_empty() {
                saved.push(SavedItem { entries });
            }
        }
        saved
    }

    fn restore_pasteboard(pb: &NSPasteboard, snapshot: &[SavedItem]) -> Result<(), String> {
        pb.clearContents();
        if snapshot.is_empty() {
            return Ok(());
        }
        let mut restored_items: Vec<Retained<NSPasteboardItem>> = Vec::with_capacity(snapshot.len());
        for item_data in snapshot {
            let item = NSPasteboardItem::new();
            for (uti, bytes) in &item_data.entries {
                let ty = NSString::from_str(uti);
                let data = NSData::with_bytes(bytes);
                let _ = item.setData_forType(&data, &ty);
            }
            restored_items.push(item);
        }
        let refs: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = restored_items
            .iter()
            .map(|item| ProtocolObject::from_ref(&**item))
            .collect();
        let arr = NSArray::from_slice(&refs);
        if pb.writeObjects(&arr) {
            Ok(())
        } else {
            Err("محتوای قبلی کلیپ‌بورد برنگشت".into())
        }
    }

    pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        let ns = NSString::from_str(text);
        if pb.setString_forType(&ns, unsafe { NSPasteboardTypeString }) {
            Ok(())
        } else {
            Err("متن در کلیپ‌بورد کپی نشد".into())
        }
    }

    fn wait_for_modifiers() -> Result<(), String> {
        let modifier_keycodes: [u16; 8] = [0x37, 0x36, 0x3A, 0x3D, 0x3B, 0x3E, 0x38, 0x3C];
        let deadline = Instant::now() + Duration::from_millis(750);
        while modifier_keycodes
            .iter()
            .any(|&kc| CGEventSource::key_state(CGEventSourceStateID::CombinedSessionState, kc))
        {
            if Instant::now() >= deadline {
                return Err("کلیدها رها نشدند. عبارت در تاریخچهٔ منو است.".into());
            }
            thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    }

    fn post_cmd_v(target_pid: WindowTarget) -> Result<(), String> {
        if current_target() != Some(target_pid) {
            return Err("پنجرهٔ فعال عوض شد. عبارت در تاریخچهٔ منو است.".into());
        }
        let source = CGEventSource::new(CGEventSourceStateID::Private)
            .or_else(|| CGEventSource::new(CGEventSourceStateID::HIDSystemState));
        let cmd_down = CGEvent::new_keyboard_event(source.as_deref(), KVK_COMMAND, true)
            .ok_or("فرمان چسباندن ساخته نشد")?;
        let v_down = CGEvent::new_keyboard_event(source.as_deref(), KVK_ANSI_V, true)
            .ok_or("فرمان چسباندن ساخته نشد")?;
        let v_up = CGEvent::new_keyboard_event(source.as_deref(), KVK_ANSI_V, false)
            .ok_or("فرمان چسباندن ساخته نشد")?;
        let cmd_up = CGEvent::new_keyboard_event(source.as_deref(), KVK_COMMAND, false)
            .ok_or("فرمان چسباندن ساخته نشد")?;

        CGEvent::set_flags(Some(&cmd_down), CGEventFlags::MaskCommand);
        CGEvent::set_flags(Some(&v_down), CGEventFlags::MaskCommand);
        CGEvent::set_flags(Some(&v_up), CGEventFlags::MaskCommand);
        CGEvent::set_flags(Some(&cmd_up), CGEventFlags::empty());

        for ev in [&cmd_down, &v_down, &v_up, &cmd_up] {
            CGEvent::set_integer_value_field(
                Some(ev),
                CGEventField::EventSourceUserData,
                DICTOR_INJECTED_TAG,
            );
        }

        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&cmd_down));
        thread::sleep(Duration::from_millis(4));
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&v_down));
        thread::sleep(Duration::from_millis(6));
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&v_up));
        thread::sleep(Duration::from_millis(4));
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&cmd_up));
        Ok(())
    }

    fn paste(text: &str, target_pid: WindowTarget) -> Result<(), String> {
        if target_pid <= 0 {
            return Err("پنجرهٔ فعالی نیست. عبارت در تاریخچهٔ منو است.".into());
        }
        if !is_accessibility_trusted() {
            return Err("مجوز دسترس‌پذیری داده نشده است. عبارت در تاریخچهٔ منو است.".into());
        }
        wait_for_modifiers()?;
        if current_target() != Some(target_pid) {
            return Err("پنجرهٔ فعال عوض شد. عبارت در تاریخچهٔ منو است.".into());
        }

        let pb = NSPasteboard::generalPasteboard();
        if pb.accessBehavior() == NSPasteboardAccessBehavior::AlwaysDeny {
            return Err("دسترسی به کلیپ‌بورد رد شد. عبارت در تاریخچهٔ منو است.".into());
        }
        let previous = snapshot_pasteboard(&pb);

        pb.clearContents();
        let transient_item = NSPasteboardItem::new();
        let text_ns = NSString::from_str(text);
        transient_item.setString_forType(&text_ns, unsafe { NSPasteboardTypeString });
        let empty = NSData::new();
        let transient_ty = NSString::from_str(TRANSIENT_TYPE);
        let auto_ty = NSString::from_str(AUTO_GENERATED_TYPE);
        let _ = transient_item.setData_forType(&empty, &transient_ty);
        let _ = transient_item.setData_forType(&empty, &auto_ty);
        let item_ref = [ProtocolObject::from_ref(&*transient_item)];
        let items = NSArray::from_slice(&item_ref);
        if !pb.writeObjects(&items) {
            let _ = restore_pasteboard(&pb, &previous);
            return Err("متن در کلیپ‌بورد نوشته نشد.".into());
        }
        let sequence = pb.changeCount();

        let paste_res = post_cmd_v(target_pid);
        if paste_res.is_ok() {
            thread::sleep(Duration::from_millis(250));
        }
        if pb.changeCount() == sequence {
            let _ = restore_pasteboard(&pb, &previous);
        }
        paste_res
    }

    pub fn paste_text_and_restore(text: &str, target: WindowTarget) -> PasteOutcome {
        if text.trim().is_empty() {
            return PasteOutcome::EmptySkipped;
        }
        match paste(text, target) {
            Ok(()) => PasteOutcome::PastedRestored,
            Err(error) => PasteOutcome::ClipboardLocked(error),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn filters_transient_and_promised_pasteboard_utis() {
            assert!(is_restorable_uti("public.utf8-plain-text"));
            assert!(is_restorable_uti("public.png"));
            assert!(!is_restorable_uti(TRANSIENT_TYPE));
            assert!(!is_restorable_uti(AUTO_GENERATED_TYPE));
            assert!(!is_restorable_uti("com.apple.pasteboard.promised-file-content-type"));
        }
    }
}

pub use imp::{WindowTarget, copy_text_to_clipboard, current_target, paste_text_and_restore};

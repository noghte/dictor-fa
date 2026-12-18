#[cfg(target_os = "windows")]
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
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum WindowTarget {}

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

}

#[cfg(target_os = "macos")]
pub use imp::{WindowTarget, copy_text_to_clipboard};

#[cfg(target_os = "windows")]
pub use imp::{WindowTarget, copy_text_to_clipboard, current_target, paste_text_and_restore};

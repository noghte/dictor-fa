#[cfg(target_os = "windows")]
mod imp {
    use std::thread;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM,
        WPARAM,
    };

    /// `SYNCHRONIZE` access mask (0x00100000), not re-exported by windows 0.61.
    const SYNCHRONIZE: u32 = 0x0010_0000;
    use windows::Win32::Security::GetTokenInformation;
    use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenMutexW};
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
    };
    use windows::core::PCWSTR;

    use crate::ui::WM_APP_SHOW_SETTINGS;

    /// Per-user controller window class (SID-suffixed at runtime, see
    /// `controller_window_class()`); the plain name is only a fallback shape.
    pub const CONTROLLER_WINDOW_CLASS: &str = "TinyASR-FA-ControllerWnd";

    /// Short hash (hex) of the current user's SID string, for per-user
    /// mutex/window names that never collide across admin/user sessions
    /// or with the upstream dictor.exe. Falls back to hashing
    /// USERDOMAIN\USERNAME when the token query fails.
    fn user_sid_hash() -> String {
        use windows::Win32::Security::{GetLengthSid, TOKEN_QUERY as TQ, TOKEN_USER, TokenUser};
        use windows::Win32::System::Threading::OpenProcessToken;
        unsafe {
            let mut token = HANDLE::default();
            let opened = OpenProcessToken(GetCurrentProcess(), TQ, &mut token).is_ok();
            if opened {
                let mut needed: u32 = 0;
                let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
                if needed > 0 {
                    let mut buf = vec![0u8; needed as usize];
                    if GetTokenInformation(
                        token,
                        TokenUser,
                        Some(buf.as_mut_ptr() as *mut _),
                        needed,
                        &mut needed,
                    )
                    .is_ok()
                    {
                        let user = &*(buf.as_ptr() as *const TOKEN_USER);
                        let sid_len = GetLengthSid(user.User.Sid);
                        let sid_bytes = std::slice::from_raw_parts(
                            user.User.Sid.0 as *const u8,
                            sid_len as usize,
                        );
                        let _ = CloseHandle(token);
                        return fnv1a_hex(sid_bytes);
                    }
                }
                let _ = CloseHandle(token);
            }
        }
        // Fallback: hash USERDOMAIN\USERNAME (stable per user+machine).
        let basis = format!(
            "{}|{}",
            std::env::var("USERDOMAIN").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default()
        );
        fnv1a_hex(basis.as_bytes())
    }

    fn fnv1a_hex(bytes: &[u8]) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    /// `Local\TinyASR-FA-SingleInstance-<sidhash>` — one instance per user.
    pub fn mutex_name() -> String {
        format!("Local\\TinyASR-FA-SingleInstance-{}", user_sid_hash())
    }

    /// Window class matching the mutex identity (same suffix).
    pub fn controller_window_class() -> String {
        format!("{CONTROLLER_WINDOW_CLASS}-{}", user_sid_hash())
    }

    pub struct SingleInstanceGuard {
        handle: HANDLE,
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if !self.handle.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.handle);
                }
            }
        }
    }

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub enum InstanceCheck {
        Primary(SingleInstanceGuard),
        AlreadyRunning,
    }

    /// Проверяет, запущен ли уже экземпляр приложения; при наличии — просит его показать окно настроек.
    ///
    /// Per-user identity (mutex + window class carry a SID hash) so this
    /// fork never collides with upstream dictor.exe or with the same user
    /// in another elevation/session. Access-denied (0x80070005) on either
    /// open or create means an instance we cannot own already exists —
    /// treated as AlreadyRunning (notify + exit 0), never an error dialog.
    pub fn acquire_or_notify_existing() -> Result<InstanceCheck, String> {
        let name = wide_null(&mutex_name());
        unsafe {
            // 1) Open-only probe with SYNCHRONIZE (least privilege).
            match OpenMutexW(
                windows::Win32::System::Threading::SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZE),
                false,
                PCWSTR(name.as_ptr()),
            ) {
                Ok(handle) => {
                    let _ = CloseHandle(handle);
                    notify_existing();
                    return Ok(InstanceCheck::AlreadyRunning);
                }
                Err(error) => {
                    let code = GetLastError();
                    if code == ERROR_ACCESS_DENIED {
                        // Exists but owned by another token/session.
                        notify_existing();
                        return Ok(InstanceCheck::AlreadyRunning);
                    }
                    if code.0 != 2 /* ERROR_FILE_NOT_FOUND */ {
                        crate::storage::logger::log_event(
                            crate::storage::logger::LogLevel::Warn,
                            "single-instance",
                            format!("OpenMutexW probe failed ({error}); trying create"),
                        );
                    }
                }
            }

            // 2) Create (we are likely the first instance for this user).
            match CreateMutexW(None, false, PCWSTR(name.as_ptr())) {
                Ok(handle) => {
                    if GetLastError() == ERROR_ALREADY_EXISTS {
                        let _ = CloseHandle(handle);
                        notify_existing();
                        return Ok(InstanceCheck::AlreadyRunning);
                    }
                    Ok(InstanceCheck::Primary(SingleInstanceGuard { handle }))
                }
                Err(error) => {
                    if GetLastError() == ERROR_ACCESS_DENIED {
                        notify_existing();
                        return Ok(InstanceCheck::AlreadyRunning);
                    }
                    Err(format!("Не удалось проверить запуск Диктора. {error}"))
                }
            }
        }
    }

    /// Ask the running instance (same user) to show Settings. Best-effort:
    /// failures are silent by design (cross-session we may not be allowed).
    fn notify_existing() {
        let class_w = wide_null(&controller_window_class());
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR(class_w.as_ptr()), None) } {
                let mut pid = 0;
                unsafe {
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid != 0 {
                        let _ = AllowSetForegroundWindow(pid);
                    }
                    let _ = PostMessageW(
                        Some(hwnd),
                        WM_APP_SHOW_SETTINGS,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
                return;
            }
            thread::sleep(Duration::from_millis(40));
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::fs::{self, File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use crate::storage::paths;

    static SHOW_SETTINGS_CB: Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

    pub struct SingleInstanceGuard {
        _lock_file: File,
        sock_path: PathBuf,
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
    }

    impl SingleInstanceGuard {
        /// Регистрирует обработчик активации настроек от повторного запуска приложения.
        pub fn set_show_settings_handler(&self, handler: Arc<dyn Fn() + Send + Sync>) {
            if let Ok(mut guard) = SHOW_SETTINGS_CB.lock() {
                *guard = Some(handler);
            }
        }
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            let _ = UnixStream::connect(&self.sock_path);
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
            let _ = fs::remove_file(&self.sock_path);
            if let Ok(mut guard) = SHOW_SETTINGS_CB.lock() {
                *guard = None;
            }
        }
    }

    pub enum InstanceCheck {
        Primary(SingleInstanceGuard),
        AlreadyRunning,
    }

    /// Проверяет, запущен ли уже экземпляр приложения; при наличии — просит его показать окно настроек.
    pub fn acquire_or_notify_existing() -> Result<InstanceCheck, String> {
        let dir = paths::app_data_dir()
            .map_err(|e| format!("پوشهٔ داده‌ها پیدا نشد: {e}"))?;
        fs::create_dir_all(&dir)
            .map_err(|e| format!("پوشهٔ داده‌ها ساخته نشد: {e}"))?;

        let lock_path = dir.join("dictor.lock");
        let sock_path = dir.join("dictor.sock");

        let lock_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| format!("فایل قفل باز نشد: {e}"))?;

        let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                if let Ok(mut stream) = UnixStream::connect(&sock_path) {
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
                    let _ = stream.write_all(b"SHOW_SETTINGS\n");
                }
                return Ok(InstanceCheck::AlreadyRunning);
            }
            return Err(format!("وضعیت اجرای دیکتور بررسی نشد: {err}"));
        }

        let _ = fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path)
            .map_err(|e| format!("ارتباط داخلی ساخته نشد: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();

        let join = thread::Builder::new()
            .name("single-instance-ipc".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if stop_clone.load(Ordering::Acquire) {
                        break;
                    }
                    let mut stream = stream;
                    let mut buf = [0_u8; 32];
                    if let Ok(n) = stream.read(&mut buf)
                        && std::str::from_utf8(&buf[..n]).is_ok_and(|s| s.contains("SHOW_SETTINGS"))
                        && let Ok(guard) = SHOW_SETTINGS_CB.lock()
                        && let Some(cb) = guard.as_ref()
                    {
                        cb();
                    }
                }
            })
            .map_err(|e| format!("ارتباط داخلی آغاز نشد: {e}"))?;

        Ok(InstanceCheck::Primary(SingleInstanceGuard {
            _lock_file: lock_file,
            sock_path,
            stop,
            join: Some(join),
        }))
    }
}

pub use imp::{InstanceCheck, SingleInstanceGuard, acquire_or_notify_existing};
#[cfg(target_os = "windows")]
pub use imp::{CONTROLLER_WINDOW_CLASS, controller_window_class};

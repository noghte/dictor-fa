pub mod binding;
pub mod state;
#[cfg(target_os = "windows")]
pub mod win32_hook;

#[cfg(target_os = "windows")]
pub use win32_hook::Win32KeyboardHook as PlatformKeyboardHook;

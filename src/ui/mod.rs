pub mod icon;
pub mod theme;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "macos")]
pub use macos::import::{ImportAction, ImportWindow};
#[cfg(target_os = "macos")]
pub use macos::overlay::{OverlayModel, OverlayPhase, OverlayWindow};
#[cfg(target_os = "macos")]
pub use macos::settings::{SettingsAction, SettingsWindow};
#[cfg(target_os = "macos")]
pub use macos::tray::{TrayAction, TrayController};

#[cfg(target_os = "windows")]
pub use windows::import::{ImportAction, ImportWindow};
#[cfg(target_os = "windows")]
pub use windows::overlay::{OverlayModel, OverlayPhase, OverlayWindow};
#[cfg(target_os = "windows")]
pub use windows::settings::{HOTKEY_CAPTURE_RX, SettingsAction, SettingsWindow};
#[cfg(target_os = "windows")]
pub use windows::tray::{TrayAction, TrayController};
#[cfg(target_os = "windows")]
pub use windows::{
    WM_APP_COORDINATOR_WAKE, WM_APP_SHOW_SETTINGS, WM_APP_SHOW_SETTINGS_POSTED,
    WM_APP_TRAY_CALLBACK, WM_APP_TRAY_POSTED,
};

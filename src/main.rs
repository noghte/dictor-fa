#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tinyasr_desktop::app::coordinator::run_application;
use tinyasr_desktop::app::single_instance::{InstanceCheck, acquire_or_notify_existing};
use tinyasr_desktop::asr::engine::AsrEngine;
use tinyasr_desktop::update::apply::{run_apply_update_mode, run_cleanup_update_mode};
use tinyasr_desktop::update::{UpdateCliMode, parse_cli_mode};

#[cfg(target_os = "windows")]
fn show_error_box(msg: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::PCWSTR;

    let title: Vec<u16> = "خطای دیکتور"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let body: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(target_os = "macos")]
fn show_error_box(msg: &str) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSAlertStyle};
    use objc2_foundation::NSString;

    eprintln!("Dictor-FA — Error: {msg}");
    if let Some(mtm) = MainThreadMarker::new() {
        let alert = NSAlert::new(mtm);
        alert.setAlertStyle(NSAlertStyle::Critical);
        alert.setMessageText(&NSString::from_str("خطای دیکتور"));
        alert.setInformativeText(&NSString::from_str(msg));
        alert.runModal();
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn show_error_box(msg: &str) {
    eprintln!("Dictor-FA — Error: {msg}");
}

fn main() {
    // Fresh-machine safety (task): create the data dir (+ legacy migration)
    // before ANY write — config/history/log/checkpoint/recordings all live
    // under it, and a missing dir surfaces as os error 5 on first write.
    let _ = tinyasr_desktop::storage::paths::ensure_app_data_dir();
    {
        use tinyasr_desktop::storage::logger::{LogLevel, log_event};
        use tinyasr_desktop::storage::paths;
        let status = paths::app_data_dir_status();
        log_event(
            LogLevel::Info,
            "storage",
            format!(
                "app_data_dir resolved: primary={} effective={} fallback={} recordings={} config={} log={}{}",
                status.primary.display(),
                status.effective.display(),
                status.used_fallback,
                paths::app_data_dir_resolved().join("Recordings").display(),
                paths::config_file_path().map(|p| p.display().to_string()).unwrap_or_default(),
                paths::log_file_path().map(|p| p.display().to_string()).unwrap_or_default(),
                match &status.primary_error {
                    Some(e) => format!(" primary_error={e}"),
                    None => String::new(),
                }
            ),
        );
    }

    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let args: Vec<String> = std::env::args().collect();
    if tinyasr_desktop::cli::parse_version_args(&args) {
        tinyasr_desktop::cli::print_version();
        return;
    }
    // Offline file transcription runs before any GUI/single-instance logic so
    // `dictor transcribe …` works headless and alongside a running instance.
    if let Some(cli) = tinyasr_desktop::cli::parse_transcribe_args(&args) {
        // Release builds set `windows_subsystem = "windows"` (no console):
        // attach to the caller's console so output is visible.
        #[cfg(target_os = "windows")]
        unsafe {
            use windows::Win32::System::Console::AttachConsole;
            let _ = AttachConsole(0xFFFFFFFF);
        }
        match cli {
            Ok(transcribe) => {
                std::process::exit(tinyasr_desktop::cli::run_transcribe(transcribe));
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(2);
            }
        }
    }
    match parse_cli_mode(&args) {
        Ok(UpdateCliMode::ApplyUpdate(apply_args)) => {
            std::process::exit(run_apply_update_mode(&apply_args));
        }
        Ok(UpdateCliMode::CleanupUpdate(cleanup_args)) => {
            run_cleanup_update_mode(&cleanup_args);
        }
        Ok(UpdateCliMode::Normal) => {}
        Err(error) => {
            show_error_box(&error);
            return;
        }
    }

    let instance_guard = match acquire_or_notify_existing() {
        Ok(InstanceCheck::Primary(guard)) => guard,
        Ok(InstanceCheck::AlreadyRunning) => return,
        Err(error) => {
            show_error_box(&error);
            return;
        }
    };

    let engine = match AsrEngine::load_embedded() {
        Ok(e) => e,
        Err(err) => {
            show_error_box(&err);
            return;
        }
    };

    if let Err(err) = run_application(engine, &instance_guard) {
        show_error_box(&err);
    }
}

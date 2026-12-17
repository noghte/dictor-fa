pub mod apply;
pub mod transport;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use crossbeam_channel::{Sender, unbounded};

use crate::storage::logger::{LogLevel, log_event};
use crate::storage::paths;

pub const REPO_URL: &str = "https://github.com/payman21/dictor-fa";
pub const CHECK_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;

/// Тройка стабильной семантической версии `MAJOR.MINOR.PATCH`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Возвращает текущую скомпилированную версию из `Cargo.toml`.
pub fn current_version() -> SemVer {
    parse_semver(env!("CARGO_PKG_VERSION")).unwrap_or(SemVer {
        major: 0,
        minor: 0,
        patch: 0,
    })
}

/// Возвращает имя целевого релизного артефакта для текущей ОС.
pub fn current_asset_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "dictor-fa.exe"
    }
    #[cfg(target_os = "macos")]
    {
        "Dictor-macos-arm64.zip"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "dictor-fa"
    }
}

/// Разбирает стабильную версию вида `vX.Y.Z` или `X.Y.Z`.
/// Пререлизы и суффиксы (`-beta`, `-rc1`, `+build`) намеренно отклоняются.
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    let no_prefix = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    let mut parts = no_prefix.split('.');
    let major_s = parts.next()?;
    let minor_s = parts.next()?;
    let patch_s = parts.next()?;
    if parts.next().is_some() {
        return None;
    }

    let is_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !is_digits(major_s) || !is_digits(minor_s) || !is_digits(patch_s) {
        return None;
    }

    Some(SemVer {
        major: major_s.parse().ok()?,
        minor: minor_s.parse().ok()?,
        patch: patch_s.parse().ok()?,
    })
}

/// Извлекает тег `vX.Y.Z` и `SemVer` из URL редиректа GitHub Releases (`/releases/tag/vX.Y.Z`).
pub fn parse_release_tag_from_url(url: &str) -> Option<(String, SemVer)> {
    let clean = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .trim()
        .trim_end_matches('/');
    let marker = "/releases/tag/";
    let idx = clean.find(marker)?;
    let tag = &clean[idx + marker.len()..];
    if tag.is_empty() || tag.contains('/') {
        return None;
    }
    let ver = parse_semver(tag)?;
    Some((tag.to_string(), ver))
}

/// Находит SHA-256 (64 hex-символа в нижнем регистре) для `asset_name` в содержимом `SHA256SUMS.txt`.
pub fn parse_sha256sums(content: &str, asset_name: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut split = line.splitn(2, char::is_whitespace);
        let hash = split.next()?.trim();
        let file_part = split
            .next()?
            .trim()
            .trim_start_matches('*')
            .trim_start_matches("./");
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && file_part == asset_name
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Определяет, пора ли выполнять автоматическую фоновую проверку (интервал >= 24ч).
pub fn is_check_due(auto_check: bool, last_check_ms: u64, now_ms: u64) -> bool {
    auto_check && (last_check_ms == 0 || now_ms.saturating_sub(last_check_ms) >= CHECK_INTERVAL_MS)
}

/// Определяет, находится ли путь macOS на смонтированном `.dmg` (`/Volumes/...`) или в App Translocation.
pub fn is_macos_readonly_or_translocated(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.starts_with("/Volumes/") || s.contains("/AppTranslocation/")
}

/// Описание доступного стабильного релиза на GitHub Releases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseTarget {
    pub tag: String,
    pub version: SemVer,
    pub release_page_url: String,
    pub asset_name: String,
    pub asset_url: String,
    pub checksums_url: String,
}

pub fn build_release_target(tag: String, version: SemVer) -> ReleaseTarget {
    let asset_name = current_asset_name().to_string();
    let release_page_url = format!("{REPO_URL}/releases/tag/{tag}");
    let asset_url = format!("{REPO_URL}/releases/download/{tag}/{asset_name}");
    let checksums_url = format!("{REPO_URL}/releases/download/{tag}/SHA256SUMS.txt");
    ReleaseTarget {
        tag,
        version,
        release_page_url,
        asset_name,
        asset_url,
        checksums_url,
    }
}

/// Подготовленное и проверенное по SHA-256 обновление во временном staging-каталоге.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: SemVer,
    pub tag: String,
    pub staging_dir: PathBuf,
    pub artifact_path: PathBuf,
    pub staged_app_path: PathBuf,
    pub target_path: PathBuf,
}

/// Текущее состояние подсистемы обновлений для координатора и UI.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking {
        manual: bool,
    },
    UpToDate {
        current_version: String,
    },
    Available(ReleaseTarget),
    Downloading {
        version: String,
        received_bytes: u64,
        total_bytes: Option<u64>,
    },
    WaitingForIdle(ReleaseTarget),
    Applying {
        version: String,
    },
    SavedToDownloads {
        version: String,
        path: PathBuf,
    },
    Error {
        message: String,
        manual: bool,
    },
}

impl UpdateStatus {
    pub fn available_target(&self) -> Option<&ReleaseTarget> {
        match self {
            UpdateStatus::Available(t) | UpdateStatus::WaitingForIdle(t) => Some(t),
            _ => None,
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            UpdateStatus::Checking { .. }
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::WaitingForIdle(_)
                | UpdateStatus::Applying { .. }
        )
    }

    pub fn has_tray_badge(&self) -> bool {
        matches!(
            self,
            UpdateStatus::Available(_)
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::WaitingForIdle(_)
        )
    }

    pub fn download_percent(&self) -> Option<u8> {
        match self {
            UpdateStatus::Downloading {
                received_bytes,
                total_bytes: Some(total),
                ..
            } if *total > 0 => Some((received_bytes.saturating_mul(100) / *total).min(100) as u8),
            UpdateStatus::WaitingForIdle(_) | UpdateStatus::Applying { .. } => Some(100),
            _ => None,
        }
    }

    pub fn tray_menu_label(&self) -> Option<String> {
        match self {
            UpdateStatus::Available(target) => {
                Some(format!("Доступно обновление {} — Обновить", target.tag))
            }
            UpdateStatus::Downloading { version, .. } => match self.download_percent() {
                Some(pct) => Some(format!("Загрузка обновления v{version} ({pct}%)…")),
                None => Some(format!("Загрузка обновления v{version}…")),
            },
            UpdateStatus::WaitingForIdle(target) => Some(format!(
                "Обновление {} готово — ожидание простоя…",
                target.tag
            )),
            UpdateStatus::Applying { version } => {
                Some(format!("Установка обновления v{version}…"))
            }
            _ => None,
        }
    }

    pub fn settings_status_text(&self) -> String {
        let cur = current_version();
        match self {
            UpdateStatus::Idle => format!("Версия v{cur}"),
            UpdateStatus::Checking { .. } => format!("Версия v{cur} — проверка обновлений…"),
            UpdateStatus::UpToDate { current_version } => {
                format!("Установлена последняя версия v{current_version}")
            }
            UpdateStatus::Available(target) => {
                format!("Версия v{cur} — доступно обновление {}", target.tag)
            }
            UpdateStatus::Downloading {
                version,
                received_bytes,
                total_bytes,
            } => {
                let rx_mb = *received_bytes as f64 / (1024.0 * 1024.0);
                match total_bytes {
                    Some(total) if *total > 0 => {
                        let pct = (received_bytes.saturating_mul(100) / *total).min(100);
                        let tot_mb = *total as f64 / (1024.0 * 1024.0);
                        format!("Загрузка v{version}: {pct}% ({rx_mb:.1} / {tot_mb:.1} МиБ)")
                    }
                    _ => format!("Загрузка v{version}: {rx_mb:.1} МиБ…"),
                }
            }
            UpdateStatus::WaitingForIdle(target) => format!(
                "Обновление {} скачано — ожидание завершения диктовки/импорта…",
                target.tag
            ),
            UpdateStatus::Applying { version } => {
                format!("Применение обновления v{version} и перезапуск…")
            }
            UpdateStatus::SavedToDownloads { version, path } => format!(
                "v{version} сохранена в Загрузки: {}",
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("файл")
            ),
            UpdateStatus::Error { message, .. } => format!("Ошибка: {message}"),
        }
    }
}

/// Аргументы режима `--apply-update` (trampoline-подмена).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyArgs {
    pub pid: u32,
    pub target: PathBuf,
    pub staged: PathBuf,
    pub staging_dir: PathBuf,
    pub elevated: bool,
    pub autostart_enabled: bool,
    pub version_tag: Option<String>,
}

/// Аргументы режима `--cleanup-update` (очистка резервной копии после старта новой версии).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanupArgs {
    pub helper_pid: u32,
    pub bak_path: PathBuf,
    pub staging_dir: PathBuf,
    pub updated_version: Option<String>,
}

/// Режим запуска бинарника из аргументов командной строки.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCliMode {
    Normal,
    ApplyUpdate(ApplyArgs),
    CleanupUpdate(CleanupArgs),
}

fn next_arg_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, String> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .ok_or_else(|| format!("Отсутствует значение для аргумента {flag}"))
}

/// Разбирает служебные флаги обновления из `std::env::args()`.
pub fn parse_cli_mode(args: &[String]) -> Result<UpdateCliMode, String> {
    let has_apply = args.iter().any(|a| a == "--apply-update");
    let has_cleanup = args.iter().any(|a| a == "--cleanup-update");
    if !has_apply && !has_cleanup {
        return Ok(UpdateCliMode::Normal);
    }
    if has_apply && has_cleanup {
        return Err("Несовместимые флаги обновления".into());
    }

    if has_apply {
        let mut pid: Option<u32> = None;
        let mut target: Option<PathBuf> = None;
        let mut staged: Option<PathBuf> = None;
        let mut staging_dir: Option<PathBuf> = None;
        let mut elevated = false;
        let mut autostart_enabled = false;
        let mut version_tag: Option<String> = None;

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--apply-update" => {}
                "--elevated" => elevated = true,
                "--autostart" => autostart_enabled = true,
                "--pid" => {
                    let raw = next_arg_value(args, &mut i, "--pid")?;
                    pid = Some(
                        raw.parse::<u32>()
                            .map_err(|_| format!("Некорректный --pid: {raw}"))?,
                    );
                }
                "--target" => target = Some(PathBuf::from(next_arg_value(args, &mut i, "--target")?)),
                "--staged" => staged = Some(PathBuf::from(next_arg_value(args, &mut i, "--staged")?)),
                "--staging" => {
                    staging_dir = Some(PathBuf::from(next_arg_value(args, &mut i, "--staging")?))
                }
                "--version" => version_tag = Some(next_arg_value(args, &mut i, "--version")?),
                _ => {}
            }
            i += 1;
        }

        return Ok(UpdateCliMode::ApplyUpdate(ApplyArgs {
            pid: pid.ok_or("Не указан --pid")?,
            target: target.ok_or("Не указан --target")?,
            staged: staged.ok_or("Не указан --staged")?,
            staging_dir: staging_dir.ok_or("Не указан --staging")?,
            elevated,
            autostart_enabled,
            version_tag,
        }));
    }

    let mut helper_pid: Option<u32> = None;
    let mut bak_path: Option<PathBuf> = None;
    let mut staging_dir: Option<PathBuf> = None;
    let mut updated_version: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cleanup-update" => {}
            "--helper-pid" => {
                let raw = next_arg_value(args, &mut i, "--helper-pid")?;
                helper_pid = Some(
                    raw.parse::<u32>()
                        .map_err(|_| format!("Некорректный --helper-pid: {raw}"))?,
                );
            }
            "--bak" => bak_path = Some(PathBuf::from(next_arg_value(args, &mut i, "--bak")?)),
            "--staging" => {
                staging_dir = Some(PathBuf::from(next_arg_value(args, &mut i, "--staging")?))
            }
            "--updated-version" => {
                updated_version = Some(next_arg_value(args, &mut i, "--updated-version")?)
            }
            _ => {}
        }
        i += 1;
    }

    Ok(UpdateCliMode::CleanupUpdate(CleanupArgs {
        helper_pid: helper_pid.ok_or("Не указан --helper-pid")?,
        bak_path: bak_path.ok_or("Не указан --bak")?,
        staging_dir: staging_dir.ok_or("Не указан --staging")?,
        updated_version,
    }))
}

pub enum UpdateCommand {
    CheckLatest { manual: bool },
    DownloadAndVerify(ReleaseTarget),
    CancelDownload,
    Shutdown,
}

#[derive(Clone, Debug)]
pub enum UpdateUiEvent {
    CheckFinished {
        manual: bool,
        checked_at_unix_ms: u64,
        result: Result<Option<ReleaseTarget>, String>,
    },
    DownloadProgress {
        version: String,
        received_bytes: u64,
        total_bytes: Option<u64>,
    },
    DownloadReady(Result<StagedUpdate, String>),
}

/// Управляет выделенным фоновым потоком `tinyasr-updater`.
pub struct UpdateHandle {
    tx: Sender<UpdateCommand>,
    cancel_download: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl UpdateHandle {
    pub fn spawn(on_event: Box<dyn Fn(UpdateUiEvent) + Send + Sync>) -> Self {
        let (tx, rx) = unbounded::<UpdateCommand>();
        let cancel_download = Arc::new(AtomicBool::new(false));
        let cancel_worker = cancel_download.clone();

        let join = thread::Builder::new()
            .name("tinyasr-updater".into())
            .spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        UpdateCommand::CheckLatest { manual } => {
                            let latest_url = format!("{REPO_URL}/releases/latest");
                            let res = transport::resolve_latest_tag(&latest_url).map(|(tag, ver)| {
                                let local = current_version();
                                if ver > local {
                                    Some(build_release_target(tag, ver))
                                } else {
                                    None
                                }
                            });
                            match &res {
                                Ok(Some(target)) => log_event(
                                    LogLevel::Info,
                                    "update",
                                    format_args!("New release available: {}", target.tag),
                                ),
                                Ok(None) => log_event(
                                    LogLevel::Info,
                                    "update",
                                    format_args!("No updates available (current={})", current_version()),
                                ),
                                Err(err) => log_event(
                                    LogLevel::Warn,
                                    "update",
                                    format_args!("Release check failed (manual={manual}): {err}"),
                                ),
                            }
                            on_event(UpdateUiEvent::CheckFinished {
                                manual,
                                checked_at_unix_ms: paths::unix_time_ms(),
                                result: res,
                            });
                        }
                        UpdateCommand::DownloadAndVerify(target) => {
                            cancel_worker.store(false, Ordering::Release);
                            log_event(
                                LogLevel::Info,
                                "update",
                                format_args!("Starting update download for {}", target.tag),
                            );
                            let version_str = target.version.to_string();
                            let res = apply::download_and_stage(&target, &cancel_worker, |rx, total| {
                                on_event(UpdateUiEvent::DownloadProgress {
                                    version: version_str.clone(),
                                    received_bytes: rx,
                                    total_bytes: total,
                                });
                            });
                            if let Err(err) = &res {
                                log_event(
                                    LogLevel::Warn,
                                    "update",
                                    format_args!("Update download/verify failed: {err}"),
                                );
                            }
                            on_event(UpdateUiEvent::DownloadReady(res));
                        }
                        UpdateCommand::CancelDownload => {
                            cancel_worker.store(true, Ordering::Release);
                        }
                        UpdateCommand::Shutdown => {
                            cancel_worker.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
            })
            .ok();

        Self {
            tx,
            cancel_download,
            join,
        }
    }

    pub fn send(&self, cmd: UpdateCommand) {
        if matches!(cmd, UpdateCommand::CancelDownload | UpdateCommand::Shutdown) {
            self.cancel_download.store(true, Ordering::Release);
        }
        let _ = self.tx.send(cmd);
    }
}

impl Drop for UpdateHandle {
    fn drop(&mut self) {
        self.cancel_download.store(true, Ordering::Release);
        let _ = self.tx.send(UpdateCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stable_semver_and_rejects_prereleases() {
        assert_eq!(
            parse_semver("v0.2.0"),
            Some(SemVer {
                major: 0,
                minor: 2,
                patch: 0
            })
        );
        assert_eq!(
            parse_semver("1.10.3"),
            Some(SemVer {
                major: 1,
                minor: 10,
                patch: 3
            })
        );
        assert!(parse_semver("v0.3.0-rc1").is_none());
        assert!(parse_semver("0.3.0-beta.2").is_none());
        assert!(parse_semver("0.3").is_none());
        assert!(parse_semver("latest").is_none());
        assert!(parse_semver("v0.3.0") > parse_semver("0.2.9"));
    }

    #[test]
    fn parses_tag_from_github_redirect_url() {
        let parsed = parse_release_tag_from_url(
            "https://github.com/Nassami1/dictor-fa/releases/tag/v0.3.1/?ref=1#top",
        );
        assert_eq!(
            parsed,
            Some((
                "v0.3.1".to_string(),
                SemVer {
                    major: 0,
                    minor: 3,
                    patch: 1
                }
            ))
        );
        assert!(parse_release_tag_from_url("https://github.com/Nassami1/dictor-fa/releases/tag/v0.4.0-rc1").is_none());
        assert!(parse_release_tag_from_url("https://github.com/Nassami1/dictor-fa/releases").is_none());
    }

    #[test]
    fn parses_sha256sums_correctly() {
        let sample = "\
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  dictor.exe
ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789 *./Dictor-macos-arm64.zip
deadbeef  bad.exe
";
        assert_eq!(
            parse_sha256sums(sample, "dictor.exe").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(
            parse_sha256sums(sample, "Dictor-macos-arm64.zip").as_deref(),
            Some("abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789")
        );
        assert!(parse_sha256sums(sample, "bad.exe").is_none());
        assert!(parse_sha256sums(sample, "missing.exe").is_none());
    }

    #[test]
    fn check_due_respects_toggle_and_24h_interval() {
        let now = 100_000_000_000;
        assert!(!is_check_due(false, 0, now));
        assert!(!is_check_due(false, now - CHECK_INTERVAL_MS - 1, now));
        assert!(is_check_due(true, 0, now));
        assert!(!is_check_due(true, now - CHECK_INTERVAL_MS + 1000, now));
        assert!(is_check_due(true, now - CHECK_INTERVAL_MS, now));
    }

    #[test]
    fn detects_macos_readonly_and_translocated_paths() {
        assert!(is_macos_readonly_or_translocated(Path::new(
            "/Volumes/Dictor/Dictor.app"
        )));
        assert!(is_macos_readonly_or_translocated(Path::new(
            "/private/var/folders/xx/AppTranslocation/UUID/d/Dictor.app"
        )));
        assert!(!is_macos_readonly_or_translocated(Path::new(
            "/Applications/Dictor.app"
        )));
    }

    #[test]
    fn parses_cli_modes_roundtrip() {
        assert_eq!(
            parse_cli_mode(&["dictor".into()]).unwrap(),
            UpdateCliMode::Normal
        );

        let apply_args = vec![
            "dictor".into(),
            "--apply-update".into(),
            "--pid".into(),
            "4242".into(),
            "--target".into(),
            "C:\\Tools\\dictor.exe".into(),
            "--staged".into(),
            "C:\\Temp\\new.exe".into(),
            "--staging".into(),
            "C:\\Temp\\upd".into(),
            "--elevated".into(),
            "--autostart".into(),
            "--version".into(),
            "v0.3.0".into(),
        ];
        assert_eq!(
            parse_cli_mode(&apply_args).unwrap(),
            UpdateCliMode::ApplyUpdate(ApplyArgs {
                pid: 4242,
                target: PathBuf::from("C:\\Tools\\dictor.exe"),
                staged: PathBuf::from("C:\\Temp\\new.exe"),
                staging_dir: PathBuf::from("C:\\Temp\\upd"),
                elevated: true,
                autostart_enabled: true,
                version_tag: Some("v0.3.0".into()),
            })
        );

        let cleanup_args = vec![
            "dictor".into(),
            "--cleanup-update".into(),
            "--helper-pid".into(),
            "99".into(),
            "--bak".into(),
            "C:\\Tools\\dictor.exe.bak".into(),
            "--staging".into(),
            "C:\\Temp\\upd".into(),
            "--updated-version".into(),
            "v0.3.0".into(),
        ];
        assert_eq!(
            parse_cli_mode(&cleanup_args).unwrap(),
            UpdateCliMode::CleanupUpdate(CleanupArgs {
                helper_pid: 99,
                bak_path: PathBuf::from("C:\\Tools\\dictor.exe.bak"),
                staging_dir: PathBuf::from("C:\\Temp\\upd"),
                updated_version: Some("v0.3.0".into()),
            })
        );
    }
}

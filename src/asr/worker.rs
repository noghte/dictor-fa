use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use tinyasr::{Event, Models, Options, Session, Word};

use crate::asr::engine::AsrEngine;
use crate::asr::formatting::{append_words, compose_with_prefix};
use crate::storage::config::LanguageMode;
use crate::storage::draft::DraftSession;
use crate::storage::logger::{LogLevel, log_event};
use crate::storage::recordings::{Recording, RecordingReader};

pub enum AsrCommand {
    TranscribeFile {
        path: PathBuf,
        language: LanguageMode,
        cancel: Arc<AtomicBool>,
    },
    StartSession {
        session_id: u64,
        language_mode: LanguageMode,
        cancel_flag: Arc<AtomicBool>,
        recording: Arc<Recording>,
        draft_path: Option<PathBuf>,
    },
    FinishSession {
        session_id: u64,
    },
    CancelSession {
        session_id: u64,
        draft_path: Option<PathBuf>,
    },
    Shutdown,
}

#[derive(Clone, Debug)]
pub enum AsrUiEvent {
    FileProgress(u32),
    FileFinished(Result<Option<String>, String>),
    Partial {
        session_id: u64,
        text: String,
    },
    Completed {
        session_id: u64,
        text: String,
        language: Option<String>,
    },
    Cancelled {
        session_id: u64,
    },
    Failed {
        session_id: u64,
        error: String,
    },
}

enum DictationCommand {
    StartSession {
        session_id: u64,
        language_mode: LanguageMode,
        cancel_flag: Arc<AtomicBool>,
        recording: Arc<Recording>,
        draft_path: Option<PathBuf>,
    },
    FinishSession {
        session_id: u64,
    },
    CancelSession {
        session_id: u64,
        draft_path: Option<PathBuf>,
    },
    Shutdown,
}

enum ImportCommand {
    TranscribeFile {
        path: PathBuf,
        language: LanguageMode,
        cancel: Arc<AtomicBool>,
    },
    Shutdown,
}

pub struct AsrWorkerHandle {
    dictation_tx: Sender<DictationCommand>,
    import_tx: Sender<ImportCommand>,
    import_busy: Arc<AtomicBool>,
    emit: Arc<dyn Fn(AsrUiEvent) + Send + Sync>,
    dictation_join: Option<JoinHandle<()>>,
    import_join: Option<JoinHandle<()>>,
}

impl AsrWorkerHandle {
    pub fn spawn(engine: AsrEngine, event_callback: Box<dyn Fn(AsrUiEvent) + Send + Sync>) -> Self {
        let models = engine.models().clone();
        let low_cpu = engine.cpu_profile().low_cpu;
        let emit: Arc<dyn Fn(AsrUiEvent) + Send + Sync> = Arc::from(event_callback);
        let import_busy = Arc::new(AtomicBool::new(false));

        let (dictation_tx, dictation_rx) = unbounded::<DictationCommand>();
        let dictation_models = models.clone();
        let dictation_emit = emit.clone();
        let dictation_join = thread::Builder::new()
            .name("tinyasr-dictation".to_string())
            .spawn(move || {
                run_dictation_loop(dictation_models, low_cpu, dictation_rx, dictation_emit);
            })
            .expect("spawn tinyasr dictation worker thread");

        let (import_tx, import_rx) = unbounded::<ImportCommand>();
        let import_emit = emit.clone();
        let import_busy_worker = import_busy.clone();
        let import_join = thread::Builder::new()
            .name("tinyasr-import".to_string())
            .spawn(move || {
                run_import_loop(models, low_cpu, import_rx, import_busy_worker, import_emit);
            })
            .expect("spawn tinyasr import worker thread");

        Self {
            dictation_tx,
            import_tx,
            import_busy,
            emit,
            dictation_join: Some(dictation_join),
            import_join: Some(import_join),
        }
    }

    pub fn send(&self, cmd: AsrCommand) {
        match cmd {
            AsrCommand::TranscribeFile {
                path,
                language,
                cancel,
            } => {
                if self
                    .import_busy
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    (self.emit)(AsrUiEvent::FileFinished(Err(
                        "یک فایل در حال پردازش است. منتظر بمانید یا لغو کنید."
                            .into(),
                    )));
                    return;
                }
                if self
                    .import_tx
                    .send(ImportCommand::TranscribeFile {
                        path,
                        language,
                        cancel,
                    })
                    .is_err()
                {
                    self.import_busy.store(false, Ordering::Release);
                    (self.emit)(AsrUiEvent::FileFinished(Err(
                        "رونویسی فایل متوقف شده است.".into(),
                    )));
                }
            }
            AsrCommand::StartSession {
                session_id,
                language_mode,
                cancel_flag,
                recording,
                draft_path,
            } => {
                let _ = self.dictation_tx.send(DictationCommand::StartSession {
                    session_id,
                    language_mode,
                    cancel_flag,
                    recording,
                    draft_path,
                });
            }
            AsrCommand::FinishSession { session_id } => {
                let _ = self
                    .dictation_tx
                    .send(DictationCommand::FinishSession { session_id });
            }
            AsrCommand::CancelSession {
                session_id,
                draft_path,
            } => {
                let _ = self.dictation_tx.send(DictationCommand::CancelSession {
                    session_id,
                    draft_path,
                });
            }
            AsrCommand::Shutdown => {
                let _ = self.dictation_tx.send(DictationCommand::Shutdown);
                let _ = self.import_tx.send(ImportCommand::Shutdown);
            }
        }
    }
}

impl Drop for AsrWorkerHandle {
    fn drop(&mut self) {
        let _ = self.dictation_tx.send(DictationCommand::Shutdown);
        let _ = self.import_tx.send(ImportCommand::Shutdown);
        if let Some(join) = self.dictation_join.take() {
            let _ = join.join();
        }
        if let Some(join) = self.import_join.take() {
            let _ = join.join();
        }
    }
}

struct ActiveSession<'m> {
    id: u64,
    session: Session<'m>,
    committed: String,
    has_committed: bool,
    draft_path: Option<PathBuf>,
    draft_len: usize,
    next_checkpoint: Instant,
    open: Vec<Word>,
    tail: Vec<Word>,
    last_lang: Option<String>,
    cancel_flag: Arc<AtomicBool>,
    recording: Arc<Recording>,
    reader: RecordingReader,
}

impl<'m> ActiveSession<'m> {
    fn apply_events(&mut self, events: Vec<Event>) -> bool {
        let mut changed = false;
        for ev in events {
            match ev {
                Event::Commit(words) => {
                    append_words(&mut self.committed, &mut self.has_committed, &words);
                    self.open.clear();
                    self.tail.clear();
                    changed = true;
                }
                Event::Partial { open, tail } => {
                    self.open = open;
                    self.tail = tail;
                    changed = true;
                }
                Event::Language(lang) => {
                    self.last_lang = Some(lang);
                }
                Event::Eou { .. } => {}
            }
        }
        changed
    }

    fn current_text(&self) -> String {
        let start = self
            .committed
            .char_indices()
            .rev()
            .nth(360)
            .map_or(0, |(idx, _)| idx);
        compose_with_prefix(
            &self.committed[start..],
            self.has_committed,
            &self.open,
            &self.tail,
        )
    }

    fn checkpoint_draft(&mut self, force: bool) {
        let Some(path) = &self.draft_path else { return };
        let now = Instant::now();
        if self.committed.len() == self.draft_len || (!force && now < self.next_checkpoint) {
            return;
        }
        self.next_checkpoint = now + Duration::from_secs(1);
        if DraftSession::checkpoint(path, self.id, &self.committed, self.last_lang.clone()).is_ok()
        {
            self.draft_len = self.committed.len();
        } else {
            log_event(
                LogLevel::Warn,
                "draft",
                "Could not save the committed transcript checkpoint",
            );
        }
    }

    fn advance_recording(&mut self) -> io::Result<Option<bool>> {
        let Some(samples) = self.reader.read(&self.recording)? else {
            return Ok(None);
        };
        let events = self.session.push(&samples);
        Ok(Some(self.apply_events(events)))
    }

    fn report_read_failure(&self, error: io::Error, emit: &dyn Fn(AsrUiEvent)) {
        let message = format!("ضبط خوانده نشد: {error}");
        #[cfg(target_os = "windows")]
        let mut message = message;
        #[cfg(target_os = "windows")]
        let partial =
            compose_with_prefix(&self.committed, self.has_committed, &self.open, &self.tail);
        #[cfg(target_os = "windows")]
        if !partial.is_empty() && self.recording.save_partial(&partial).is_ok() {
            message.push_str(". متن موقت ذخیره شد");
        }
        emit(AsrUiEvent::Failed {
            session_id: self.id,
            error: message,
        });
    }
}

pub(super) fn speech_session(
    models: &Models,
    language: LanguageMode,
    low_cpu: bool,
) -> Session<'_> {
    let started = Instant::now();
    Session::new(
        models,
        language.tinyasr_langs(),
        Options {
            start_lang: language.start_lang().to_string(),
            clock: Some(Box::new(move || started.elapsed().as_secs_f64())),
            decode_rtf: 0.1,
            beam: tinyasr::DEFAULT_BEAM,
            low_cpu,
        },
    )
}

mod thread_priority {
    #[cfg(target_os = "macos")]
    pub(super) fn prefer_interactive() {
        unsafe {
            let _ = libc::pthread_set_qos_class_self_np(
                libc::qos_class_t::QOS_CLASS_USER_INITIATED,
                0,
            );
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn prefer_interactive() {}

    #[cfg(target_os = "macos")]
    pub(super) fn prefer_background() {
        unsafe {
            let _ =
                libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
        }
    }

    #[cfg(target_os = "windows")]
    pub(super) fn prefer_background() {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub(super) fn prefer_background() {}
}

fn run_import_loop(
    models: Arc<Models>,
    low_cpu: bool,
    rx: Receiver<ImportCommand>,
    import_busy: Arc<AtomicBool>,
    emit: Arc<dyn Fn(AsrUiEvent) + Send + Sync>,
) {
    thread_priority::prefer_background();
    while let Ok(command) = rx.recv() {
        match command {
            ImportCommand::TranscribeFile {
                path,
                language,
                cancel,
            } => {
                let result = super::file::transcribe(
                    &models,
                    &path,
                    language,
                    low_cpu,
                    &cancel,
                    |progress| emit(AsrUiEvent::FileProgress(progress)),
                );
                // Освобождаем слот до отправки события завершения, чтобы следующий
                // импорт по FileFinished не получил ложный отказ занятости.
                import_busy.store(false, Ordering::Release);
                emit(AsrUiEvent::FileFinished(result));
            }
            ImportCommand::Shutdown => break,
        }
    }
}

fn run_dictation_loop(
    models: Arc<Models>,
    low_cpu: bool,
    rx: Receiver<DictationCommand>,
    emit: Arc<dyn Fn(AsrUiEvent) + Send + Sync>,
) {
    thread_priority::prefer_interactive();
    let mut active: Option<ActiveSession<'_>> = None;

    loop {
        let command = if let Some(cur) = active.as_ref() {
            let wait = if cur.reader.has_samples(&cur.recording) {
                Duration::ZERO
            } else {
                Duration::from_millis(15)
            };
            match rx.recv_timeout(wait) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => None,
            }
        } else {
            let Ok(command) = rx.recv() else { break };
            Some(command)
        };
        let Some(cmd) = command else {
            if let Some(cur) = active.as_mut() {
                if cur.cancel_flag.load(Ordering::Acquire) {
                    cur.checkpoint_draft(true);
                    emit(AsrUiEvent::Cancelled { session_id: cur.id });
                    active = None;
                    continue;
                }
                match cur.advance_recording() {
                    Ok(Some(true)) => emit(AsrUiEvent::Partial {
                        session_id: cur.id,
                        text: cur.current_text(),
                    }),
                    Ok(_) => {}
                    Err(error) => {
                        cur.report_read_failure(error, emit.as_ref());
                        active = None;
                    }
                }
                if let Some(cur) = active.as_mut() {
                    cur.checkpoint_draft(false);
                }
            }
            continue;
        };
        match cmd {
            DictationCommand::StartSession {
                session_id,
                language_mode,
                cancel_flag,
                recording,
                draft_path,
            } => {
                if cancel_flag.load(Ordering::Acquire) {
                    emit(AsrUiEvent::Cancelled { session_id });
                    continue;
                }
                let session = speech_session(&models, language_mode, low_cpu);
                active = Some(ActiveSession {
                    id: session_id,
                    session,
                    committed: String::new(),
                    has_committed: false,
                    draft_path,
                    draft_len: 0,
                    next_checkpoint: Instant::now(),
                    open: Vec::new(),
                    tail: Vec::new(),
                    last_lang: Some(language_mode.start_lang().to_string()),
                    cancel_flag,
                    recording,
                    #[cfg(target_os = "macos")]
                    reader: RecordingReader,
                    #[cfg(target_os = "windows")]
                    reader: RecordingReader::default(),
                });
            }
            DictationCommand::FinishSession { session_id } => {
                let Some(mut cur) = active.take() else {
                    continue;
                };
                if cur.id != session_id {
                    active = Some(cur);
                    continue;
                }
                let ready = loop {
                    if cur.cancel_flag.load(Ordering::Acquire) {
                        cur.checkpoint_draft(true);
                        emit(AsrUiEvent::Cancelled { session_id });
                        break false;
                    }
                    match cur.advance_recording() {
                        Ok(Some(_)) => cur.checkpoint_draft(false),
                        Ok(None) => break true,
                        Err(error) => {
                            cur.report_read_failure(error, emit.as_ref());
                            break false;
                        }
                    }
                };
                if !ready {
                    continue;
                }
                let events = cur.session.finish();
                cur.apply_events(events);
                cur.checkpoint_draft(true);
                let final_text = cur.committed;
                let lang = cur
                    .last_lang
                    .or_else(|| Some(cur.session.lang().to_string()));
                emit(AsrUiEvent::Completed {
                    session_id,
                    text: final_text,
                    language: lang,
                });
            }
            DictationCommand::CancelSession {
                session_id,
                draft_path,
            } => {
                if let Some(cur) = &active
                    && cur.id == session_id
                {
                    active = None;
                    emit(AsrUiEvent::Cancelled { session_id });
                }
                if let Some(path) = draft_path {
                    let _ = DraftSession::clear(&path);
                }
            }
            DictationCommand::Shutdown => {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_import_channel_releases_busy_slot_and_reports_error() {
        let (dictation_tx, _dictation_rx) = unbounded();
        let (import_tx, import_rx) = unbounded();
        drop(import_rx);

        let (ev_tx, ev_rx) = unbounded();
        let handle = AsrWorkerHandle {
            dictation_tx,
            import_tx,
            import_busy: Arc::new(AtomicBool::new(false)),
            emit: Arc::new(move |ev| {
                let _ = ev_tx.send(ev);
            }),
            dictation_join: None,
            import_join: None,
        };

        handle.send(AsrCommand::TranscribeFile {
            path: PathBuf::from("missing.wav"),
            language: LanguageMode::Auto,
            cancel: Arc::new(AtomicBool::new(false)),
        });

        assert!(!handle.import_busy.load(Ordering::Acquire));
        match ev_rx.try_recv().expect("error event emitted") {
            AsrUiEvent::FileFinished(Err(err)) => assert!(!err.is_empty()),
            other => panic!("unexpected event: {other:?}"),
        }
    }
}

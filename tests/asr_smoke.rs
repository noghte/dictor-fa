use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::unbounded;
use tinyasr_desktop::asr::engine::AsrEngine;
use tinyasr_desktop::asr::formatting::format_transcript;
use tinyasr_desktop::asr::worker::{AsrCommand, AsrUiEvent, AsrWorkerHandle};
use tinyasr_desktop::storage::config::LanguageMode;
use tinyasr_desktop::storage::recordings::{Recording, RecordingWriter};
use tinyasr_desktop::{Event, Options, Session};

#[test]
fn embedded_en_fa_model_loads_and_processes_silence_cleanly() {
    let engine = AsrEngine::load_embedded().expect("embedded tinyasr model should load");
    let langs = engine.models().langs();
    assert!(langs.contains(&"fa"));
    assert!(langs.contains(&"en"));
    assert_eq!(langs.len(), 2);

    let mut session = Session::new(
        engine.models(),
        LanguageMode::Auto.tinyasr_langs(),
        Options {
            start_lang: LanguageMode::Auto.start_lang().to_string(),
            clock: None,
            decode_rtf: 0.1,
            beam: tinyasr::DEFAULT_BEAM,
            low_cpu: false,
        },
    );

    // 1.5 сек тишины на 16 кГц — должно отработать без паник и выдать пустую строку
    let silence = vec![0.0_f32; 24_000];
    let mut committed = Vec::new();
    for ev in session.push(&silence).into_iter().chain(session.finish()) {
        if let Event::Commit(words) = ev {
            committed.extend(words);
        }
    }

    let text = format_transcript(&committed, &[], &[]);
    assert!(text.trim().is_empty());
}

fn write_silence_wav(path: &Path, channels: u16, sample_rate: u32, seconds: u32) {
    let mut wav = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    let total_samples = sample_rate as usize * channels as usize * seconds as usize;
    for _ in 0..total_samples {
        wav.write_sample(0_i16).unwrap();
    }
    wav.finalize().unwrap();
}

#[test]
fn import_handles_stereo_wav_cancel_and_invalid_file() {
    let dir = std::env::temp_dir().join(format!("dictor-import-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let valid = dir.join("тишина.wav");
    let invalid = dir.join("повреждённый.wav");
    write_silence_wav(&valid, 2, 44_100, 1);
    std::fs::write(&invalid, b"not a WAV").unwrap();
    let checksum_input = std::fs::read(&valid).unwrap();

    let engine = AsrEngine::load_embedded().expect("load model");
    let (tx, rx) = unbounded();
    let worker = AsrWorkerHandle::spawn(
        engine,
        Box::new(move |event| {
            let _ = tx.send(event);
        }),
    );
    let import = |path, cancelled| {
        worker.send(AsrCommand::TranscribeFile {
            path,
            language: LanguageMode::Fa,
            cancel: Arc::new(AtomicBool::new(cancelled)),
        });
        loop {
            if let AsrUiEvent::FileFinished(result) =
                rx.recv_timeout(Duration::from_secs(30)).unwrap()
            {
                break result;
            }
        }
    };
    assert_eq!(import(valid.clone(), false).unwrap(), Some(String::new()));
    assert_eq!(import(valid.clone(), true).unwrap(), None);
    assert!(import(invalid.clone(), false).is_err());
    assert_eq!(std::fs::read(&valid).unwrap(), checksum_input);

    std::fs::remove_file(valid).unwrap();
    std::fs::remove_file(invalid).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
#[ignore = "requires local recordings in the formats being checked"]
fn offline_file_import_recognizes_speech_across_formats() {
    let dir = std::env::var_os("DICTOR_AUDIO_FIXTURES").expect("path to fixture directory");
    let expected = std::env::var("DICTOR_AUDIO_EXPECTED").expect("expected text");
    let engine = AsrEngine::load_embedded().expect("load model");
    let (tx, rx) = unbounded();
    let worker = AsrWorkerHandle::spawn(
        engine,
        Box::new(move |event| {
            let _ = tx.send(event);
        }),
    );
    let mut fixtures: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    fixtures.sort();
    assert!(!fixtures.is_empty());
    for path in fixtures {
        let before = std::fs::read(&path).unwrap();
        worker.send(AsrCommand::TranscribeFile {
            path: path.clone(),
            language: LanguageMode::Fa,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        loop {
            if let AsrUiEvent::FileFinished(result) =
                rx.recv_timeout(Duration::from_secs(30)).unwrap()
            {
                let text = result
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
                    .unwrap();
                eprintln!("{}: {text}", path.file_name().unwrap().to_string_lossy());
                assert!(
                    text.to_lowercase().contains(&expected.to_lowercase()),
                    "{}",
                    path.display()
                );
                break;
            }
        }
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[test]
#[ignore = "requires a local 16 kHz mono PCM fixture"]
fn embedded_worker_streams_and_finalizes_speech() {
    let path = std::env::var_os("TINYASR_TEST_PCM16").expect("path to raw PCM signed 16-bit LE");
    let expected = std::env::var("TINYASR_TEST_EXPECTED").expect("word or phrase to recognize");
    let pcm = std::fs::read(path).expect("read PCM fixture");
    assert!(!pcm.is_empty() && pcm.len().is_multiple_of(2));
    let samples: Vec<f32> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
        .collect();
    let language_mode = match std::env::var("TINYASR_TEST_LANGUAGE").as_deref() {
        Ok("fa") => LanguageMode::Fa,
        Ok("en") => LanguageMode::En,
        _ => LanguageMode::Auto,
    };
    let start = Instant::now();
    let engine = AsrEngine::load_embedded().expect("load embedded models");
    let load_time = start.elapsed();
    let (tx, rx) = unbounded();
    let worker = AsrWorkerHandle::spawn(
        engine,
        Box::new(move |event| {
            let _ = tx.send(event);
        }),
    );
    #[cfg(target_os = "windows")]
    let disposable = std::env::temp_dir().join(format!("tinyasr-fixture-{}", std::process::id()));
    #[cfg(target_os = "windows")]
    let recording = Recording::new(&disposable);
    #[cfg(target_os = "macos")]
    let recording = Recording::in_memory();
    let mut writer = RecordingWriter::create(recording.clone()).expect("create wav spool");
    worker.send(AsrCommand::StartSession {
        session_id: 1,
        language_mode,
        cancel_flag: Arc::new(AtomicBool::new(false)),
        recording: recording.clone(),
        draft_path: None,
    });

    let started = Instant::now();
    let mut first_partial = None;
    for (index, chunk) in samples.chunks(320).enumerate() {
        writer.append(chunk).expect("append PCM");
        for event in rx.try_iter() {
            if matches!(event, AsrUiEvent::Partial { text, .. } if !text.trim().is_empty()) {
                first_partial.get_or_insert_with(|| started.elapsed());
            }
        }
        let expected_elapsed = Duration::from_millis((index as u64 + 1) * 20);
        thread::sleep(expected_elapsed.saturating_sub(started.elapsed()));
    }

    writer.finish().expect("finalize WAV");
    let finalizing = Instant::now();
    worker.send(AsrCommand::FinishSession { session_id: 1 });
    let text = loop {
        match rx
            .recv_deadline(finalizing + Duration::from_secs(8))
            .expect("final result")
        {
            AsrUiEvent::Completed { text, .. } => break text,
            AsrUiEvent::Partial { .. } => {}
            AsrUiEvent::Cancelled { .. } => panic!("speech session was cancelled"),
            AsrUiEvent::Failed { error, .. } => panic!("{error}"),
            AsrUiEvent::FileProgress(_) | AsrUiEvent::FileFinished(_) => unreachable!(),
        }
    };
    let first_partial = first_partial.expect("no preview before finalization");
    eprintln!(
        "Model load {load_time:?}; first partial {first_partial:?}; final pass {:?}; text {text:?}",
        finalizing.elapsed()
    );
    assert!(text.to_lowercase().contains(&expected.to_lowercase()));
    drop(worker);
    #[cfg(target_os = "windows")]
    std::fs::remove_file(recording.path()).expect("clean sound fixture");
    #[cfg(target_os = "windows")]
    std::fs::remove_dir(disposable).expect("clean sound fixture directory");
}

#[test]
fn concurrent_file_import_and_dictation_do_not_block_each_other() {
    let dir = std::env::temp_dir().join(format!("dictor-concurrent-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();

    let long_wav = dir.join("long.wav");
    let short_wav = dir.join("short.wav");
    write_silence_wav(&long_wav, 1, 44_100, 45);
    write_silence_wav(&short_wav, 1, 44_100, 1);

    let engine = AsrEngine::load_embedded().expect("load model");
    let (tx, rx) = unbounded();
    let worker = AsrWorkerHandle::spawn(
        engine,
        Box::new(move |event| {
            let _ = tx.send(event);
        }),
    );

    // 1. Запускаем импорт длинного файла и, не дожидаясь FileFinished, проводим сессию диктовки.
    let cancel_first = Arc::new(AtomicBool::new(false));
    worker.send(AsrCommand::TranscribeFile {
        path: long_wav.clone(),
        language: LanguageMode::Fa,
        cancel: cancel_first,
    });

    #[cfg(target_os = "windows")]
    let recording = Recording::new(&dir);
    #[cfg(target_os = "macos")]
    let recording = Recording::in_memory();
    let mut writer = RecordingWriter::create(recording.clone()).expect("create wav spool");
    writer.append(&vec![0.0_f32; 8_000]).expect("append PCM");
    writer.finish().expect("finalize WAV");

    worker.send(AsrCommand::StartSession {
        session_id: 42,
        language_mode: LanguageMode::Auto,
        cancel_flag: Arc::new(AtomicBool::new(false)),
        recording: recording.clone(),
        draft_path: None,
    });
    worker.send(AsrCommand::FinishSession { session_id: 42 });

    let mut dictation_done = false;
    let mut file_done = false;
    let mut dictation_finished_before_file = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(dictation_done && file_done) {
        match rx.recv_deadline(deadline).expect("receive concurrent ASR event") {
            AsrUiEvent::Completed { session_id: 42, .. } => {
                dictation_done = true;
                dictation_finished_before_file = !file_done;
            }
            AsrUiEvent::FileFinished(result) => {
                assert_eq!(result.unwrap(), Some(String::new()));
                file_done = true;
            }
            AsrUiEvent::FileProgress(_) | AsrUiEvent::Partial { .. } => {}
            AsrUiEvent::Cancelled { .. } => panic!("unexpected cancellation"),
            AsrUiEvent::Failed { error, .. } => panic!("dictation failed: {error}"),
            other => panic!("unexpected event: {other:?}"),
        }
    }
    assert!(
        dictation_finished_before_file,
        "expected dictation session to finish while the 45s file import was still running"
    );

    // 2. Повторный TranscribeFile поверх активного импорта отклоняется немедленно,
    // а после отмены первого слот импорта снова становится доступным.
    let cancel_second = Arc::new(AtomicBool::new(false));
    worker.send(AsrCommand::TranscribeFile {
        path: long_wav.clone(),
        language: LanguageMode::Fa,
        cancel: cancel_second.clone(),
    });
    worker.send(AsrCommand::TranscribeFile {
        path: short_wav.clone(),
        language: LanguageMode::Fa,
        cancel: Arc::new(AtomicBool::new(false)),
    });

    let reject_err = loop {
        match rx.recv_deadline(Instant::now() + Duration::from_secs(10)).expect("reject second import") {
            AsrUiEvent::FileFinished(Err(err)) => break err,
            AsrUiEvent::FileProgress(_) => {}
            other => panic!("expected immediate rejection before active file finished, got {other:?}"),
        }
    };
    assert!(reject_err.contains("یک فایل در حال پردازش است"));

    cancel_second.store(true, Ordering::Release);
    loop {
        match rx.recv_deadline(Instant::now() + Duration::from_secs(10)).expect("first import cancel") {
            AsrUiEvent::FileFinished(Ok(_)) => break,
            AsrUiEvent::FileProgress(_) => {}
            other => panic!("expected clean FileFinished after cancel, got {other:?}"),
        }
    }

    worker.send(AsrCommand::TranscribeFile {
        path: short_wav.clone(),
        language: LanguageMode::Fa,
        cancel: Arc::new(AtomicBool::new(false)),
    });
    loop {
        match rx.recv_deadline(Instant::now() + Duration::from_secs(15)).expect("third import after free") {
            AsrUiEvent::FileFinished(res) => {
                assert_eq!(res.unwrap(), Some(String::new()));
                break;
            }
            AsrUiEvent::FileProgress(_) => {}
            other => panic!("unexpected event on third import: {other:?}"),
        }
    }

    // 3. Обратный порядок: пока активна открытая сессия диктовки, импорт файла
    // стартует и завершается до остановки диктовки, не прерывая её.
    #[cfg(target_os = "windows")]
    let active_recording = Recording::new(&dir);
    #[cfg(target_os = "macos")]
    let active_recording = Recording::in_memory();
    let mut active_writer =
        RecordingWriter::create(active_recording.clone()).expect("create open dictation wav");
    active_writer
        .append(&vec![0.0_f32; 8_000])
        .expect("append initial dictation PCM");

    worker.send(AsrCommand::StartSession {
        session_id: 77,
        language_mode: LanguageMode::Auto,
        cancel_flag: Arc::new(AtomicBool::new(false)),
        recording: active_recording,
        draft_path: None,
    });
    worker.send(AsrCommand::TranscribeFile {
        path: short_wav,
        language: LanguageMode::Fa,
        cancel: Arc::new(AtomicBool::new(false)),
    });

    loop {
        match rx
            .recv_deadline(Instant::now() + Duration::from_secs(15))
            .expect("import completes while dictation is active")
        {
            AsrUiEvent::FileFinished(res) => {
                assert_eq!(res.unwrap(), Some(String::new()));
                break;
            }
            AsrUiEvent::FileProgress(_) | AsrUiEvent::Partial { .. } => {}
            other => panic!("unexpected event while dictation remained open: {other:?}"),
        }
    }

    active_writer.finish().expect("finalize open dictation WAV");
    worker.send(AsrCommand::FinishSession { session_id: 77 });
    loop {
        match rx
            .recv_deadline(Instant::now() + Duration::from_secs(15))
            .expect("open dictation completes after concurrent import")
        {
            AsrUiEvent::Completed { session_id: 77, .. } => break,
            AsrUiEvent::Partial { .. } => {}
            AsrUiEvent::Failed { error, .. } => panic!("open dictation failed: {error}"),
            other => panic!("unexpected event finalizing open dictation: {other:?}"),
        }
    }

    drop(worker);
    std::fs::remove_dir_all(dir).expect("clean concurrent test dir");
}

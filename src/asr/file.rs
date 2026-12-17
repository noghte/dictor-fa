use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::formats::{FormatOptions, TrackType, probe::Hint};
use symphonia::core::io::MediaSourceStream;
use symphonia_opus::OpusDecoder;
use tinyasr::{Event, Models};

use super::formatting::append_words;
use super::worker::speech_session;
use crate::audio::resample::Resampler16k;
use crate::storage::config::LanguageMode;
use tinyasr::Word;

fn language_mode_for(code: &str) -> LanguageMode {
    match code.to_ascii_lowercase().as_str() {
        "en" => LanguageMode::En,
        "fa" => LanguageMode::Fa,
        _ => LanguageMode::Auto,
    }
}

/// Transcribes `path` and returns committed words with timings (for `--srt`).
/// `low_cpu`: mirror of the import worker (`Some` reuses its default); `None`
/// keeps the pre-fork behaviour of the worker's own default.
pub(crate) fn transcribe_with_words(
    models: &Models,
    path: &Path,
    lang: Option<&str>,
    srt: bool,
    low_cpu: Option<bool>,
) -> Result<String, String> {
    let language = lang.map_or(LanguageMode::Auto, language_mode_for);
    let low_cpu = low_cpu.unwrap_or(models_low_cpu_default());
    let cancel = AtomicBool::new(false);
    let mut words: Vec<Word> = Vec::new();
    let words_out = transcribe_words(models, path, language, low_cpu, &cancel, &mut words)?;
    if words_out.is_none() {
        return Err("رونویسی لغو شد.".into());
    }
    if srt {
        Ok(format_srt(&words))
    } else {
        let mut text = String::new();
        let mut has_any = false;
        append_words(&mut text, &mut has_any, &words);
        Ok(text)
    }
}

fn models_low_cpu_default() -> bool {
    // Same heuristic as the import worker: weak machines (<=4 cores) save CPU.
    super::engine::AsrCpuProfile::detect().low_cpu
}

/// Formats committed `tinyasr` words as SubRip (sequential 1-based cue numbers).
fn format_srt(words: &[Word]) -> String {
    fn stamp(t: f32) -> String {
        let ms = (t.max(0.0) * 1000.0).round() as u64;
        format!(
            "{:02}:{:02}:{:02},{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1_000 % 60,
            ms % 1_000
        )
    }
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        // shortcut: cues can overlap on zero-length words; keep order, clamp end.
        let end = w.end.max(w.start + 0.04);
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            stamp(w.start),
            stamp(end),
            w.text
        ));
    }
    out
}

fn transcribe_words(
    models: &Models,
    path: &Path,
    language: LanguageMode,
    low_cpu: bool,
    cancel: &AtomicBool,
    words: &mut Vec<Word>,
) -> Result<Option<String>, String> {
    transcribe_impl(models, path, language, low_cpu, cancel, |_| {}, Some(words))
}

pub(crate) fn transcribe(
    models: &Models,
    path: &Path,
    language: LanguageMode,
    low_cpu: bool,
    cancel: &AtomicBool,
    progress: impl Fn(u32),
) -> Result<Option<String>, String> {
    transcribe_impl(
        models, path, language, low_cpu, cancel, progress, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn transcribe_impl(
    models: &Models,
    path: &Path,
    language: LanguageMode,
    low_cpu: bool,
    cancel: &AtomicBool,
    progress: impl Fn(u32),
    mut words_out: Option<&mut Vec<Word>>,
) -> Result<Option<String>, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(None);
    }
    let file = File::open(path).map_err(|error| format!("فایل باز نشد: {error}"))?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), Default::default())
        .map_err(|error| format!("فایل صوتی پشتیبانی نمی‌شود یا خراب است: {error}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or("این فایل صدا ندارد.")?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or("نوع کدک صدا مشخص نشد.")?;
    let track_id = track.id;
    let start = track.start_ts.get();
    let duration = track
        .duration
        .map(|duration| duration.get())
        .filter(|&value| value > 0);
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder_at_tier::<OpusDecoder>(Tier::Fallback);
    let mut decoder = codecs
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|error| format!("کدک صدا پشتیبانی نمی‌شود: {error}"))?;

    let mut session = speech_session(models, language, low_cpu);
    let mut result = String::new();
    let mut has_words = false;
    let mut accept = |events: Vec<Event>| {
        for event in events {
            if let Event::Commit(words) = event {
                append_words(&mut result, &mut has_words, &words);
                if let Some(out) = words_out.as_mut() {
                    out.extend(words);
                }
            }
        }
    };
    let mut next_notice = Instant::now();
    let mut samples = Vec::<f32>::new();
    let mut filter: Option<(u32, Resampler16k)> = None;
    while !cancel.load(Ordering::Acquire) {
        let Some(packet) = format
            .next_packet()
            .map_err(|error| format!("صدا خوانده نشد: {error}"))?
        else {
            if let Some((_, resampler)) = &mut filter {
                progress(99);
                accept(session.push(&resampler.finish()));
                accept(session.finish());
            }
            return Ok((!cancel.load(Ordering::Acquire)).then_some(result));
        };
        if packet.track_id != track_id {
            continue;
        }
        let audio = decoder
            .decode(&packet)
            .map_err(|error| format!("صدا رمزگشایی نشد: {error}"))?;
        let rate = audio.spec().rate();
        let channels = audio.spec().channels().count();
        if !(1..=32).contains(&channels) || !(8_000..=384_000).contains(&rate) {
            return Err("فقط ۱ تا ۳۲ کانال با ۸ تا ۳۸۴ کیلوهرتز پشتیبانی می‌شود.".into());
        }
        if filter
            .as_ref()
            .is_some_and(|(previous, _)| *previous != rate)
            && let Some((_, mut previous)) = filter.take()
        {
            accept(session.push(&previous.finish()));
        }
        let (_, resampler) = filter.get_or_insert_with(|| (rate, Resampler16k::new(rate)));
        samples.clear();
        audio.copy_to_vec_interleaved(&mut samples);
        for sample in &mut samples {
            if !sample.is_finite() {
                *sample = 0.0;
            }
        }
        for chunk in samples.chunks((rate as usize / 25) * channels) {
            if cancel.load(Ordering::Acquire) {
                return Ok(None);
            }
            let (pcm, _) = resampler.push(chunk, channels);
            accept(session.push(&pcm));
        }

        if next_notice <= Instant::now()
            && let Some(duration) = duration
        {
            let processed = packet.pts.get().saturating_sub(start).max(0) as u64;
            let position = processed.saturating_add(packet.dur.get()).min(duration);
            progress((position.saturating_mul(99) / duration) as u32);
            next_notice = Instant::now() + Duration::from_millis(180);
        }
    }
    Ok(None)
}

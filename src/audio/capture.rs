use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, DeviceId, ErrorKind, FromSample, I24, SampleFormat, SizedSample, StreamConfig,
};
use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded, select_biased};

use crate::audio::resample::Resampler16k;
use crate::storage::logger::{LogLevel, log_event};
use crate::storage::recordings::{Recording, RecordingWriter};

const PACKETS: usize = 512;

#[cfg(target_os = "windows")]
mod platform_priority {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::{
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
    };
    use windows::core::w;

    struct CapturePriority(Option<HANDLE>);

    thread_local! {
        static CAPTURE_PRIORITY: CapturePriority = {
            let mut task = 0;
            CapturePriority(unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task) }.ok())
        };
    }

    impl Drop for CapturePriority {
        fn drop(&mut self) {
            if let Some(handle) = self.0 {
                let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
            }
        }
    }

    pub fn touch_callback_thread() {
        CAPTURE_PRIORITY.with(|_| {});
    }
}

#[cfg(not(target_os = "windows"))]
mod platform_priority {
    pub fn touch_callback_thread() {}
}

#[derive(Clone, Debug)]
pub struct AudioInputDeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
struct CaptureStatus {
    started: AtomicBool,
    level: AtomicU32,
    xruns: AtomicU64,
    lost_frames: AtomicU64,
}

pub struct CaptureOutcome {
    pub failure: Option<String>,
    pub xruns: u64,
    pub lost_frames: u64,
}

impl CaptureOutcome {
    pub fn warning(&self) -> Option<String> {
        let mut warnings = Vec::new();
        if let Some(error) = &self.failure {
            warnings.push(format!("ضبط قطع شد. {error}"));
        }
        if self.xruns > 0 {
            warnings.push(format!(
                "خطای دستگاه صوتی: {}. ممکن است بخشی از صدا افتاده باشد.",
                self.xruns
            ));
        }
        if self.lost_frames > 0 {
            warnings.push(format!(
                "حافظهٔ ضبط پر شد. فریم‌های ازدست‌رفته: {}.",
                self.lost_frames
            ));
        }
        (!warnings.is_empty()).then(|| warnings.join(" "))
    }
}

pub fn list_input_devices() -> Vec<AudioInputDeviceInfo> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|device| {
            Some(AudioInputDeviceInfo {
                id: device.id().ok()?.to_string(),
                name: device.description().ok()?.name().to_owned(),
            })
        })
        .collect()
}

pub struct AudioCaptureHandle {
    stop: Option<Sender<()>>,
    join: Option<JoinHandle<()>>,
    outcome: Receiver<CaptureOutcome>,
    status: Arc<CaptureStatus>,
}

impl AudioCaptureHandle {
    pub fn start(
        device_id: Option<String>,
        recording: Option<Arc<Recording>>,
    ) -> Result<Self, String> {
        let (stop, closed) = bounded::<()>(0);
        let (finished, outcome) = bounded(1);
        let status = Arc::new(CaptureStatus::default());
        let thread_status = status.clone();
        let join = thread::Builder::new()
            .name("audio-capture".into())
            .spawn(move || {
                let result = run_capture(
                    device_id.as_deref(),
                    recording.clone(),
                    closed,
                    &thread_status,
                );
                let outcome = CaptureOutcome {
                    failure: result.err(),
                    xruns: thread_status.xruns.load(Ordering::Relaxed),
                    lost_frames: thread_status.lost_frames.load(Ordering::Relaxed),
                };
                if outcome.failure.is_some() || outcome.xruns > 0 || outcome.lost_frames > 0 {
                    log_event(LogLevel::Warn, "audio", format!(
                        "Capture summary: xruns={}, dropped_frames={}, device_or_storage_failure={}",
                        outcome.xruns, outcome.lost_frames, outcome.failure.is_some()
                    ));
                }
                #[cfg(target_os = "windows")]
                if let Some(recording) = recording
                    && recording.has_audio()
                    && let Some(warning) = outcome.warning()
                {
                    let _ = recording.save_status(&warning);
                }
                let _ = finished.send(outcome);
            })
            .map_err(|error| format!("ضبط آغاز نشد: {error}"))?;
        Ok(Self {
            stop: Some(stop),
            join: Some(join),
            outcome,
            status,
        })
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.status.level.load(Ordering::Relaxed))
    }

    pub fn has_started(&self) -> bool {
        self.status.started.load(Ordering::Acquire)
    }

    pub fn finished(&self) -> Option<CaptureOutcome> {
        match self.outcome.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(CaptureOutcome {
                failure: Some("ضبط ناگهان متوقف شد".into()),
                xruns: self.status.xruns.load(Ordering::Relaxed),
                lost_frames: self.status.lost_frames.load(Ordering::Relaxed),
            }),
        }
    }

    pub fn request_stop(&mut self) {
        drop(self.stop.take());
    }

    pub fn wait(mut self) {
        self.request_stop();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for AudioCaptureHandle {
    fn drop(&mut self) {
        self.request_stop();
    }
}

fn run_capture(
    id: Option<&str>,
    recording: Option<Arc<Recording>>,
    stop: Receiver<()>,
    status: &Arc<CaptureStatus>,
) -> Result<(), String> {
    if matches!(stop.try_recv(), Err(TryRecvError::Disconnected)) {
        return Ok(());
    }
    let host = cpal::default_host();
    let preferred = id
        .and_then(|id| DeviceId::from_str(id).ok())
        .and_then(|id| host.device_by_id(&id));
    let device = preferred
        .or_else(|| host.default_input_device())
        .ok_or("میکروفون پیدا نشد")?;
    let supported = device
        .default_input_config()
        .map_err(|error| format!("خطا در تنظیم میکروفون: {error}"))?;
    let format = supported.sample_format();
    let mut config = supported.config();
    let rate = config.sample_rate;
    if rate == 0 || config.channels == 0 {
        return Err("قالب صدای میکروفون نامعتبر است".into());
    }
    let frames_per_packet = (rate / 50).clamp(1, 8192) as usize;
    #[cfg(target_os = "windows")]
    { config.buffer_size = BufferSize::Fixed(rate / 8); }

    let (stream, packets) = open_stream(&device, config, format, frames_per_packet, status)
        .or_else(|_| {
            log_event(
                LogLevel::Info,
                "audio",
                "Device rejected fixed buffer; trying the system default",
            );
            config.buffer_size = BufferSize::Default;
            open_stream(&device, config, format, frames_per_packet, status)
        })
        .map_err(|error| format!("میکروفون باز نشد: {error}"))?;

    // WAV writer with TEMP fallback (task): a storage failure (AccessDenied,
    // long path, AV lock) must NEVER abort capture — retry once in %TEMP%,
    // then run writerless (ASR still receives audio; checkpoint recovery
    // simply has nothing to recover).
    #[cfg(target_os = "windows")]
    let mut writer = recording.and_then(|rec| {
        match RecordingWriter::create(rec) {
            Ok(w) => Some(w),
            Err(error) => {
                crate::storage::logger::log_event(
                    crate::storage::logger::LogLevel::Warn,
                    "audio",
                    format!("WAV create failed ({error}); retrying in TEMP"),
                );
                let temp_rec = Recording::new(&crate::storage::recordings::temp_folder());
                match RecordingWriter::create(temp_rec) {
                    Ok(w) => Some(w),
                    Err(temp_error) => {
                        crate::storage::logger::log_event(
                            crate::storage::logger::LogLevel::Warn,
                            "audio",
                            format!("WAV TEMP create failed ({temp_error}); recording without WAV"),
                        );
                        None
                    }
                }
            }
        }
    });
    #[cfg(target_os = "macos")]
    let mut writer = recording.map(RecordingWriter);
    #[cfg(target_os = "windows")]
    let mut writer_failed_logged = false;
    let mut resampler = Resampler16k::new(rate);
    #[cfg(target_os = "macos")]
    let mut received_signal = false;
    let mut consume = |packet: &[f32], writer: &mut Option<RecordingWriter>| {
        let (samples, level) = resampler.push(packet, 1);
        #[cfg(target_os = "macos")]
        if let Some(w) = writer.as_mut() {
            received_signal |= level > 0.0;
            w.push(&samples);
        }
        #[cfg(target_os = "windows")]
        if let Some(w) = writer.as_mut()
            && let Err(error) = w.append(&samples)
        {
            if !writer_failed_logged {
                writer_failed_logged = true;
                crate::storage::logger::log_event(
                    crate::storage::logger::LogLevel::Warn,
                    "audio",
                    format!("WAV append failed ({error}); switching writer to TEMP"),
                );
            }
            // Switch to a fresh TEMP writer; keep capturing regardless.
            let temp_rec = Recording::new(&crate::storage::recordings::temp_folder());
            match RecordingWriter::create(temp_rec) {
                Ok(new_writer) => *writer = Some(new_writer),
                Err(temp_error) => {
                    crate::storage::logger::log_event(
                        crate::storage::logger::LogLevel::Warn,
                        "audio",
                        format!("WAV TEMP writer failed ({temp_error}); continuing without WAV"),
                    );
                    *writer = None;
                }
            }
        }
        status.level.store(level.to_bits(), Ordering::Relaxed);
        if !samples.is_empty() {
            status.started.store(true, Ordering::Release);
        }
    };

    let already_stopped = matches!(stop.try_recv(), Err(TryRecvError::Disconnected));
    let mut result = if already_stopped {
        Ok(())
    } else {
        stream
            .play()
            .map_err(|error| format!("ضبط شروع نشد: {error}"))
    };
    if !already_stopped && result.is_ok() {
        loop {
            select_biased! {
                recv(stop) -> _ => break,
                recv(packets.errors) -> error => {
                    result = Err(error.map_or_else(|_| "ارتباط با میکروفون قطع شد".into(), |error| error.to_string()));
                    break;
                }
                recv(packets.ready) -> packet => {
                    let Ok(packet) = packet else {
                        result = Err("میکروفون دیگر صدایی نمی‌فرستد".into());
                        break;
                    };
                    consume(&packet, &mut writer);
                    let _ = packets.free.try_send(packet);
                }
            }
        }
    }
    drop(stream);
    // WASAPI may hand us additional packets before its capture thread exits.
    for packet in packets.ready.try_iter() {
        consume(&packet, &mut writer);
    }
    #[cfg(target_os = "macos")]
    if let Some(w) = writer.as_mut() {
        w.push(&resampler.finish());
        if result.is_ok() && !received_signal && status.started.load(Ordering::Acquire) {
            return Err("ورودی صدا صفر است. میکروفون و مجوز آن را بررسی کنید.".into());
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(w) = writer.as_mut()
        && let Err(error) = w.append(&resampler.finish())
    {
        // Final flush failure is logged, never fatal (capture already done).
        crate::storage::logger::log_event(
            crate::storage::logger::LogLevel::Warn,
            "audio",
            format!("WAV final append failed (continuing): {error}"),
        );
    }
    #[cfg(target_os = "windows")]
    if let Some(writer) = writer
        && let Err(error) = writer.finish()
    {
        crate::storage::logger::log_event(
            crate::storage::logger::LogLevel::Warn,
            "audio",
            format!("WAV finish failed (continuing): {error}"),
        );
    }
    result
}

struct Packets {
    ready: Receiver<Vec<f32>>,
    free: Sender<Vec<f32>>,
    errors: Receiver<cpal::Error>,
}

fn open_stream(
    device: &cpal::Device,
    config: StreamConfig,
    format: SampleFormat,
    frames: usize,
    status: &Arc<CaptureStatus>,
) -> Result<(cpal::Stream, Packets), cpal::Error> {
    match format {
        SampleFormat::U8 => build_stream::<u8>(device, config, frames, status),
        SampleFormat::U16 => build_stream::<u16>(device, config, frames, status),
        SampleFormat::I16 => build_stream::<i16>(device, config, frames, status),
        SampleFormat::I24 => build_stream::<I24>(device, config, frames, status),
        SampleFormat::I32 => build_stream::<i32>(device, config, frames, status),
        SampleFormat::I64 => build_stream::<i64>(device, config, frames, status),
        SampleFormat::F32 => build_stream::<f32>(device, config, frames, status),
        SampleFormat::F64 => build_stream::<f64>(device, config, frames, status),
        _ => Err(ErrorKind::UnsupportedConfig.into()),
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    frames: usize,
    status: &Arc<CaptureStatus>,
) -> Result<(cpal::Stream, Packets), cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let (free, available) = bounded(PACKETS);
    let (filled, ready) = bounded(PACKETS);
    let (fatal, errors) = bounded(1);
    for _ in 0..PACKETS {
        let _ = free.try_send(Vec::<f32>::with_capacity(frames));
    }
    let input_status = status.clone();
    let error_status = status.clone();
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _| {
            platform_priority::touch_callback_thread();
            queue_samples(
                data,
                frames,
                channels,
                &available,
                &filled,
                &input_status.lost_frames,
            );
        },
        move |error| report_stream_error(error, &error_status, &fatal),
        None,
    )?;
    Ok((
        stream,
        Packets {
            ready,
            free,
            errors,
        },
    ))
}

fn queue_samples<T>(
    data: &[T],
    frames: usize,
    channels: usize,
    available: &Receiver<Vec<f32>>,
    filled: &Sender<Vec<f32>>,
    lost: &AtomicU64,
) where
    T: SizedSample,
    f32: FromSample<T>,
{
    for slice in data.chunks(frames * channels) {
        let Ok(mut packet) = available.try_recv() else {
            lost.fetch_add((slice.len() / channels) as u64, Ordering::Relaxed);
            continue;
        };
        packet.clear();
        packet.extend(slice.chunks_exact(channels).map(|frame| {
            let sum: f32 = frame
                .iter()
                .copied()
                .map(f32::from_sample_)
                .filter(|sample| sample.is_finite())
                .sum();
            sum / channels as f32
        }));
        // A free packet always owns one slot in the filled queue.
        let _ = filled.try_send(packet);
    }
}

fn report_stream_error(error: cpal::Error, status: &CaptureStatus, fatal: &Sender<cpal::Error>) {
    match error.kind() {
        ErrorKind::Xrun => {
            status.xruns.fetch_add(1, Ordering::Relaxed);
        }
        ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {}
        _ => {
            let _ = fatal.try_send(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xrun_is_not_a_fatal_stream_error() {
        let (tx, rx) = bounded(1);
        let status = CaptureStatus::default();
        for _ in 0..3 {
            report_stream_error(ErrorKind::Xrun.into(), &status, &tx);
        }
        assert_eq!(status.xruns.load(Ordering::Relaxed), 3);
        assert!(
            rx.try_recv().is_err(),
            "a recoverable xrun must not cancel the recording"
        );
        report_stream_error(ErrorKind::DeviceNotAvailable.into(), &status, &tx);
        assert_eq!(rx.try_recv().unwrap().kind(), ErrorKind::DeviceNotAvailable);
    }

    #[test]
    fn full_packet_pool_keeps_queued_audio_and_counts_missing_frames() {
        let (free, available) = bounded(2);
        let (filled, ready) = bounded(2);
        for _ in 0..2 {
            free.send(Vec::with_capacity(2)).unwrap();
        }
        let lost = AtomicU64::new(0);
        queue_samples(
            &[0.125_f32, 0.25, 0.5, 0.75, 1.0],
            2,
            1,
            &available,
            &filled,
            &lost,
        );
        assert_eq!(lost.load(Ordering::Relaxed), 1);
        assert_eq!(ready.try_recv().unwrap(), vec![0.125, 0.25]);
        assert_eq!(ready.try_recv().unwrap(), vec![0.5, 0.75]);
    }
}

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::paths;

const HEADER_BYTES: u64 = 44;
const MAX_DATA_BYTES: u64 = (u32::MAX as u64 - 36) & !1;
const SAMPLE_RATE: u32 = 16_000;
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

pub fn folder() -> io::Result<PathBuf> {
    Ok(paths::app_data_dir_resolved().join("Recordings"))
}

/// Recordings folder with %TEMP% fallback (task §6): if the app-data
/// Recordings dir cannot be created/opened (e.g. AccessDenied), fall back
/// to `%TEMP%\dictor-fa-recordings\` so dictation never aborts over storage.
/// Returns `(path, used_fallback)`.
pub fn folder_with_fallback() -> (PathBuf, bool) {
    let primary = match folder() {
        Ok(p) => p,
        Err(_) => return (temp_folder(), true),
    };
    match fs::create_dir_all(&primary) {
        Ok(()) => (primary, false),
        Err(_) => (temp_folder(), true),
    }
}

/// `%TEMP%\dictor-fa-recordings\` (created best-effort).
pub fn temp_folder() -> PathBuf {
    let dir = std::env::temp_dir().join("dictor-fa-recordings");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn to_base36(mut n: u128) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".to_string();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

pub struct Recording {
    path: PathBuf,
    data_bytes: AtomicU64,
}

impl Recording {
    pub fn new(dir: &Path) -> Arc<Self> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        // Short filename (deep/space exe paths + MAX_PATH headroom, task):
        // milliseconds in base36 (~8 chars) instead of zero-padded decimal.
        Arc::new(Self {
            path: dir.join(format!(
                "d{}-{}-{id}.wav",
                to_base36(timestamp),
                std::process::id()
            )),
            data_bytes: AtomicU64::new(0),
        })
    }

    pub fn has_audio(&self) -> bool {
        self.data_bytes.load(Ordering::Acquire) > 0
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn save_text(&self, text: &str) -> io::Result<()> {
        paths::atomic_write(&self.path.with_extension("txt"), text.as_bytes())
    }

    pub fn save_status(&self, text: &str) -> io::Result<()> {
        paths::atomic_write(&self.path.with_extension("status.txt"), text.as_bytes())
    }

    pub fn save_partial(&self, text: &str) -> io::Result<()> {
        paths::atomic_write(&self.path.with_extension("partial.txt"), text.as_bytes())
    }
}

pub struct RecordingWriter {
    recording: Arc<Recording>,
    file: File,
    buffer: Vec<u8>,
    checkpoint: Instant,
    checkpoint_failed: bool,
}

impl RecordingWriter {
    pub fn create(recording: Arc<Recording>) -> io::Result<Self> {
        fs::create_dir_all(recording.path.parent().unwrap())?;
        let mut file = File::create_new(&recording.path)?;
        file.write_all(&wav_header(0))?;
        file.sync_all()?;
        Ok(Self {
            recording,
            file,
            buffer: Vec::new(),
            checkpoint: Instant::now(),
            checkpoint_failed: false,
        })
    }

    pub fn append(&mut self, samples: &[f32]) -> io::Result<()> {
        let current = self.recording.data_bytes.load(Ordering::Relaxed);
        let total = current + samples.len() as u64 * 2;
        if total > MAX_DATA_BYTES {
            return Err(io::Error::other("حجم فایل WAV به حداکثر رسید"));
        }
        self.buffer.clear();
        self.buffer.extend(
            samples
                .iter()
                .map(|&sample| (sample.clamp(-1.0, 1.0) * 32768.0).round() as i16)
                .flat_map(i16::to_le_bytes),
        );
        self.file.write_all(&self.buffer)?;
        self.recording.data_bytes.store(total, Ordering::Release);
        if self.checkpoint.elapsed() >= Duration::from_secs(1) {
            // Checkpoint header rewrite is best-effort: a transient
            // AccessDenied (AV/indexer holding the WAV) must NOT kill the
            // capture session or the hotkey — log once and keep recording.
            // The final header is rewritten in finish() regardless.
            match write_header(&mut self.file, total) {
                Ok(()) => {
                    self.checkpoint = Instant::now();
                    self.checkpoint_failed = false;
                }
                Err(error) => {
                    if !self.checkpoint_failed {
                        self.checkpoint_failed = true;
                        crate::storage::logger::log_event(
                            crate::storage::logger::LogLevel::Warn,
                            "recordings",
                            format!("WAV checkpoint failed (continuing without it): {error}"),
                        );
                    }
                    // Retry sooner on the next append.
                    self.checkpoint = Instant::now() - Duration::from_millis(900);
                }
            }
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> {
        let len = self.file.metadata()?.len().saturating_sub(HEADER_BYTES) & !1;
        write_header(&mut self.file, len)?;
        self.recording.data_bytes.store(len, Ordering::Release);
        if len == 0 {
            drop(self.file);
            fs::remove_file(&self.recording.path)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct RecordingReader {
    file: Option<File>,
    position: u64,
}

impl RecordingReader {
    pub fn has_samples(&self, recording: &Recording) -> bool {
        self.position < recording.data_bytes.load(Ordering::Acquire)
    }

    pub fn read(&mut self, recording: &Recording) -> io::Result<Option<Vec<f32>>> {
        let mut bytes = [0; 2560];
        let available = recording
            .data_bytes
            .load(Ordering::Acquire)
            .saturating_sub(self.position);
        let size = available.min(bytes.len() as u64) as usize;
        if size == 0 {
            return Ok(None);
        }
        if self.file.is_none() {
            let mut file = File::open(&recording.path)?;
            file.seek(SeekFrom::Start(HEADER_BYTES))?;
            self.file = Some(file);
        }
        self.file.as_mut().unwrap().read_exact(&mut bytes[..size])?;
        self.position += size as u64;
        let samples = bytes[..size]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
            .collect();
        Ok(Some(samples))
    }
}

pub fn latest_unfinished() -> io::Result<Option<Arc<Recording>>> {
    let dir = folder()?;
    fs::create_dir_all(&dir)?;
    let mut candidates = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let file = entry.path();
        if file.extension().is_some_and(|ext| ext == "wav")
            && entry
                .file_name()
                .to_string_lossy()
                .starts_with("dictation-")
            && !file.with_extension("txt").try_exists()?
        {
            candidates.push(file);
        }
    }
    candidates.sort_unstable();
    for path in candidates.into_iter().rev() {
        if let Some(recording) = recover(path)? {
            return Ok(Some(Arc::new(recording)));
        }
    }
    Ok(None)
}

fn recover(path: PathBuf) -> io::Result<Option<Recording>> {
    let mut file = OpenOptions::new().read(true).write(true).open(&path)?;
    let len = file.metadata()?.len();
    if len <= HEADER_BYTES {
        return Ok(None);
    }
    let mut header = [0; HEADER_BYTES as usize];
    file.read_exact(&mut header)?;
    let empty = wav_header(0);
    if header[..4] != empty[..4] || header[8..40] != empty[8..40] {
        return Ok(None);
    }
    let bytes = (len - HEADER_BYTES) & !1;
    write_header(&mut file, bytes)?;
    Ok(Some(Recording {
        path,
        data_bytes: AtomicU64::new(bytes),
    }))
}

fn write_header(file: &mut File, data_bytes: u64) -> io::Result<()> {
    if data_bytes > MAX_DATA_BYTES {
        return Err(io::Error::other("ضبط برای قالب WAV بیش از حد بزرگ است"));
    }
    let bytes = data_bytes as u32;
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&(36 + bytes).to_le_bytes())?;
    file.seek(SeekFrom::Start(40))?;
    file.write_all(&bytes.to_le_bytes())?;
    file.seek(SeekFrom::End(0))?;
    file.sync_all()
}

fn wav_header(data_bytes: u32) -> [u8; HEADER_BYTES as usize] {
    let mut header =
        *b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\0\0\0\0\0\0\0\0\x02\0\x10\0data\0\0\0\0";
    header[4..8].copy_from_slice(&(36 + data_bytes).to_le_bytes());
    header[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    header[28..32].copy_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    header
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_recording() -> Arc<Recording> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        Arc::new(Recording {
            path: std::env::temp_dir()
                .join(format!("tinyasr-test-{}-{id}.wav", std::process::id())),
            data_bytes: AtomicU64::new(0),
        })
    }

    #[test]
    fn replays_all_persisted_audio_even_when_the_reader_falls_behind() {
        let recording = create_recording();
        let mut writer = RecordingWriter::create(recording.clone()).unwrap();
        let samples = vec![0.25; SAMPLE_RATE as usize];
        // The ASR reader can stall for minutes without retaining a queue of audio in RAM.
        for _ in 0..240 {
            writer.append(&samples).unwrap();
        }
        writer.finish().unwrap();
        let mut reader = RecordingReader::default();
        let mut count = 0;
        while let Some(chunk) = reader.read(&recording).unwrap() {
            assert!(chunk.iter().all(|&sample| sample == 0.25));
            count += chunk.len();
        }
        assert_eq!(count, samples.len() * 240);
        drop(reader);
        fs::remove_file(&recording.path).unwrap();
    }

    #[test]
    fn interrupted_wav_recovers_samples_after_the_last_checkpoint() {
        let recording = create_recording();
        let mut writer = RecordingWriter::create(recording.clone()).unwrap();
        writer.append(&[0.5, -0.5]).unwrap();
        drop(writer);
        let resumed = recover(recording.path.clone()).unwrap().unwrap();
        let mut reader = RecordingReader::default();
        assert_eq!(reader.read(&resumed).unwrap(), Some(vec![0.5, -0.5]));
        assert_eq!(
            &fs::read(&resumed.path).unwrap()[40..44],
            &4_u32.to_le_bytes()
        );
        drop(reader);
        fs::remove_file(&recording.path).unwrap();
    }
}

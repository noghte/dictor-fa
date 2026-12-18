// Live dictation has one producer and one ASR consumer. Drop consumed samples immediately.
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Recording {
    samples: Mutex<VecDeque<f32>>,
}

impl Recording {
    pub fn in_memory() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

pub struct RecordingWriter(pub Arc<Recording>);

impl RecordingWriter {
    pub fn push(&mut self, samples: &[f32]) {
        self.0.samples.lock().unwrap().extend(samples);
    }

    pub fn create(recording: Arc<Recording>) -> io::Result<Self> {
        Ok(Self(recording))
    }

    pub fn append(&mut self, samples: &[f32]) -> io::Result<()> {
        self.push(samples);
        Ok(())
    }

    pub fn finish(self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
pub struct RecordingReader;

impl RecordingReader {
    pub fn has_samples(&self, recording: &Recording) -> bool {
        !recording.samples.lock().unwrap().is_empty()
    }

    pub fn read(&mut self, recording: &Recording) -> io::Result<Option<Vec<f32>>> {
        let mut samples = recording.samples.lock().unwrap();
        let count = samples.len().min(1280);
        Ok((count > 0).then(|| samples.drain(..count).collect()))
    }
}

#[test]
fn consumes_audio_once_and_drains_after_stop() {
    let recording = Recording::in_memory();
    let mut writer = RecordingWriter::create(recording.clone()).unwrap();
    let mut reader = RecordingReader;
    writer.append(&[0.25; 1281]).unwrap();
    assert_eq!(reader.read(&recording).unwrap().unwrap(), vec![0.25; 1280]);
    writer.append(&[-0.5]).unwrap();
    writer.finish().unwrap();
    assert_eq!(reader.read(&recording).unwrap().unwrap(), vec![0.25, -0.5]);
    assert!(!reader.has_samples(&recording));
    assert!(reader.read(&recording).unwrap().is_none());
}

//! One explicit bus tap. A single writer drains a bounded SPSC queue. The
//! PipeWire callback never blocks, opens files, allocates or logs.
use std::fs::OpenOptions;
use std::io::{self, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::studio_audio::PcmStream;
use pipewire::core::CoreRc;
use pipewire::{
    properties::properties,
    stream::{StreamListener, StreamRc},
};

pub(crate) const RATE: u32 = 48_000;
const FRAMES: usize = 65536;
const MAX_DATA: u32 = (u32::MAX - 36) & !3;

pub(crate) struct Queue {
    // One interleaved stereo PCM16 frame per atomic word.
    frames: Box<[AtomicU32]>,
    read: AtomicUsize,
    written: AtomicUsize,
    negotiated: AtomicBool,
    failed: AtomicBool,
    stop: AtomicBool,
}

impl Queue {
    fn new() -> Self {
        Self {
            frames: (0..FRAMES).map(|_| AtomicU32::new(0)).collect(),
            read: AtomicUsize::new(0),
            written: AtomicUsize::new(0),
            negotiated: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        }
    }

    pub(crate) fn fail(&self) {
        self.failed.store(true, Release);
    }

    pub(crate) fn push(&self, samples: &[f32], channels: usize, rate: u32) {
        let (frames, tail) = samples.as_chunks::<2>();
        if channels != 2 || rate != RATE || !tail.is_empty() {
            return self.fail();
        }
        let pcm = |s: f32| (s * 32768.0) as i16 as u16 as u32;
        self.publish(
            frames
                .iter()
                .map(|pair| pcm(pair[0]) | (pcm(pair[1]) << 16)),
        );
    }

    fn publish(&self, frames: impl ExactSizeIterator<Item = u32>) {
        if self.failed.load(Relaxed) || self.stop.load(Relaxed) {
            return;
        }
        let start = self.written.load(Relaxed);
        let used = start.wrapping_sub(self.read.load(Acquire));
        let count = frames.len();
        if count > FRAMES.saturating_sub(used) {
            return self.fail();
        }
        for (i, frame) in frames.enumerate() {
            self.frames[start.wrapping_add(i) % FRAMES].store(frame, Relaxed);
        }
        self.written.store(start.wrapping_add(count), Release);
    }

    fn drain(&self, bytes: &mut Vec<u8>) {
        let start = self.read.load(Relaxed);
        let count = self.written.load(Acquire).wrapping_sub(start);
        bytes.clear();
        for i in 0..count {
            bytes.extend_from_slice(
                &self.frames[start.wrapping_add(i) % FRAMES]
                    .load(Relaxed)
                    .to_le_bytes(),
            );
        }
        self.read.store(start.wrapping_add(count), Release);
    }
}

pub(crate) fn header(n: u32) -> [u8; 44] {
    let mut h = [0; 44];
    h[..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + n).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..24].copy_from_slice(&[1, 0, 2, 0]);
    h[24..28].copy_from_slice(&RATE.to_le_bytes());
    h[28..32].copy_from_slice(&(RATE * 4).to_le_bytes());
    h[32..36].copy_from_slice(&[4, 0, 16, 0]);
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&n.to_le_bytes());
    h
}

fn write_wav(path: PathBuf, queue: Arc<Queue>) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let result = drain_wav(&mut file, &queue, MAX_DATA);
    file.sync_data()?;
    result
}

fn drain_wav(file: &mut (impl Write + Seek), queue: &Queue, limit: u32) -> io::Result<()> {
    let mut n = 0u32;
    let mut bytes = Vec::with_capacity(FRAMES * 4);
    let mut last = Instant::now();
    file.write_all(&header(0))?;
    let result = loop {
        let stopped = queue.stop.load(Acquire);
        queue.drain(&mut bytes);
        if !bytes.is_empty() {
            if bytes.len() as u32 > limit - n {
                break Err(io::Error::other("WAV size limit reached"));
            }
            if let Err(e) = file.write_all(&bytes) {
                break Err(e);
            }
            n += bytes.len() as u32;
            last = Instant::now();
        }
        if queue.failed.load(Acquire) {
            break Err(io::Error::other(
                "recording input lost, format changed or buffer filled",
            ));
        }
        if stopped || last.elapsed() > Duration::from_secs(5) {
            break if stopped && n > 0 {
                Ok(())
            } else {
                Err(io::Error::other("no audio frames received"))
            };
        }
        thread::sleep(Duration::from_millis(15));
    };
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header(n))?;
    result
}

fn recordable(info: &libspa::param::audio::AudioInfoRaw) -> bool {
    info.format() == libspa::param::audio::AudioFormat::F32LE
        && info.channels() == 2
        && info.rate() == RATE
}

pub(crate) struct Capture {
    pub node_name: String,
    // Unregister the main-loop format listener before disconnecting so a
    // normal teardown's final Format(None) cannot fail the file.
    _format: StreamListener<()>,
    _pcm: PcmStream,
}

impl Capture {
    fn open(core: CoreRc, queue: Arc<Queue>) -> io::Result<Self> {
        let name = "lm.meter.record";
        let stream = StreamRc::new(
            core,
            name,
            properties! {
                "media.type" => "Audio", "media.category" => "Capture",
                "node.name" => name, "node.autoconnect" => "false",
                "node.passive" => "false", "node.virtual" => "true",
                "state.restore-props" => "false"
            },
        )
        .map_err(|e| io::Error::other(e.to_string()))?;
        let format = queue.clone();
        let listener = stream
            .add_local_listener::<()>()
            .param_changed(move |_, _, id, param| {
                if id != libspa::param::ParamType::Format.as_raw() {
                    return;
                }
                let mut info = libspa::param::audio::AudioInfoRaw::new();
                let valid = param.is_some_and(|p| info.parse(p).is_ok() && recordable(&info));
                let had_format = format.negotiated.swap(valid, AcqRel);
                if !valid && (param.is_some() || had_format) {
                    format.fail();
                }
            })
            .register()
            .map_err(|e| io::Error::other(e.to_string()))?;
        let pcm = PcmStream::connect(stream, libspa::utils::Direction::Input, move |stream| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let [data] = buffer.datas_mut() else {
                return queue.fail();
            };
            let chunk = data.chunk();
            if chunk
                .flags()
                .contains(libspa::buffer::ChunkFlags::CORRUPTED)
            {
                return queue.fail();
            }
            let size = chunk.size() as usize;
            if size == 0 {
                return;
            }
            if !queue.negotiated.load(Acquire) {
                return queue.fail();
            }
            // SPA marks silence without guaranteeing that the mapped
            // buffer was cleared. Never copy a previous block into the WAV.
            let empty = chunk.flags().bits() as u32 & libspa::sys::SPA_CHUNK_FLAG_EMPTY != 0;
            let offset = chunk.offset() as usize;
            let stride = chunk.stride();
            match data
                .data()
                .and_then(|b| crate::meter::audio_chunk(b, offset, size, stride, 2))
            {
                Some(samples) if empty => queue.publish(std::iter::repeat_n(0, samples.len() / 2)),
                Some(samples) => queue.push(samples, 2, RATE),
                None => queue.fail(),
            }
        })
        .map_err(io::Error::other)?;
        Ok(Self {
            node_name: name.into(),
            _format: listener,
            _pcm: pcm,
        })
    }
}

pub(crate) struct Recording {
    pub source: String,
    pub stopped_hidden: bool,
    pub tap: Option<Capture>,
    queue: Arc<Queue>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl Recording {
    pub fn start(core: CoreRc, source: String, path: PathBuf) -> io::Result<Self> {
        let queue = Arc::new(Queue::new());
        let tap = Capture::open(core, queue.clone())?;
        let output = queue.clone();
        let worker = thread::Builder::new()
            .name("wav-writer".into())
            .spawn(move || write_wav(path, output))?;
        Ok(Self {
            source,
            stopped_hidden: false,
            tap: Some(tap),
            queue,
            worker: Some(worker),
        })
    }

    pub fn input_failed(&self) {
        self.queue.fail();
    }

    pub fn stop(&mut self) {
        self.tap.take();
        self.queue.stop.store(true, Release);
    }

    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_some_and(JoinHandle::is_finished)
    }

    pub fn finish(&mut self) -> io::Result<()> {
        self.stop();
        if let Some(handle) = self.worker.take() {
            handle
                .join()
                .map_err(|_| io::Error::other("recording worker exited"))??;
        }
        Ok(())
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_requires_interleaved_stereo_float_at_48k() {
        use libspa::param::audio::{AudioFormat, AudioInfoRaw};
        let mut info = AudioInfoRaw::new();
        info.set_format(AudioFormat::F32LE);
        info.set_rate(48_000);
        info.set_channels(2);
        assert!(recordable(&info));
        info.set_rate(44_100);
        assert!(!recordable(&info));
        info.set_rate(48_000);
        info.set_channels(1);
        assert!(!recordable(&info));
        info.set_channels(2);
        info.set_format(AudioFormat::S16LE);
        assert!(!recordable(&info));
    }

    #[test]
    fn stereo_pcm_wraps_clips_and_rejects_overrun() {
        let q = Queue::new();
        q.written.store(usize::MAX, Relaxed);
        q.read.store(usize::MAX, Relaxed);
        q.push(&[-2., 2., 0., 0.5], 2, RATE);
        let mut bytes = vec![];
        q.drain(&mut bytes);
        assert_eq!(bytes, [0, 128, 255, 127, 0, 0, 0, 64]);
        q.push(&vec![0.0; 2 * FRAMES + 2], 2, RATE);
        assert!(q.failed.load(Acquire));
    }

    #[test]
    fn bad_input_after_valid_audio_cannot_be_saved_as_a_success() {
        for (channels, rate, count) in [(1, RATE, 2), (2, 44_100, 2), (2, RATE, 1), (2, RATE, 0)] {
            let queue = Queue::new();
            queue.push(&[0.1, 0.2], 2, RATE);
            if count == 0 {
                queue.fail();
            } else {
                queue.push(&[0.1, 0.2][..count], channels, rate);
            }
            queue.stop.store(true, Release);
            let mut out = io::Cursor::new(Vec::new());
            assert!(drain_wav(&mut out, &queue, MAX_DATA).is_err());
            assert_eq!(&out.get_ref()[40..44], &4u32.to_le_bytes());
        }
    }

    #[test]
    fn riff_limit_and_short_writes_do_not_claim_unwritten_frames() {
        let queue = Queue::new();
        queue.push(&[0.5; 4], 2, RATE);
        queue.stop.store(true, Release);
        let mut out = io::Cursor::new(Vec::new());
        let error = drain_wav(&mut out, &queue, 4).unwrap_err();
        assert!(error.to_string().contains("limit"));
        assert_eq!(out.into_inner(), header(0));
        let queue = Queue::new();
        queue.push(&[0.5; 4], 2, RATE);
        queue.stop.store(true, Release);
        let mut short = [0u8; 46];
        let mut file = io::Cursor::new(&mut short[..]);
        assert_eq!(
            drain_wav(&mut file, &queue, MAX_DATA).unwrap_err().kind(),
            io::ErrorKind::WriteZero
        );
        assert_eq!(short[..44], header(0));
    }

    #[test]
    fn wav_header_matches_data_and_existing_files_are_never_truncated() {
        let dir = std::env::temp_dir().join(format!("lm-wav-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("out.wav");
        let q = Arc::new(Queue::new());
        q.push(&[-1., 0.5], 2, RATE);
        q.stop.store(true, Release);
        write_wav(path.clone(), q.clone()).unwrap();
        assert_eq!(
            write_wav(path.clone(), q).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[4..8], &40u32.to_le_bytes());
        assert_eq!(&bytes[40..], &[4, 0, 0, 0, 0, 128, 0, 64]);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}

#[cfg(test)]
mod stall;

//! Bounded local playback. File decoding runs before the engine command.
//! The stream waits for its explicit links before advancing the first frame.
use pipewire::{
    core::CoreRc,
    properties::properties,
    stream::{StreamFlags, StreamListener, StreamRc},
};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

const MAX: usize = 64 * 1024 * 1024;

pub fn read_wav(path: &std::path::Path) -> Result<Arc<[u8]>, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX as u64 {
        return Err("Choose a regular WAV file up to 64 MiB".into());
    }
    let mut bytes = Vec::new();
    file.take((MAX + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    parse(&bytes)
        .map(Arc::from)
        .ok_or_else(|| "Choose a 48 kHz stereo PCM16 WAV up to 64 MiB".into())
}

fn parse(buf: &[u8]) -> Option<&[u8]> {
    fn len(b: &[u8]) -> Option<usize> {
        Some(u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize)
    }
    if buf.len() > MAX
        || buf.get(..4)? != b"RIFF"
        || buf.get(8..12)? != b"WAVE"
        || len(&buf[4..])? != buf.len() - 8
    {
        return None;
    }
    let mut rest = &buf[12..];
    let mut fmt = false;
    let mut data = None;
    while !rest.is_empty() {
        let id = rest.get(..4)?;
        let n = len(&rest[4..])?;
        let chunk = rest.get(8..8usize.checked_add(n)?)?;
        match id {
            b"fmt " if !fmt => {
                if chunk.get(..16)? != [1, 0, 2, 0, 128, 187, 0, 0, 0, 238, 2, 0, 4, 0, 16, 0] {
                    return None;
                }
                fmt = true;
            }
            b"data" if data.is_none() && fmt && n > 0 && n.is_multiple_of(4) => data = Some(chunk),
            b"data" | b"fmt " => return None,
            _ => (),
        }
        rest = rest.get(8usize.checked_add(n)?.checked_add(n % 2)?..)?;
    }
    data
}

/// Generate a short stereo diffuse room response on the desktop worker.
/// The mixer retains an anonymous file descriptor for the convolver.
pub fn room() -> io::Result<Arc<File>> {
    use std::os::fd::FromRawFd;
    // SAFETY: a successful memfd_create returns a new, owned descriptor.
    let fd = unsafe { libc::memfd_create(c"lm-room".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    let mut samples = Vec::with_capacity(96000);
    let mut seed = 93241_u32;
    for frame in 0..24000 {
        let env = if frame < 720 {
            0.0
        } else {
            (-6.9 * (frame - 720) as f32 / 23280.).exp()
        };
        for _ in 0..2 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let v = ((seed >> 16) as i16 as f32 * env * 0.023) as i16;
            samples.extend_from_slice(&v.to_le_bytes());
        }
    }
    file.write_all(&crate::recording::header(samples.len() as u32))?;
    file.write_all(&samples)?;
    Ok(Arc::new(file))
}

pub(crate) struct Player {
    pub ready: Arc<AtomicBool>,
    pub done: Arc<AtomicBool>,
    _listener: StreamListener<usize>,
    _stream: StreamRc,
}

impl Player {
    pub fn open(core: CoreRc, name: &str, pcm: Arc<[u8]>, gain: f32) -> Result<Self, String> {
        if pcm.is_empty() || pcm.len() > MAX || !pcm.len().is_multiple_of(4) {
            return Err("Invalid PCM".into());
        }
        Self::stream(core, name, pcm, gain, None)
    }

    pub fn receiver(
        core: CoreRc,
        name: &str,
        ring: Arc<crate::vban::Ring>,
    ) -> Result<Self, String> {
        Self::stream(core, name, Arc::from([]), 1.0, Some(ring))
    }

    fn stream(
        core: CoreRc,
        name: &str,
        pcm: Arc<[u8]>,
        gain: f32,
        ring: Option<Arc<crate::vban::Ring>>,
    ) -> Result<Self, String> {
        let stream = StreamRc::new(
            core,
            name,
            properties! {
                "media.type"=>"Audio", "media.category"=>"Playback", "node.name"=>name,
                "node.autoconnect"=>"false","node.dont-reconnect"=>"true","node.virtual"=>"true",
                "state.restore-props"=>"false"
            },
        )
        .map_err(|e| e.to_string())?;
        let ready = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (go, end) = (ready.clone(), done.clone());
        let listener = stream
            .add_local_listener_with_user_data(0usize)
            .process(move |stream, cursor| {
                let Some(mut b) = stream.dequeue_buffer() else {
                    return;
                };
                let requested = b.requested() as usize;
                let Some(data) = b.datas_mut().first_mut() else {
                    return;
                };
                let Some(slice) = data.data() else { return };
                let frames = if requested == 0 {
                    slice.len() / 8
                } else {
                    requested.min(slice.len() / 8)
                };
                let out = &mut slice[..frames * 8];
                out.fill(0);
                if let Some(source) = &ring {
                    if go.load(Ordering::Acquire) {
                        source.render(out);
                    }
                } else if go.load(Ordering::Acquire) {
                    if *cursor == pcm.len() {
                        end.store(true, Ordering::Release);
                    }
                    for (src, dst) in pcm[*cursor..]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .zip(out.as_chunks_mut::<4>().0)
                    {
                        let value = i16::from_le_bytes(*src) as f32 * (gain / 32768.);
                        dst.copy_from_slice(&value.to_le_bytes());
                        *cursor += 2;
                    }
                }
                let chunk = data.chunk_mut();
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = 8;
                *chunk.size_mut() = (frames * 8) as u32;
            })
            .register()
            .map_err(|e| e.to_string())?;
        let mut info = libspa::param::audio::AudioInfoRaw::new();
        info.set_format(libspa::param::audio::AudioFormat::F32LE);
        info.set_rate(48000);
        info.set_channels(2);
        let mut pos = [0; libspa::sys::SPA_AUDIO_MAX_CHANNELS as usize];
        pos[0] = libspa::sys::SPA_AUDIO_CHANNEL_FL;
        pos[1] = libspa::sys::SPA_AUDIO_CHANNEL_FR;
        info.set_position(pos);
        let obj = libspa::pod::Object {
            type_: libspa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: libspa::param::ParamType::EnumFormat.as_raw(),
            properties: info.into(),
        };
        let bytes = libspa::pod::serialize::PodSerializer::serialize(
            io::Cursor::new(Vec::new()),
            &libspa::pod::Value::Object(obj),
        )
        .map_err(|_| "Cannot prepare PCM format")?
        .0
        .into_inner();
        let mut params = [libspa::pod::Pod::from_bytes(&bytes).ok_or("Invalid PCM format")?];
        stream
            .connect(
                libspa::utils::Direction::Output,
                None,
                StreamFlags::MAP_BUFFERS,
                &mut params,
            )
            .map_err(|e| e.to_string())?;
        Ok(Self {
            ready,
            done,
            _listener: listener,
            _stream: stream,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wav_checks_every_boundary() {
        let mut good = crate::recording::header(4).to_vec();
        good.extend([0; 4]);
        assert_eq!(parse(&good), Some(&good[44..]));
        for i in 0..good.len() {
            assert!(parse(&good[..i]).is_none());
        }
        for i in [4, 8, 16, 20, 22, 24, 28, 32, 34, 40] {
            let mut bad = good.clone();
            bad[i] ^= 255;
            assert!(parse(&bad).is_none());
        }
    }
}

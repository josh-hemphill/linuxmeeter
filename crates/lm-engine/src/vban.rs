//! One opt-in unicast receiver. Validate every datagram, including after
//! the stream starts. No UDP or allocation in the playback callback.
use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::{
    atomic::{AtomicU32, AtomicUsize, Ordering::*},
    Arc,
};
use std::time::{Duration, Instant};

const FRAMES: usize = 4096;
pub(crate) struct Ring {
    samples: Box<[AtomicU32]>,
    write: AtomicUsize,
    read: AtomicUsize,
}
impl Ring {
    fn push(&self, data: &[u8]) {
        let w = self.write.load(Relaxed);
        let used = w.wrapping_sub(self.read.load(Acquire));
        if used + data.len() / 4 > FRAMES {
            return;
        }
        for (i, chunk) in data.as_chunks::<4>().0.iter().enumerate() {
            self.samples[w.wrapping_add(i) % FRAMES].store(u32::from_le_bytes(*chunk), Relaxed);
        }
        self.write.store(w.wrapping_add(data.len() / 4), Release);
    }
    pub fn render(&self, out: &mut [u8]) {
        let r = self.read.load(Relaxed);
        let n = self.write.load(Acquire).wrapping_sub(r).min(out.len() / 8);
        for (i, frame) in out.as_chunks_mut::<8>().0.iter_mut().take(n).enumerate() {
            let value = self.samples[r.wrapping_add(i) % FRAMES].load(Relaxed);
            for (ch, s) in frame.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let v = (value >> (ch * 16)) as i16 as f32 / 32768.;
                s.copy_from_slice(&v.to_le_bytes());
            }
        }
        self.read.store(r.wrapping_add(n), Release);
    }
}

// VBAN PCM16, stereo, 48 kHz. Only this exact wire format is supported.
fn payload<'a>(buf: &'a [u8], name: &[u8; 16]) -> Option<(u32, &'a [u8])> {
    if buf.len() < 32
        || &buf[..4] != b"VBAN"
        || buf[4] != 3
        || buf[6] != 1
        || buf[7] != 1
        || &buf[8..24] != name
        || buf.len() != 28 + 4 * (buf[5] as usize + 1)
    {
        return None;
    }
    Some((u32::from_le_bytes(buf[24..28].try_into().ok()?), &buf[28..]))
}

pub(crate) struct Receiver {
    socket: UdpSocket,
    sender: Ipv4Addr,
    name: [u8; 16],
    pub ring: Arc<Ring>,
    last: Option<(u32, Instant)>,
    running: bool,
}

impl Receiver {
    pub fn open(local: Ipv4Addr, port: u16, sender: Ipv4Addr, name: &str) -> io::Result<Self> {
        let socket = UdpSocket::bind((local, port))?;
        socket.set_nonblocking(true)?;
        let mut id = [0; 16];
        id[..name.len()].copy_from_slice(name.as_bytes());
        Ok(Self {
            socket,
            sender,
            name: id,
            ring: Arc::new(Ring {
                samples: (0..FRAMES).map(|_| AtomicU32::new(0)).collect(),
                read: AtomicUsize::new(0),
                write: AtomicUsize::new(0),
            }),
            last: None,
            running: false,
        })
    }

    /// Called on the control loop. Discard packets during startup, route
    /// changes, and stalls. Never play an unrouted backlog into a new bus.
    pub fn tick(&mut self, active: bool) -> io::Result<()> {
        let play = active && self.running;
        if !play {
            self.ring.read.store(self.ring.write.load(Acquire), Release);
            self.last = None;
        }
        let mut packet = [0; 1053];
        for _ in 0..64 {
            let (n, from) = match self.socket.recv_from(&mut packet) {
                Ok(v) => v,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    self.running = active;
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            if !play || from.ip() != self.sender {
                continue;
            }
            let Some((seq, data)) = payload(&packet[..n], &self.name) else {
                continue;
            };
            if self.last.is_some_and(|(prev, time)| {
                time.elapsed() < Duration::from_secs(1) && seq.wrapping_sub(prev) as i32 <= 0
            }) {
                continue;
            }
            self.ring.push(data);
            self.last = Some((seq, Instant::now()));
        }
        self.running = play;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_truncation_names_and_wrong_format() {
        let mut b = [0; 32];
        b[..8].copy_from_slice(b"VBAN\x03\x00\x01\x01");
        assert!(payload(&b, &[0; 16]).is_some());
        assert!(payload(&b, &[1; 16]).is_none());
        for i in 0..32 {
            assert!(payload(&b[..i], &[0; 16]).is_none())
        }
        for i in 4..8 {
            let mut bad = b;
            bad[i] ^= 4;
            assert!(payload(&bad, &[0; 16]).is_none());
        }
    }
}

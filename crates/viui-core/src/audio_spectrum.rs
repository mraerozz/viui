//! Decoded title audio, upstream of the final mix. The host can run two producers.
use crate::host::{Host, LogLevel};
use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const N: usize = 1024;
const STALE: Duration = Duration::from_millis(250);
type Bands = [f32; 20];

struct Chunk {
    seq: usize,
    stream: u32,
    len: usize,
    pcm: [f32; 512],
}
struct Slot {
    state: AtomicU8,
    chunk: UnsafeCell<Chunk>,
}
// SAFETY: only the successful 0 -> 1 producer and the sole consumer observing
// 2 may access chunk. Both release ownership before the other can acquire it.
unsafe impl Sync for Slot {}

struct Tap {
    stopped: AtomicBool,
    cursor: AtomicUsize,
    slots: [Slot; 16],
    revision: AtomicUsize,
    bands: [AtomicU32; 20],
}
impl Tap {
    fn new() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            cursor: AtomicUsize::new(0),
            slots: std::array::from_fn(|_| Slot {
                state: AtomicU8::new(0),
                chunk: UnsafeCell::new(Chunk {
                    seq: 0,
                    stream: 0,
                    len: 0,
                    pcm: [0.; 512],
                }),
            }),
            revision: AtomicUsize::new(0),
            bands: Default::default(),
        }
    }

    fn push(&self, stream: u32, channels: usize, input: &[f32]) {
        for part in input.chunks(512 * channels).take(self.slots.len()) {
            let seq = self.cursor.fetch_add(1, Relaxed);
            let Some(slot) = (0..16)
                .map(|i| &self.slots[seq.wrapping_add(i) % 16])
                .find(|s| s.state.compare_exchange(0, 1, Acquire, Relaxed).is_ok())
            else {
                break;
            };
            // SAFETY: this producer owns the slot until publishing state 2.
            let c = unsafe { &mut *slot.chunk.get() };
            c.seq = seq;
            c.stream = stream;
            c.len = part.len() / channels;
            for (dst, frame) in c.pcm.iter_mut().zip(part.chunks_exact(channels)) {
                let x = if channels == 1 {
                    frame[0]
                } else {
                    (frame[0] + frame[1]) * 0.5
                };
                *dst = if x.is_finite() { x.clamp(-1., 1.) } else { 0. };
            }
            slot.state.store(2, Release);
        }
    }

    fn run(&self) {
        let mut streams = HashMap::<u32, History>::new();
        let mut envelope = Envelope::default();
        let mut last = Instant::now();
        let mut ready = Vec::with_capacity(self.slots.len());
        while !self.stopped.load(Acquire) {
            let now = Instant::now();
            let dt = now.duration_since(last).as_secs_f32();
            last = now;
            streams.retain(|_, h| now.duration_since(h.updated) <= STALE);
            ready.extend(self.slots.iter().filter(|s| s.state.load(Acquire) == 2));
            // SAFETY: a ready slot cannot be reclaimed until we store 0.
            ready.sort_unstable_by_key(|s| unsafe { (*s.chunk.get()).seq });
            for slot in ready.drain(..) {
                let c = unsafe { &*slot.chunk.get() };
                let h = streams.entry(c.stream).or_insert_with(|| History::new(now));
                h.append(&c.pcm[..c.len], now);
                slot.state.store(0, Release);
            }
            let mut peaks = [0_f32; 20];
            for h in streams.values_mut() {
                if h.dirty {
                    h.level = analyze(&h.samples);
                    h.dirty = false;
                }
                for (p, x) in peaks.iter_mut().zip(h.level) {
                    *p = p.max(x);
                }
            }
            let bands = envelope.update(peaks, dt);
            self.revision.fetch_add(1, AcqRel);
            for (dst, x) in self.bands.iter().zip(bands) {
                dst.store(x.to_bits(), Relaxed);
            }
            self.revision.fetch_add(1, Release);
            let idle = streams.is_empty() && bands == [0.; 20];
            thread::park_timeout(Duration::from_millis(if idle { 64 } else { 16 }));
        }
    }
}

fn sample_count(channels: u16, samples: *mut f32, frames: usize) -> Option<usize> {
    if !matches!(channels, 1 | 2) || samples.is_null() || !samples.is_aligned() {
        return None;
    }
    frames
        .checked_mul(usize::from(channels))
        .filter(|&n| n > 0 && n <= isize::MAX as usize / 4)
}

// Host ABI verified in pengvin-hle/src/modules/apu.rs (invoke_mod_pcm_taps) and
// pengvin-runtime/src/mods/audio.rs (register_apu_tap). Despite the SDK names,
// argument 2 is a stream ID and argument 5 is samples.len() / channels, in frames.
// The buffer contains frames * channels interleaved f32 values for this call only.
unsafe extern "C" fn apu_tap(
    user: usize,
    stream_id: u32,
    channels: u16,
    samples: *mut f32,
    frames: usize,
) {
    let Some(n) = sample_count(channels, samples, frames) else {
        return;
    };
    // SAFETY: registration pins Tap for late callbacks. The host owns the
    // interleaved buffer and guarantees it stays valid for this invocation.
    let tap = unsafe { &*(user as *const Tap) };
    if !tap.stopped.load(Acquire) {
        tap.push(stream_id, usize::from(channels), unsafe {
            std::slice::from_raw_parts(samples, n)
        });
    }
}

struct History {
    samples: [f32; N],
    updated: Instant,
    dirty: bool,
    level: Bands,
}
impl History {
    fn new(updated: Instant) -> Self {
        Self {
            samples: [0.; N],
            updated,
            dirty: false,
            level: [0.; 20],
        }
    }
    fn append(&mut self, pcm: &[f32], now: Instant) {
        self.samples.copy_within(pcm.len().., 0);
        self.samples[N - pcm.len()..].copy_from_slice(pcm);
        self.updated = now;
        self.dirty = true;
    }
}

// Hann-windowed radix-2 FFT. Include the closest bin for sub-bin bass bands.
fn analyze(pcm: &[f32; N]) -> Bands {
    use std::f32::consts::TAU;
    let mut fft = [(0., 0.); N];
    for (i, &sample) in pcm.iter().enumerate() {
        let j = i.reverse_bits() >> (usize::BITS - N.ilog2());
        fft[j].0 = sample * (0.5 - 0.5 * (TAU * i as f32 / (N - 1) as f32).cos());
    }
    for stage in 1..=N.ilog2() {
        let size = 1 << stage;
        let (si, co) = (-TAU / size as f32).sin_cos();
        for block in fft.chunks_exact_mut(size) {
            let (left, right) = block.split_at_mut(size / 2);
            let (mut re, mut im) = (1., 0.);
            for (a, b) in left.iter_mut().zip(right) {
                let (x, y) = (b.0 * re - b.1 * im, b.0 * im + b.1 * re);
                *b = (a.0 - x, a.1 - y);
                *a = (a.0 + x, a.1 + y);
                (re, im) = (re * co - im * si, re * si + im * co);
            }
        }
    }
    let bin = |i: usize| {
        (45. * (14000_f32 / 45.).powf(i as f32 / 20.) * N as f32 / 48000.).round() as usize
    };
    std::array::from_fn(|i| {
        let lo = bin(i);
        fft[lo..bin(i + 1).max(lo + 1)]
            .iter()
            .map(|(r, j)| r * r + j * j)
            .sum::<f32>()
            .sqrt()
            * (4. / N as f32)
    })
}

#[derive(Default)]
struct Envelope {
    reference: f32,
    level: Bands,
}
impl Envelope {
    fn update(&mut self, peaks: Bands, dt: f32) -> Bands {
        let db = peaks.map(|x| 20. * x.max(1e-6).log10());
        self.reference = db
            .into_iter()
            .fold((self.reference - dt * 12.).max(-35.), f32::max);
        for (old, p) in self.level.iter_mut().zip(db) {
            let target = ((p - self.reference + 56.) / 56.).clamp(0., 1.);
            let tau = if target > *old { 0.025 } else { 0.160 };
            *old += (target - *old) * (1. - (-dt / tau).exp());
            if *old < 0.0001 {
                *old = 0.;
            }
        }
        self.level
    }
}

pub struct Spectrum {
    // Individual unregister can race a cloned callback. Keep the allocation until
    // mod destruction. Client::close calls audio.stop_taps() before SDK shutdown,
    // and pengvin-core/src/callback.rs Callbacks::close drains running callbacks.
    tap: Arc<Tap>,
    worker: Mutex<Option<JoinHandle<()>>>,
}
impl Spectrum {
    pub fn new() -> Self {
        Self {
            tap: Arc::new(Tap::new()),
            worker: Mutex::new(None),
        }
    }

    pub fn start(&self, host: &Host) {
        let mut worker = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if worker.is_some() || self.tap.stopped.load(Acquire) {
            return;
        }
        let Some(audio) = host.audio() else { return };
        let Some(handle) = audio.register_apu_tap(apu_tap, Arc::as_ptr(&self.tap) as usize) else {
            host.log(LogLevel::Warn, "viui: audio tap unavailable");
            return;
        };
        let tap = Arc::clone(&self.tap);
        match thread::Builder::new().spawn(move || tap.run()) {
            Ok(join) => *worker = Some(join),
            Err(error) => {
                self.tap.stopped.store(true, Release);
                if !audio.unregister_apu_tap(handle) {
                    host.log(LogLevel::Warn, "viui: failed to unregister audio tap");
                }
                host.log(
                    LogLevel::Warn,
                    &format!("viui: spectrum worker unavailable ({error})"),
                );
            }
        }
    }

    pub fn sample(&self) -> Bands {
        // Retry a concurrent publication without waiting on the worker.
        for _ in 0..3 {
            let before = self.tap.revision.load(Acquire);
            if before & 1 != 0 {
                continue;
            }
            let bands = std::array::from_fn(|i| f32::from_bits(self.tap.bands[i].load(Relaxed)));
            std::sync::atomic::fence(Acquire);
            if self.tap.revision.load(Relaxed) == before {
                return bands;
            }
        }
        [0.; 20]
    }
    pub fn shutdown(&self) -> thread::Result<()> {
        // The host has already unregistered the tap on normal shutdown.
        self.tap.stopped.store(true, Release);
        let worker = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(worker) = worker {
            worker.thread().unpark();
            worker.join()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(hz: f32) -> Bands {
        analyze(&std::array::from_fn(|i| {
            (std::f32::consts::TAU * hz * i as f32 / 48000.).sin()
        }))
    }
    #[test]
    fn bass_and_treble() {
        let peak = |a: Bands| (0..20).max_by(|&i, &j| a[i].total_cmp(&a[j])).unwrap();
        assert!(peak(tone(120.)) < 6);
        assert!(peak(tone(4000.)) >= 14);
    }
    #[test]
    fn silence_decays() {
        let mut env = Envelope::default();
        assert!(env.update(tone(120.), 0.016).iter().any(|&v| v > 0.1));
        for _ in 0..110 {
            env.update([0.; 20], 0.016);
        }
        assert_eq!(env.level, [0.; 20]);
    }
    #[test]
    fn checked_frames_and_stereo() {
        let mut a = [1., -1., 1., 0.];
        let p = a.as_mut_ptr();
        assert_eq!(sample_count(2, p, 2), Some(4));
        for (ch, ptr, n) in [
            (0, p, 2),
            (3, p, 2),
            (1, std::ptr::null_mut(), 1),
            (2, p, usize::MAX),
        ] {
            assert_eq!(sample_count(ch, ptr, n), None);
        }
        let tap = Tap::new();
        unsafe { apu_tap(std::ptr::from_ref(&tap) as usize, 7, 2, p, 2) };
        let c = unsafe { &*tap.slots[0].chunk.get() };
        assert_eq!(&c.pcm[..c.len], &[0., 0.5]);
    }
    #[test]
    fn concurrent_producers_never_overwrite_ready_slots() {
        let tap = Tap::new();
        thread::scope(|scope| {
            for id in 1..=2 {
                let t = &tap;
                scope.spawn(move || {
                    for _ in 0..32 {
                        t.push(id, 1, &[id as f32 * 0.25; 512]);
                    }
                });
            }
        });
        let mut seq = std::collections::HashSet::new();
        for s in &tap.slots {
            assert_eq!(s.state.load(Acquire), 2);
            let c = unsafe { &*s.chunk.get() };
            assert!(seq.insert(c.seq));
            assert_eq!(c.pcm, [c.stream as f32 * 0.25; 512]);
        }
    }

    #[test]
    fn idempotent_shutdown_keeps_callback_alive_until_mod_drop() {
        let s = Spectrum::new();
        let owner = Arc::downgrade(&s.tap);
        let tap = Arc::clone(&s.tap);
        *s.worker.lock().unwrap() = Some(thread::spawn(move || tap.run()));
        let user = Arc::as_ptr(&s.tap) as usize;
        assert!(s.shutdown().is_ok());
        assert!(s.shutdown().is_ok());
        let mut pcm = [1., 1.];
        unsafe { apu_tap(user, 7, 2, pcm.as_mut_ptr(), 1) };
        assert_eq!(s.tap.cursor.load(Relaxed), 0);
        assert_eq!(owner.strong_count(), 1);
        drop(s);
        assert!(owner.upgrade().is_none());
    }

    #[test]
    fn worker_panic_is_reported_without_panicking_shutdown() {
        let s = Spectrum::new();
        *s.worker.lock().unwrap() = Some(thread::spawn(|| panic!("worker failed")));
        assert!(s.shutdown().is_err());
        assert!(s.shutdown().is_ok());
    }
}

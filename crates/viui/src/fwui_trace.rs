//! Optional, read-only capture. Install on first request and leave dormant chains
//! linked until teardown so toggling never patches code under an active callback.
use super::{
    GAME_BASE, Host, Ordering, install_checked_chain, is_canonical_ptr, monotonic_ms,
    safe_read_bytes,
};
use serde_json::json;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize},
};

const CAPACITY: usize = 256; // Compact records fit the console's response limit.
type Record = [u64; 8];
struct Ring {
    entries: [Record; CAPACITY],
    total: u64,
}
impl Ring {
    const fn new() -> Self {
        Self {
            entries: [[0; 8]; CAPACITY],
            total: 0,
        }
    }
    fn push(&mut self, entry: Record) {
        self.entries[self.total as usize % CAPACITY] = entry;
        self.total = self.total.wrapping_add(1);
    }
    fn records(&self) -> impl Iterator<Item = Record> + '_ {
        (self.total.saturating_sub(CAPACITY as u64)..self.total)
            .map(|n| self.entries[n as usize % CAPACITY])
    }
}
static RING: Mutex<Ring> = Mutex::new(Ring::new());
static ATTEMPTED: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static MISSED: AtomicU64 = AtomicU64::new(0);
static CONTROL: Mutex<()> = Mutex::new(());

struct Site {
    rva: usize,
    name: &'static str,
    prefix: &'static [u8],
    original: AtomicUsize,
    handle: AtomicU64,
}
impl Site {
    const fn new(rva: usize, name: &'static str, prefix: &'static [u8]) -> Self {
        Self {
            rva,
            name,
            prefix,
            original: AtomicUsize::new(0),
            handle: AtomicU64::new(0),
        }
    }
    // Never block a title thread or keep the ring locked while calling the next link.
    fn record(&self, args: [usize; 3], payload: impl FnOnce() -> [u64; 3]) {
        if !ACTIVE.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut ring) = RING.try_lock() else {
            MISSED.fetch_add(1, Ordering::Relaxed);
            return;
        };
        if !ACTIVE.load(Ordering::Acquire) {
            return;
        }
        let [x, y, z] = payload();
        ring.push([
            monotonic_ms(),
            self.rva as u64,
            args[0] as u64,
            args[1] as u64,
            args[2] as u64,
            x,
            y,
            z,
        ]);
    }
}

// 1.0.2.1: checked whole instructions, ending before any relative operand.
// The host accepts 5..=32 bytes and publishes the original before linking.
static QUEUE: Site = Site::new(
    0x1b96760,
    "queue",
    &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec,
        0x78, 0x01, 0, 0,
    ],
);
static ACCEPT: Site = Site::new(
    0x232cc00,
    "accept",
    &[
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xcf, 0x48, 0x8b, 0x49, 0x30, 0x89,
        0xd6,
    ],
);
static FOCUS: Site = Site::new(
    0x232f300,
    "focus",
    &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec,
        0x38,
    ],
);
static PHOTO: Site = Site::new(
    0x2332b30,
    "photo",
    &[
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40, 0x0f, 0xbe, 0x7a, 0x08, 0x85, 0xff,
    ],
);
static STACK: Site = Site::new(
    0x3ea4a50,
    "stackable",
    &[
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x60, 0x48, 0x89, 0xd7, 0x89, 0xca,
    ],
);
static CONSUME: Site = Site::new(
    0x3eabfc0,
    "consume",
    &[
        0x56, 0x57, 0x48, 0x83, 0xec, 0x68, 0x48, 0x89, 0xd6, 0x89, 0xca,
    ],
);

fn words(ptr: usize) -> [u64; 3] {
    let mut bytes = [0; 24];
    if !is_canonical_ptr(ptr) || !safe_read_bytes(ptr, &mut bytes) {
        return [0; 3];
    }
    std::array::from_fn(|i| u64::from_le_bytes(std::array::from_fn(|j| bytes[i * 8 + j])))
}

// ABI verified 0x1b96760: queue, channel, message (24 bytes copied at 0x1b96e4c) -> eax.
unsafe extern "win64" fn queue(q: usize, channel: u32, msg: usize) -> u32 {
    super::guard_detour(|| {
        QUEUE.record([q, channel as usize, msg], || words(msg));
        let next: extern "win64" fn(usize, u32, usize) -> u32 =
            unsafe { std::mem::transmute(QUEUE.original.load(Ordering::Acquire)) };
        next(q, channel, msg)
    })
}
// ABI verified 0x232cc00: behavior, flags -> u32.
unsafe extern "win64" fn accept(b: usize, flags: u32) -> u32 {
    super::guard_detour(|| {
        ACCEPT.record([b, flags as usize, 0], || [0; 3]);
        let next: extern "win64" fn(usize, u32) -> u32 =
            unsafe { std::mem::transmute(ACCEPT.original.load(Ordering::Acquire)) };
        next(b, flags)
    })
}
// ABI verified 0x232f300: primary controller, FocusResult[24], mode -> void.
unsafe extern "win64" fn focus(fc: usize, target: usize, mode: u32) {
    super::guard_detour(|| {
        FOCUS.record([fc, target, mode as usize], || words(target));
        let next: extern "win64" fn(usize, usize, u32) =
            unsafe { std::mem::transmute(FOCUS.original.load(Ordering::Acquire)) };
        next(fc, target, mode)
    })
}
// ABI verified 0x2332b30: stepper, event (+8 signed delta) -> u32.
unsafe extern "win64" fn photo(stepper: usize, event: usize) -> u32 {
    super::guard_detour(|| {
        PHOTO.record([stepper, event, 0], || {
            let mut delta = [0];
            if is_canonical_ptr(event) && safe_read_bytes(event + 8, &mut delta) {
                [delta[0] as u64, 0, 0]
            } else {
                [0; 3]
            }
        });
        let next: extern "win64" fn(usize, usize) -> u32 =
            unsafe { std::mem::transmute(PHOTO.original.load(Ordering::Acquire)) };
        next(stepper, event)
    })
}
// ABI verified 0x3ea4a50 / 0x3eabfc0: inventory id, &managed request -> i32.
fn request(site: &Site, inventory: u32, object: usize) -> i32 {
    site.record([inventory as usize, object, 0], || {
        let ptr = super::read_usize(object).filter(|&p| is_canonical_ptr(p));
        let ty = ptr
            .and_then(super::read_usize)
            .filter(|&p| is_canonical_ptr(p));
        [
            ptr.unwrap_or(0) as u64,
            ty.and_then(|t| super::read_u64(t + 0x10)).unwrap_or(0),
            0,
        ]
    });
    let next: extern "win64" fn(u32, usize) -> i32 =
        unsafe { std::mem::transmute(site.original.load(Ordering::Acquire)) };
    next(inventory, object)
}
unsafe extern "win64" fn stackable(id: u32, object: usize) -> i32 {
    super::guard_detour(|| request(&STACK, id, object))
}
unsafe extern "win64" fn consume(id: u32, object: usize) -> i32 {
    super::guard_detour(|| request(&CONSUME, id, object))
}

fn sites() -> [(&'static Site, usize); 6] {
    [
        (&QUEUE, queue as *const () as usize),
        (&ACCEPT, accept as *const () as usize),
        (&FOCUS, focus as *const () as usize),
        (&PHOTO, photo as *const () as usize),
        (&STACK, stackable as *const () as usize),
        (&CONSUME, consume as *const () as usize),
    ]
}
pub(super) fn uninstall(host: Host) {
    let _control = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    ACTIVE.store(false, Ordering::Release);
    ATTEMPTED.store(false, Ordering::Release);
    let api = host.raw().detours;
    for (site, _) in sites() {
        let handle = site.handle.load(Ordering::Acquire);
        if handle != 0 {
            let rc = unsafe { (api.remove)(api.ctx, handle) };
            if rc == super::HOOK_OK {
                site.handle.store(0, Ordering::Release)
            } else {
                host.log(
                    super::LogLevel::Warn,
                    &format!("viui: trace remove {} failed rc={rc}", site.name),
                )
            }
        }
    }
}

pub(crate) fn command(host: Host, args: &[&str]) -> Result<String, String> {
    let _control = CONTROL.lock().map_err(|_| "trace control unavailable")?;
    let base = GAME_BASE.load(Ordering::Acquire);
    match args {
        ["on"] if !super::check_title_build(host) => return Err("unsupported title build".into()),
        ["on"] if base != 0 => {
            for (s, detour) in sites() {
                if s.handle.load(Ordering::Acquire) == 0 {
                    install_checked_chain(
                        host,
                        s.name,
                        base + s.rva,
                        detour,
                        &s.original,
                        &s.handle,
                        s.prefix,
                    );
                }
            }
            ATTEMPTED.store(true, Ordering::Release);
            ACTIVE.store(
                sites()
                    .iter()
                    .any(|(s, _)| s.handle.load(Ordering::Acquire) != 0),
                Ordering::Release,
            );
        }
        ["on"] => return Err("title image unavailable".into()),
        ["off"] => ACTIVE.store(false, Ordering::Release),
        ["status"] | ["dump"] | ["clear"] => {}
        _ => return Err("usage: viui.trace on | off | clear | status | dump".into()),
    }
    let mut installed = Vec::new();
    let mut skipped = Vec::new();
    for (s, _) in sites() {
        let mut info =
            json!({"name":s.name,"rva":format!("{:#x}",s.rva),"checked_bytes":s.prefix.len()});
        if s.handle.load(Ordering::Acquire) != 0 {
            installed.push(info)
        } else {
            info["reason"] = json!(if ATTEMPTED.load(Ordering::Acquire) {
                "host rejected checked chain"
            } else {
                "not requested"
            });
            skipped.push(info)
        }
    }
    let mut ring = RING.lock().map_err(|_| "trace buffer unavailable")?;
    if args == ["clear"] {
        ring.total = 0;
        MISSED.store(0, Ordering::Relaxed)
    }
    let total = ring.total;
    let records = (args == ["dump"]).then(|| ring.records().collect::<Vec<_>>());
    drop(ring);
    serde_json::to_string(
        &json!({"enabled":ACTIVE.load(Ordering::Acquire),"installed":installed,"skipped":skipped,
        "capacity":CAPACITY,"total":total,"missed":MISSED.load(Ordering::Relaxed),
        "columns":["ms","rva","rcx","rdx","r8","payload0","payload1","payload2"],
        "payload":"queue and focus: three qwords; photo: delta byte; inventory: object and type id",
        "records":records}),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_order_and_clear() {
        let mut ring = Ring::new();
        for n in 0..CAPACITY as u64 + 4 {
            ring.push([n; 8]);
        }
        assert_eq!(ring.records().count(), CAPACITY);
        assert_eq!(ring.records().next(), Some([4; 8]));
        assert_eq!(ring.records().last(), Some([CAPACITY as u64 + 3; 8]));
        ring.total = 0;
        assert_eq!(ring.records().count(), 0);
    }
}

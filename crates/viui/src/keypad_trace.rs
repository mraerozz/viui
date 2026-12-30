//! Checked PAD chains stay dormant between captures. Only owned scalar data is exported.
use crate::fwui_hooks::{self, GAME_BASE, is_canonical_ptr, monotonic_ms, safe_read_bytes};
use pengvin_mod::{Host, LogLevel, detours::HOOK_OK, hooks::Memory};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    panic::catch_unwind,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

// ABI verified 0x04bcf540: RCX context, group/action qword cells -> bool.
const RVA_IS_CONTROL_JUST_PRESSED: usize = 0x04BC_F540;
// ABI verified 0x04bcf600: RCX context, group/action qword cells -> bool.
const RVA_IS_CONTROL_PRESSED: usize = 0x04BC_F600;
// ABI verified 0x04bca980: RCX context, group/action qword cells -> f32.
const RVA_GET_CONTROL_NORMAL: usize = 0x04BC_A980;
// ABI verified 0x04bca9e0: RCX context, group/action qword cells -> f32.
const RVA_GET_CONTROL_UNBOUND_NORMAL: usize = 0x04BC_A9E0;
// ABI verified 0x008a7801: pointer to array of instance pointers, stride 8.
const RVA_SCR_THREAD_ARRAY: usize = 0x09DF_7858;
// ABI verified 0x008a781a: u16 thread count.
const RVA_SCR_THREAD_COUNT: usize = 0x09DF_7860;
const PAD_HANDLER_PREFIX: [u8; 13] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xce,
];
const ACTIONS: [u32; 27] = [
    0xaabdb7de, 0xe9094ba0, 0x914f6edd, 0x0a1e5701, 0xa5fb9dc0, 0x390937fc, 0xb2915fe0, 0x597c337f,
    0x0dc15add, 0xb1da5574, 0x1af81d9e, 0x82a9b758, 0x37933367, 0x771d6e13, 0xa4db0458, 0x22a3b800,
    0xe624c062, 0x91e9231c, 0x2b314a1e, 0x26e9cd17, 0xaaddc975, 0xd04e9fe2, 0xc8722109, 0x1f8eef84,
    0x5418d8ab, 0xa6b769e9, 0x27a5ebc0,
];
fn keypad_action(hash: u32) -> bool {
    ACTIONS.contains(&hash)
}

const CALLSITES: usize = 128;
const EVENTS: usize = 256;
const FRAMES: usize = 16;
const LIMIT: usize = 56 * 1024;
static MEMORY: OnceLock<Memory> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static MISSED: AtomicU64 = AtomicU64::new(0);
static CONTROL: Mutex<()> = Mutex::new(());
static TRACE: Mutex<Option<Trace>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Script {
    thread_id: u32,
    name_hash: u32,
    state: u8,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    script: Script,
    offset: usize,
    rva: usize,
    group: u32,
    action: u32,
}
#[derive(Clone)]
struct Callsite {
    key: Key,
    calls: u64,
    nonzero_calls: u64,
    last_result: u64,
}
type Locals = [Option<u32>; 48];
#[derive(Clone, Default)]
struct Changes {
    cells: [(u8, u64, u64); 8],
    len: usize,
}
#[derive(Clone)]
struct Event {
    ms: u64,
    key: Key,
    result: u64,
    changes: Changes,
}
struct Trace {
    total: u64,
    calls: Vec<Callsite>,
    events: VecDeque<Event>,
    frames: VecDeque<((u32, usize), Locals)>,
}

fn diff_scalar_locals(old: &Locals, new: &Locals) -> Changes {
    let mut changes = Changes::default();
    for (i, (&a, &b)) in old.iter().zip(new).enumerate() {
        if let (Some(a), Some(b)) = (a, b)
            && a != b
        {
            changes.cells[changes.len] = (i as u8, a.into(), b.into());
            changes.len += 1;
            if changes.len == changes.cells.len() {
                break;
            }
        }
    }
    changes
}

impl Trace {
    fn new() -> Self {
        Self {
            total: 0,
            calls: Vec::with_capacity(CALLSITES),
            events: VecDeque::with_capacity(EVENTS),
            frames: VecDeque::with_capacity(FRAMES),
        }
    }
    fn record(&mut self, key: Key, result: u64, frame: usize, locals: Option<Locals>) {
        self.total += 1;
        let nonzero = match key.rva {
            RVA_GET_CONTROL_NORMAL | RVA_GET_CONTROL_UNBOUND_NORMAL => {
                f32::from_bits(result as u32).abs() > 0.05
            }
            _ => result & 0xff != 0,
        };
        if let Some(site) = self.calls.iter_mut().find(|c| c.key == key) {
            site.calls += 1;
            site.nonzero_calls += u64::from(nonzero);
            site.last_result = result;
        } else if self.calls.len() < CALLSITES {
            self.calls.push(Callsite {
                key,
                calls: 1,
                nonzero_calls: u64::from(nonzero),
                last_result: result,
            });
        }
        let mut changes = Changes::default();
        if let Some(values) = locals {
            let id = (key.script.thread_id, frame);
            if let Some((_, prev)) = self.frames.iter_mut().find(|(k, _)| *k == id) {
                changes = diff_scalar_locals(prev, &values);
                *prev = values;
            } else {
                if self.frames.len() == FRAMES {
                    self.frames.pop_front();
                }
                self.frames.push_back((id, values));
            }
        }
        if nonzero || changes.len != 0 {
            if self.events.len() == EVENTS {
                self.events.pop_front();
            }
            self.events.push_back(Event {
                ms: monotonic_ms(),
                key,
                result,
                changes,
            });
        }
    }
}

fn read<const N: usize>(addr: usize) -> Option<[u8; N]> {
    let mut buf = [0; N];
    (is_canonical_ptr(addr) && safe_read_bytes(addr, &mut buf)).then_some(buf)
}
fn ptr(addr: usize) -> Option<usize> {
    let p = usize::from_le_bytes(read(addr)?);
    is_canonical_ptr(p).then_some(p)
}
fn script(instance: usize) -> Option<Script> {
    Some(Script {
        name_hash: u32::from_le_bytes(read(instance + 0x2b8)?),
        state: read::<1>(instance + 0x344)?[0],
        thread_id: u32::from_le_bytes(read(instance + 0x348)?),
    })
}
fn scripts(base: usize) -> Result<Vec<Value>, String> {
    let count = u16::from_le_bytes(read(base + RVA_SCR_THREAD_COUNT).ok_or("thread count unavailable")?);
    if count == 0 {
        return Ok(Vec::new());
    }
    let table = ptr(base + RVA_SCR_THREAD_ARRAY).ok_or("thread table unavailable")?;
    Ok((0..usize::from(count)).filter_map(|i| script(ptr(table+i*8)?))
        .filter(|s| !matches!(s.state,4..=7))
        .map(|s| json!({"thread_id":s.thread_id,"name_hash":format!("{:#010x}",s.name_hash),"state":s.state})).collect())
}

fn scalar_locals(bytes: [u8; 384]) -> Locals {
    std::array::from_fn(|i| {
        let cell = u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
        u32::try_from(cell).ok()
    })
}

// ABI verified 0x04bcf540: capture arguments before the wrapper can reuse its input cells.
fn caller(ctx: usize, rva: usize) -> Option<(Key, usize)> {
    let args = ptr(ctx)?;
    let action = u32::from_le_bytes(read(args + 8)?);
    if !keypad_action(action) {
        return None;
    }
    let group = u32::from_le_bytes(read(args)?);
    let tls = MEMORY.get()?.title_tls_block();
    if !is_canonical_ptr(tls) {
        return None;
    }
    let thread = ptr(tls + 0x1478)?;
    let script = script(ptr(thread + 8)?)?;
    let frame = ptr(thread + 0x48)?;
    let ip = ptr(frame)?;
    let code = ptr(ptr(frame + 8)? + 0xe8)?;
    let offset = ip.checked_sub(code)?;
    Some((
        Key {
            script,
            offset,
            rva,
            group,
            action,
        },
        frame,
    ))
}

struct Handler {
    name: &'static str,
    rva: usize,
    detour: unsafe extern "win64" fn(usize),
    original: AtomicUsize,
    handle: AtomicU64,
}
impl Handler {
    const fn new(name: &'static str, rva: usize, detour: unsafe extern "win64" fn(usize)) -> Self {
        Self {
            name,
            rva,
            detour,
            original: AtomicUsize::new(0),
            handle: AtomicU64::new(0),
        }
    }
    fn invoke(&self, ctx: usize) {
        let original = self.original.load(Ordering::Acquire);
        if original == 0 {
            MISSED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let next: extern "win64" fn(usize) = unsafe { std::mem::transmute(original) };
        // Isolate fallible observation so an unwind cannot suppress or replay the call.
        let sample = if ACTIVE.load(Ordering::Acquire) {
            catch_unwind(|| caller(ctx, self.rva)).unwrap_or_else(|payload| {
                std::mem::forget(payload);
                MISSED.fetch_add(1, Ordering::Relaxed);
                None
            })
        } else {
            None
        };
        next(ctx);
        let Some((key, frame)) = sample else { return };
        let Some(bytes) = ptr(ctx + 8).and_then(read) else {
            MISSED.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let locals = ptr(frame + 0x10).and_then(read).map(scalar_locals);
        match TRACE.try_lock() {
            Ok(mut guard) => {
                if ACTIVE.load(Ordering::Acquire)
                    && let Some(trace) = guard.as_mut()
                {
                    trace.record(key, u64::from_le_bytes(bytes), frame, locals);
                }
            }
            Err(_) => {
                MISSED.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}
macro_rules! handler {
    ($fn:ident,$index:expr) => {
        unsafe extern "win64" fn $fn(ctx: usize) {
            if let Err(payload) = catch_unwind(|| HANDLERS[$index].invoke(ctx)) {
                std::mem::forget(payload);
                MISSED.fetch_add(1, Ordering::Relaxed);
            }
        }
    };
}
handler!(just_pressed, 0);
handler!(pressed, 1);
handler!(normal, 2);
handler!(unbound, 3);
static HANDLERS: [Handler; 4] = [
    Handler::new(
        "IS_CONTROL_JUST_PRESSED",
        RVA_IS_CONTROL_JUST_PRESSED,
        just_pressed,
    ),
    Handler::new("IS_CONTROL_PRESSED", RVA_IS_CONTROL_PRESSED, pressed),
    Handler::new("GET_CONTROL_NORMAL", RVA_GET_CONTROL_NORMAL, normal),
    Handler::new(
        "GET_CONTROL_UNBOUND_NORMAL",
        RVA_GET_CONTROL_UNBOUND_NORMAL,
        unbound,
    ),
];

pub(crate) fn uninstall(host: Host) {
    let _control = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    ACTIVE.store(false, Ordering::Release);
    let api = host.raw().detours;
    for h in &HANDLERS {
        let handle = h.handle.load(Ordering::Acquire);
        if handle != 0 {
            let rc = unsafe { (api.remove)(api.ctx, handle) };
            if rc == HOOK_OK {
                h.handle.store(0, Ordering::Release);
            } else {
                host.log(
                    LogLevel::Warn,
                    &format!("viui: keypad trace remove {} failed rc={rc}", h.name),
                );
            }
        }
    }
}

// Charge the exact compact row size plus a conservative comma against the envelope.
fn fit(rows: impl Iterator<Item = Value>, remaining: &mut usize) -> Vec<Value> {
    rows.take_while(|row| {
        let cost = row.to_string().len() + 1;
        if cost > *remaining {
            return false;
        }
        *remaining -= cost;
        true
    })
    .collect()
}
fn dump_json(
    mut out: Value,
    scripts: Vec<Value>,
    mut calls: Vec<Callsite>,
    events: VecDeque<Event>,
) -> String {
    out["active_scripts_count"] = json!(scripts.len());
    out["active_scripts"] = json!([]);
    out["callsites"] = json!([]);
    out["events"] = json!([]);
    out["key_columns"] = json!([
        "thread_id",
        "name_hash",
        "state",
        "callsite_offset",
        "native_rva",
        "group",
        "action_hash"
    ]);
    out["callsite_columns"] = json!(["key", "calls", "nonzero_calls", "last_result"]);
    out["event_columns"] = json!(["ms", "key", "result", "changes"]);
    out["change_columns"] = json!(["idx", "old_u64", "new_u64"]);
    let key = |k: Key| {
        json!([
            k.script.thread_id,
            k.script.name_hash,
            k.script.state,
            k.offset,
            k.rva,
            k.group,
            k.action
        ])
    };
    let mut remaining = LIMIT - 1 - out.to_string().len();
    // Even an unusually large script table must leave space for trace data.
    let reserve = if calls.is_empty() { 0 } else { 1024 };
    remaining -= reserve;
    out["active_scripts"] = Value::Array(fit(scripts.into_iter(), &mut remaining));
    remaining += reserve;
    calls.sort_by_key(|c| std::cmp::Reverse(c.calls));
    // Keep at least the latest event, then prefer high-count sites and recent history.
    let mut rows = events
        .iter()
        .rev()
        .map(|e| json!([e.ms, key(e.key), e.result, &e.changes.cells[..e.changes.len]]))
        .peekable();
    let mut budget = remaining - rows.peek().map_or(0, |row| row.to_string().len() + 1);
    let initial = budget;
    out["callsites"] = Value::Array(fit(
        calls
            .iter()
            .map(|c| json!([key(c.key), c.calls, c.nonzero_calls, c.last_result])),
        &mut budget,
    ));
    remaining -= initial - budget;
    let mut recent = fit(rows, &mut remaining);
    recent.reverse();
    out["events"] = Value::Array(recent);
    out.to_string()
}

pub(crate) fn command(host: Host, args: &[&str]) -> Result<String, String> {
    let _control = CONTROL.lock().map_err(|_| "keypad trace control unavailable")?;
    let base = GAME_BASE.load(Ordering::Acquire);
    if matches!(args, ["on" | "scripts" | "dump"]) {
        if !fwui_hooks::is_supported_title_build(host) {
            return Err("unsupported title build".into());
        }
        if !is_canonical_ptr(base) {
            return Err("title image unavailable".into());
        }
    }
    match args {
        ["scripts"] => return Ok(json!(scripts(base)?).to_string()),
        ["on"] => {
            MEMORY.get_or_init(|| host.memory());
            monotonic_ms();
            for h in &HANDLERS {
                if h.handle.load(Ordering::Acquire) == 0 {
                    fwui_hooks::install_checked_chain(
                        host,
                        h.name,
                        base + h.rva,
                        h.detour as usize,
                        &h.original,
                        &h.handle,
                        &PAD_HANDLER_PREFIX,
                    );
                }
            }
        }
        ["off"] => ACTIVE.store(false, Ordering::Release),
        ["status" | "clear" | "dump"] => {}
        _ => return Err("usage: mod.viui.keypad_trace on | off | clear | status | dump | scripts".into()),
    }
    let (installed, skipped): (Vec<_>, Vec<_>) = HANDLERS
        .iter()
        .partition(|h| h.handle.load(Ordering::Acquire) != 0);
    let mut guard = TRACE.lock().map_err(|_| "keypad trace unavailable")?;
    let trace = guard.get_or_insert_with(Trace::new);
    if args == ["clear"] {
        trace.total = 0;
        trace.calls.clear();
        trace.events.clear();
        trace.frames.clear();
        MISSED.store(0, Ordering::Relaxed);
    }
    if args == ["on"] {
        if !ACTIVE.load(Ordering::Acquire) {
            trace.frames.clear();
        }
        ACTIVE.store(!installed.is_empty(), Ordering::Release);
    }
    let snapshot = (args == ["dump"]).then(|| (trace.calls.clone(), trace.events.clone()));
    let (total, calls, events, missed) = (
        trace.total,
        trace.calls.len(),
        trace.events.len(),
        MISSED.load(Ordering::Relaxed),
    );
    drop(guard);
    let names = |v: Vec<&Handler>| v.into_iter().map(|h| h.name).collect::<Vec<_>>();
    let status = json!({"enabled":ACTIVE.load(Ordering::Acquire),"installed":names(installed),"skipped":names(skipped),
        "total":total,"missed":missed,"callsites_count":calls,"events_count":events});
    if let Some((calls, events)) = snapshot {
        return Ok(dump_json(status, scripts(base)?, calls, events));
    }
    Ok(status.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(offset: usize) -> Key {
        Key {
            script: Script {
                thread_id: u32::MAX,
                name_hash: u32::MAX,
                state: 3,
            },
            offset,
            rva: RVA_IS_CONTROL_PRESSED,
            group: u32::MAX,
            action: ACTIONS[0],
        }
    }

    #[test]
    fn action_filter_matches_only_keypad_hashes() {
        assert_eq!(
            ACTIONS
                .into_iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            27
        );
        assert!(ACTIONS.into_iter().all(keypad_action));
        assert!(!keypad_action(0x9720fcee));
        assert!(!keypad_action(0x07ce1e61));
    }

    #[test]
    fn callsite_dedup_collapses_zero_polls_and_records_nonzero_events() {
        let mut t = Trace::new();
        for _ in 0..100 {
            t.record(key(0), 0, 1, None);
        }
        t.record(key(0), 256, 1, None);
        assert!(t.events.is_empty());
        t.record(key(0), 1, 1, None);
        assert_eq!(t.calls.len(), 1);
        let c = &t.calls[0];
        assert_eq!((c.calls, c.nonzero_calls, c.last_result), (102, 1, 1));
        assert_eq!(t.events.len(), 1);
        let mut analog = key(0);
        analog.rva = RVA_GET_CONTROL_NORMAL;
        for v in [0.05f32, -0.051] {
            t.record(analog, v.to_bits() as u64, 1, None);
        }
        assert_eq!(t.events.len(), 2);
        assert_eq!(t.calls[1].nonzero_calls, 1);
    }

    #[test]
    fn diff_scalar_locals_tracks_scalars_skips_pointers_and_caps_count() {
        let mut a = [0; 384];
        let mut b = [0; 384];
        a[..8].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        b[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        for i in 2..48 {
            b[i * 8] = 1;
        }
        let mut t = Trace::new();
        t.record(key(1), 0, 1, Some(scalar_locals(a)));
        t.record(key(1), 0, 2, Some(scalar_locals(b)));
        assert!(t.events.is_empty());
        t.record(key(2), 0, 1, Some(scalar_locals(b)));
        t.record(key(2), 0, 1, Some(scalar_locals(b)));
        assert_eq!(t.events.len(), 1);
        let changes = &t.events[0].changes;
        assert_eq!(changes.len, 8);
        assert_eq!(changes.cells[0], (2, 0, 1));
        assert_eq!(changes.cells[7], (9, 0, 1));
    }

    #[test]
    fn dump_json_stays_under_56k_at_full_capacity() {
        let mut t = Trace::new();
        for i in 0..=EVENTS {
            t.record(
                key(i),
                1,
                1,
                Some([Some(if i % 2 == 0 { u32::MAX } else { u32::MAX - 1 }); 48]),
            );
        }
        assert_eq!((t.calls.len(), t.events.len()), (128, 256));
        assert!(t.events.iter().all(|e| e.changes.len == 8));
        let out = dump_json(
            json!({"installed":[],"total":t.total,"missed":0}),
            vec![json!({"state":1}); 100],
            t.calls,
            t.events,
        );
        assert!(out.len() < 56 * 1024);
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["callsites"].as_array().unwrap().len(), 128);
        let events = parsed["events"].as_array().unwrap();
        assert!(events.len() < 256);
        assert_eq!(events.last().unwrap()[1][3], 256);
    }
}

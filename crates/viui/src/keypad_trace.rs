//! Read-only keypad trace v2. Both checked chains stay dormant between captures.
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

// ABI verified 0x0501bc50: RCX Action* -> RAX ActionState* (+0xd0 when flags at +0x158 have bit 1).
const RVA_ACTION_GET_STATE: usize = 0x0501_BC50;
// ABI verified 0x04db8640: RCX state, EDX channel index, R8D flags -> XMM0 f32.
const RVA_READ_CURRENT_VALUE: usize = 0x04DB_8640;
// ABI verified 0x0501bc62: RIP-relative address returned for null or inactive actions.
const RVA_DEFAULT_ACTION_STATE: usize = 0x099F_F490;
// ABI verified 0x010e68de: u32 ActionTable count.
const RVA_ACTION_COUNT: usize = 0x0AB7_7BD4;
// ABI verified 0x010e68eb: Action* array, stride 0x160, hash at +0x128.
const RVA_ACTION_ARRAY: usize = 0x0AB7_7BD8;
// ABI verified 0x008a7801: pointer to array of instance pointers, stride 8.
const RVA_SCR_THREAD_ARRAY: usize = 0x09DF_7858;
// ABI verified 0x008a781a: u16 thread count.
const RVA_SCR_THREAD_COUNT: usize = 0x09DF_7860;
const STATE_PREFIX: [u8; 12] = [
    0x48, 0x85, 0xc9, 0x74, 0x0d, 0xf6, 0x81, 0x58, 0x01, 0x00, 0x00, 0x02,
];
const VALUE_PREFIX: [u8; 15] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xcf, 0x44, 0x89, 0xc6, 0x41, 0x89, 0xd0,
];
const ACTIONS: [u32; 41] = [
    0xe624c062, 0xa4db0458, 0xaaddc975, 0x2b314a1e, 0xd82e0bd2, 0xe9094ba0, 0x26e9cd17, 0x9e9c0ee4,
    0xb1da5574, 0x064d1698, 0xbdb8d6f3, 0x0a1e5701, 0x5418d8ab, 0x4bc9dabb, 0x0dc15add, 0x1af81d9e,
    0xa5fb9dc0, 0xb2915fe0, 0xd04e9fe2, 0xc8722109, 0xa987235f, 0x91e9231c, 0xcdc4e4e9, 0xa6b769e9,
    0xe31c6a41, 0x53296b75, 0x27a5ebc0, 0x744aedd7, 0x771d6e13, 0x914f6edd, 0x1f8eef84, 0x0b7bf12d,
    0x597c337f, 0x37933367, 0x82a9b758, 0xaabdb7de, 0x390937fc, 0x22a3b800, 0xd2047988, 0x4a903c11,
    0x9720fcee,
];
fn keypad_action(hash: u32) -> bool {
    ACTIONS.contains(&hash)
}

fn caller_tag(rva: usize) -> &'static str {
    match rva {
        0x4be82db => "pad_just_pressed",
        0xb1b00b => "pad_pressed",
        0xa335bb => "pad_normal",
        0x4beb8fb => "pad_unbound_normal",
        0x4be825b => "pad_just_released",
        0x4be81db => "pad_released",
        0x4beb85b => "pad_value",
        0x223db80 => "script_val",
        0x223dd00 => "script_pressed",
        0x223dfc0 => "script_just_pressed",
        0x223e070 => "script_just_released",
        0x223e123 => "script_idx_val",
        0x223e5e3 => "script_idx_just_pressed",
        0x223eaae => "script_thresh_just_pressed",
        0x2356797 | 0x23567e6 => "cpp_2356570",
        _ => "other",
    }
}

const CALLSITES: usize = 128;
const EVENTS: usize = 256;
const FRAMES: usize = 16;
const UNMATCHED: usize = 32;
const LIMIT: usize = 56 * 1024;
static MEMORY: OnceLock<Memory> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static CONTROL: Mutex<()> = Mutex::new(());
static TRACE: Mutex<Option<Trace>> = Mutex::new(None);

// A single list keeps clear, status and dump in sync. No trace lock is needed to count a drop.
macro_rules! counters {
    ($($name:ident),+ $(,)?) => {
        struct Counters { $($name: AtomicU64,)+ }
        impl Counters {
            const fn new() -> Self {
                Self { $($name: AtomicU64::new(0),)+ }
            }
            fn clear(&self) {
                $(self.$name.store(0, Ordering::Relaxed);)+
            }
            fn snapshot(&self) -> Value {
                json!({ $( (stringify!($name)): self.$name.load(Ordering::Relaxed), )+ })
            }
        }
    };
}
counters!(
    entered_action_state,
    entered_read_value,
    inactive,
    action_null,
    action_unresolved,
    action_inactive,
    action_filtered,
    action_matched,
    tls_unavailable,
    thread_unavailable,
    instance_unavailable,
    frame_unavailable,
    ip_unavailable,
    module_unavailable,
    code_unavailable,
    offset_invalid,
    locals_unavailable,
    lock_busy,
    buffer_evicted,
    observer_panic,
    recorded_cpp,
    recorded_script,
    channel_unavailable,
    unmatched_overflow,
);
static COUNTERS: Counters = Counters::new();

fn bump(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Script {
    thread_id: u32,
    name_hash: u32,
    state: u8,
}

impl Script {
    fn active(&self) -> bool {
        self.thread_id != 0 && !matches!(self.state, 4..=7)
    }

    fn json(self) -> Value {
        json!({"thread_id":self.thread_id,"name_hash":format!("{:#010x}",self.name_hash),"state":self.state})
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    ActionState,
    ReadValue { index: u32, flags: u32 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    script: Option<(Script, usize)>,
    caller_rva: usize,
    action_hash: u32,
    source: Source,
}
impl Key {
    fn json(self) -> Value {
        let script = self.script.map(|(script, offset)| {
            let mut s = script.json();
            s["callsite_offset"] = json!(offset);
            s
        });
        let mut key = json!({
            "script":script, "caller_rva":format!("{:#x}", self.caller_rva),
            "caller_tag":caller_tag(self.caller_rva), "action_hash":format!("{:#010x}", self.action_hash),
            "hook":"action_state"
        });
        if let Source::ReadValue { index, flags } = self.source {
            key["hook"] = json!("read_value");
            key["index"] = json!(index);
            key["flags"] = json!(flags);
        }
        key
    }
}

#[derive(Clone)]
struct Callsite {
    key: Key,
    calls: u64,
    nonzero_calls: u64,
    last_result: Option<f32>,
}
type Locals = [Option<i64>; 48];
#[derive(Clone, Default)]
struct Changes {
    cells: [(u8, i64, i64); 8],
    len: usize,
}
#[derive(Clone)]
struct Event {
    ms: u64,
    key: Key,
    result: Option<f32>,
    changes: Changes,
}
struct Trace {
    total: u64,
    calls: VecDeque<Callsite>,
    events: VecDeque<Event>,
    frames: VecDeque<((u32, usize), Locals)>,
    unmatched: Vec<(u32, u64)>,
}

fn diff_scalar_locals(old: &Locals, new: &Locals) -> Changes {
    let mut changes = Changes::default();
    for (i, (&a, &b)) in old.iter().zip(new).enumerate() {
        if let (Some(a), Some(b)) = (a, b)
            && a != b
        {
            changes.cells[changes.len] = (i as u8, a, b);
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
            calls: VecDeque::with_capacity(CALLSITES),
            events: VecDeque::with_capacity(EVENTS),
            frames: VecDeque::with_capacity(FRAMES),
            unmatched: Vec::with_capacity(UNMATCHED),
        }
    }
    fn record_unmatched(&mut self, hash: u32, counters: &Counters) {
        if let Some((_, hits)) = self.unmatched.iter_mut().find(|(h, _)| *h == hash) {
            *hits += 1;
        } else if self.unmatched.len() < UNMATCHED {
            self.unmatched.push((hash, 1));
        } else {
            bump(&counters.unmatched_overflow);
        }
    }

    fn record(
        &mut self,
        key: Key,
        result: Option<f32>,
        locals: Option<(usize, Locals)>,
        counters: &Counters,
    ) {
        self.total += 1;
        let nonzero = result.is_some_and(|v| v.abs() > 0.05);
        if let Some(site) = self.calls.iter_mut().find(|c| c.key == key) {
            site.calls += 1;
            site.nonzero_calls += u64::from(nonzero);
            site.last_result = result;
        } else {
            if self.calls.len() == CALLSITES {
                self.calls.pop_front();
                bump(&counters.buffer_evicted);
            }
            self.calls.push_back(Callsite {
                key,
                calls: 1,
                nonzero_calls: u64::from(nonzero),
                last_result: result,
            });
        }
        let mut changes = Changes::default();
        if let (Some((script, _)), Some((frame, values))) = (key.script, locals) {
            let id = (script.thread_id, frame);
            if let Some((_, prev)) = self.frames.iter_mut().find(|(k, _)| *k == id) {
                changes = diff_scalar_locals(prev, &values);
                *prev = values;
            } else {
                if self.frames.len() == FRAMES {
                    self.frames.pop_front();
                    bump(&counters.buffer_evicted);
                }
                self.frames.push_back((id, values));
            }
        }
        if nonzero || changes.len != 0 {
            if self.events.len() == EVENTS {
                self.events.pop_front();
                bump(&counters.buffer_evicted);
            }
            self.events.push_back(Event {
                ms: monotonic_ms(),
                key,
                result,
                changes,
            });
        }
        bump(if key.script.is_some() {
            &counters.recorded_script
        } else {
            &counters.recorded_cpp
        });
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
    let count =
        u16::from_le_bytes(read(base + RVA_SCR_THREAD_COUNT).ok_or("thread count unavailable")?);
    if count == 0 {
        return Ok(Vec::new());
    }
    let table = ptr(base + RVA_SCR_THREAD_ARRAY).ok_or("thread table unavailable")?;
    Ok((0..usize::from(count))
        .filter_map(|i| script(ptr(table + i * 8)?))
        .filter(Script::active)
        .map(Script::json)
        .collect())
}

fn scalar_locals(bytes: [u8; 384]) -> Locals {
    std::array::from_fn(|i| {
        let cell = u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
        (cell < 0x1_0000_0000 || cell >= 0xffff_ffff_8000_0000).then_some(cell as i64)
    })
}

fn attribution(c: &Counters) -> Result<(Script, usize, usize), &AtomicU64> {
    let tls = MEMORY
        .get()
        .map(Memory::title_tls_block)
        .filter(|&p| is_canonical_ptr(p))
        .ok_or(&c.tls_unavailable)?;
    let thread = ptr(tls + 0x1478).ok_or(&c.thread_unavailable)?;
    let instance = ptr(thread + 8)
        .and_then(script)
        .filter(Script::active)
        .ok_or(&c.instance_unavailable)?;
    let frame = ptr(thread + 0x48).ok_or(&c.frame_unavailable)?;
    let ip = ptr(frame).ok_or(&c.ip_unavailable)?;
    let module = ptr(frame + 8).ok_or(&c.module_unavailable)?;
    let code = ptr(module + 0xe8).ok_or(&c.code_unavailable)?;
    let offset = ip.checked_sub(code).ok_or(&c.offset_invalid)?;
    Ok((instance, offset, frame))
}

fn action_from_state(state: usize, default: usize, array: usize, count: usize) -> Option<usize> {
    if state == default || array == 0 {
        return None;
    }
    let action = state.checked_sub(0xd0)?;
    let rel = action.checked_sub(array)?;
    (rel.is_multiple_of(0x160) && rel / 0x160 < count).then_some(action)
}

fn table_action(base: usize, state: usize) -> Option<usize> {
    let count = u32::from_le_bytes(read(base + RVA_ACTION_COUNT)?) as usize;
    let array = ptr(base + RVA_ACTION_ARRAY)?;
    action_from_state(state, base + RVA_DEFAULT_ACTION_STATE, array, count)
}

// ABI verified 0x04db864f/0x04db8680: channel 0 at [state+8], stride 0x30, current f32 at +4.
fn channel_zero(state: usize) -> Option<f32> {
    if u32::from_le_bytes(read(state + 4)?) == 0 {
        return None;
    }
    let channel = ptr(state + 8)?;
    Some(f32::from_le_bytes(read(channel + 4)?))
}

fn with_trace(record: impl FnOnce(&mut Trace)) {
    let mut trace = match TRACE.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(err)) => err.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return bump(&COUNTERS.lock_busy),
    };
    if let Some(trace) = trace.as_mut()
        && ACTIVE.load(Ordering::Acquire)
    {
        record(trace);
    } else {
        bump(&COUNTERS.inactive);
    }
}

fn observe(
    state: usize,
    action: Option<usize>,
    ret_addr: usize,
    source: Source,
    value: Option<f32>,
) {
    let c = &COUNTERS;
    let base = GAME_BASE.load(Ordering::Acquire);
    if action == Some(0) {
        return bump(&c.action_null);
    }
    if state == base + RVA_DEFAULT_ACTION_STATE {
        return bump(&c.action_inactive);
    }
    // The leaf's actual return already reflects the active bit. Avoid re-reading mutable flags.
    let Some(action) = action.or_else(|| table_action(base, state)) else {
        return bump(&c.action_unresolved);
    };
    if !is_canonical_ptr(action) || state != action + 0xd0 {
        return bump(&c.action_unresolved);
    }
    let Some(hash) = read(action + 0x128).map(u32::from_le_bytes) else {
        return bump(&c.action_unresolved);
    };
    if !keypad_action(hash) {
        bump(&c.action_filtered);
        return with_trace(|trace| trace.record_unmatched(hash, c));
    }
    bump(&c.action_matched);
    let result = value.or_else(|| channel_zero(state));
    if result.is_none() {
        bump(&c.channel_unavailable);
    }
    let mut key = Key {
        script: None,
        caller_rva: ret_addr.wrapping_sub(base),
        action_hash: hash,
        source,
    };
    let locals = attach_script(&mut key, c);
    with_trace(|trace| trace.record(key, result, locals, c));
}

// Missing VM context leaves the native key intact. Locals are optional even for a valid script.
fn attach_script(key: &mut Key, c: &Counters) -> Option<(usize, Locals)> {
    match attribution(c) {
        Ok((script, offset, frame)) => {
            key.script = Some((script, offset));
            let locals = ptr(frame + 0x10).and_then(read).map(scalar_locals);
            if locals.is_none() {
                bump(&c.locals_unavailable);
            }
            locals.map(|cells| (frame, cells))
        }
        Err(reason) => {
            bump(reason);
            None
        }
    }
}

// Leave the original call outside fallible observation so a panic cannot skip or replay it.
fn capture(f: impl FnOnce() + std::panic::UnwindSafe) {
    if !ACTIVE.load(Ordering::Acquire) {
        return bump(&COUNTERS.inactive);
    }
    if let Err(payload) = catch_unwind(f) {
        bump(&COUNTERS.observer_panic);
        std::mem::forget(payload);
    }
}

// ABI verified 0x0501bc50: the host publishes the original pointer before enabling the chain.
extern "win64" fn observe_action_state(action: usize, ret_addr: usize) -> usize {
    bump(&COUNTERS.entered_action_state);
    let original: extern "win64" fn(usize) -> usize =
        unsafe { std::mem::transmute(ACTION_STATE.original.load(Ordering::Acquire)) };
    let state = original(action);
    capture(|| observe(state, Some(action), ret_addr, Source::ActionState, None));
    state
}

// ABI verified 0x04db8640: forward all three inputs, preserve the post-scaling float exactly.
extern "win64" fn observe_read_value(state: usize, index: u32, flags: u32, ret_addr: usize) -> f32 {
    bump(&COUNTERS.entered_read_value);
    let original: extern "win64" fn(usize, u32, u32) -> f32 =
        unsafe { std::mem::transmute(READ_VALUE.original.load(Ordering::Acquire)) };
    let value = original(state, index, flags);
    capture(|| {
        observe(
            state,
            None,
            ret_addr,
            Source::ReadValue { index, flags },
            Some(value),
        )
    });
    value
}

// Win64 entry RSP % 16 = 8. Subtract 0xb8 = 0x20 shadow + 6*8 GP + 6*16 XMM
// + 8 for RAX, so RSP % 16 = 0 at call and each movaps slot is aligned.
// Only the observer's return register is excluded from restoration.
macro_rules! preserve_volatile {
    ($entry:literal, $arg:literal, $observer:ident, $restore:literal) => {
        core::arch::naked_asm!(
            $entry,
            "sub rsp, 0xb8",
            "mov [rsp+0x20], rcx",
            "mov [rsp+0x28], rdx",
            "mov [rsp+0x30], r8",
            "mov [rsp+0x38], r9",
            "mov [rsp+0x40], r10",
            "mov [rsp+0x48], r11",
            "movaps [rsp+0x50], xmm0",
            "movaps [rsp+0x60], xmm1",
            "movaps [rsp+0x70], xmm2",
            "movaps [rsp+0x80], xmm3",
            "movaps [rsp+0x90], xmm4",
            "movaps [rsp+0xa0], xmm5",
            "mov [rsp+0xb0], rax",
            $arg,
            "call {observer}",
            "movaps xmm5, [rsp+0xa0]",
            "movaps xmm4, [rsp+0x90]",
            "movaps xmm3, [rsp+0x80]",
            "movaps xmm2, [rsp+0x70]",
            "movaps xmm1, [rsp+0x60]",
            $restore,
            "mov r11, [rsp+0x48]",
            "mov r10, [rsp+0x40]",
            "mov r9, [rsp+0x38]",
            "mov r8, [rsp+0x30]",
            "mov rdx, [rsp+0x28]",
            "mov rcx, [rsp+0x20]",
            "add rsp, 0xb8",
            "ret",
            observer = sym $observer,
        )
    };
}

// ABI verified 0x0501bc50: read [entry RSP] before allocating the 0xb8-byte aligned call frame.
#[unsafe(naked)]
unsafe extern "win64" fn action_state_thunk(action: usize) -> usize {
    preserve_volatile!(
        "mov rax, [rsp]",
        "mov rdx, rax",
        observe_action_state,
        "movaps xmm0, [rsp+0x50]"
    );
}

// ABI verified 0x04db8640: [RSP+0xb8] is the original caller even after a tail jump into this hook.
#[unsafe(naked)]
unsafe extern "win64" fn read_value_thunk(state: usize, index: u32, flags: u32) -> f32 {
    preserve_volatile!(
        "",
        "mov r9, [rsp+0xb8]",
        observe_read_value,
        "mov rax, [rsp+0xb0]"
    );
}

struct Handler {
    name: &'static str,
    rva: usize,
    prefix: &'static [u8],
    original: AtomicUsize,
    handle: AtomicU64,
}
impl Handler {
    const fn new(name: &'static str, rva: usize, prefix: &'static [u8]) -> Self {
        Self {
            name,
            rva,
            prefix,
            original: AtomicUsize::new(0),
            handle: AtomicU64::new(0),
        }
    }
    fn install(&self, host: Host, base: usize, detour: usize) {
        if self.handle.load(Ordering::Acquire) == 0 {
            fwui_hooks::install_checked_chain(
                host,
                self.name,
                base + self.rva,
                detour,
                &self.original,
                &self.handle,
                self.prefix,
            );
        }
    }
}
// ABI verified 0x0501bc50: Action* -> ActionState*, including the short null branch.
static ACTION_STATE: Handler = Handler::new("action_state", RVA_ACTION_GET_STATE, &STATE_PREFIX);
// ABI verified 0x04db8640: (ActionState*, u32, u32) -> f32.
static READ_VALUE: Handler = Handler::new("read_value", RVA_READ_CURRENT_VALUE, &VALUE_PREFIX);
const HANDLERS: [&Handler; 2] = [&ACTION_STATE, &READ_VALUE];

pub(crate) fn uninstall(host: Host) {
    let _control = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    ACTIVE.store(false, Ordering::Release);
    let api = host.raw().detours;
    for h in HANDLERS {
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
    unmatched: Vec<(u32, u64)>,
) -> String {
    out["active_scripts_count"] = json!(scripts.len());
    out["active_scripts"] = json!([]);
    out["unmatched_actions"] = Value::Array(
        unmatched
            .into_iter()
            .map(|(hash, hits)| json!({"action_hash":format!("{hash:#010x}"),"hits":hits}))
            .collect(),
    );
    out["callsites"] = json!([]);
    out["events"] = json!([]);
    out["callsite_columns"] = json!(["key", "calls", "nonzero_calls", "last_result"]);
    out["event_columns"] = json!(["ms", "key", "result", "changes"]);
    out["change_columns"] = json!(["idx", "old_i64", "new_i64"]);
    let mut remaining = LIMIT - 1 - out.to_string().len();
    // Bound a busy script table, then reserve the newest event before filling in callsites.
    let script_budget = if calls.is_empty() {
        remaining
    } else {
        remaining / 4
    };
    let mut budget = script_budget;
    out["active_scripts"] = Value::Array(fit(scripts.into_iter(), &mut budget));
    remaining -= script_budget - budget;
    calls.sort_by_key(|c| std::cmp::Reverse(c.calls));
    let mut rows = events
        .iter()
        .rev()
        .map(|e| {
            json!([
                e.ms,
                e.key.json(),
                e.result,
                &e.changes.cells[..e.changes.len]
            ])
        })
        .peekable();
    let mut budget = remaining - rows.peek().map_or(0, |row| row.to_string().len() + 1);
    let initial = budget;
    out["callsites"] = Value::Array(fit(
        calls
            .iter()
            .map(|c| json!([c.key.json(), c.calls, c.nonzero_calls, c.last_result])),
        &mut budget,
    ));
    remaining -= initial - budget;
    let mut recent = fit(rows, &mut remaining);
    recent.reverse();
    out["events"] = Value::Array(recent);
    out.to_string()
}

pub(crate) fn command(host: Host, args: &[&str]) -> Result<String, String> {
    let _control = CONTROL
        .lock()
        .map_err(|_| "keypad trace control unavailable")?;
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
            // ABI verified 0x0501bc50: Win64 RCX -> RAX.
            ACTION_STATE.install(host, base, action_state_thunk as *const () as usize);
            // ABI verified 0x04db8640: Win64 RCX/EDX/R8D -> XMM0.
            READ_VALUE.install(host, base, read_value_thunk as *const () as usize);
        }
        ["off"] => ACTIVE.store(false, Ordering::Release),
        ["status" | "clear" | "dump"] => {}
        _ => {
            return Err(
                "usage: mod.viui.keypad_trace on | off | clear | status | dump | scripts".into(),
            );
        }
    }
    let (installed, skipped): (Vec<_>, Vec<_>) = HANDLERS
        .into_iter()
        .partition(|h| h.handle.load(Ordering::Acquire) != 0);
    let mut guard = TRACE.lock().unwrap_or_else(|e| e.into_inner());
    let trace = guard.get_or_insert_with(Trace::new);
    if args == ["clear"] {
        trace.total = 0;
        trace.calls.clear();
        trace.events.clear();
        trace.frames.clear();
        trace.unmatched.clear();
        COUNTERS.clear();
    }
    if args == ["on"] {
        if !ACTIVE.load(Ordering::Acquire) {
            trace.frames.clear();
        }
        ACTIVE.store(!installed.is_empty(), Ordering::Release);
    }
    let snapshot = (args == ["dump"]).then(|| {
        (
            trace.calls.clone(),
            trace.events.clone(),
            trace.unmatched.clone(),
        )
    });
    let (total, calls, events) = (trace.total, trace.calls.len(), trace.events.len());
    let counters = COUNTERS.snapshot();
    drop(guard);
    let names = |v: Vec<&Handler>| v.into_iter().map(|h| h.name).collect::<Vec<_>>();
    let mut status = json!({"version":2,"enabled":ACTIVE.load(Ordering::Acquire),
        "installed":names(installed),"skipped":names(skipped),"counters":counters,
        "total":total,"callsites_count":calls,"events_count":events});
    if let Some((calls, events, unmatched)) = snapshot {
        let scripts = scripts(base).unwrap_or_else(|err| {
            status["scripts_error"] = json!(err);
            Vec::new()
        });
        return Ok(dump_json(status, scripts, calls.into(), events, unmatched));
    }
    Ok(status.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(offset: usize) -> Key {
        Key {
            script: Some((
                Script {
                    thread_id: u32::MAX,
                    name_hash: u32::MAX,
                    state: 3,
                },
                offset,
            )),
            caller_rva: 0x223eaae,
            action_hash: ACTIONS[0],
            source: Source::ActionState,
        }
    }

    #[test]
    fn inactive_thunks_forward_once_and_count_both_entries() {
        static STATE_CALLS: AtomicU64 = AtomicU64::new(0);
        static VALUE_CALLS: AtomicU64 = AtomicU64::new(0);
        extern "win64" fn state(action: usize) -> usize {
            bump(&STATE_CALLS);
            action + 0xd0
        }
        extern "win64" fn value(state: usize, index: u32, flags: u32) -> f32 {
            bump(&VALUE_CALLS);
            if (state, index, flags) == (0x1234_5678_00d0, 3, 0x20) {
                -0.75
            } else {
                0.0
            }
        }

        // Exercise the real entry assembly with local Win64 callees and no title memory.
        let _control = CONTROL.lock().unwrap();
        assert!(!ACTIVE.load(Ordering::Acquire));
        ACTION_STATE
            .original
            .store(state as *const () as usize, Ordering::Release);
        READ_VALUE
            .original
            .store(value as *const () as usize, Ordering::Release);
        let result = unsafe { action_state_thunk(0x1234_5678_0000) };
        let reading = unsafe { read_value_thunk(result, 3, 0x20) };
        ACTION_STATE.original.store(0, Ordering::Release);
        READ_VALUE.original.store(0, Ordering::Release);
        let counts = COUNTERS.snapshot();
        COUNTERS.clear();
        assert_eq!(result, 0x1234_5678_00d0);
        assert_eq!(reading, -0.75);
        assert_eq!(STATE_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(VALUE_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(counts["entered_action_state"], 1);
        assert_eq!(counts["entered_read_value"], 1);
        assert_eq!(counts["inactive"], 2);
    }

    #[test]
    fn action_filter_matches_only_keypad_hashes() {
        assert_eq!(
            ACTIONS
                .into_iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            41
        );
        assert!(ACTIONS.into_iter().all(keypad_action));
        assert!(keypad_action(0x9720fcee));
        assert!(!keypad_action(0x07ce1e61));
        assert!(!keypad_action(0));
    }

    #[test]
    fn caller_tags_classify_return_addresses_only() {
        for (rva, tag) in [
            (0x4be82db, "pad_just_pressed"),
            (0xb1b00b, "pad_pressed"),
            (0xa335bb, "pad_normal"),
            (0x4beb8fb, "pad_unbound_normal"),
            (0x4be825b, "pad_just_released"),
            (0x4be81db, "pad_released"),
            (0x4beb85b, "pad_value"),
            (0x223db80, "script_val"),
            (0x223dd00, "script_pressed"),
            (0x223dfc0, "script_just_pressed"),
            (0x223e070, "script_just_released"),
            (0x223e123, "script_idx_val"),
            (0x223e5e3, "script_idx_just_pressed"),
            (0x223eaae, "script_thresh_just_pressed"),
            (0x2356797, "cpp_2356570"),
            (0x23567e6, "cpp_2356570"),
            (0x23567e5, "other"),
        ] {
            assert_eq!(caller_tag(rva), tag);
        }
    }

    #[test]
    fn state_must_belong_to_an_exact_nondefault_action_slot() {
        let array = 0x10000;
        let action = array + 2 * 0x160;
        let state = action + 0xd0;
        assert_eq!(action_from_state(state, 0, array, 3), Some(action));
        assert_eq!(action_from_state(array + 0xd0, 0, array, 1), Some(array));
        assert_eq!(action_from_state(state + 1, 0, array, 3), None);
        assert_eq!(action_from_state(state, 0, array, 2), None);
        assert_eq!(action_from_state(state, state, array, 3), None);
        assert_eq!(action_from_state(array, 0, array, 3), None);
        assert_eq!(action_from_state(1, 0, array, 3), None);
    }

    #[test]
    fn scripts_exclude_empty_and_stopped_threads() {
        let mut s = key(0).script.unwrap().0;
        assert!(s.active());
        for state in 4..=7 {
            s.state = state;
            assert!(!s.active());
        }
        s.state = 0;
        assert!(s.active());
        s.thread_id = 0;
        assert!(!s.active());
    }

    #[test]
    fn callsite_dedup_collapses_zero_polls_and_records_nonzero_events() {
        let mut t = Trace::new();
        let c = Counters::new();
        let mut cpp = Key {
            script: None,
            caller_rva: 0xabc123,
            source: Source::ReadValue { index: 1, flags: 4 },
            ..key(0)
        };
        for _ in 0..100 {
            t.record(cpp, Some(0.0), None, &c);
        }
        t.record(cpp, Some(0.05), None, &c);
        assert!(t.events.is_empty());
        let locals = attach_script(&mut cpp, &c);
        assert_eq!(c.snapshot()["tls_unavailable"], 1);
        t.record(cpp, Some(-0.25), locals, &c);
        assert_eq!(t.calls.len(), 1);
        let site = &t.calls[0];
        assert_eq!(
            (site.calls, site.nonzero_calls, site.last_result),
            (102, 1, Some(-0.25))
        );
        t.record(key(0), Some(1.0), None, &c);
        assert_eq!(t.events.len(), 2);
        let out = dump_json(
            json!({"counters":c.snapshot()}),
            vec![],
            t.calls.into(),
            t.events,
            t.unmatched,
        );
        let dump: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(dump["counters"]["recorded_cpp"], 102);
        assert_eq!(dump["counters"]["recorded_script"], 1);
        let event = &dump["events"][0];
        assert_eq!(event[1]["script"], Value::Null);
        assert_eq!(event[1]["caller_rva"], "0xabc123");
        assert_eq!(event[1]["caller_tag"], "other");
        assert_eq!(event[1]["action_hash"], "0xe624c062");
        assert_eq!(event[1]["flags"], 4);
        assert_eq!(event[2], -0.25);
        assert_eq!(dump["events"][1][1]["script"]["callsite_offset"], 0);
        c.clear();
        assert!(c.snapshot().as_object().unwrap().values().all(|v| v == 0));
    }

    #[test]
    fn unmatched_hashes_keep_counting_at_capacity() {
        let mut t = Trace::new();
        let c = Counters::new();
        for i in 0..40 {
            t.record_unmatched(i, &c);
        }
        t.record_unmatched(0, &c);
        assert_eq!(t.unmatched.len(), 32);
        assert_eq!(t.unmatched[0], (0, 2));
        assert_eq!(c.snapshot()["unmatched_overflow"], 8);
    }

    #[test]
    fn diff_scalar_locals_tracks_scalars_skips_pointers_and_caps_count() {
        let mut a = [0; 384];
        let mut b = [0; 384];
        for (i, cell) in [
            0x0000_000d_85ec_9b40u64,
            u32::MAX as u64,
            0x1_0000_0000,
            0xffff_ffff_7fff_ffff,
            i32::MIN as i64 as u64,
        ]
        .into_iter()
        .enumerate()
        {
            a[8 * i..8 * i + 8].copy_from_slice(&cell.to_le_bytes());
        }
        b[8..16].copy_from_slice(&(-1i32 as i64 as u64).to_le_bytes());
        for i in 5..48 {
            b[i * 8] = 1;
        }
        let (a, b) = (scalar_locals(a), scalar_locals(b));
        assert_eq!(
            &a[..5],
            &[None, Some(4294967295), None, None, Some(-2147483648)]
        );
        assert_eq!(b[1], Some(-1));
        let mut t = Trace::new();
        let c = Counters::new();
        t.record(key(1), Some(0.0), Some((1, a)), &c);
        t.record(key(1), Some(0.0), Some((2, b)), &c);
        assert!(t.events.is_empty());
        t.record(key(2), Some(0.0), Some((1, b)), &c);
        t.record(key(2), Some(0.0), Some((1, b)), &c);
        assert_eq!(t.events.len(), 1);
        let changes = &t.events[0].changes;
        assert_eq!(changes.len, 8);
        assert_eq!(changes.cells[0], (1, 4294967295, -1));
        assert_eq!(changes.cells[7], (10, 0, 1));
    }

    #[test]
    fn dump_json_stays_under_56k_at_full_capacity() {
        let mut t = Trace::new();
        let c = Counters::new();
        for i in 0..=EVENTS {
            let cells = [Some(if i % 2 == 0 {
                u32::MAX as i64
            } else {
                i32::MIN as i64
            }); 48];
            t.record(key(i), Some(1.0), Some((1, cells)), &c);
            t.record_unmatched(i as u32, &c);
        }
        assert_eq!((t.calls.len(), t.events.len()), (128, 256));
        assert_eq!(c.snapshot()["buffer_evicted"], 130);
        assert!(t.events.iter().all(|e| e.changes.len == 8));
        for script_count in [100, 1000] {
            let out = dump_json(
                json!({"installed":["action_state","read_value"],"total":t.total,"counters":c.snapshot()}),
                vec![key(0).script.unwrap().0.json(); script_count],
                t.calls.clone().into(),
                t.events.clone(),
                t.unmatched.clone(),
            );
            assert!(out.len() < 56 * 1024);
            let parsed: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(parsed["counters"]["recorded_script"], 257);
            assert_eq!(parsed["active_scripts_count"], script_count);
            assert!(!parsed["active_scripts"].as_array().unwrap().is_empty());
            assert_eq!(parsed["unmatched_actions"].as_array().unwrap().len(), 32);
            assert_eq!(parsed["callsites"].as_array().unwrap().len(), 128);
            let events = parsed["events"].as_array().unwrap();
            assert!(events.len() < 256);
            assert_eq!(events.last().unwrap()[1]["script"]["callsite_offset"], 256);
        }
    }
}

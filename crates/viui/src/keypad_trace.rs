//! Read-only keypad trace v2. Both checked chains stay dormant between captures.
use crate::fwui_hooks::{self, GAME_BASE, is_canonical_ptr, monotonic_ms, safe_read_bytes};
use pengvin_mod::{Host, LogLevel, detours::HOOK_OK, hooks::Memory};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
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
// ABI verified 0x57d3809: u32 number of 16-slot groups.
const RVA_SCRIPT_SUB_GROUPS: usize = 0x0745_3C08;
// ABI verified 0x57d380f/0x57d382b: group array pointer, stride 0x210.
const RVA_SCRIPT_SUB_ARRAY: usize = 0x0745_3C10;
// ABI verified 0x57d3697: script callback function in record cell 0.
const RVA_SCRIPT_CALLBACK: usize = 0x0223_14B0;
// ABI verified 0x57d36c2/0x57d36ce: paired callback function at record +0x18.
const RVA_SCRIPT_CALLBACK_PAIR: usize = 0x0223_16C0;
// ABI verified 0x223132f/0x2231602: ScriptAction native subobject at managed object +8.
const RVA_SCRIPT_ACTION_VTABLE: usize = 0x0619_4C10;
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
static SCRIPT_RUNTIME_PTR: AtomicUsize = AtomicUsize::new(0);
static MODULES: Mutex<VecDeque<(u32, Module)>> = Mutex::new(VecDeque::new());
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
    script: Option<(Script, FrameChain)>,
    caller_rva: usize,
    action_hash: u32,
    source: Source,
}
impl Key {
    fn json(self) -> Value {
        let script = self.script.map(|(script, chain)| {
            let mut s = script.json();
            s["callsite_offset"] = json!(chain.frames[0].callsite_offset);
            s["frames"] = json!(&chain.frames[..chain.len]);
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
fn word(addr: usize) -> Option<u32> {
    read(addr).map(u32::from_le_bytes)
}
fn word_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn addr_at(bytes: &[u8], offset: usize) -> usize {
    usize::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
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

fn active_scripts(base: usize) -> Result<Vec<Script>, String> {
    let count =
        u16::from_le_bytes(read(base + RVA_SCR_THREAD_COUNT).ok_or("thread count unavailable")?);
    if count == 0 {
        return Ok(Vec::new());
    }
    let table = ptr(base + RVA_SCR_THREAD_ARRAY).ok_or("thread table unavailable")?;
    Ok((0..usize::from(count))
        .filter_map(|i| script(ptr(table + i * 8)?))
        .filter(Script::active)
        .collect())
}

fn scripts(base: usize) -> Result<Vec<Value>, String> {
    Ok(active_scripts(base)?
        .into_iter()
        .map(Script::json)
        .collect())
}

fn scalar(cell: u64) -> Option<i64> {
    (cell < 0x1_0000_0000 || cell >= 0xffff_ffff_8000_0000).then_some(cell as i64)
}

fn scalar_locals(bytes: [u8; 384]) -> Locals {
    std::array::from_fn(|i| scalar(addr_at(&bytes, i * 8) as u64))
}

// ABI verified 0x223153a/0x3de0574: runtime and current VM thread at TLS +0x1470/+0x1478.
fn title_tls() -> Option<usize> {
    let tls = MEMORY.get()?.title_tls_block();
    is_canonical_ptr(tls).then_some(tls)
}

fn cache_runtime(tls: usize) -> Option<usize> {
    let runtime = ptr(tls + 0x1470)?;
    SCRIPT_RUNTIME_PTR.store(runtime, Ordering::Release);
    Some(runtime)
}

// The console may have no title TLS, even before the first capture.
pub(crate) fn cache_tick_runtime(host: Host) {
    if fwui_hooks::is_supported_title_build(host) {
        MEMORY.get_or_init(|| host.memory());
        title_tls().and_then(cache_runtime);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Module {
    address: usize,
    id: u32,
    code: usize,
}

impl Module {
    // ABI verified 0x3de24bd..0x3de24cf: module ID at +0x10, bytecode pointer at +0xe8.
    fn read(address: usize) -> Option<Self> {
        Some(Self {
            address,
            id: word(address + 0x10)?,
            code: ptr(address + 0xe8)?,
        })
    }

    fn remember(self, hash: u32) {
        // Never block a title hook behind a console command.
        let Ok(mut cache) = MODULES.try_lock() else {
            return;
        };
        if let Some((_, entry)) = cache.iter_mut().find(|(h, _)| *h == hash) {
            *entry = self;
        } else {
            if cache.len() == CALLSITES {
                cache.pop_front();
            }
            cache.push_back((hash, self));
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
struct VmFrame {
    module_id: u32,
    callsite_offset: u32,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct FrameChain {
    frames: [VmFrame; 12],
    len: usize,
}

// ABI verified 0x3de1da4/0x3de239a/0x3de5871: inclusive root and top, exclusive limit.
fn frame_addresses(
    base: usize,
    top: usize,
    root: usize,
    limit: usize,
) -> Option<impl Iterator<Item = usize>> {
    // ABI verified 0x3de1e2b/0x3de23a8: adjacent VM frame records are 0x38 bytes apart.
    const STRIDE: usize = 0x38;
    if !is_canonical_ptr(base)
        || !is_canonical_ptr(limit)
        || !(base <= root && root <= top && top < limit)
        || !(top - base).is_multiple_of(STRIDE)
        || !(root - base).is_multiple_of(STRIDE)
    {
        return None;
    }
    Some(
        (0..=((top - root) / STRIDE))
            .take(12)
            .map(move |i| top - i * STRIDE),
    )
}

fn vm_frame(frame: usize, c: &Counters) -> Result<(Module, VmFrame), &AtomicU64> {
    // ABI verified 0x3de23c2/0x3de24bd: saved IP and module pointer in the first two cells.
    let ip = ptr(frame).ok_or(&c.ip_unavailable)?;
    let address = ptr(frame + 8).ok_or(&c.module_unavailable)?;
    let module = Module::read(address).ok_or(&c.code_unavailable)?;
    let callsite_offset = ip
        .checked_sub(module.code)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(&c.offset_invalid)?;
    Ok((
        module,
        VmFrame {
            module_id: module.id,
            callsite_offset,
        },
    ))
}

fn attribution(c: &Counters) -> Result<(Script, FrameChain, usize), &AtomicU64> {
    let tls = title_tls().ok_or(&c.tls_unavailable)?;
    cache_runtime(tls);
    let thread = ptr(tls + 0x1478).ok_or(&c.thread_unavailable)?;
    let instance = ptr(thread + 8)
        .and_then(script)
        .filter(Script::active)
        .ok_or(&c.instance_unavailable)?;
    let bounds = read::<32>(thread + 0x40).ok_or(&c.frame_unavailable)?;
    let top = addr_at(&bounds, 8);
    let frames = frame_addresses(
        addr_at(&bounds, 0),
        top,
        addr_at(&bounds, 16),
        addr_at(&bounds, 24),
    )
    .ok_or(&c.frame_unavailable)?;
    let mut chain = FrameChain::default();
    for frame in frames {
        match vm_frame(frame, c) {
            Ok((module, entry)) => {
                // Callers can belong to other modules. Keep the name bound to the observed IP.
                if frame == top {
                    module.remember(instance.name_hash);
                }
                chain.frames[chain.len] = entry;
                chain.len += 1;
            }
            Err(reason) if frame == top => return Err(reason),
            Err(reason) => {
                bump(reason);
                break;
            }
        }
    }
    Ok((instance, chain, top))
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
        Ok((script, chain, frame)) => {
            key.script = Some((script, chain));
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
    SCRIPT_RUNTIME_PTR.store(0, Ordering::Release);
    MODULES.lock().unwrap_or_else(|e| e.into_inner()).clear();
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

// ABI verified 0x2231565..0x223158c: signed handle, low-nibble pool, BEXTR 0x1004 index.
fn handle_parts(handle: u32) -> Option<(usize, u32)> {
    (handle & 0x8000_0000 != 0).then_some((((handle & 15) as usize) << 6, (handle >> 4) & 0xffff))
}

fn handle_slot(slots: usize, index: u32, stride: u32) -> Option<usize> {
    if stride < 8 || !is_canonical_ptr(slots) {
        return None;
    }
    slots
        .checked_add(index.checked_mul(stride)? as usize)
        .filter(|&p| is_canonical_ptr(p))
}

fn object_pointer(raw: usize) -> Option<usize> {
    let object = raw & 0x00ff_ffff_ffff_ffff;
    is_canonical_ptr(object).then_some(object)
}

fn managed(runtime: usize, handle: u32) -> Option<usize> {
    let (offset, index) = handle_parts(handle)?;
    let pool = runtime + offset;
    let slot = handle_slot(ptr(pool + 0x1590)?, index, word(pool + 0x159c)?)?;
    object_pointer(usize::from_le_bytes(read(slot)?))
}

// Keep the metadata for every watched action before spending space on subscribers.
struct SubsJson {
    out: Value,
    remaining: usize,
    truncated: bool,
}

impl SubsJson {
    fn new(runtime_ok: bool) -> Self {
        let out = json!({"version":2,"runtime_ok":runtime_ok,"active_actions_count":u32::MAX,
            "watched_count":u32::MAX,"script_subs":[],"truncated":false});
        let remaining = LIMIT - 1 - out.to_string().len();
        Self {
            out,
            remaining,
            truncated: false,
        }
    }

    fn push(&mut self, action: Option<usize>, row: Value) -> Option<usize> {
        let cost = row.to_string().len() + 1;
        if cost > self.remaining {
            self.truncated = true;
            return None;
        }
        self.remaining -= cost;
        let rows = &mut self.out["script_subs"];
        let dest = match action {
            Some(i) => &mut rows[i]["subscribers"],
            None => rows,
        }
        .as_array_mut()
        .unwrap();
        dest.push(row);
        Some(dest.len() - 1)
    }

    fn finish(mut self, active: u32, watched: u32) -> String {
        self.out["active_actions_count"] = json!(active);
        self.out["watched_count"] = json!(watched);
        self.out["truncated"] = json!(self.truncated);
        self.out.to_string()
    }
}

// ABI verified 0xb7b740..0xb7b805: D+0x1c selects direct D+0x28, adjusted, or metadata.
fn effective_self(raw: usize, descriptor: u32) -> Option<usize> {
    match descriptor {
        0..=0x3fff_ffff => Some(raw),
        0x4000_0000..=0x7fff_ffff => raw.checked_add(8),
        _ => None,
    }
}

// ABI verified 0x3de5857..0x3de5862: module+0x148 points to 24-byte reference records.
fn modref_entry_addr(refs: usize, index: usize) -> Option<usize> {
    refs.checked_add(index.checked_mul(0x18)?)
}

// ABI verified 0xb7b740..0xb7b805: snapshot starts at D+0x10, before the entry at D+0x18.
#[derive(Clone, Copy)]
struct Delegate([u8; 32]);

impl Delegate {
    fn entry(self) -> u32 {
        word_at(&self.0, 8)
    }

    fn descriptor(self) -> u32 {
        word_at(&self.0, 12)
    }

    fn module(self) -> Option<usize> {
        let p = addr_at(&self.0, 16);
        is_canonical_ptr(p).then_some(p)
    }

    fn raw(self) -> usize {
        addr_at(&self.0, 24)
    }

    fn receiver(self) -> Option<usize> {
        let raw = self.raw();
        if !is_canonical_ptr(raw) {
            return None;
        }
        effective_self(raw, self.descriptor()).filter(|&p| is_canonical_ptr(p))
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    let digits = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        hex.push(digits[(b >> 4) as usize] as char);
        hex.push(digits[(b & 15) as usize] as char);
    }
    hex
}

// Keep indices relative to the object so omitted pointer cells leave gaps.
fn scalar_cells(bytes: &[u8]) -> Vec<(usize, i64)> {
    (1..bytes.len() / 8)
        .filter_map(|i| scalar(addr_at(bytes, i * 8) as u64).map(|v| (i, v)))
        .collect()
}

// The same range checks apply to live reads and to offline snapshot tests.
struct Probe<F>(F);

impl<F: Fn(usize, &mut [u8]) -> bool> Probe<F> {
    fn bytes<const N: usize>(&self, base: Option<usize>, offset: usize) -> Option<[u8; N]> {
        let addr = base.filter(|&p| is_canonical_ptr(p))?.checked_add(offset)?;
        let end = addr.checked_add(N.checked_sub(1)?)?;
        let mut bytes = [0; N];
        (is_canonical_ptr(end) && (self.0)(addr, &mut bytes)).then_some(bytes)
    }

    fn pointer(&self, base: Option<usize>, offset: usize) -> Option<usize> {
        let p = usize::from_le_bytes(self.bytes(base, offset)?);
        is_canonical_ptr(p).then_some(p)
    }

    // ABI verified 0x0d6422/0x0d66ad: physical controller offsets include the managed header.
    fn controller(
        &self,
        delegate: Option<Delegate>,
        listing: Option<(usize, usize)>,
    ) -> (Value, Value) {
        let object = delegate.and_then(Delegate::receiver);
        let data = self.bytes::<0x1f0>(object, 0);
        let field = |off| data.as_ref().map(|d| word_at(d, off));
        let address = |off| data.as_ref().map(|d| addr_at(d, off));
        // ABI verified 0x1ea535: backing array, read index, count and mutation count.
        let queue = self.bytes::<0x20>(address(0xd0), 0);
        let queue_field = |off| queue.as_ref().map(|q| word_at(q, off));
        let limit_len = self.bytes(address(0xf0), 8).map(u32::from_le_bytes);
        let k = address(0x1e8);
        let meta = self.pointer(k, 0);
        let mut summary = json!({
            "receiver_descriptor":delegate.map(Delegate::descriptor),"self_ptr_ok":data.is_some(),
            "flags_c0":field(0xc0),"horiz_c4":field(0xc4).map(|v| v as i32),
            "vert_c8":field(0xc8).map(|v| v as i32),"last_button_d8":field(0xd8).map(|v| v as i32),
            "queue_count":queue_field(0x18),"limit_len":limit_len,"k_ok":meta.is_some()
        });
        if let Some((base, size)) = listing {
            // Preserve the original 32-cell listing after the header.
            summary["receiver_scalars"] = json!(
                data.as_ref()
                    .map(|d| scalar_cells(&d[..8 + 32 * 8]))
                    .unwrap_or_default()
            );
            summary["receiver_vtbl_rva"] = json!(
                address(8)
                    .and_then(|v| v.checked_sub(base))
                    .filter(|&rva| rva < size)
            );
            return (summary, Value::Null);
        }
        summary["self_ptr"] = json!(object);
        summary["queue_d0"] = json!(address(0xd0));
        summary["queue"] = json!({
            "backing_array":queue.as_ref().map(|q| addr_at(q, 8)),
            "read_idx":queue_field(0x10),"count":queue_field(0x18),"mut_cnt":queue_field(0x1c)
        });
        summary["limit_f0"] = json!(address(0xf0));
        summary["feedback_150"] = json!(address(0x150));
        summary["continuation_158"] = json!(address(0x158));
        summary["k_1e8"] = json!(k);
        summary["scalars"] = json!(data.as_ref().map(|d| scalar_cells(d)));

        // ABI verified 0x3de41e7..0x3de4207: K[0] is type metadata, +0x58 is a qword table.
        // Capture a bounded prefix without guessing the interface resolver's slot mapping.
        let table = self.pointer(meta, 0x58);
        let vm = json!({
            "type_meta":meta,"scalars":self.bytes::<256>(k,0).map(|d| scalar_cells(&d)),
            "interface_table":table,
            "interface_table_hex":self.bytes::<256>(table,0).map(|d| hex_bytes(&d))
        });
        (summary, vm)
    }

    // ABI verified 0x53f357e/0x3de5857..0x3de5878: count, refs, target module and code.
    fn modref_code(&self, module: Option<usize>, index: usize) -> Option<usize> {
        let count = u32::from_le_bytes(self.bytes(module, 0x144)?) as usize;
        if index >= count {
            return None;
        }
        let refs = self.pointer(module, 0x148)?;
        let target = self.pointer(modref_entry_addr(refs, index), 0);
        self.pointer(target, 0xe8)
    }

    fn slice<const N: usize>(&self, code: Option<usize>, offset: usize) -> Value {
        let data = self.bytes::<N>(code, offset);
        json!({"ok":data.is_some(),"offset":offset,"len":N,"hex":data.map(|d| hex_bytes(&d))})
    }

    fn inspect_json(
        &self,
        selected: Option<(u32, Delegate)>,
        truncated: bool,
    ) -> Result<String, String> {
        let delegate = selected.map(|(_, d)| d);
        let module = delegate.and_then(Delegate::module);
        let (summary, vm) = self.controller(delegate, None);
        // ABI verified 0x3de58d7..0x3de5901: switch offsets are relative to *(module+0xf0).
        let switch = self.bytes::<24>(self.pointer(module, 0xf0), 0xf1713);
        let out = json!({
            "version":2,"found":selected.is_some(),"truncated":truncated,
            "action_hash":selected.map(|(hash,_)| format!("{hash:#010x}")),
            "entry_offset":delegate.map(Delegate::entry),
            "delegate_raw_hex":delegate.map(|d| hex_bytes(&d.0[8..])),
            "self_summary":summary,"keypad_vm":vm,"switch_table_hex":switch.map(|d| hex_bytes(&d)),
            "bytecodes":{
                "modref0_0xd6a78":self.slice::<512>(self.modref_code(module,0),0xd6a78),
                "modref2_0x1ea535":self.slice::<384>(self.modref_code(module,2),0x1ea535),
                "primary_0xd66ad":self.slice::<512>(self.pointer(module,0xe8),0xd66ad)
            }
        })
        .to_string();
        if out.len() >= LIMIT {
            return Err("keypad inspection exceeded output limit".into());
        }
        Ok(out)
    }
}

// ABI verified 0x0d6422: Story000 keypad controller entry, preferred over other handlers.
const KEYPAD_ENTRY: u32 = 0x0d6422;
const STORY: u32 = 0x5b5e_effe;
pub(crate) const MINIGAME_ACTION: u32 = 0xaabd_b7de;

struct Inspection {
    selected: Option<(u32, Delegate)>,
    remaining: usize,
}

impl Inspection {
    fn new() -> Self {
        Self {
            selected: None,
            remaining: 65536,
        }
    }

    fn consider(
        &mut self,
        hash: u32,
        name: Option<u32>,
        read_delegate: impl FnOnce() -> Option<Delegate>,
    ) {
        self.remaining = self.remaining.saturating_sub(1);
        if name == Some(STORY)
            && let Some(d) = read_delegate()
            && (self.selected.is_none() || d.entry() == KEYPAD_ENTRY)
        {
            self.selected = Some((hash, d));
        }
    }

    fn exact(&self) -> bool {
        self.selected
            .is_some_and(|(_, d)| d.entry() == KEYPAD_ENTRY)
    }
}

enum SubOutput {
    List(SubsJson),
    Inspect(Inspection),
}

impl SubOutput {
    fn done(&self) -> bool {
        match self {
            Self::List(report) => report.remaining == 0,
            Self::Inspect(scan) => scan.exact() || scan.remaining == 0,
        }
    }

    fn finish(self, active: u32, watched: u32, truncated: bool) -> Result<String, String> {
        match self {
            Self::List(mut report) => {
                report.truncated |= truncated;
                Ok(report.finish(active, watched))
            }
            Self::Inspect(scan) => Probe(safe_read_bytes).inspect_json(
                scan.selected,
                truncated || (scan.remaining == 0 && !scan.exact()),
            ),
        }
    }
}

struct WatchedAction {
    address: usize,
    hash: u32,
    row: usize,
}

struct ScriptRegistry {
    base: usize,
    runtime: usize,
}

impl ScriptRegistry {
    // ABI verified 0x223195d..0x2231974/0x2231aee: delegate handle, execution context, thread ID.
    fn delegate(&self, record: &[u8; 12]) -> Option<Delegate> {
        let d = aligned(managed(self.runtime, word_at(record, 0))?)?;
        read(d.checked_add(0x10)?).map(Delegate)
    }

    // ABI verified 0x2231602/0x2231930..0x2231974: embedded native +8, array at O+0x18, stride 12.
    fn subscriber_array(&self, handle: u32, action: usize) -> Option<(usize, usize, u32)> {
        let object = aligned(managed(self.runtime, handle)?)?;
        let data = read::<0x44>(object)?;
        if addr_at(&data, 8) != self.base + RVA_SCRIPT_ACTION_VTABLE
            || addr_at(&data, 0x38) != action
        {
            return None;
        }
        Some((
            addr_at(&data, 0x18),
            word_at(&data, 0x14) as usize,
            word_at(&data, 0x40),
        ))
    }
}

struct SubContext {
    registry: ScriptRegistry,
    image_size: usize,
    names: HashMap<u32, u32>,
}

impl SubContext {
    fn receiver(&self, delegate: Option<Delegate>) -> Value {
        let (summary, _) = Probe(safe_read_bytes)
            .controller(delegate, Some((self.registry.base, self.image_size)));
        summary
    }

    fn subscriber(&self, record: &[u8; 12], owner: u32) -> Value {
        let thread_id = word_at(record, 8);
        let name = self.names.get(&thread_id).copied();
        let delegate = self.registry.delegate(record);
        let module = delegate.and_then(Delegate::module);
        let code = module.and_then(Module::read);
        if let (Some(hash), Some(m)) = (name, code) {
            m.remember(hash);
        }
        let mut row = self.receiver(delegate);
        row["owner_thread_id"] = json!(owner);
        row["thread_id"] = json!(thread_id);
        row["name_hash"] = json!(name.map(|h| format!("{h:#010x}")));
        row["exec_ctx"] = json!(word_at(record, 4));
        row["is_multicast"] = json!(delegate.map(|d| addr_at(&d.0, 0) != 0));
        row["entry_offset"] = json!(delegate.map(|d| d.entry() as i32));
        row["module_id"] = json!(
            code.map(|m| m.id)
                .or_else(|| module.and_then(|m| word(m + 0x10)))
        );
        row["bytecode_base_ok"] = json!(code.is_some());
        row["receiver_raw"] = json!(delegate.map(Delegate::raw));
        row
    }

    fn subscribers(
        &self,
        handle: u32,
        action: &WatchedAction,
        output: &mut SubOutput,
    ) -> Option<()> {
        let (records, count, owner) = self.registry.subscriber_array(handle, action.address)?;
        for i in 0..count {
            let record = array_record(records, i)?;
            match output {
                SubOutput::List(report) => {
                    if report
                        .push(Some(action.row), self.subscriber(&record, owner))
                        .is_none()
                    {
                        report.remaining = 0;
                    }
                }
                SubOutput::Inspect(scan) => {
                    let name = self.names.get(&word_at(&record, 8)).copied();
                    scan.consider(action.hash, name, || self.registry.delegate(&record));
                }
            }
            if output.done() {
                break;
            }
        }
        Some(())
    }
}

fn script_callback(base: usize, record: &[u8; 32]) -> bool {
    addr_at(record, 0) == base + RVA_SCRIPT_CALLBACK
        && addr_at(record, 0x18) == base + RVA_SCRIPT_CALLBACK_PAIR
}

// Bound total reads even if a mutable table or several nested counts are inconsistent.
fn bounded_count(count: u32, budget: &mut usize, truncated: &mut bool) -> usize {
    let n = (count as usize).min(*budget);
    *truncated |= n != count as usize;
    *budget -= n;
    n
}

// ABI verified 0x57d3819..0x57d3876: occupied control bytes hold seven-bit tags.
// ABI verified 0x22314f2..0x2231516: 16 tags then 16 entries, count +0xc, array +0x10.
fn registry_entries(group: &[u8; 0x210]) -> impl Iterator<Item = ((u16, u8), u32, usize)> + '_ {
    group[..16]
        .iter()
        .zip(group[16..].chunks_exact(32))
        .filter(|(tag, _)| **tag & 0x80 == 0)
        .map(|(_, entry)| {
            let key = (u16::from_le_bytes([entry[0], entry[1]]), entry[2]);
            (key, word_at(entry, 0xc), addr_at(entry, 0x10))
        })
}

fn array_record<const N: usize>(array: usize, index: usize) -> Option<[u8; N]> {
    if !is_canonical_ptr(array) {
        return None;
    }
    read(array.checked_add(index.checked_mul(N)?)?)
}

// The live path starts with occupied registry slots to avoid scanning the whole
// ActionTable each frame. Share the guarded ScriptAction and delegate reads with inspect.
const KEYPAD_HANDLERS: [(u32, u32); 9] = [
    (MINIGAME_ACTION, KEYPAD_ENTRY),
    (0xe909_4ba0, 0x0d6570),
    (0xb291_5fe0, 0x632ab1),
    (0x597c_337f, 0x632ab1),
    (0x914f_6edd, 0x632b89),
    (0x0a1e_5701, 0x632b89),
    (0xa5fb_9dc0, 0x632b89),
    (0x3909_37fc, 0x632b89),
    (0x5329_6b75, 0x632c64),
];

fn aligned(p: usize) -> Option<usize> {
    (is_canonical_ptr(p) && p.is_multiple_of(8)).then_some(p)
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
struct Receiver {
    thread: u32,
    module: usize,
    object: usize,
}

impl Delegate {
    fn direct(self, entry: u32, thread: u32, owner: u32) -> Option<Receiver> {
        if self.entry() != entry
            || self.descriptor() != 0
            || addr_at(&self.0, 0) != 0
            || thread == 0
            || thread != owner
        {
            return None;
        }
        Some(Receiver {
            thread,
            module: aligned(self.module()?)?,
            object: aligned(self.receiver()?)?,
        })
    }
}

fn live_receiver(base: usize, runtime: usize) -> Option<Receiver> {
    let groups = word(base + RVA_SCRIPT_SUB_GROUPS)?;
    let count = word(base + RVA_ACTION_COUNT)?;
    if !(1..=8192).contains(&groups) || !(1..=65536).contains(&count) {
        return None;
    }
    let registry = aligned(ptr(base + RVA_SCRIPT_SUB_ARRAY)?)?;
    let actions = aligned(ptr(base + RVA_ACTION_ARRAY)?)?;
    let ctx = ScriptRegistry { base, runtime };
    let mut found = [false; KEYPAD_HANDLERS.len()];
    let mut receiver = None;
    for i in 0..groups as usize {
        let group = array_record(registry, i)?;
        for ((index, generation), objects, handles) in registry_entries(&group) {
            if objects == 0 || u32::from(index) >= count {
                continue;
            }
            // ABI verified 0x010e68f2/0x0501bc50: indexed action, generation and active bit.
            let action = actions + usize::from(index) * 0x160;
            let data = read::<0x160>(action)?;
            if data[0x158] & 2 == 0
                || data[0x12c..0x12e] != index.to_le_bytes()
                || data[0x12e] != generation
            {
                continue;
            }
            let hash = word_at(&data, 0x128);
            let Some(slot) = KEYPAD_HANDLERS.iter().position(|&(h, _)| hash == h) else {
                continue;
            };
            // Only the unambiguous single subscriber signature from the live capture.
            let callbacks = word_at(&data, 0x84);
            if found[slot]
                || objects != 1
                || callbacks > 65536
                || !(0..callbacks as usize).any(|j| {
                    array_record(addr_at(&data, 0x88), j).is_some_and(|r| script_callback(base, &r))
                })
            {
                return None;
            }
            // ABI verified 0x041c6a80: a press requires a writable action sample.
            if hash == MINIGAME_ACTION
                && (word_at(&data, 0xd4) == 0
                    || read::<8>(aligned(addr_at(&data, 0xd8))?).is_none())
            {
                return None;
            }
            let (records, len, owner) =
                ctx.subscriber_array(u32::from_le_bytes(array_record(handles, 0)?), action)?;
            if len != 1 {
                return None;
            }
            let record = array_record(records, 0)?;
            let current = ctx.delegate(&record)?.direct(
                KEYPAD_HANDLERS[slot].1,
                word_at(&record, 8),
                owner,
            )?;
            if receiver.is_some_and(|previous| previous != current) {
                return None;
            }
            receiver = Some(current);
            found[slot] = true;
        }
    }
    if !found.iter().all(|&v| v) {
        return None;
    }
    let r = receiver?;
    let module = Module::read(r.module)?;
    read::<1>(module.code.checked_add(KEYPAD_ENTRY as usize)?)?;
    active_scripts(base)
        .ok()?
        .iter()
        .any(|s| s.thread_id == r.thread && s.name_hash == STORY)
        .then_some(r)
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct KeypadOwner {
    receiver: Receiver,
    pub k: usize,
    queue: usize,
    limit: usize,
}

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct KeypadSnapshot {
    pub owner: KeypadOwner,
    pub col: u32,
    pub row: u32,
    pub selected: u32,
    pub mut_cnt: u32,
    pub last_button_d8: i32,
    pub limit_len: u32,
}

impl<F: Fn(usize, &mut [u8]) -> bool> Probe<F> {
    // ABI verified 0x0d6422/0x0d6a78/0x1ea535: controller, selection and queue layout.
    fn snapshot(&self, receiver: Receiver) -> Option<KeypadSnapshot> {
        let data = self.bytes::<0x1f0>(Some(aligned(receiver.object)?), 0)?;
        let k = aligned(addr_at(&data, 0x1e8))?;
        let queue = aligned(addr_at(&data, 0xd0))?;
        let limit = aligned(addr_at(&data, 0xf0))?;
        let vm = self.bytes::<0x7c>(Some(k), 0)?;
        let meta = aligned(addr_at(&vm, 0))?;
        let table = self.pointer(Some(meta), 0x58)?;
        self.bytes::<8>(Some(table), 0)?;
        let q = self.bytes::<0x20>(Some(queue), 0)?;
        let backing = aligned(addr_at(&q, 8))?;
        let capacity = u32::from_le_bytes(self.bytes(Some(backing), 8)?);
        let limit_len = u32::from_le_bytes(self.bytes(Some(limit), 8)?);
        let col = word_at(&vm, 0x10);
        let row = word_at(&vm, 0x14);
        let selected = word_at(&vm, 0x78);
        // K+8 was 1 throughout the capture. Use it as a signature only, not a decoded getter.
        // An empty queue may have a zero-length backing array until the first enqueue.
        if word_at(&vm, 8) != 1
            || col > 2
            || row > 3
            || selected > 11
            || selected != row * 3 + col
            || !(1..=u16::MAX as u32).contains(&limit_len)
            || capacity > i32::MAX as u32
            || word_at(&q, 0x18) > capacity
            || word_at(&q, 0x10) >= capacity.max(1)
            || word_at(&q, 0x14) >= capacity.max(1)
        {
            return None;
        }
        Some(KeypadSnapshot {
            owner: KeypadOwner {
                receiver,
                k,
                queue,
                limit,
            },
            col,
            row,
            selected,
            mut_cnt: word_at(&q, 0x1c),
            last_button_d8: word_at(&data, 0xd8) as i32,
            limit_len,
        })
    }
}

pub(crate) fn live_keypad(host: Host) -> Option<KeypadSnapshot> {
    if !fwui_hooks::is_supported_title_build(host) {
        return None;
    }
    let base = aligned(GAME_BASE.load(Ordering::Acquire))?;
    // Never use the console's cached TLS fallback for writes.
    let runtime = aligned(ptr(title_tls()? + 0x1470)?)?;
    Probe(safe_read_bytes).snapshot(live_receiver(base, runtime)?)
}

fn subs(base: usize, image_size: usize, inspect: bool) -> Result<String, String> {
    let runtime = title_tls()
        .and_then(cache_runtime)
        .unwrap_or_else(|| SCRIPT_RUNTIME_PTR.load(Ordering::Acquire));
    let runtime_ok = is_canonical_ptr(runtime) && read::<8>(runtime + 0x1590).is_some();
    let mut output = if inspect {
        SubOutput::Inspect(Inspection::new())
    } else {
        SubOutput::List(SubsJson::new(runtime_ok))
    };
    let mut truncated = inspect && !runtime_ok;
    let count = word(base + RVA_ACTION_COUNT).ok_or("action count unavailable")?;
    if count == 0 {
        return output.finish(0, 0, truncated);
    }
    let array = ptr(base + RVA_ACTION_ARRAY).ok_or("action array unavailable")?;
    let mut matches = HashMap::new();
    let (mut active, mut watched) = (0, 0);
    let mut callbacks = 65536;
    // ABI verified 0x10e68f2/0x501bc50: 0x160-byte actions, active bit at +0x158.
    for i in 0..bounded_count(count, &mut 65536, &mut truncated) {
        let action = array + i * 0x160;
        let Some(data) = read::<0x160>(action) else {
            truncated = true;
            continue;
        };
        if data[0x158] & 2 == 0 {
            continue;
        }
        active += 1;
        let hash = word_at(&data, 0x128);
        if !keypad_action(hash) {
            continue;
        }
        watched += 1;
        let index = u16::from_le_bytes([data[0x12c], data[0x12d]]);
        let generation = data[0x12e];
        // Inspection must search beyond the point where a subscriber listing would fill up.
        let SubOutput::List(report) = &mut output else {
            matches.insert(
                (index, generation),
                WatchedAction {
                    address: action,
                    hash,
                    row: 0,
                },
            );
            continue;
        };
        let count = word_at(&data, 0x84);
        let records = addr_at(&data, 0x88);
        let mut has_script_cb = false;
        for j in 0..bounded_count(count, &mut callbacks, &mut truncated) {
            let Some(record) = array_record(records, j) else {
                truncated = true;
                break;
            };
            if script_callback(base, &record) {
                has_script_cb = true;
                break;
            }
        }
        let entry = json!({"action_hash":format!("{hash:#010x}"),"action_index":index,
            "generation":generation,"active":true,"callback_count":count,"has_script_cb":has_script_cb,
            "secondary_count":word_at(&data,0x14c),"object_count":null,"subscribers":[]});
        if let Some(row) = report.push(None, entry) {
            matches.insert(
                (index, generation),
                WatchedAction {
                    address: action,
                    hash,
                    row,
                },
            );
        }
    }

    let groups = word(base + RVA_SCRIPT_SUB_GROUPS).ok_or("registry count unavailable")?;
    if groups == 0 || matches.is_empty() {
        return output.finish(active, watched, truncated);
    }
    let array = ptr(base + RVA_SCRIPT_SUB_ARRAY).ok_or("registry unavailable")?;
    let scripts = if runtime_ok {
        active_scripts(base).unwrap_or_else(|_| {
            truncated = true;
            Vec::new()
        })
    } else {
        Vec::new()
    };
    let ctx = SubContext {
        registry: ScriptRegistry { base, runtime },
        image_size,
        names: scripts
            .into_iter()
            .map(|s| (s.thread_id, s.name_hash))
            .collect(),
    };
    let mut handles = 65536;
    for i in 0..bounded_count(groups, &mut 8192, &mut truncated) {
        let Some(group) = array_record(array, i) else {
            truncated = true;
            continue;
        };
        for (key, count, objects) in registry_entries(&group) {
            let Some(action) = matches.remove(&key) else {
                continue;
            };
            if let SubOutput::List(report) = &mut output {
                let row = action.row;
                // Replacing null by a u32 can cost up to six additional bytes.
                let extra = count.to_string().len().saturating_sub(4);
                if extra > report.remaining {
                    truncated = true;
                    continue;
                }
                report.remaining -= extra;
                report.out["script_subs"][row]["object_count"] = json!(count);
            }
            if !runtime_ok || output.done() {
                truncated |= count > 0;
                continue;
            }
            for k in 0..bounded_count(count, &mut handles, &mut truncated) {
                let Some(raw) = array_record(objects, k) else {
                    truncated = true;
                    break;
                };
                if ctx
                    .subscribers(u32::from_le_bytes(raw), &action, &mut output)
                    .is_none()
                {
                    truncated = true;
                }
                if output.done() {
                    if inspect {
                        return output.finish(active, watched, truncated);
                    }
                    // Continue recording object counts even after the listing fills.
                    break;
                }
            }
        }
        if matches.is_empty() {
            break;
        }
    }
    output.finish(active, watched, truncated)
}

fn bytecode_args(hash: &str, offset: &str, len: Option<&str>) -> Result<(u32, u32, usize), String> {
    fn hex(s: &str) -> Option<&str> {
        s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))
    }
    fn number(s: &str) -> Result<u64, std::num::ParseIntError> {
        match hex(s) {
            Some(digits) => u64::from_str_radix(digits, 16),
            None => s.parse(),
        }
    }
    let hash = u32::from_str_radix(hex(hash).unwrap_or(hash), 16).map_err(|_| "invalid hash")?;
    let offset = number(offset)
        .ok()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("invalid offset")?;
    let len = len
        .map(number)
        .transpose()
        .map_err(|_| "invalid length")?
        .unwrap_or(128)
        .clamp(1, 512);
    offset
        .checked_add(len as u32 - 1)
        .ok_or("bytecode range overflow")?;
    Ok((hash, offset, len as usize))
}

fn bytecode(hash: &str, offset: &str, len: Option<&str>) -> Result<String, String> {
    let (hash, offset, len) = bytecode_args(hash, offset, len)?;
    let module = MODULES
        .lock()
        .map_err(|_| "module cache unavailable")?
        .iter()
        .find(|(h, _)| *h == hash)
        .map(|(_, m)| *m)
        .ok_or("unknown script hash; run subs or capture a script observation first")?;
    if Module::read(module.address) != Some(module) {
        return Err("stale script module".into());
    }
    let start = module
        .code
        .checked_add(offset as usize)
        .ok_or("bytecode address overflow")?;
    let mut bytes = [0; 512];
    if !start.checked_add(len - 1).is_some_and(is_canonical_ptr)
        || !safe_read_bytes(start, &mut bytes[..len])
    {
        return Err("bytecode range unavailable".into());
    }
    let hex = hex_bytes(&bytes[..len]);
    Ok(
        json!({"name_hash":format!("{hash:#010x}"),"offset":offset,"len":len,"hex":hex})
            .to_string(),
    )
}

pub(crate) fn command(host: Host, args: &[&str]) -> Result<String, String> {
    let _control = CONTROL
        .lock()
        .map_err(|_| "keypad trace control unavailable")?;
    let base = GAME_BASE.load(Ordering::Acquire);
    if matches!(
        args,
        ["on" | "scripts" | "dump" | "subs" | "inspect"] | ["bytecode", ..]
    ) {
        if !fwui_hooks::is_supported_title_build(host) {
            return Err("unsupported title build".into());
        }
        if !is_canonical_ptr(base) {
            return Err("title image unavailable".into());
        }
    }
    match args {
        ["subs" | "inspect"] => {
            MEMORY.get_or_init(|| host.memory());
            return subs(base, host.title_image_size() as usize, args == ["inspect"]);
        }
        ["bytecode", hash, offset, tail @ ..] if tail.len() <= 1 => {
            return bytecode(hash, offset, tail.first().copied());
        }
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
                "usage: mod.viui.keypad_trace on | off | clear | status | dump | scripts | subs | inspect | bytecode <hash_hex> <offset> [len]".into(),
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
                {
                    let mut chain = FrameChain::default();
                    chain.frames[0].callsite_offset = offset as u32;
                    chain.len = 1;
                    chain
                },
            )),
            caller_rva: 0x223eaae,
            action_hash: ACTIONS[0],
            source: Source::ActionState,
        }
    }

    #[test]
    fn effective_self_handles_descriptor_ranges() {
        let raw = 0x1_1234_5678;
        for descriptor in [0, 0x3fff_ffff] {
            assert_eq!(effective_self(raw, descriptor), Some(raw));
        }
        for descriptor in [0x4000_0000, 0x7fff_ffff] {
            assert_eq!(effective_self(raw, descriptor), Some(raw + 8));
            assert_eq!(effective_self(usize::MAX - 7, descriptor), None);
        }
        for descriptor in [0x8000_0000, u32::MAX] {
            assert_eq!(effective_self(raw, descriptor), None);
        }
    }

    #[test]
    fn modref_entry_addr_math() {
        assert_eq!(modref_entry_addr(0x1_0000_0000, 0), Some(0x1_0000_0000));
        assert_eq!(modref_entry_addr(0x1_0000_0000, 2), Some(0x1_0000_0030));
        assert_eq!(modref_entry_addr(usize::MAX - 23, 1), None);
        assert_eq!(modref_entry_addr(0, usize::MAX / 24 + 1), None);
    }

    fn test_delegate(entry: u32, descriptor: u32, module: usize, raw: usize) -> Delegate {
        let mut bytes = [0; 32];
        bytes[8..12].copy_from_slice(&entry.to_le_bytes());
        bytes[12..16].copy_from_slice(&descriptor.to_le_bytes());
        bytes[16..24].copy_from_slice(&module.to_le_bytes());
        bytes[24..].copy_from_slice(&raw.to_le_bytes());
        Delegate(bytes)
    }

    #[test]
    fn live_delegate_requires_single_cast_direct_aligned_and_matching_owner() {
        let direct = test_delegate(KEYPAD_ENTRY, 0, 0x20000, 0x30000);
        assert_eq!(direct.direct(KEYPAD_ENTRY, 7, 7).unwrap().object, 0x30000);
        assert!(direct.direct(KEYPAD_ENTRY, 6, 7).is_none());
        assert!(direct.direct(KEYPAD_ENTRY, 0, 0).is_none());
        assert!(direct.direct(0x0d6570, 7, 7).is_none());
        for offset in [0, 12, 16, 24] {
            let mut bad = direct;
            bad.0[offset] = 1;
            assert!(bad.direct(KEYPAD_ENTRY, 7, 7).is_none());
        }
        let null = test_delegate(KEYPAD_ENTRY, 0, 0x20000, 0);
        assert!(null.direct(KEYPAD_ENTRY, 7, 7).is_none());
    }

    #[test]
    fn live_snapshot_checks_every_pointer_selection_and_queue_bounds() {
        let mut bytes = [0u8; 0x900];
        let receiver = Receiver {
            object: 0x10000,
            ..Default::default()
        };
        for (off, ptr) in [
            (0xd0, 0x10200usize),
            (0xf0, 0x10300),
            (0x1e8, 0x10400),
            (0x208, 0x10500),
            (0x400, 0x10600),
            (0x658, 0x10707),
        ] {
            bytes[off..off + 8].copy_from_slice(&ptr.to_le_bytes());
        }
        bytes[0x308] = 4;
        bytes[0x408] = 1;
        bytes[0x410] = 2;
        bytes[0x414] = 3;
        bytes[0x478] = 11;
        let snapshot = |data: &[u8]| {
            Probe(|addr: usize, out: &mut [u8]| {
                let Some(start) = addr.checked_sub(0x10000) else {
                    return false;
                };
                let Some(src) = data.get(start..start + out.len()) else {
                    return false;
                };
                out.copy_from_slice(src);
                true
            })
            .snapshot(receiver)
        };
        let empty = snapshot(&bytes).unwrap();
        assert_eq!((empty.col, empty.row, empty.selected), (2, 3, 11));
        assert_eq!(empty.limit_len, 4);
        assert!(snapshot(&bytes[..0x70e]).is_none());
        for (off, v) in [
            (0xd0, 1),
            (0xf0, 1),
            (0x1e8, 1),
            (0x208, 1),
            (0x400, 1),
            (0x408, 0),
            (0x410, 3),
            (0x414, 4),
            (0x478, 12),
            (0x478, 10),
            (0x308, 0),
            (0x210, 1),
            (0x214, 1),
            (0x218, 1),
        ] {
            let mut bad = bytes;
            bad[off] = v;
            assert!(snapshot(&bad).is_none(), "accepted invalid offset {off:x}");
        }
        bytes[0x508] = 4;
        bytes[0x210] = 1;
        bytes[0x214] = 1;
        bytes[0x21c] = 3;
        bytes[0xd8] = 4;
        let live = snapshot(&bytes).unwrap();
        assert_eq!((live.mut_cnt, live.last_button_d8), (3, 4));
    }

    #[test]
    fn inspect_prefers_exact_story_entry_over_fallback() {
        let mut scan = Inspection::new();
        let fallback = test_delegate(1, 0, 0, 0);
        let exact = test_delegate(KEYPAD_ENTRY, 0, 0, 0);
        scan.consider(ACTIONS[0], Some(123), || Some(exact));
        scan.consider(ACTIONS[0], None, || Some(exact));
        scan.consider(ACTIONS[0], Some(0x5b5e_effe), || None);
        assert!(scan.selected.is_none());
        scan.consider(ACTIONS[1], Some(0x5b5e_effe), || Some(fallback));
        assert_eq!(scan.selected.unwrap().0, ACTIONS[1]);
        assert!(!scan.exact());
        scan.consider(ACTIONS[2], Some(0x5b5e_effe), || Some(exact));
        assert!(scan.exact());
        assert_eq!(scan.selected.unwrap().0, ACTIONS[2]);
    }

    #[test]
    fn inspect_json_stays_under_56k() {
        let delegate = test_delegate(KEYPAD_ENTRY, 0x4000_0000, 0x20000, 0x1_0000_0000);
        let mut controller = [0xff; 0x1f0];
        controller[0xc8..0xcc].copy_from_slice(&(-2i32).to_le_bytes());
        controller[0xd0..0xd8].copy_from_slice(&0x30000usize.to_le_bytes());
        controller[0xf0..0xf8].copy_from_slice(&0x40000usize.to_le_bytes());
        controller[0x1e8..].copy_from_slice(&0x50000usize.to_le_bytes());
        let mut queue = [0; 32];
        queue[8..16].copy_from_slice(&0x80000usize.to_le_bytes());
        queue[0x10] = 4;
        queue[0x18] = 3;
        queue[0x1c] = 8;
        let probe = Probe(|addr: usize, out: &mut [u8]| {
            match addr {
                0x1_0000_0008 => out.copy_from_slice(&controller),
                0x30000 => out.copy_from_slice(&queue),
                0x40008 => out.copy_from_slice(&9u32.to_le_bytes()),
                0x50000 => {
                    out.fill(0xff);
                    out[..8].copy_from_slice(&0x60000usize.to_le_bytes());
                }
                0x60058 => out.copy_from_slice(&0x70000usize.to_le_bytes()),
                0x70000 => out.fill(0xab),
                0x20144 => out.copy_from_slice(&3u32.to_le_bytes()),
                0x20148 => out.copy_from_slice(&0x90000usize.to_le_bytes()),
                0x90000 => out.copy_from_slice(&0xa0000usize.to_le_bytes()),
                0x90030 => out.copy_from_slice(&0xb0000usize.to_le_bytes()),
                0xa00e8 => out.copy_from_slice(&0x100000usize.to_le_bytes()),
                0xb00e8 => out.copy_from_slice(&0x200000usize.to_le_bytes()),
                0x200e8 => out.copy_from_slice(&0x400000usize.to_le_bytes()),
                0x200f0 => out.copy_from_slice(&0x500000usize.to_le_bytes()),
                0x1d6a78 => out.fill(0x11),
                0x3ea535 => out.fill(0x22),
                0x4d66ad => out.fill(0x33),
                0x5f1713 => out.fill(0x44),
                _ => return false,
            }
            true
        });
        let (compact, _) = probe.controller(Some(delegate), Some((0x10000, 0x10000)));
        assert_eq!(compact["receiver_descriptor"], 0x4000_0000);
        assert_eq!(compact["self_ptr_ok"], true);
        assert_eq!(compact["flags_c0"], u32::MAX);
        assert_eq!(compact["horiz_c4"], -1);
        assert_eq!(compact["vert_c8"], -2);
        assert_eq!(compact["last_button_d8"], -1);
        assert_eq!(compact["queue_count"], 3);
        assert_eq!(compact["limit_len"], 9);
        assert_eq!(compact["k_ok"], true);

        let out = probe
            .inspect_json(Some((ACTIONS[0], delegate)), false)
            .unwrap();
        assert!(out.len() < 56 * 1024);
        let dump: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(dump["version"], 2);
        assert_eq!(dump["found"], true);
        assert_eq!(dump["action_hash"], format!("{:#010x}", ACTIONS[0]));
        assert_eq!(dump["entry_offset"], KEYPAD_ENTRY);
        assert_eq!(dump["delegate_raw_hex"], hex_bytes(&delegate.0[8..]));
        assert_eq!(
            dump["self_summary"]["queue"],
            json!({
                "backing_array":0x80000,"read_idx":4,"count":3,"mut_cnt":8
            })
        );
        assert_eq!(dump["self_summary"]["self_ptr"], 0x1_0000_0008usize);
        assert_eq!(dump["self_summary"]["scalars"][0], json!([1, -1]));
        assert_eq!(dump["keypad_vm"]["scalars"][30], json!([31, -1]));
        assert_eq!(dump["keypad_vm"]["type_meta"], 0x60000);
        assert_eq!(dump["keypad_vm"]["interface_table_hex"], "ab".repeat(256));
        assert_eq!(dump["switch_table_hex"], "44".repeat(24));
        for (key, offset, len, byte) in [
            ("modref0_0xd6a78", 0xd6a78, 512, "11"),
            ("modref2_0x1ea535", 0x1ea535, 384, "22"),
            ("primary_0xd66ad", 0xd66ad, 512, "33"),
        ] {
            assert_eq!(
                dump["bytecodes"][key],
                json!({
                    "ok":true,"offset":offset,"len":len,"hex":byte.repeat(len)
                })
            );
        }
    }

    #[test]
    fn inspect_rejects_metadata_and_unreadable_ranges() {
        let probe = Probe(|_: usize, _: &mut [u8]| -> bool { panic!("unexpected read") });
        let missing: Value =
            serde_json::from_str(&probe.inspect_json(None, false).unwrap()).unwrap();
        assert_eq!(missing["found"], false);
        for (descriptor, raw) in [
            (0x8000_0000, 0x20000),
            (0, usize::MAX),
            (0, 0x7fff_ffff_fff8),
        ] {
            let d = test_delegate(KEYPAD_ENTRY, descriptor, usize::MAX, raw);
            let out = probe.inspect_json(Some((ACTIONS[0], d)), false).unwrap();
            let dump: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(dump["self_summary"]["self_ptr_ok"], false);
            assert!(dump["self_summary"]["flags_c0"].is_null());
            assert!(dump["switch_table_hex"].is_null());
            assert_eq!(dump["bytecodes"]["modref2_0x1ea535"]["ok"], false);
        }
        let unavailable = Probe(|_: usize, _: &mut [u8]| false);
        let d = test_delegate(KEYPAD_ENTRY, 0, 0x10000, 0x20000);
        let out = unavailable
            .inspect_json(Some((ACTIONS[1], d)), false)
            .unwrap();
        let dump: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(dump["self_summary"]["self_ptr_ok"], false);
        assert_eq!(dump["bytecodes"]["primary_0xd66ad"]["ok"], false);
    }

    #[test]
    fn managed_handles_decode_pool_slot_and_tagged_pointer() {
        assert_eq!(handle_parts(0x7fff_ffff), None);
        let (pool, index) = handle_parts(0xfffa_bcde).unwrap();
        assert_eq!((pool, index), (14 * 64, 0xabcd));
        assert_eq!(handle_slot(0x10000, index, 24), Some(0x10000 + 0xabcd * 24));
        assert_eq!(handle_slot(0x10000, index, 0), None);
        assert_eq!(handle_slot(0x10000, index, u32::MAX), None);
        assert_eq!(object_pointer(0xfe00_0001_2345_6789), Some(0x1_2345_6789));
        assert_eq!(object_pointer(0xff00_0000_0000_0000), None);
        assert_eq!(object_pointer(0xff01_0000_0001_0000), None);
    }

    #[test]
    fn vm_walk_includes_root_and_caps_at_twelve() {
        let slot = |i: usize| 0x10000 + i * 0x38;
        let walk = |top, root| frame_addresses(slot(0), top, root, slot(20));
        assert_eq!(
            walk(slot(4), slot(2)).unwrap().collect::<Vec<_>>(),
            [slot(4), slot(3), slot(2)]
        );
        assert_eq!(walk(slot(0), slot(0)).unwrap().count(), 1);
        assert_eq!(
            walk(slot(19), slot(0)).unwrap().collect::<Vec<_>>(),
            (8..20).rev().map(slot).collect::<Vec<_>>()
        );
        for (top, root) in [
            (slot(0), slot(1)),
            (slot(20), slot(0)),
            (slot(2), slot(0) - 0x38),
            (slot(2) + 1, slot(1)),
            (slot(2), slot(1) + 1),
        ] {
            assert!(walk(top, root).is_none());
        }
    }

    #[test]
    fn script_callers_distinguish_callsites_and_survive_event_dump() {
        let mut trace = Trace::new();
        let c = Counters::new();
        for caller in [23, 24] {
            let mut k = key(17);
            let chain = &mut k.script.as_mut().unwrap().1;
            chain.frames[1] = VmFrame {
                module_id: 3,
                callsite_offset: caller,
            };
            chain.len = 2;
            trace.record(k, Some(1.0), None, &c);
        }
        let out = dump_json(json!({}), vec![], trace.calls.into(), trace.events, vec![]);
        let dump: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(dump["callsites"].as_array().unwrap().len(), 2);
        let script = &dump["events"][1][1]["script"];
        assert_eq!(script["callsite_offset"], 17);
        assert_eq!(
            script["frames"],
            json!([{"module_id":0,"callsite_offset":17},{"module_id":3,"callsite_offset":24}])
        );
    }

    #[test]
    fn registry_skips_vacant_slots_and_matches_both_handle_fields() {
        let mut group = [0; 0x210];
        group[..16].fill(0x80);
        group[15] = 0x7f;
        let last = &mut group[16 + 15 * 32..];
        last[..3].copy_from_slice(&[0x34, 0x12, 3]);
        last[0xc..0x10].copy_from_slice(&7u32.to_le_bytes());
        last[0x10..0x18].copy_from_slice(&0x12345678usize.to_le_bytes());
        let mut entries = registry_entries(&group);
        assert_eq!(entries.next(), Some(((0x1234, 3), 7, 0x12345678)));
        assert_eq!(entries.next(), None);
        assert!(!registry_entries(&group).any(|(key, _, _)| key == (0x1234, 2)));
    }

    #[test]
    fn script_callback_requires_both_entrypoints() {
        let base = 0x140000000usize;
        let mut data = [0; 32];
        data[..8].copy_from_slice(&(base + RVA_SCRIPT_CALLBACK).to_le_bytes());
        assert!(!script_callback(base, &data));
        data[24..].copy_from_slice(&(base + RVA_SCRIPT_CALLBACK_PAIR).to_le_bytes());
        assert!(script_callback(base, &data));
        data[0] ^= 1;
        assert!(!script_callback(base, &data));
    }

    #[test]
    fn subs_json_truncates_individual_subscribers_under_load() {
        let mut report = SubsJson::new(true);
        let row = report
            .push(None, json!({"action_index":42,"subscribers":[]}))
            .unwrap();
        let sub = json!({"thread_id":u32::MAX,"receiver_scalars":vec![(32,i32::MIN);32]});
        for _ in 0..10_000 {
            if report.push(Some(row), sub.clone()).is_none() {
                break;
            }
        }
        let out = report.finish(u32::MAX, 1);
        assert!(out.len() < 56 * 1024);
        let dump: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(dump["truncated"], true);
        assert_eq!(dump["watched_count"], 1);
        let rows = dump["script_subs"][0]["subscribers"].as_array().unwrap();
        assert!(rows.len() > 1 && rows.len() < 10_000);
        assert_eq!(rows.last(), Some(&sub));
    }

    #[test]
    fn bytecode_ranges_validate_and_clamp() {
        assert_eq!(
            bytecode_args("5b5eeffe", "0x632B0D", None).unwrap(),
            (0x5b5eeffe, 0x632b0d, 128)
        );
        assert_eq!(bytecode_args("0X10", "10", Some("0")).unwrap(), (16, 10, 1));
        assert_eq!(
            bytecode_args("10", "0", Some("9999")).unwrap(),
            (16, 0, 512)
        );
        assert_eq!(bytecode_args("10", "0", Some("0x20")).unwrap(), (16, 0, 32));
        for (hash, offset, len) in [
            ("ff", "-1", "1"),
            ("ff", "0", "-1"),
            ("gg", "0", "1"),
            ("1", "notanumber", "5"),
            ("100000000", "0", "1"),
            ("1", "0x100000000", "1"),
            ("1", "0xffffffff", "2"),
        ] {
            assert!(bytecode_args(hash, offset, Some(len)).is_err());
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

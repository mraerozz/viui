//! Recording C host. Each runtime test owns its image, callback registry and
//! pack directory. Only the single-session plugin entry points are serialized.
use crate::{
    abi::*,
    draw::{Cache, Frame, vertex},
    input::{Edge, InputState},
    lifecycle::{init, with_session},
    *,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
    time::{Duration, Instant},
};
use viui_core::host::{
    draw::{DrawBackend, MeshVertex},
    events::EventBackend,
    input::*,
    title::{HookBackend, MemoryBackend, NativeBackend},
};
use viui_sdk::*;

static SERIAL: Mutex<()> = Mutex::new(());
const IMAGE: [u8; 64] = [0x90; 64];

#[derive(Default)]
struct Log {
    image: [u8; 32],
    bad_image: bool,
    missing: String,
    fail: String,
    next: u32,
    handles: HashMap<Handle, String>,
    registrations: Vec<String>,
    key: Option<(KeyFn, usize)>,
    script: Option<(ScriptFn, usize)>,
    hud: Option<(HudFn, usize)>,
    mouse: Option<(MouseFn, usize)>,
    menu: bool,
    waits: usize,
    repeat: usize,
    listeners: HashMap<String, (EventFn, usize)>,
    events: Vec<(String, String, u32)>,
    deferred: Vec<(String, String)>,
    reenter: bool,
    hook: Option<(u64, Vec<u8>)>,
    busy: bool,
    calls: Vec<(u64, Vec<u64>)>,
    returns: u32,
    next_id: u32,
    created: Vec<(u32, u32, u32)>,
    destroyed: Vec<u32>,
    uploads: HashMap<u32, Vec<u8>>,
    blits: Vec<(u32, f32, f32)>,
    gradients: Vec<i32>,
    primitives: Vec<&'static str>,
    meshes: usize,
}
impl Log {
    fn image(&self) -> TargetImage {
        TargetImage {
            size: 40,
            coff_timestamp: if self.bad_image { 0 } else { 1_794_606_036 },
            base_address: self.image.as_ptr() as u64,
            image_size: self.image.len() as u64,
            build: View::from_str_ref("1.0.2.1"),
        }
    }
    fn register(&mut self, name: &str, out: *mut Handle) -> Status {
        if self.fail == name {
            return UNAVAILABLE;
        }
        self.next += 1;
        let h = Handle {
            id: self.next,
            generation: 0xcafe,
        };
        self.handles.insert(h, name.into());
        self.registrations.push(name.into());
        unsafe { out.write(h) }
        OK
    }
}
fn record<'a>(ctx: Ctx) -> MutexGuard<'a, Log> {
    lock(unsafe { &*ctx.cast::<Mutex<Log>>() })
}
fn text(v: View) -> String {
    unsafe { v.text(32768) }.unwrap_or_default().into()
}
unsafe extern "C" fn capability(ctx: Ctx, n: View, out: *mut i32) -> Status {
    let name = text(n);
    let known = matches!(
        name.as_str(),
        "target_image"
            | "hooks"
            | "script_tick"
            | "natives"
            | "fibers"
            | "events"
            | "keyboard"
            | "overlay_draw"
            | MOUSE_CAP
            | MESH_CAP
    );
    unsafe { *out = i32::from(known && record(ctx).missing != name) }
    OK
}
unsafe extern "C" fn target(ctx: Ctx, out: *mut TargetImage) -> Status {
    if unsafe { (*out).size } != 40 {
        return INVALID;
    }
    unsafe { *out = record(ctx).image() }
    OK
}
macro_rules! registration {
    ($name:ident,$ty:ty) => {
        unsafe extern "C" fn $name(
            ctx: Ctx,
            f: Option<$ty>,
            user: Ctx,
            out: *mut Handle,
        ) -> Status {
            let Some(f) = f else { return INVALID };
            let mut r = record(ctx);
            let result = r.register(stringify!($name), out);
            if result == OK {
                r.$name = Some((f, user as usize))
            }
            result
        }
    };
}
registration!(key, KeyFn);
registration!(script, ScriptFn);
registration!(hud, HudFn);
registration!(mouse, MouseFn);
unsafe extern "C" fn remove(ctx: Ctx, h: Handle) -> Status {
    let mut r = record(ctx);
    if r.busy && r.handles.get(&h).is_some_and(|s| s == "hook") {
        return UNAVAILABLE;
    }
    let Some(name) = r.handles.remove(&h) else {
        return NOT_FOUND;
    };
    match name.as_str() {
        "script" => r.script = None,
        "hud" => r.hud = None,
        "key" => r.key = None,
        "mouse" => r.mouse = None,
        "hook" => r.hook = None,
        _ => {
            r.listeners.remove(&name);
        }
    }
    OK
}
unsafe extern "C" fn wait(ctx: Ctx, ms: f64) -> Status {
    let mut r = record(ctx);
    if ms != 0. {
        return INVALID;
    }
    r.waits += 1;
    if r.repeat > 0 {
        r.repeat -= 1;
        OK
    } else {
        UNAVAILABLE
    }
}
unsafe extern "C" fn menu(ctx: Ctx, out: *mut i32) -> Status {
    unsafe { *out = record(ctx).menu.into() };
    OK
}
unsafe extern "C" fn hook(ctx: Ctx, p: *const HookDesc, out: *mut Handle) -> Status {
    let d = unsafe { &*p };
    if d.size != 48 || d.flags | d.reserved != 0 || d.expected_len > 32 || d.detour.is_null() {
        return INVALID;
    }
    let expected = unsafe { std::slice::from_raw_parts(d.expected, d.expected_len as usize) };
    let mut r = record(ctx);
    if !r.image[d.target_rva as usize..].starts_with(expected) {
        return NOT_FOUND;
    }
    r.hook = Some((d.target_rva, expected.to_vec()));
    unsafe { d.original.write(0x1234usize as Ctx) }
    r.register("hook", out)
}
unsafe extern "C" fn native(ctx: Ctx, hash: u64, call: *mut NativeCtx) -> Status {
    let c = unsafe { &mut *call };
    if c.size != 304
        || c.flags != 0
        || c.return_count != 0
        || c.arg_count > 32
        || c.returns != [0; 4]
        || c.args[c.arg_count as usize..].iter().any(|&v| v != 0)
    {
        return INVALID;
    }
    let mut r = record(ctx);
    r.calls
        .push((hash, c.args[..c.arg_count as usize].to_vec()));
    if r.fail == "native" {
        return UNAVAILABLE;
    }
    c.returns = [42, 43, 44, 45];
    c.return_count = r.returns;
    OK
}
unsafe extern "C" fn subscribe(
    ctx: Ctx,
    n: View,
    cb: Option<EventFn>,
    user: Ctx,
    out: *mut Handle,
) -> Status {
    let Some(cb) = cb else { return INVALID };
    let mut r = record(ctx);
    let name = text(n);
    let rc = r.register(&name, out);
    if rc == OK {
        r.listeners.insert(name, (cb, user as usize));
    }
    rc
}
fn deliver(ctx: Ctx, topic: &str, payload: View) {
    for name in [topic, "*"] {
        let callback = record(ctx).listeners.get(name).copied();
        if let Some((cb, user)) = callback {
            unsafe { cb(user as Ctx, View::from_str_ref(topic), payload) }
        }
    }
}
const QUERY: &str = r#"{"schema":1,"client_id":"test","request_id":"r1"}"#;
unsafe extern "C" fn emit(ctx: Ctx, n: View, p: View, flags: u32) -> Status {
    let mut r = record(ctx);
    if r.fail == "emit" {
        return UNAVAILABLE;
    }
    let name = text(n);
    if name == TOPIC_READY {
        r.registrations.push(name.clone())
    }
    r.events.push((name.clone(), text(p), flags));
    if flags == 1 {
        r.deferred.push((name.clone(), text(p)))
    }
    let reenter = r.reenter && name == TOPIC_READY;
    drop(r);
    if reenter {
        deliver(ctx, TOPIC_STATE_QUERY, View::from_str_ref(QUERY))
    }
    if flags == 0 {
        deliver(ctx, &name, p)
    }
    OK
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("viui_vise_{}_{seq}", std::process::id()));
        if let Err(err) = fs::remove_dir_all(&path) {
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "cleaning {path:?}: {err}");
        }
        fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct Host {
    _serial: MutexGuard<'static, ()>,
    root: TempDirGuard,
    log: Box<Mutex<Log>>,
    table: Box<MouseApi>,
}
impl Host {
    fn new() -> Self {
        let serial = lock(&SERIAL);
        let root = TempDirGuard::new();
        let log = Box::new(Mutex::new(Log {
            image: [0x90; 32],
            returns: 4,
            ..Default::default()
        }));
        let ctx = std::ptr::from_ref(log.as_ref()).cast_mut().cast();
        let host = HostApi {
            size: 240,
            abi_major: 1,
            abi_minor: 11,
            ctx,
            query_capability: Some(capability),
            is_menu_open: Some(menu),
            target_image: Some(target),
            register_hook: Some(hook),
            unregister_hook: Some(remove),
            invoke_native: Some(native),
            register_script: Some(script),
            unregister_script: Some(remove),
            script_wait: Some(wait),
            register_hud: Some(hud),
            unregister_hud: Some(remove),
            register_key: Some(key),
            unregister_key: Some(remove),
            subscribe_event: Some(subscribe),
            unsubscribe_event: Some(remove),
            emit_event: Some(emit),
            ..Default::default()
        };
        Self {
            _serial: serial,
            root,
            log,
            table: Box::new(MouseApi {
                host,
                register_mouse: Some(mouse),
                unregister_mouse: Some(remove),
            }),
        }
    }
    fn log(&self) -> MutexGuard<'_, Log> {
        lock(&self.log)
    }
    fn ctx(&self) -> Ctx {
        self.table.host.ctx
    }
    fn start(&self) -> Status {
        let mut info = PluginInfo::default();
        let rc = unsafe { init(&self.table.host, &mut info, self.root.path.clone()) };
        if rc == OK {
            assert_eq!(
                (info.size, info.abi_major, info.abi_minor, text(info.name)),
                (56, 1, 11, "VIUI".into())
            )
        }
        rc
    }
    fn stop(&self) {
        unsafe { vise_plugin_shutdown(&self.table.host) }
    }
    fn session<T>(&self, f: impl FnOnce(&lifecycle::Session) -> T) -> T {
        let user = self.log().script.unwrap().1;
        with_session(user as Ctx, f).expect("missing or panicked session")
    }
    fn tick(&self) {
        let events = std::mem::take(&mut self.log().deferred);
        for (topic, payload) in events {
            self.send(&topic, &payload)
        }
        let (cb, user) = self.log().script.unwrap();
        unsafe { cb(user as Ctx) }
    }
    fn render(&self) {
        let (cb, user) = self.log().hud.unwrap();
        let api = draw_table(self.ctx());
        unsafe { cb(user as Ctx, &api) }
    }
    fn key(&self, vk: u8, down: bool, mods: u32) {
        let (cb, user) = self.log().key.unwrap();
        unsafe { cb(user as Ctx, vk.into(), down.into(), mods) }
    }
    fn send(&self, name: &str, p: &str) {
        deliver(self.ctx(), name, View::from_str_ref(p))
    }
    fn command(&self, name: &str, args: &[&str]) -> Result<String, String> {
        self.session(|s| lock(&s.host.services).commands[name](args))
    }
    fn status(&self, name: &str) -> Value {
        serde_json::from_str(&self.command(name, &[]).unwrap()).unwrap()
    }
    fn last(&self, name: &str) -> Value {
        let r = self.log();
        serde_json::from_str(&r.events.iter().rev().find(|e| e.0 == name).unwrap().1).unwrap()
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

#[test]
fn rejects_short_wrong_or_missing_tables() {
    let mut h = Host::new();
    let mut info = PluginInfo::default();
    unsafe {
        assert_eq!(vise_plugin_init(std::ptr::null(), &mut info), INVALID);
        assert_eq!(
            vise_plugin_init(&h.table.host, std::ptr::null_mut()),
            INVALID
        );
        assert_eq!(
            vise_plugin_init((&4u32 as *const u32).cast(), &mut info),
            MISMATCH
        );
    }
    for (size, major, minor) in [(239, 1, 11), (240, 2, 11), (240, 1, 10)] {
        let a = &mut h.table.host;
        (a.size, a.abi_major, a.abi_minor) = (size, major, minor);
        assert_eq!(h.start(), MISMATCH);
    }
    h.table.host.abi_minor = 11;
    for name in [
        "script_tick",
        "natives",
        "target_image",
        "hooks",
        "fibers",
        "events",
        "keyboard",
        "overlay_draw",
    ] {
        h.log().missing = name.into();
        assert_eq!(h.start(), UNSUPPORTED);
    }
    h.log().missing.clear();
    h.table.host.script_wait = None;
    assert_eq!(h.start(), UNSUPPORTED);
    assert!(h.log().handles.is_empty());
}
#[test]
fn image_gate_and_checked_arithmetic() {
    let h = Host::new();
    let t = h.log().image();
    let image = unsafe { title::validate(&t) }.unwrap();
    assert_eq!(image.address(31, 1), Some(t.base_address as usize + 31));
    assert!(image.address(usize::MAX, 2).is_none());
    for bad in [
        TargetImage { size: 39, ..t },
        TargetImage {
            build: View::from_str_ref("1.0.2.2"),
            ..t
        },
        TargetImage {
            base_address: 0,
            ..t
        },
        TargetImage { image_size: 0, ..t },
        TargetImage {
            base_address: u64::MAX - 5,
            ..t
        },
        TargetImage {
            image_size: u64::MAX,
            ..t
        },
    ] {
        assert!(unsafe { title::validate(&bad) }.is_none());
    }
    unsafe { vise_plugin_start_early(&t) }
    h.log().bad_image = true;
    assert_eq!(h.start(), MISMATCH);
    assert!(h.log().registrations.is_empty());
}
#[test]
fn rolls_back_partial_registration_and_failed_bus() {
    let h = Host::new();
    for fail in ["hud", "script", TOPIC_STATE_QUERY, "emit"] {
        h.log().fail = fail.into();
        assert_eq!(h.start(), UNAVAILABLE);
        assert!(h.log().handles.is_empty());
    }
    h.log().fail.clear();
    assert_eq!(h.start(), OK);
}
#[test]
fn early_fiber_hud_shutdown_reinit_and_stale_callbacks() {
    let h = Host::new();
    let image = h.log().image();
    unsafe { vise_plugin_start_early(&image) }
    assert_eq!(h.start(), OK);
    assert_eq!(h.start(), DUPLICATE);
    let (old, user) = h.log().key.unwrap();
    let (tick, token) = h.log().script.unwrap();
    assert_eq!(token, user);
    h.log().repeat = 1;
    h.tick();
    h.render();
    assert_eq!(h.log().waits, 2);
    assert_eq!(h.session(|s| s.frame.load(Ordering::Relaxed)), 2);
    assert_eq!(h.status("luau_status")["pack_id"], "editorial");
    h.stop();
    assert!(h.log().handles.is_empty());
    assert_eq!(h.start(), OK);
    unsafe {
        old(user as Ctx, 119, 1, 1);
        tick(token as Ctx)
    }
    assert_ne!(h.log().script.unwrap().1, user);
    assert!(!h.session(|s| s.host.input.is_key_down(VK_F8)));
    assert_eq!(h.session(|s| s.frame.load(Ordering::Relaxed)), 0);
    h.stop();
    assert!(h.log().handles.is_empty());
}

#[test]
fn checked_prologue_and_generation_safe_removal() {
    let h = Host::new();
    assert_eq!(h.start(), OK);
    let original = AtomicUsize::new(0);
    h.session(|s| {
        let b = &s.host;
        let base = b.image.base;
        let install = |addr, p: &[u8]| unsafe { b.install_checked("test", addr, p, 1, &original) };
        for (addr, p) in [
            (base - 1, &IMAGE[..1]),
            (base, &IMAGE[..33]),
            (base, &IMAGE[..0]),
            (base + 31, &IMAGE[..2]),
        ] {
            assert_eq!(install(addr, p), Err(INVALID as u32));
        }
        let mut out = [0; 2];
        assert!(b.read(base + 2, &mut out));
        assert_eq!(out, [0x90; 2]);
        assert_eq!(install(base + 2, &[0x91]), Err(NOT_FOUND as u32));
        let id = install(base + 2, &out).unwrap();
        assert_eq!(h.log().hook, Some((2, out.to_vec())));
        assert_eq!(original.load(Ordering::Acquire), 0x1234);
        assert_eq!(install(base + 2, &out), Err(DUPLICATE as u32));
        assert_eq!(b.remove(id ^ (1 << 32)), NOT_FOUND as u32);
        h.log().busy = true;
        assert_eq!(b.remove(id), UNAVAILABLE as u32);
        h.log().busy = false;
        assert_eq!(b.remove(id), 0);
    });
}
#[test]
fn native_cells_and_script_scope() {
    let h = Host::new();
    assert_eq!(h.start(), OK);
    h.session(|s| {
        let b = &s.host;
        let call = |args: &[u64], out: &mut [u64]| unsafe { b.invoke(5, args, out) };
        assert!(!call(&[], &mut []));
        assert!(!b.exists(5));
        title::scoped(b.token, || {
            assert!(!call(&[0; 33], &mut []));
            assert!(!call(&[], &mut [0; 5]));
            let mut out = [0; 4];
            let mut args = [0; 32];
            args[..2].copy_from_slice(&[u64::MAX, 12]);
            assert!(call(&args, &mut out));
            assert_eq!(out, [42, 43, 44, 45]);
            assert_eq!(h.log().calls, [(5, args.to_vec())]);
            assert!(!h.session(|nested| nested.host.on_script_thread()));
            h.log().returns = 1;
            assert!(!call(&[], &mut out));
            h.log().returns = 5;
            assert!(!call(&[], &mut out));
            h.log().fail = "native".into();
            assert!(!call(&[], &mut []));
        });
        assert!(!b.on_script_thread());
    })
}

#[test]
fn ready_reentry_state_reply_focus_and_hotkey_edges() {
    let h = Host::new();
    h.log().reenter = true;
    assert_eq!(h.start(), OK);
    let inbound = [
        TOPIC_REGISTER_PLUGIN,
        TOPIC_REGISTER_PACK_DIR,
        TOPIC_REGISTER_PANEL,
        TOPIC_STATE_QUERY,
        TOPIC_UNREGISTER_PANEL,
    ];
    assert_eq!(h.log().registrations[3..8], inbound);
    assert_eq!(h.log().registrations[8], TOPIC_READY);
    h.tick();
    let reply: StateReplyEvent = serde_json::from_value(h.last(TOPIC_STATE_REPLY)).unwrap();
    assert_eq!(reply.request_id, "r1");
    assert_eq!(h.last(TOPIC_FOCUS_CHANGED)["cursor_captured"], false);
    h.key(VK_F8, true, 1);
    h.key(VK_F8, true, 9);
    h.key(VK_F8, false, 1);
    h.tick();
    assert_eq!(h.status("status")["editor_open"], true);
    assert_eq!(h.last(TOPIC_FOCUS_CHANGED)["cursor_captured"], true);
    assert!(h.session(|s| s.host.input.focus_held()));
    h.key(VK_ESCAPE, true, 0);
    assert!(!h.session(|s| s.host.input.focus_held()));
    h.tick();
    assert_eq!(h.last(TOPIC_FOCUS_CHANGED)["cursor_captured"], false);
    assert!(h.log().events.iter().all(|e| e.2 == 2));
    h.key(VK_F8, true, 1);
    h.tick();
    h.log().menu = true;
    h.render();
    assert!(!h.session(|s| s.host.input.window_focused()));
}
#[test]
fn bus_limits_utf8_json_flags_and_all_topics() {
    let h = Host::new();
    assert_eq!(h.start(), OK);
    let max = format!("\"{}\"", "é".repeat(16383));
    let name = "é".repeat(64);
    h.session(|s| {
        let bus = &s.host;
        assert!(bus.emit(&name, &max, 3));
        assert_eq!(h.log().events.last().unwrap().2, 3);
        for bad in ["", "*", "a\0b", &format!("{name}x")] {
            assert!(!bus.emit(bad, "{}", 0));
        }
        for bad in ["", "nul\0", "{", &format!("{max} ")] {
            assert!(!bus.emit(&name, bad, 0));
        }
        assert!(!bus.emit(&name, "{}", 4));
        for n in [
            TOPIC_READY,
            TOPIC_REGISTER_PLUGIN,
            TOPIC_REGISTER_PACK_DIR,
            TOPIC_REGISTER_PANEL,
            TOPIC_UNREGISTER_PANEL,
            TOPIC_PANEL_ACTION,
            TOPIC_THEME_CHANGED,
            TOPIC_STATE_QUERY,
            TOPIC_STATE_REPLY,
            TOPIC_STATE_CHANGED,
            TOPIC_FOCUS_CHANGED,
        ] {
            assert!(bus.emit(n, "{}", 2));
        }
        static SEEN: AtomicUsize = AtomicUsize::new(0);
        let id = bus
            .subscribe(
                &name,
                |_, _, p| {
                    SEEN.fetch_add(p.len(), Ordering::Relaxed);
                },
                0,
            )
            .unwrap();
        assert!(bus.emit(&name, &max, 0));
        assert!(bus.emit(&name, &max, 2));
        h.send(&name, "{");
        h.send(&name, &format!("{max} "));
        deliver(
            h.ctx(),
            &name,
            View {
                data: [255u8].as_ptr().cast(),
                len: 1,
            },
        );
        assert_eq!(SEEN.load(Ordering::Relaxed), 32768);
        assert!(bus.emit(&name, "{}", 1));
        assert_eq!(SEEN.load(Ordering::Relaxed), 32768);
        h.tick();
        assert_eq!(SEEN.load(Ordering::Relaxed), 32770);
        assert!(bus.unsubscribe(id));
        assert!(!bus.unsubscribe(id));
    })
}
#[test]
fn pointer_scaling_click_drag_wheel_and_release() {
    let input = InputState::default();
    lock(&input.0).viewport = (1280., 720.);
    let msg = |kind, w, x| win32::message(&mut lock(&input.0), kind, w, (x, 32), (640, 360), false);
    assert!(!msg(0x201, 1, 16));
    assert_eq!(input.pointer_pos(), Some((32., 64.)));
    msg(0x202, 0, 16);
    input.block_title(BLOCK_MOUSE);
    assert!(!msg(0x100, 65, 0));
    assert!(!msg(0x101, 65, 0));
    assert!(msg(0x201, 1, 20));
    assert!(msg(0x200, 1, 21));
    assert_eq!(input.mouse_buttons(), MOUSE_LEFT);
    for _ in 0..2 {
        assert!(msg(0x20a, ((-60i16) as u16 as usize) << 16 | 1, 21));
    }
    assert!(msg(0x202, 0, 21));
    let events = lock(&input.0).begin_frame(false);
    lock(&input.0).finish_frame();
    assert!(events.contains(&Edge::Mouse(1, 2, 0, 0)));
    assert!(events.contains(&Edge::Mouse(1, 0, 0, -1)));
    assert!(input.focus(true));
    input.set_cursor_visible(true);
    input.block_title(BLOCK_KEYBOARD | BLOCK_MOUSE);
    assert!(lock(&input.0).visible());
    assert!(msg(0x100, 65, 0));
    assert!(!msg(0x100, 27, 0));
    assert!(!input.focus_held());
    assert!(!lock(&input.0).visible());
    for kind in [0x215, 8, 0x82] {
        msg(7, 0, 0);
        input.focus(true);
        msg(0x204, 2, 10);
        assert_eq!(input.mouse_buttons(), MOUSE_RIGHT);
        msg(kind, 0, 0);
        assert!(!input.focus_held());
        assert_eq!(input.mouse_buttons(), 0);
    }
    msg(7, 0, 0);
    input.focus(true);
    lock(&input.0).expire(Instant::now() + Duration::from_secs(3));
    assert!(!input.focus_held());
}
#[test]
fn modifiers_utf16_repeat_and_single_keyboard_source() {
    let input = InputState::default();
    input.set_want_text(true);
    let mut s = lock(&input.0);
    for unit in "A🌊".encode_utf16() {
        assert!(win32::message(
            &mut s,
            0x102,
            unit.into(),
            (0, 0),
            (1, 1),
            false
        ))
    }
    win32::message(&mut s, 0x100, 65, (0, 0), (1, 1), false);
    s.key(65, true, 1);
    s.key(65, true, 10);
    s.key(65, false, 4);
    s.key(500, true, 0);
    assert_eq!(
        s.queue,
        [
            Edge::Key(65, true, 0, MOD_SHIFT),
            Edge::Key(65, true, 1, MOD_CTRL),
            Edge::Key(65, false, 0, MOD_ALT)
        ]
    );
    drop(s);
    let mut out = String::new();
    input.drain_typed(&mut out);
    assert_eq!(out, "A🌊");
}
#[test]
fn mouse_extension_requires_minor_size_and_capability() {
    let mut h = Host::new();
    for (minor, size, missing, enabled) in [
        (11, 256, "", false),
        (12, 240, "", false),
        (12, 256, MOUSE_CAP, false),
        (12, 256, "", true),
    ] {
        h.table.host.abi_minor = minor;
        h.table.host.size = size;
        h.log().missing = missing.into();
        assert_eq!(h.start(), OK);
        let m = h.log().mouse;
        assert_eq!(m.is_some(), enabled);
        if let Some((cb, user)) = m {
            unsafe { cb(user as Ctx, 1., 2., 1, 120) }
            assert_eq!(h.session(|s| s.host.input.pointer_pos()), Some((1., 2.)));
        }
        h.stop();
        assert!(h.log().handles.is_empty());
    }
}

fn copy(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for row in fs::read_dir(src).unwrap() {
        let row = row.unwrap();
        let dest = dst.join(row.file_name());
        if row.path().is_dir() {
            copy(&row.path(), &dest)
        } else {
            fs::copy(row.path(), dest).unwrap();
        }
    }
}
fn addon(name: &str, id: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../addons/viui-pack-{name}/packs/{id}"))
}
#[test]
fn portable_unmodified_addons_load_on_real_hud_and_event_bus() {
    let h = Host::new();
    let cases = [
        ("ink-blade", "ink-blade", "has_pause_hook"),
        ("survival-cross", "survival-cross", "has_wheel_hook"),
        ("template", "my-pack", "has_hud_hook"),
    ];
    let root = h.root.path.join("packs");
    for (name, id, _) in cases {
        copy(&addon(name, id), &root.join(id))
    }
    assert_eq!(h.start(), OK);
    for (name, id, hook) in cases {
        h.command("pack", &[id]).unwrap();
        h.send(TOPIC_STATE_QUERY, QUERY);
        h.tick();
        h.render();
        let st = h.status("luau_status");
        assert_eq!(st["pack_id"], id, "{st}");
        assert_eq!(st["loaded"], true, "{st}");
        assert_eq!(st[hook], true, "{st}");
        assert!(st["last_error"].is_null(), "{st}");
        assert_eq!(h.last(TOPIC_STATE_REPLY)["state"]["theme"]["pack_id"], id);
        assert_eq!(
            fs::read(addon(name, id).join("ui.luau")).unwrap(),
            fs::read(root.join(id).join("ui.luau")).unwrap()
        );
    }
    let preferred = addon("template", "my-pack");
    let payload = json!({"plugin_id":"template","dir":preferred.parent().unwrap()}).to_string();
    h.send(TOPIC_REGISTER_PACK_DIR, &payload);
    h.send(TOPIC_REGISTER_PACK_DIR, &payload);
    let status = h.status("status");
    assert_eq!(
        status["active_pack_dir"],
        json!(preferred.canonicalize().unwrap())
    );
    assert_eq!(
        status["pack_ids"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| *v == "my-pack")
            .count(),
        1
    );
}
#[test]
fn drop_in_rescan_repair_removal_preserves_dirty_layout() {
    let h = Host::new();
    assert_eq!(h.start(), OK);
    let folder = h.root.path.join("packs/late");
    let poll = || {
        std::thread::sleep(Duration::from_millis(470));
        h.tick()
    };
    h.send(TOPIC_STATE_QUERY, QUERY);
    h.tick();
    let id = h.last(TOPIC_STATE_REPLY)["state"]["layout"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    h.command("layout", &[&id, "0.123", "0.234"]).unwrap();
    copy(&addon("template", "my-pack"), &folder);
    let manifest = folder.join("pack.toml");
    let valid = fs::read(&manifest).unwrap();
    fs::write(&manifest, "invalid [").unwrap();
    poll();
    assert!(h.command("pack", &["my-pack"]).is_err());
    fs::write(&manifest, valid).unwrap();
    poll();
    assert!(
        h.status("status")["pack_ids"]
            .as_array()
            .unwrap()
            .contains(&json!("my-pack"))
    );
    fs::rename(folder, h.root.path.join("retired")).unwrap();
    poll();
    assert!(h.command("pack", &["my-pack"]).is_err());
    h.send(TOPIC_STATE_QUERY, QUERY);
    h.tick();
    let offset = h.last(TOPIC_STATE_REPLY)["state"]["layout"][0]["offset_x"]
        .as_f64()
        .unwrap();
    assert!((offset - 0.123).abs() < 0.0001);
}

unsafe extern "C" fn create(ctx: Ctx, w: u32, h: u32) -> u32 {
    let mut r = record(ctx);
    if r.fail == "create" {
        return 0;
    }
    r.next_id += 1;
    let id = r.next_id;
    r.created.push((id, w, h));
    id
}
unsafe extern "C" fn upload(ctx: Ctx, id: u32, p: *const u8, len: usize, stride: u32) -> i32 {
    let mut r = record(ctx);
    if r.fail == "upload"
        || !r
            .created
            .iter()
            .any(|&(n, w, h)| n == id && stride == w * 4 && len == (stride * h) as usize)
    {
        return 0;
    }
    r.uploads
        .insert(id, unsafe { std::slice::from_raw_parts(p, len) }.to_vec());
    1
}
unsafe extern "C" fn blit(
    ctx: Ctx,
    id: u32,
    x: f32,
    y: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
) -> i32 {
    let mut r = record(ctx);
    if r.fail == "blit" {
        return 0;
    }
    r.blits.push((id, x, y));
    r.primitives.push("canvas");
    1
}
unsafe extern "C" fn destroy(ctx: Ctx, id: u32) {
    let mut r = record(ctx);
    r.destroyed.push(id);
    r.uploads.remove(&id);
}
unsafe extern "C" fn gradient(
    ctx: Ctx,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    d: i32,
) {
    record(ctx).gradients.push(d);
}
unsafe extern "C" fn mesh(
    ctx: Ctx,
    _: u32,
    _: *const MeshVertex,
    _: usize,
    _: *const u32,
    _: usize,
) -> i32 {
    let mut r = record(ctx);
    r.meshes += 1;
    i32::from(r.fail != "mesh")
}
unsafe extern "C" fn rect(
    ctx: Ctx,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
) {
    record(ctx).primitives.push("rect")
}
unsafe extern "C" fn outline(
    ctx: Ctx,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
) {
    record(ctx).primitives.push("outline")
}
unsafe extern "C" fn line(
    ctx: Ctx,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
) {
    record(ctx).primitives.push("line")
}
unsafe extern "C" fn label(
    ctx: Ctx,
    _: f32,
    _: f32,
    _: View,
    px: f32,
    _: i32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: i32,
) {
    if px > 0. {
        record(ctx).primitives.push("label")
    }
}
unsafe extern "C" fn measure(_: Ctx, _: View, px: f32, _: i32, w: *mut f32, h: *mut f32) {
    unsafe {
        *w = px * 2.;
        *h = px;
    }
}
unsafe extern "C" fn push(ctx: Ctx, _: f32, _: f32, _: f32, _: f32) {
    record(ctx).primitives.push("push")
}
unsafe extern "C" fn pop(ctx: Ctx) {
    record(ctx).primitives.push("pop")
}
unsafe extern "C" fn backdrop(
    ctx: Ctx,
    _: u32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
) -> i32 {
    record(ctx).primitives.push("backdrop");
    1
}
fn draw_table(ctx: Ctx) -> DrawApi {
    DrawApi {
        size: 144,
        ctx,
        viewport_width: 1280.,
        viewport_height: 720.,
        draw_rect: Some(rect),
        draw_rect_outline: Some(outline),
        draw_line: Some(line),
        draw_text_px: Some(label),
        measure_text_px: Some(measure),
        draw_rect_gradient: Some(gradient),
        push_clip_rect: Some(push),
        pop_clip_rect: Some(pop),
        create_canvas: Some(create),
        update_canvas: Some(upload),
        draw_canvas: Some(blit),
        destroy_canvas: Some(destroy),
        draw_game_backdrop: Some(backdrop),
        ..Default::default()
    }
}
fn table(log: &Mutex<Log>) -> DrawApi {
    draw_table(std::ptr::from_ref(log).cast_mut().cast())
}
fn frame<'a>(api: &DrawApi, c: &'a mut Cache) -> Frame<'a> {
    unsafe { Frame::new(api, false, c) }.unwrap()
}
fn triangle(f: &Frame<'_>) {
    f.triangle(1., 1., 3., 1., 1., 3., [1.; 4])
}

#[test]
fn canvas_reconstruction_and_pack_switch_destroy() {
    let log = Mutex::<Log>::default();
    let mut c = Cache::default();
    let api = table(&log);
    let f = frame(&api, &mut c);
    let id = f.canvas_create(2, 2).unwrap();
    assert!(f.canvas_update(id, &[1; 16], 8));
    assert!(!f.canvas_update_rect(id, 1, 1, 2, 1, &[3; 8], 8));
    assert!(!f.canvas_update_rect(id, 0, 0, 2, 1, &[3; 8], 7));
    assert!(!f.canvas_update_rect(id, 1, 0, 1, 2, &[3; 8], 8));
    assert!(f.canvas_update_rect(id, 1, 0, 1, 2, &[2, 2, 2, 2, 0, 0, 0, 0, 3, 3, 3, 3], 8));
    assert_eq!(
        lock(&log).uploads[&id],
        [1, 1, 1, 1, 2, 2, 2, 2, 1, 1, 1, 1, 3, 3, 3, 3]
    );
    f.draw_mesh(
        id,
        &[
            vertex(0., 0., [1.; 4]),
            vertex(2., 0., [1.; 4]),
            vertex(0., 2., [1.; 4]),
        ],
        &[0, 1, 2],
    );
    assert_eq!(&lock(&log).uploads[&2][..4], &[1; 4]);
    f.canvas_destroy(id);
    f.canvas_destroy(id);
    assert!(!f.canvas_update(id, &[0; 16], 8));
    assert_eq!(lock(&log).destroyed, [id]);
}
#[test]
fn same_frame_staging_order_clip_reuse_and_retirement() {
    let log = Mutex::<Log>::default();
    let mut c = Cache::default();
    let api = table(&log);
    for _ in 0..2 {
        let f = frame(&api, &mut c);
        f.push_clip(1., 1., 1., 1.);
        triangle(&f);
        f.pop_clip();
        f.rect(0., 0., 1., 1., [1.; 4], 0.);
        triangle(&f);
    }
    frame(&api, &mut c).retire_scratch();
    let r = lock(&log);
    assert_eq!(r.created, [(1, 1, 1), (2, 2, 2)]);
    assert_eq!(
        r.blits,
        [(1, 1., 1.), (2, 1., 1.), (1, 1., 1.), (2, 1., 1.)]
    );
    assert_eq!(
        &r.primitives[..5],
        ["push", "canvas", "pop", "rect", "canvas"]
    );
    assert_eq!(r.destroyed, [1, 2]);
}
#[test]
fn canvas_failures_do_not_submit_or_leak() {
    let log = Mutex::<Log>::default();
    let api = table(&log);
    let mut c = Cache::default();
    for fail in ["create", "upload", "blit"] {
        lock(&log).fail = fail.into();
        triangle(&frame(&api, &mut c));
    }
    assert!(lock(&log).blits.is_empty());
    assert_eq!(lock(&log).destroyed, [1, 2]);
    lock(&log).fail.clear();
    triangle(&frame(&api, &mut c));
    assert_eq!(lock(&log).blits.len(), 1);
}
#[test]
fn drawing_slots_gradient_and_truncated_draw_table() {
    let log = Mutex::<Log>::default();
    let mut api = table(&log);
    let mut c = Cache::default();
    let a = [1.; 4];
    let b = [0.; 4];
    {
        let f = frame(&api, &mut c);
        f.outline(0., 0., 1., 1., a, 0., 1.);
        f.line(0., 0., 1., 1., a, 1.);
        f.text(0., 0., "abc", 2., a, 0);
        assert_eq!(f.measure("abc", 2.), (72., 36.));
        assert!(f.backdrop(0, [0., 0., 1., 1.], a));
        f.rect_gradient(0., 0., 2., 2., &[a, b, b, a]);
        f.rect_gradient(0., 0., 2., 2., &[a, a, b, b]);
        f.rect_gradient(0., 0., 2., 2., &[a, b, a, b]);
        assert_eq!(lock(&log).gradients, [0, 1]);
        assert_eq!(
            lock(&log).primitives,
            ["outline", "line", "label", "backdrop", "canvas"]
        );
    }
    api.size = 143;
    assert!(!frame(&api, &mut c).backdrop(0, [0.; 4], a));
    api.size = 63;
    let f = frame(&api, &mut c);
    assert_eq!(f.measure("test", 1.), (0., 0.));
    assert!(f.canvas_create(1, 1).is_none());
}
#[test]
fn negotiated_mesh_fast_path_and_software_fallback() {
    let log = Mutex::<Log>::default();
    let mut c = Cache::default();
    let mut api = MeshApi {
        draw: table(&log),
        draw_mesh: Some(mesh),
    };
    for (size, enabled, fail) in [
        (144, true, ""),
        (152, false, ""),
        (152, true, ""),
        (152, true, "mesh"),
    ] {
        api.draw.size = size;
        lock(&log).fail = fail.into();
        let f = unsafe { Frame::new(&api.draw, enabled, &mut c) }.unwrap();
        triangle(&f)
    }
    assert_eq!(lock(&log).meshes, 2);
    assert_eq!(lock(&log).blits.len(), 3);
}

#[test]
fn shutdown_drains_leases_and_refuses_new_work() {
    let h = Host::new();
    assert_eq!(h.start(), OK);
    let user = h.log().script.unwrap().1;
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        with_session(user as Ctx, |s| {
            tx.send(()).unwrap();
            let start = Instant::now();
            while with_session(user as Ctx, |_| ()).is_some() {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::yield_now()
            }
            // Our lease must keep the original session alive through this read.
            s.host.image.size
        })
    });
    rx.recv().unwrap();
    h.stop();
    assert_eq!(worker.join().unwrap(), Some(32));
    assert!(h.log().handles.is_empty());
    assert_eq!(h.start(), OK);
}

#[test]
fn device_recovery_reuploads_png_svg_and_atlas_pixels() {
    let log = Mutex::<Log>::default();
    let api = table(&log);
    let mut c = Cache::default();
    let mut bytes = Vec::new();
    {
        let mut png = png::Encoder::new(&mut bytes, 1, 1);
        png.set_color(png::ColorType::Rgba);
        let mut writer = png.write_header().unwrap();
        writer.write_image_data(&[40, 50, 60, 70]).unwrap();
    }
    let svg=br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1" fill="red"/></svg>"#;
    let key;
    {
        let f = frame(&api, &mut c);
        assert_eq!(f.image_load_memory(7, &bytes), Some((1, 1)));
        assert_eq!(lock(&log).uploads[&1], [40, 50, 60, 70]);
        assert_eq!(f.image_load_memory(8, svg), Some((1, 1)));
        assert_eq!(lock(&log).uploads[&2], [255, 0, 0, 255]);
        key = f.canvas_create(2, 1).unwrap();
        assert!(f.canvas_update(key, &[1; 8], 8));
    }
    frame(&api, &mut c).release_device();
    assert!(lock(&log).uploads.is_empty());
    let f = frame(&api, &mut c);
    assert!(f.canvas_update_rect(key, 1, 0, 1, 1, &[3; 4], 4));
    assert_eq!(lock(&log).uploads[&4], [1, 1, 1, 1, 3, 3, 3, 3]);
    assert!(f.image_draw_memory(7, 0., 0., 1., 1., [1.; 4], false));
    assert_eq!(lock(&log).uploads[&5], [40, 50, 60, 70]);
}

#[test]
fn extension_callbacks_are_optional_and_shortened_tables_fail_closed() {
    let mut h = Host::new();
    h.table.host.abi_minor = 12;
    h.table.host.size = 256;
    h.table.unregister_mouse = None;
    assert_eq!(h.start(), OK);
    assert!(h.log().mouse.is_none());
    let mut c = Cache::default();
    assert!(unsafe { Frame::new(std::ptr::null(), true, &mut c) }.is_none());
    assert!(unsafe { Frame::new((&4u32 as *const u32).cast(), true, &mut c) }.is_none());
    let mut api = draw_table(h.ctx());
    api.viewport_width = f32::NAN;
    assert!(unsafe { Frame::new(&api, true, &mut c) }.is_none());
    h.stop();
    h.table.host.register_key = None;
    assert_eq!(h.start(), UNSUPPORTED);
}

#[test]
fn wildcard_and_exact_callbacks_are_independent() {
    static EXACT: AtomicUsize = AtomicUsize::new(0);
    static ANY: AtomicUsize = AtomicUsize::new(0);
    let h = Host::new();
    assert_eq!(h.start(), OK);
    h.session(|s| {
        let bus = &s.host;
        let exact = bus
            .subscribe(
                "test:a",
                |_, _, _| {
                    EXACT.fetch_add(1, Ordering::Relaxed);
                },
                0,
            )
            .unwrap();
        let any = bus
            .subscribe(
                "*",
                |_, topic, _| {
                    if matches!(topic, "test:a" | "test:b") {
                        ANY.fetch_add(1, Ordering::Relaxed);
                    }
                },
                0,
            )
            .unwrap();
        assert!(bus.emit("test:a", "{}", 0));
        assert_eq!(EXACT.load(Ordering::Relaxed), 1);
        assert_eq!(ANY.load(Ordering::Relaxed), 1);
        assert!(bus.emit("test:b", "{}", 0));
        assert_eq!(ANY.load(Ordering::Relaxed), 2);
        assert!(bus.unsubscribe(any));
        assert!(bus.emit("test:a", "{}", 0));
        assert_eq!(EXACT.load(Ordering::Relaxed), 2);
        assert_eq!(ANY.load(Ordering::Relaxed), 2);
        assert!(bus.unsubscribe(exact));
    });
}

#[test]
fn release_follows_first_down_across_capture_changes() {
    let input = InputState::default();
    let msg = |kind| win32::message(&mut lock(&input.0), kind, 65, (0, 0), (1, 1), false);
    assert!(!msg(0x100));
    input.block_title(BLOCK_KEYBOARD);
    assert!(!msg(0x100));
    assert!(!msg(0x101));
    assert!(msg(0x100));
    lock(&input.0).release();
    assert!(msg(0x100));
    assert!(msg(0x101));
    input.block_title(BLOCK_KEYBOARD);
    assert!(!msg(0x104));
    assert!(!msg(0x101));
    assert!(msg(0x100));
    assert!(msg(0x105));
    assert!(!msg(0x105));
}

#[test]
fn modal_focus_restores_cached_cursor_request() {
    let input = InputState::default();
    input.set_cursor_visible(true);
    assert!(input.focus(true));
    for kind in [0x215, 0x1f, 0x113] {
        if kind == 0x113 {
            lock(&input.0).expire(Instant::now() + Duration::from_secs(3));
        } else {
            win32::message(&mut lock(&input.0), kind, 0, (0, 0), (1, 1), false);
        }
        assert!(!lock(&input.0).visible());
        assert!(input.focus(true));
        assert!(lock(&input.0).visible());
    }
}

#[test]
fn keyboard_policy_changes_only_at_frame_commit() {
    let input = InputState::default();
    let check = |vk| {
        let mut s = lock(&input.0);
        let eat = s.route_key(vk, true, false);
        assert_eq!(eat, s.route_key(vk, false, false));
        eat
    };
    input.block_title(BLOCK_KEYBOARD);
    lock(&input.0).begin_frame(false);
    assert!(check(65));
    input.focus(false);
    input.block_key(66);
    assert!(check(65));
    lock(&input.0).finish_frame();
    assert!(!check(65));
    lock(&input.0).begin_frame(false);
    assert!(check(66));
    lock(&input.0).finish_frame();
    assert!(!check(66));
}

#[test]
fn vise_is_an_explicit_workspace_target() {
    let output = std::process::Command::new(env!("CARGO"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args([
            "metadata",
            "--offline",
            "--locked",
            "--no-deps",
            "--format-version=1",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let meta: Value = serde_json::from_slice(&output.stdout).unwrap();
    let host = meta["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == env!("CARGO_PKG_NAME"))
        .unwrap();
    assert!(
        meta["workspace_members"]
            .as_array()
            .unwrap()
            .contains(&host["id"])
    );
    assert!(
        !meta["workspace_default_members"]
            .as_array()
            .unwrap()
            .contains(&host["id"])
    );
}

//! WndProc never takes the core runtime lock. While subclassed it supplies
//! keyboard edges itself because a consumed key may never reach register_key.
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
use crate::input::State;

#[cfg(any(test, all(windows, target_arch = "x86_64")))]
pub(crate) fn message(
    s: &mut State,
    msg: u32,
    w: usize,
    xy: (i32, i32),
    client: (i32, i32),
    mouse_extension: bool,
) -> bool {
    s.expire(std::time::Instant::now());
    match msg {
        0x07 => s.focus_changed(true),
        0x08 | 0x82 => s.focus_changed(false),
        0x215 | 0x1f => {
            // capture changed or cancel mode
            s.release();
            if let Some((x, y)) = s.pos {
                s.pointer(x, y, 0, 0)
            }
            s.buttons = 0;
        }
        0x100 | 0x101 | 0x104 | 0x105 => {
            if w == 27 {
                s.release();
                return false;
            }
            return u8::try_from(w)
                .is_ok_and(|k| s.route_key(k, matches!(msg, 0x100 | 0x104), msg == 0x104));
        }
        0x102 => return s.character(w as u16),
        0x200 | 0x201 | 0x202 | 0x204 | 0x205 | 0x20a => {
            if !mouse_extension
                && client.0 > 0
                && client.1 > 0
                && s.viewport.0 > 0.
                && s.viewport.1 > 0.
            {
                let wheel = if msg == 0x20a {
                    (w >> 16) as i16 as i32
                } else {
                    0
                };
                s.pointer(
                    xy.0 as f32 * s.viewport.0 / client.0 as f32,
                    xy.1 as f32 * s.viewport.1 / client.1 as f32,
                    w as u32 & 3,
                    wheel,
                );
            }
            return s.owns_mouse();
        }
        _ => {}
    }
    false
}

// Session::stop drains HUD calls before detach, but a timed-out handshake
// can leave the window thread inside the hook after the HUD call returns.
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
mod hooks {
    use crate::lock;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    pub const TIMEOUT_MS: u32 = 250;

    #[derive(Default)]
    pub struct Gate {
        state: Mutex<State>,
        idle: Condvar,
    }
    #[derive(Default)]
    struct State {
        pending: Option<(usize, usize)>,
        window: usize,
        active: usize,
        unhook_failed: bool,
    }

    pub struct Callback<'a>(&'a Gate);
    impl Drop for Callback<'_> {
        fn drop(&mut self) {
            let mut s = lock(&self.0.state);
            s.active -= 1;
            if s.active == 0 {
                self.0.idle.notify_all();
            }
        }
    }

    impl Gate {
        pub fn enter(&self) -> Callback<'_> {
            lock(&self.state).active += 1;
            Callback(self)
        }
        pub fn begin(&self, h: usize, token: usize) -> bool {
            let mut s = lock(&self.state);
            if s.window != 0 || s.pending.is_some() || s.active != 0 || s.unhook_failed {
                return false;
            }
            s.pending = Some((h, token));
            true
        }
        pub fn cancel(&self, unhooked: bool) {
            let mut s = lock(&self.state);
            s.pending = None;
            s.unhook_failed |= !unhooked;
        }
        pub fn pending(&self, h: usize) -> Option<usize> {
            lock(&self.state).pending.filter(|p| p.0 == h).map(|p| p.1)
        }
        pub fn publish(&self, h: usize, token: usize) -> bool {
            let mut s = lock(&self.state);
            if s.pending != Some((h, token)) {
                return false;
            }
            s.pending = None;
            s.window = h;
            true
        }
        pub fn attached(&self, h: usize, installed: bool) {
            let mut s = lock(&self.state);
            if installed {
                s.window = h;
            } else if s.window == h {
                s.window = 0;
            }
        }
        pub fn window(&self) -> usize {
            lock(&self.state).window
        }
        pub fn detach(&self, send: impl FnOnce(usize, u32) -> bool) -> bool {
            self.cancel(true);
            let (s, _) = self
                .idle
                .wait_timeout_while(
                    lock(&self.state),
                    Duration::from_millis(TIMEOUT_MS.into()),
                    |s| s.active != 0,
                )
                .unwrap_or_else(|e| e.into_inner());
            if s.active != 0 {
                return false;
            }
            let h = s.window;
            drop(s);
            if h != 0 && !send(h, TIMEOUT_MS) {
                return false;
            }
            let s = lock(&self.state);
            s.window == 0 && s.active == 0 && !s.unhook_failed
        }
    }

    #[test]
    fn shutdown_cancels_and_drains_an_inflight_install() {
        let gate = Gate::default();
        assert!(gate.begin(42, 7));
        let active = gate.enter();
        let token = gate.pending(42).unwrap();
        std::thread::scope(|scope| {
            let stop = scope.spawn(|| gate.detach(|_, _| panic!("cancelled install")));
            while gate.pending(42).is_some() {
                std::thread::yield_now();
            }
            assert!(!gate.publish(42, token));
            assert!(!stop.is_finished());
            drop(active);
            assert!(stop.join().unwrap());
        });
        assert_eq!(gate.window(), 0);
    }

    #[test]
    fn detach_requires_bounded_delivery_and_confirmed_removal() {
        let gate = Gate::default();
        assert!(gate.begin(42, 7));
        assert!(gate.publish(42, 7));
        assert!(!gate.detach(|h, ms| {
            assert_eq!((h, ms), (42, 250));
            false
        }));
        assert!(!gate.detach(|_, _| true));
        assert_eq!(gate.window(), 42);
        assert!(gate.detach(|h, _| {
            gate.attached(h, false);
            true
        }));
        gate.cancel(false);
        assert!(!gate.detach(|_, _| unreachable!()));
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub(crate) use native::*;
#[cfg(all(windows, target_arch = "x86_64"))]
mod native {
    use super::{
        hooks::{Gate, TIMEOUT_MS},
        message,
    };
    use crate::{abi::Ctx, lifecycle::with_session, lock};
    use std::{
        cell::Cell,
        path::PathBuf,
        sync::{LazyLock, Mutex},
    };
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    struct Call {
        l: isize,
        w: usize,
        msg: u32,
        hwnd: usize,
    }
    type Proc = unsafe extern "system" fn(usize, u32, usize, isize, usize, usize) -> isize;
    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(hwnd: usize, f: Proc, id: usize, user: usize) -> i32;
        fn RemoveWindowSubclass(hwnd: usize, f: Proc, id: usize) -> i32;
        fn DefSubclassProc(hwnd: usize, msg: u32, w: usize, l: isize) -> isize;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FreeLibrary(module: usize) -> i32;
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentProcess() -> Ctx;
        fn GetModuleHandleExW(flags: u32, addr: *const u16, out: *mut usize) -> i32;
        fn GetModuleFileNameW(module: usize, buf: *mut u16, n: u32) -> u32;
        fn ReadProcessMemory(
            process: Ctx,
            addr: usize,
            out: *mut u8,
            len: usize,
            n: *mut usize,
        ) -> i32;
        fn WriteProcessMemory(
            process: Ctx,
            addr: usize,
            data: *const u8,
            len: usize,
            n: *mut usize,
        ) -> i32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetKeyState(key: i32) -> i16;
        fn GetWindow(hwnd: usize, cmd: u32) -> usize;
        fn IsWindowVisible(hwnd: usize) -> i32;
        fn GetForegroundWindow() -> usize;
        fn GetWindowThreadProcessId(hwnd: usize, pid: *mut u32) -> u32;
        fn GetClientRect(hwnd: usize, r: *mut Rect) -> i32;
        fn ScreenToClient(hwnd: usize, p: *mut Point) -> i32;
        fn SetWindowsHookExW(
            kind: i32,
            cb: unsafe extern "system" fn(i32, usize, isize) -> isize,
            module: usize,
            tid: u32,
        ) -> usize;
        fn CallNextHookEx(h: usize, code: i32, w: usize, l: isize) -> isize;
        fn UnhookWindowsHookEx(h: usize) -> i32;
        fn SendMessageTimeoutW(
            hwnd: usize,
            msg: u32,
            w: usize,
            l: isize,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> isize;
        fn SetCapture(hwnd: usize) -> usize;
        fn GetCapture() -> usize;
        fn ReleaseCapture() -> i32;
        fn ShowCursor(show: i32) -> i32;
        fn SetTimer(hwnd: usize, id: usize, ms: u32, cb: usize) -> usize;
        fn KillTimer(hwnd: usize, id: usize) -> i32;
    }
    pub fn read(addr: usize, out: &mut [u8]) -> bool {
        let mut n = 0;
        unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                addr,
                out.as_mut_ptr(),
                out.len(),
                &mut n,
            ) != 0
                && n == out.len()
        }
    }
    pub unsafe fn write(addr: usize, data: &[u8]) -> bool {
        let mut n = 0;
        unsafe {
            WriteProcessMemory(GetCurrentProcess(), addr, data.as_ptr(), data.len(), &mut n) != 0
                && n == data.len()
        }
    }
    pub fn directory() -> Option<PathBuf> {
        let mut buf = vec![0u16; 32768];
        let mut module = 0;
        unsafe {
            if GetModuleHandleExW(6, directory as *const () as *const u16, &mut module) == 0 {
                return None;
            }
            let n = GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) as usize;
            if n == 0 || n >= buf.len() {
                return None;
            }
            Some(
                PathBuf::from(String::from_utf16(&buf[..n]).ok()?)
                    .parent()?
                    .to_owned(),
            )
        }
    }
    static GATE: LazyLock<Gate> = LazyLock::new(Gate::default);
    static MODULE: Mutex<usize> = Mutex::new(0);
    thread_local! {
        static OWNED:Cell<bool>=const{Cell::new(false)};
        static SHOWN:Cell<u32>=const{Cell::new(0)};
    }
    fn id() -> usize {
        subclass as *const () as usize
    }
    // A thread-local WH_CALLWNDPROC hook runs the installation on the window
    // owner. Only our synchronous WM_NULL handshake may install the subclass.
    unsafe extern "system" fn install(code: i32, w: usize, l: isize) -> isize {
        let _active = GATE.enter();
        unsafe {
            if code >= 0 && l != 0 {
                let c = &*(l as *const Call);
                if c.msg == 0
                    && c.w == id()
                    && c.l == 0
                    && let Some(token) = GATE.pending(c.hwnd)
                    && SetWindowSubclass(c.hwnd, subclass, id(), token) != 0
                {
                    let timer = SetTimer(c.hwnd, id(), 100, 0);
                    if timer != 0 && GATE.publish(c.hwnd, token) {
                        with_session(token as Ctx, |s| lock(&s.host.input.0).focus_changed(true));
                    } else {
                        if timer != 0 {
                            KillTimer(c.hwnd, id());
                        }
                        if RemoveWindowSubclass(c.hwnd, subclass, id()) == 0 {
                            GATE.attached(c.hwnd, true);
                        }
                    }
                }
            }
            CallNextHookEx(0, code, w, l)
        }
    }
    pub fn attached() -> bool {
        GATE.window() != 0
    }
    pub fn attach(token: usize) {
        if GATE.window() != 0 {
            return;
        }
        unsafe {
            let h = GetForegroundWindow();
            let mut pid = 0;
            let tid = GetWindowThreadProcessId(h, &mut pid);
            let mut r = Rect::default();
            if tid == 0
                || pid != GetCurrentProcessId()
                || IsWindowVisible(h) == 0
                || GetWindow(h, 4) != 0
                || GetClientRect(h, &mut r) == 0
                || r.right <= 0
                || r.bottom <= 0
                || !GATE.begin(h, token)
            {
                return;
            }
            // Own a loader reference before exposing either callback. Only
            // confirmed retirement may give it back to the host.
            {
                let mut module = lock(&MODULE);
                if *module == 0
                    && GetModuleHandleExW(4, install as *const () as *const u16, &mut *module) == 0
                {
                    GATE.cancel(true);
                    return;
                }
            }
            let hook = SetWindowsHookExW(4, install, 0, tid);
            if hook != 0 {
                SendMessageTimeoutW(h, 0, id(), 0, 2, TIMEOUT_MS, std::ptr::null_mut());
            }
            GATE.cancel(hook == 0 || UnhookWindowsHookEx(hook) != 0);
        }
    }
    pub fn detach() -> bool {
        if !GATE.detach(|h, ms| unsafe {
            SendMessageTimeoutW(h, 0, id(), 1, 2, ms, std::ptr::null_mut()) != 0
        }) {
            return false;
        }
        let mut module = lock(&MODULE);
        if *module != 0 {
            if unsafe { FreeLibrary(*module) } == 0 {
                return false;
            }
            *module = 0;
        }
        true
    }
    fn apply(h: usize, drag: bool, show: bool) {
        unsafe {
            if drag && GetCapture() == 0 {
                SetCapture(h);
                OWNED.set(GetCapture() == h);
            } else if !drag && OWNED.replace(false) && GetCapture() == h {
                ReleaseCapture();
            }
            if show && SHOWN.get() == 0 {
                for _ in 0..32 {
                    SHOWN.set(SHOWN.get() + 1);
                    if ShowCursor(1) >= 0 {
                        break;
                    }
                }
            } else if !show {
                for _ in 0..SHOWN.replace(0) {
                    ShowCursor(0);
                }
            }
        }
    }
    unsafe extern "system" fn subclass(
        h: usize,
        msg: u32,
        w: usize,
        l: isize,
        _: usize,
        user: usize,
    ) -> isize {
        let _active = GATE.enter();
        unsafe {
            if msg == 0x82 || (msg == 0 && w == id() && l == 1) {
                KillTimer(h, id());
                if RemoveWindowSubclass(h, subclass, id()) != 0 {
                    GATE.attached(h, false);
                }
                apply(h, false, false);
                with_session(user as Ctx, |s| lock(&s.host.input.0).focus_changed(false));
            } else if matches!(msg,7|8|0x1f|0x215|0x100..=0x105|0x200..=0x20a)
                || (msg == 0x113 && w == id())
            {
                // ReleaseCapture synchronously notifies us. A voluntary end of
                // drag must not revoke the modal cursor or keyboard policy.
                if msg == 0x215 && !OWNED.get() {
                    return DefSubclassProc(h, msg, w, l);
                }
                let mut p = Point {
                    x: l as i16 as i32,
                    y: (l >> 16) as i16 as i32,
                };
                let mut r = Rect::default();
                if msg != 0x20a || ScreenToClient(h, &mut p) != 0 {
                    GetClientRect(h, &mut r);
                }
                let (eat, drag, show) = with_session(user as Ctx, |s| {
                    let mut state = lock(&s.host.input.0);
                    if matches!(msg, 0x100 | 0x101 | 0x104 | 0x105) {
                        let mut mods = 0;
                        for (vk, bit) in [(0x10, 1), (0x11, 2), (0x12, 4)] {
                            if GetKeyState(vk) < 0 {
                                mods |= bit
                            }
                        }
                        if l & (1 << 30) != 0 {
                            mods |= 8
                        }
                        state.key(w as u32, matches!(msg, 0x100 | 0x104), mods);
                    }
                    let eat = message(&mut state, msg, w, (p.x, p.y), (r.right, r.bottom), s.mouse);
                    (
                        eat,
                        state.owns_mouse() && state.buttons != 0,
                        state.visible(),
                    )
                })
                .unwrap_or_default();
                if msg == 0x215 {
                    OWNED.set(false)
                }
                apply(h, drag, show);
                if eat || msg == 0x113 {
                    return 0;
                }
            }
            DefSubclassProc(h, msg, w, l)
        }
    }
}

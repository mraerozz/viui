use crate::{
    abi::*,
    backend::ViseBackend,
    draw::{Cache, Frame},
    lock, title,
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
};
use viui_core::{
    ViuiMod,
    host::{
        HostBackend, HostPaths, LogLevel,
        draw::Overlay,
        title::{HookBackend, TitleImage},
    },
};

static EARLY: Mutex<Option<TitleImage>> = Mutex::new(None);
static TRANSITION: Mutex<()> = Mutex::new(());
static NEXT: AtomicUsize = AtomicUsize::new(1);
static LIVE: Mutex<Option<Arc<Session>>> = Mutex::new(None);

pub(crate) struct Session {
    owner: usize,
    pub host: Arc<ViseBackend>,
    core: Arc<ViuiMod>,
    registrations: Mutex<Vec<(Unregister, Handle)>>,
    active: Mutex<usize>,
    idle: Condvar,
    ready: AtomicBool,
    pub frame: AtomicU32,
    pub mouse: bool,
    mesh: bool,
    canvases: Mutex<Cache>,
}

// Host user data is a generation token, never a pointer to a Rust allocation.
// Release the lookup lock before calling the core or allowing event reentry.
struct Lease(Arc<Session>);
impl Drop for Lease {
    fn drop(&mut self) {
        let mut count = lock(&self.0.active);
        *count -= 1;
        if *count == 0 {
            self.0.idle.notify_all()
        }
    }
}
pub(crate) fn with_current_session<T>(f: impl FnOnce(&Session) -> T) -> Option<T> {
    let token = lock(&LIVE).as_ref()?.host.token;
    with_session(token as Ctx, f)
}
pub(crate) fn with_session<T>(user: Ctx, f: impl FnOnce(&Session) -> T) -> Option<T> {
    let lease = {
        let live = lock(&LIVE);
        let s = live.as_ref().filter(|s| s.host.token == user as usize)?;
        *lock(&s.active) += 1;
        Lease(s.clone())
    };
    match catch_unwind(AssertUnwindSafe(|| title::scoped(0, || f(&lease.0)))) {
        Ok(value) => Some(value),
        Err(_) => {
            lease.0.ready.store(false, Ordering::Release);
            lock(&lease.0.host.input.0).focus_changed(false);
            lease.0.host.log(
                LogLevel::Error,
                "VISE callback panicked, disabling frame dispatch",
            );
            None
        }
    }
}
unsafe extern "C" fn key(user: Ctx, vk: u32, down: i32, mods: u32) {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if crate::win32::attached() {
        return;
    }
    with_session(user, |s| lock(&s.host.input.0).key(vk, down != 0, mods));
}
unsafe extern "C" fn mouse(user: Ctx, x: f32, y: f32, buttons: u32, wheel: i32) {
    with_session(user, |s| {
        if s.mouse {
            lock(&s.host.input.0).pointer(x, y, buttons, wheel)
        }
    });
}
unsafe extern "C" fn hud(user: Ctx, draw: *const DrawApi) {
    with_session(user, |s| {
        if !s.ready.load(Ordering::Acquire) {
            return;
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        crate::win32::attach(s.host.token);
        let menu = s.host.menu_open();
        let Ok(mut cache) = s.canvases.try_lock() else {
            return;
        };
        let Some(frame) = (unsafe { Frame::new(draw, s.mesh, &mut cache) }) else {
            return;
        };
        let surface = Overlay::new(&frame);
        {
            let mut input = lock(&s.host.input.0);
            input.viewport = (surface.width, surface.height);
            input.menu(menu);
        }
        if menu {
            frame.release_device();
            return;
        }
        s.core.overlay(&surface);
        if !s.ready.load(Ordering::Acquire) {
            frame.release_device()
        }
    });
}
unsafe extern "C" fn script(user: Ctx) {
    // No locks, Rust owners, TLS authorization or in-flight leases may survive
    // script_wait. The host can cancel a yielded fiber without unwinding it.
    loop {
        let Some((wait, ctx)) = with_session(user, |s| {
            if s.ready.load(Ordering::Acquire) {
                s.host.drain(&s.core);
                let frame = s.frame.fetch_add(1, Ordering::Relaxed);
                title::scoped(s.host.token, || s.core.tick(frame, 0.0, false));
                lock(&s.host.input.0).finish_frame();
            }
            (s.host.api.script_wait, s.host.api.ctx)
        }) else {
            return;
        };
        let Some(wait) = wait else { return };
        if unsafe { wait(ctx, 0.) } != OK {
            return;
        }
    }
}
fn capability(api: &HostApi, name: &str) -> bool {
    let mut yes = 0;
    api.query_capability.is_some_and(
        |f| unsafe { f(api.ctx, View::from_str_ref(name), &mut yes) } == OK && yes == 1,
    )
}
impl Session {
    fn register<F: Copy>(
        &self,
        add: Option<Register<Option<F>>>,
        remove: Option<Unregister>,
        callback: F,
    ) -> Result<(), Status> {
        let remove = remove.ok_or(UNSUPPORTED)?;
        let mut h = Handle::default();
        let rc = unsafe {
            add.ok_or(UNSUPPORTED)?(
                self.host.api.ctx,
                Some(callback),
                self.host.token as Ctx,
                &mut h,
            )
        };
        if rc != OK {
            return Err(rc);
        }
        lock(&self.registrations).push((remove, h));
        Ok(())
    }
    fn start(&self, ext: Option<MouseApi>) -> Result<(), Status> {
        let a = &self.host.api;
        self.register(a.register_key, a.unregister_key, key)?;
        if let Some(ext) = ext {
            self.register(ext.register_mouse, ext.unregister_mouse, mouse)?
        }
        self.register(a.register_hud, a.unregister_hud, hud)?;
        self.register(a.register_script, a.unregister_script, script)?;
        self.core.register().map_err(|_| INTERNAL)?;
        if !self.host.bus.ready() {
            return Err(UNAVAILABLE);
        }
        self.ready.store(true, Ordering::Release);
        Ok(())
    }
    fn stop(&self) {
        self.ready.store(false, Ordering::Release);
        lock(&LIVE).take();
        let mut count = lock(&self.active);
        while *count != 0 {
            count = self.idle.wait(count).unwrap_or_else(|e| e.into_inner());
        }
        drop(count);
        lock(&self.host.input.0).focus_changed(false);
        #[cfg(all(windows, target_arch = "x86_64"))]
        if !crate::win32::detach() {
            self.host.log(
                LogLevel::Warn,
                "Window teardown incomplete, retaining module reference",
            );
        }
        for (remove, h) in std::mem::take(&mut *lock(&self.registrations))
            .into_iter()
            .rev()
        {
            let status = unsafe { remove(self.host.api.ctx, h) };
            if !matches!(status, OK | NOT_FOUND) {
                self.host
                    .log(LogLevel::Warn, "VISE registration removal failed")
            }
        }
        self.core.shutdown();
        let pending: Vec<_> = lock(&self.host.hooks).keys().copied().collect();
        for id in pending {
            if self.host.remove(id) == UNAVAILABLE as u32 {
                self.host.log(LogLevel::Warn, "VISE hook still retiring")
            }
        }
    }
}

/// # Safety
/// The optional image and its build view must be readable for this call.
#[cfg_attr(all(windows, target_arch = "x86_64"), unsafe(no_mangle))]
pub unsafe extern "C" fn vise_plugin_start_early(image: *const TargetImage) {
    *lock(&EARLY) = unsafe { title::validate(image) };
}

/// # Safety
/// The host table, callbacks and ctx must stay valid until shutdown returns.
/// The output must be writable and large enough for ABI 1.11 plugin info.
#[cfg_attr(all(windows, target_arch = "x86_64"), unsafe(no_mangle))]
pub unsafe extern "C" fn vise_plugin_init(host: *const HostApi, info: *mut PluginInfo) -> Status {
    #[cfg(all(windows, target_arch = "x86_64"))]
    let root = crate::win32::directory();
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    let root = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from));
    let Some(root) = root else { return UNAVAILABLE };
    unsafe { init(host, info, root) }
}
pub(crate) unsafe fn init(host: *const HostApi, info: *mut PluginInfo, root: PathBuf) -> Status {
    let Ok(_guard) = TRANSITION.try_lock() else {
        return DUPLICATE;
    };
    if lock(&LIVE).is_some() {
        return DUPLICATE;
    }
    let early = lock(&EARLY).take();
    let result = catch_unwind(AssertUnwindSafe(|| {
        if host.is_null() || info.is_null() {
            return Err(INVALID);
        }
        if unsafe { host.cast::<u32>().read() } < size_of::<HostApi>() as u32 {
            return Err(MISMATCH);
        }
        if unsafe { (*host).abi_major != 1 || (*host).abi_minor < 11 } {
            return Err(MISMATCH);
        }
        let api = unsafe { host.read() };
        unsafe {
            info.write(PluginInfo {
                size: size_of::<PluginInfo>() as u32,
                abi_major: 1,
                abi_minor: 11,
                name: View::from_str_ref("VIUI"),
                version: View::from_str_ref(env!("CARGO_PKG_VERSION")),
                author: View::from_str_ref("VIUI contributors"),
            })
        }
        if ![
            "target_image",
            "hooks",
            "script_tick",
            "natives",
            "fibers",
            "events",
            "keyboard",
            "overlay_draw",
        ]
        .iter()
        .all(|n| capability(&api, n))
            || api.register_hook.is_none()
            || api.unregister_hook.is_none()
            || api.invoke_native.is_none()
            || api.script_wait.is_none()
            || api.is_menu_open.is_none()
            || api.subscribe_event.is_none()
            || api.unsubscribe_event.is_none()
            || api.emit_event.is_none()
        {
            return Err(UNSUPPORTED);
        }
        let image = title::target(&api).ok_or(MISMATCH)?;
        if early.is_some_and(|e| (e.base, e.size) != (image.base, image.size)) {
            return Err(MISMATCH);
        }
        let ext = if api.abi_minor >= 12
            && api.size as usize >= size_of::<MouseApi>()
            && capability(&api, MOUSE_CAP)
        {
            let t = unsafe { host.cast::<MouseApi>().read() };
            (t.register_mouse.is_some() && t.unregister_mouse.is_some()).then_some(t)
        } else {
            None
        };
        let mesh = api.abi_minor >= 12 && capability(&api, MESH_CAP);
        let backend = Arc::new(ViseBackend {
            api,
            image,
            token: NEXT.fetch_add(1, Ordering::Relaxed),
            paths: HostPaths {
                data_dir: root.join("data"),
                packs_dir: root.join("packs"),
                mod_dir: root,
            },
            hooks: Default::default(),
            bus: Default::default(),
            input: Default::default(),
            services: Default::default(),
        });
        let core = ViuiMod::init(backend.clone()).map_err(|_| INTERNAL)?;
        let session = Arc::new(Session {
            host: backend,
            owner: host as usize,
            core,
            mesh,
            mouse: ext.is_some(),
            registrations: Default::default(),
            active: Default::default(),
            idle: Default::default(),
            ready: Default::default(),
            frame: Default::default(),
            canvases: Default::default(),
        });
        *lock(&LIVE) = Some(session.clone());
        session.start(ext)
    }))
    .unwrap_or(Err(INTERNAL));
    if let Err(rc) = result {
        shutdown_current(host);
        return rc;
    }
    OK
}
fn shutdown_current(host: *const HostApi) {
    let session = lock(&LIVE).clone();
    if let Some(s) = session.filter(|s| s.owner == host as usize) {
        if catch_unwind(AssertUnwindSafe(|| s.stop())).is_err() {
            s.host.log(LogLevel::Error, "VISE shutdown panicked");
        }
    }
}
/// # Safety
/// Call with the original host table before the session is destroyed.
#[cfg_attr(all(windows, target_arch = "x86_64"), unsafe(no_mangle))]
pub unsafe extern "C" fn vise_plugin_shutdown(host: *const HostApi) {
    let _guard = lock(&TRANSITION);
    shutdown_current(host);
}

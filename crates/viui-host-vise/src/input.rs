use crate::{backend::ViseBackend, lock};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use viui_core::{ViuiMod, host::input::*};
const LEASE: Duration = Duration::from_secs(2);
const MAX_EVENTS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Edge {
    Key(u8, bool, u16, u8),
    Mouse(u8, i32, i32, i32),
}

struct Policy {
    mask: u32,
    blocked: [bool; 256],
}
impl Policy {
    const EMPTY: Self = Self {
        mask: 0,
        blocked: [false; 256],
    };
}

pub(crate) struct State {
    focused: bool,
    menu: bool,
    held: [bool; 256],
    #[cfg(any(test, all(windows, target_arch = "x86_64")))]
    routes: [Option<bool>; 256],
    policy: Policy,
    pending: Option<Policy>,
    pub buttons: u8,
    pub pos: Option<(f32, f32)>,
    wheel: i32,
    pub viewport: (f32, f32),
    want_text: bool,
    text: Vec<u16>,
    modal: bool,
    cursor_requested: bool,
    cursor: bool,
    lease: Option<Instant>,
    pub queue: Vec<Edge>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            focused: true,
            menu: false,
            held: [false; 256],
            #[cfg(any(test, all(windows, target_arch = "x86_64")))]
            routes: [None; 256],
            policy: Policy::EMPTY,
            pending: None,
            buttons: 0,
            pos: None,
            wheel: 0,
            viewport: (0., 0.),
            want_text: false,
            text: vec![],
            modal: false,

            cursor_requested: false,
            cursor: false,
            lease: None,
            queue: vec![],
        }
    }
}
#[derive(Default)]
pub(crate) struct InputState(pub Mutex<State>);

impl State {
    pub fn active(&self) -> bool {
        self.focused && !self.menu
    }
    fn renew(&mut self) {
        self.lease = Some(Instant::now() + LEASE)
    }
    pub fn expire(&mut self, now: Instant) {
        if self.lease.is_some_and(|t| t <= now) {
            self.release()
        }
    }
    pub fn release(&mut self) {
        self.modal = false;
        self.policy = Policy::EMPTY;
        self.pending = None;
        self.cursor = false;
        self.lease = None;
        self.text.clear();
        self.want_text = false;
    }
    pub fn focus_changed(&mut self, on: bool) {
        self.focused = on;
        if !self.active() {
            self.release();
            self.pos = None;
            self.queue.clear();
            self.buttons = 0;
            self.wheel = 0;
            for (vk, held) in self.held.iter_mut().enumerate() {
                if std::mem::take(held) {
                    self.queue.push(Edge::Key(vk as u8, false, 0, 0));
                }
            }
            self.queue.push(Edge::Mouse(0, 0, 0, 0));
        }
    }
    pub fn menu(&mut self, open: bool) {
        if self.menu != open {
            self.menu = open;
            self.focus_changed(self.focused);
        }
    }
    #[cfg(any(test, all(windows, target_arch = "x86_64")))]
    pub fn route_key(&mut self, vk: u8, down: bool, system: bool) -> bool {
        let i = vk as usize;
        if !down {
            return self.routes[i].take().unwrap_or(false);
        }
        // Keep repeats and releases on the original route, including Alt transitions.
        let consume = !system
            && vk != VK_ESCAPE
            && self.active()
            && (self.policy.mask & BLOCK_KEYBOARD != 0 || self.policy.blocked[i]);
        *self.routes[i].get_or_insert(consume)
    }
    #[cfg(any(test, all(windows, target_arch = "x86_64")))]
    pub fn owns_mouse(&self) -> bool {
        self.active() && (self.modal || self.policy.mask & BLOCK_MOUSE != 0)
    }
    #[cfg(any(test, all(windows, target_arch = "x86_64")))]
    pub fn visible(&self) -> bool {
        self.active() && self.cursor
    }
    #[cfg(any(test, all(windows, target_arch = "x86_64")))]
    pub fn character(&mut self, unit: u16) -> bool {
        if !self.active() || !self.want_text || unit == 27 {
            return false;
        }
        if self.text.len() < 1024 {
            self.text.push(unit)
        }
        true
    }
    fn enqueue(&mut self, e: Edge) {
        if self.queue.len() >= MAX_EVENTS {
            // Overflow cannot leave a sticky drag or key capture behind.
            self.focus_changed(false);
            self.focused = true;
        } else {
            self.queue.push(e)
        }
    }
    pub fn key(&mut self, vk: u32, down: bool, mods: u32) {
        let Ok(k) = u8::try_from(vk) else { return };
        // A fresh physical down supersedes a release missed while unfocused.
        // If subclassing began mid-hold, the title already saw the first down.
        #[cfg(any(test, all(windows, target_arch = "x86_64")))]
        if down {
            let route = &mut self.routes[k as usize];
            if mods & 8 == 0 {
                *route = None;
            } else {
                route.get_or_insert(false);
            }
        }
        if !self.active() {
            return;
        }
        let held = std::mem::replace(&mut self.held[k as usize], down);
        if k == VK_ESCAPE && down {
            self.release()
        }
        let repeat = u16::from(down && (held || mods & 8 != 0));
        let m = (((mods & 1) << 1) | ((mods & 2) >> 1) | (mods & 4)) as u8;
        self.enqueue(Edge::Key(k, down, repeat, m))
    }
    pub fn pointer(&mut self, x: f32, y: f32, buttons: u32, delta: i32) {
        if !self.active() || !x.is_finite() || !y.is_finite() {
            return;
        }
        let (px, py) = self.pos.replace((x, y)).unwrap_or((x, y));
        self.buttons = (buttons & 3) as u8;
        self.wheel = self.wheel.saturating_add(delta);
        let steps = self.wheel / 120;
        self.wheel %= 120;
        self.enqueue(Edge::Mouse(
            self.buttons,
            (x - px) as i32,
            (y - py) as i32,
            steps,
        ))
    }
    fn next_policy(&mut self) -> &mut Policy {
        self.pending.as_mut().unwrap_or(&mut self.policy)
    }
    pub fn finish_frame(&mut self) {
        if let Some(next) = self.pending.take() {
            self.policy = next;
        }
    }
    pub fn begin_frame(&mut self, menu: bool) -> Vec<Edge> {
        self.expire(Instant::now());
        self.menu(menu);
        self.pending = Some(Policy::EMPTY);
        std::mem::take(&mut self.queue)
    }
}
impl ViseBackend {
    pub fn drain(&self, core: &ViuiMod) {
        let menu = self.menu_open();
        let events = lock(&self.input.0).begin_frame(menu);
        for event in events {
            match event {
                Edge::Key(k, down, n, m) => {
                    if !(down && n == 0 && self.action(k, m)) {
                        core.on_key(k, down, n, m);
                    }
                }
                Edge::Mouse(buttons, dx, dy, wheel) => {
                    core.on_mouse(buttons, dx, dy, wheel);
                }
            }
        }
    }
}
impl InputBackend for InputState {
    fn window_focused(&self) -> bool {
        lock(&self.0).active()
    }
    fn mouse_buttons(&self) -> u32 {
        lock(&self.0).buttons.into()
    }
    fn pointer_pos(&self) -> Option<(f32, f32)> {
        lock(&self.0).pos
    }
    fn is_key_down(&self, k: u8) -> bool {
        lock(&self.0).held[k as usize]
    }
    fn pad_state(&self, _: u32) -> Option<Pad> {
        None
    }
    fn focus(&self, on: bool) -> bool {
        let mut s = lock(&self.0);
        s.modal = on && s.active();
        if s.modal {
            // ModalCursor always requests visibility. The router caches that
            // request across asynchronous capture loss and lease expiry.
            s.cursor = s.cursor_requested;
            s.renew()
        } else {
            s.next_policy().mask = 0
        }
        s.modal
    }
    fn focus_held(&self) -> bool {
        lock(&self.0).modal
    }
    fn block_title(&self, mask: u32) {
        let mut s = lock(&self.0);
        if s.active() {
            s.next_policy().mask = mask;
            s.renew()
        }
    }
    fn block_key(&self, k: u8) {
        let mut s = lock(&self.0);
        if s.active() && k != VK_ESCAPE {
            s.next_policy().blocked[k as usize] = true;
            s.renew()
        }
    }
    fn set_cursor_visible(&self, on: bool) {
        let mut s = lock(&self.0);
        s.cursor_requested = on;
        s.cursor = on && s.active();
        if s.cursor {
            s.renew()
        }
    }
    fn set_want_text(&self, want: bool) {
        let mut s = lock(&self.0);
        s.want_text = want && s.active();
        if !s.want_text {
            s.text.clear()
        }
    }
    fn drain_typed(&self, out: &mut String) {
        let text = std::mem::take(&mut lock(&self.0).text);
        out.push_str(&String::from_utf16_lossy(&text));
    }
}

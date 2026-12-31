//! PengVIn lifecycle. The portable runtime owns registrations and title state.
mod backend;
mod draw;
mod events;
mod input;
mod media;
mod title;

use pengvin_mod::{Host, NativeMod, declare_mod, input::Pad, overlay::Overlay};
use std::sync::Arc;
use viui_core::{ViuiMod, host};

struct ReferenceMod(Arc<ViuiMod>);
impl NativeMod for ReferenceMod {
    const HAS_OVERLAY: bool = true;
    const HAS_KEY_LISTENER: bool = true;
    const HAS_MOUSE_LISTENER: bool = true;
    const HAS_GAMEPAD_LISTENER: bool = true;

    fn init(host: Host) -> Result<Self, String> {
        // Stage the radio entry before boot, while the host accepts entry hooks.
        ViuiMod::init(Arc::new(backend::Backend::new(host))).map(Self)
    }
    fn register(&self, _host: Host) -> Result<(), String> {
        self.0.register()
    }
    fn tick(&self, frame: u32, dt: f64, ready: bool) {
        self.0.tick(frame, dt, ready)
    }
    fn overlay(&self, surface: &Overlay) {
        self.0
            .overlay(&host::draw::Overlay::new(&draw::Surface(surface)))
    }
    fn on_key(&self, vk: u8, down: bool, repeats: u16, modifiers: u8) -> bool {
        self.0.on_key(vk, down, repeats, modifiers)
    }
    fn on_mouse(&self, buttons: u8, dx: i32, dy: i32, wheel: i32) -> bool {
        self.0.on_mouse(buttons, dx, dy, wheel)
    }
    fn on_gamepad(&self, slot: u32, connected: bool, pad: &mut Pad) -> u32 {
        let mut state = host::input::Pad {
            buttons: pad.buttons,
        };
        let result = self.0.on_gamepad(slot, connected, &mut state);
        pad.buttons = state.buttons;
        result
    }
    fn shutdown(&self) {
        self.0.shutdown()
    }
}
declare_mod!(ReferenceMod);

pub const BLOCK_KEYBOARD: u32 = 1 << 0;
pub const BLOCK_PAD_NAV: u32 = 1 << 1;
pub const BLOCK_MOUSE: u32 = 1 << 3;
pub const MOD_CTRL: u8 = 1 << 0;
pub const MOD_SHIFT: u8 = 1 << 1;
pub const MOD_ALT: u8 = 1 << 2;
pub const PAD_A: u32 = 1 << 2;
pub const PAD_B: u32 = 1 << 3;
pub const PAD_DPAD_UP: u32 = 1 << 6;
pub const PAD_DPAD_DOWN: u32 = 1 << 7;
pub const PAD_DPAD_LEFT: u32 = 1 << 8;
pub const PAD_DPAD_RIGHT: u32 = 1 << 9;
pub const VK_BACK: u8 = 0x08;
pub const VK_TAB: u8 = 0x09;
pub const VK_RETURN: u8 = 0x0D;
pub const VK_SHIFT: u8 = 0x10;
pub const VK_ESCAPE: u8 = 0x1B;
pub const VK_SPACE: u8 = 0x20;
pub const VK_END: u8 = 0x23;
pub const VK_HOME: u8 = 0x24;
pub const VK_LEFT: u8 = 0x25;
pub const VK_UP: u8 = 0x26;
pub const VK_RIGHT: u8 = 0x27;
pub const VK_DOWN: u8 = 0x28;
pub const VK_DELETE: u8 = 0x2E;
pub const VK_0: u8 = 0x30;
pub const VK_9: u8 = 0x39;
pub const VK_C: u8 = 0x43;
pub const VK_E: u8 = 0x45;
pub const VK_F: u8 = 0x46;
pub const VK_Q: u8 = 0x51;
pub const VK_R: u8 = 0x52;
pub const VK_NUMPAD0: u8 = 0x60;
pub const VK_NUMPAD9: u8 = 0x69;
pub const VK_F8: u8 = 0x77;
pub const VK_F9: u8 = 0x78;
pub const VK_F10: u8 = 0x79;
pub const VK_LSHIFT: u8 = 0xA0;
pub const VK_RSHIFT: u8 = 0xA1;
pub const MOUSE_LEFT: u32 = 1 << 0;
pub const MOUSE_RIGHT: u32 = 1 << 1;
#[derive(Default, Clone, Copy)]
pub struct Pad {
    pub buttons: u32,
}
pub type Input<'a> = &'a dyn InputBackend;
pub trait InputBackend {
    fn mouse_buttons(&self) -> u32;
    fn window_focused(&self) -> bool;
    fn pointer_pos(&self) -> Option<(f32, f32)>;
    fn is_key_down(&self, vk: u8) -> bool;
    fn pad_state(&self, slot: u32) -> Option<Pad>;
    fn focus(&self, active: bool) -> bool;
    fn block_title(&self, mask: u32);
    fn set_cursor_visible(&self, visible: bool);
    fn focus_held(&self) -> bool;
    fn block_key(&self, vk: u8);
    fn set_want_text(&self, want: bool);
    fn drain_typed(&self, out: &mut String);
    fn inject_key(&self, _vk: u8, _down: bool) -> bool {
        false
    }
}

use super::backend::Backend;
use viui_core::host::input::*;
impl InputBackend for Backend {
    fn mouse_buttons(&self) -> u32 {
        let api = self.host.raw().input_more;
        unsafe { (api.mouse_buttons)(api.ctx) }
    }
    fn window_focused(&self) -> bool {
        self.host.input().window_focused()
    }
    fn pointer_pos(&self) -> Option<(f32, f32)> {
        self.host.input().pointer_pos()
    }
    fn is_key_down(&self, vk: u8) -> bool {
        self.host.input().is_key_down(vk)
    }
    fn pad_state(&self, slot: u32) -> Option<Pad> {
        self.host.input().pad_state(slot).map(|pad| Pad {
            buttons: pad.buttons,
        })
    }
    fn focus(&self, active: bool) -> bool {
        self.host.input().focus(active)
    }
    fn block_title(&self, mask: u32) {
        self.host.input().block_title(mask)
    }
    fn set_cursor_visible(&self, visible: bool) {
        self.host.input().set_cursor_visible(visible)
    }
    fn focus_held(&self) -> bool {
        self.host.input_ext().focus_held()
    }
    fn block_key(&self, vk: u8) {
        self.host.input_ext().block_key(vk)
    }
    fn set_want_text(&self, want: bool) {
        self.host.input_ext().set_want_text(want)
    }
    fn drain_typed(&self, out: &mut String) {
        self.host.input_ext().drain_typed(out)
    }
    fn inject_key(&self, vk: u8, down: bool) -> bool {
        self.host.input_ext().inject_key(vk, down)
    }
}

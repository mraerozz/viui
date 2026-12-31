//! x64 bindings for sdk/include/vise.h, ABI 1.11 (714 lines).
//! SHA-256 with LF and trailing spaces stripped per line
//! 1d6f9cfb4eb950c2e5040699d0e543766d1f257fac91c07913330f7dd6d3bf68.
use std::ffi::{c_char, c_void};
use viui_core::host::draw::MeshVertex;

pub type Ctx = *mut c_void;
pub type Status = i32;
pub const OK: Status = 0;
pub const INVALID: Status = 1;
pub const MISMATCH: Status = 2;
pub const UNSUPPORTED: Status = 3;
pub const DUPLICATE: Status = 4;
pub const NOT_FOUND: Status = 6;
pub const UNAVAILABLE: Status = 7;
pub const INTERNAL: Status = 8;
pub type TickFn = unsafe extern "C" fn(Ctx, f64);
pub type ScriptFn = unsafe extern "C" fn(Ctx);
pub type KeyFn = unsafe extern "C" fn(Ctx, u32, i32, u32);
pub type EventFn = unsafe extern "C" fn(Ctx, View, View);
pub type HudFn = unsafe extern "C" fn(Ctx, *const DrawApi);
pub type LogFn = unsafe extern "C" fn(Ctx, u64, i32, View);
pub type Unregister = unsafe extern "C" fn(Ctx, Handle) -> Status;
pub type Register<F> = unsafe extern "C" fn(Ctx, F, Ctx, *mut Handle) -> Status;
pub type PluginStartEarlyFn = unsafe extern "C" fn(*const TargetImage);
pub type PluginEntryFn = unsafe extern "C" fn(*const HostApi, *mut PluginInfo) -> Status;
pub type PluginShutdownFn = unsafe extern "C" fn(*const HostApi);

impl View {
    pub fn from_str_ref(s: &str) -> Self {
        Self {
            data: s.as_ptr().cast(),
            len: s.len(),
        }
    }
    /// # Safety
    /// The caller must keep the host buffer readable, immutable and alive for the borrow.
    pub(crate) unsafe fn text(&self, max: usize) -> Option<&str> {
        if self.len == 0 || self.len > max || self.data.is_null() {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(self.data.cast(), self.len) };
        std::str::from_utf8(bytes)
            .ok()
            .filter(|s| !s.contains('\0'))
    }
}
impl Handle {
    pub fn packed(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.id)
    }
    pub fn unpack(n: u64) -> Self {
        Self {
            id: n as u32,
            generation: (n >> 32) as u32,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct View {
    pub data: *const c_char,
    pub len: usize,
}
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Hash)]
pub struct Handle {
    pub id: u32,
    pub generation: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TargetImage {
    pub size: u32,
    pub coff_timestamp: u32,
    pub base_address: u64,
    pub image_size: u64,
    pub build: View,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct NativeCtx {
    pub size: u32,
    pub arg_count: u32,
    pub return_count: u32,
    pub flags: u32,
    pub args: [u64; 32],
    pub returns: [u64; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct HookDesc {
    pub size: u32,
    pub flags: u32,
    pub target_rva: u64,
    pub detour: Ctx,
    pub original: *mut Ctx,
    pub expected: *const u8,
    pub expected_len: u32,
    pub reserved: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PluginInfo {
    pub size: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub name: View,
    pub version: View,
    pub author: View,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PauseCommand {
    pub size: u32,
    pub kind: u32,
    pub event_rva: u64,
    pub router: Ctx,
    pub event: Ctx,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PauseEntryDesc {
    pub size: u32,
    pub flags: u32,
    pub label: View,
    pub on_select: Option<unsafe extern "C" fn(Ctx, Handle) -> i32>,
    pub on_command: Option<unsafe extern "C" fn(Ctx, Handle, *const PauseCommand) -> i32>,
    pub user: Ctx,
    pub icon_kind: u32,
    pub icon_index: u32,
    pub icon_key: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct HostApi {
    pub size: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub ctx: Ctx,
    pub log: Option<unsafe extern "C" fn(Ctx, i32, View)>,
    pub register_tick: Option<Register<Option<TickFn>>>,
    pub unregister_tick: Option<Unregister>,
    pub query_capability: Option<unsafe extern "C" fn(Ctx, View, *mut i32) -> Status>,
    pub register_ui: Option<
        unsafe extern "C" fn(
            Ctx,
            View,
            Option<unsafe extern "C" fn(Ctx)>,
            Ctx,
            *mut Handle,
        ) -> Status,
    >,
    pub unregister_ui: Option<Unregister>,
    pub invoke_native: Option<unsafe extern "C" fn(Ctx, u64, *mut NativeCtx) -> Status>,
    pub invoke_interface: Option<unsafe extern "C" fn(Ctx, u32, u32, *mut NativeCtx) -> Status>,
    pub resolve_native_name: Option<unsafe extern "C" fn(Ctx, View, *mut u64) -> Status>,
    pub is_menu_open: Option<unsafe extern "C" fn(Ctx, *mut i32) -> Status>,
    pub target_image: Option<unsafe extern "C" fn(Ctx, *mut TargetImage) -> Status>,
    pub subscribe_event:
        Option<unsafe extern "C" fn(Ctx, View, Option<EventFn>, Ctx, *mut Handle) -> Status>,
    pub unsubscribe_event: Option<Unregister>,
    pub emit_event: Option<unsafe extern "C" fn(Ctx, View, View, u32) -> Status>,
    pub register_script: Option<Register<Option<ScriptFn>>>,
    pub unregister_script: Option<Unregister>,
    pub script_wait: Option<unsafe extern "C" fn(Ctx, f64) -> Status>,
    pub register_hud: Option<Register<Option<HudFn>>>,
    pub unregister_hud: Option<Unregister>,
    pub register_key: Option<Register<Option<KeyFn>>>,
    pub unregister_key: Option<Unregister>,
    pub register_pause_entry:
        Option<unsafe extern "C" fn(Ctx, *const PauseEntryDesc, *mut Handle) -> Status>,
    pub unregister_pause_entry: Option<Unregister>,
    pub set_pause_page_active: Option<unsafe extern "C" fn(Ctx, Handle, i32) -> Status>,
    pub return_to_pause_entry: Option<Unregister>,
    pub register_hook: Option<unsafe extern "C" fn(Ctx, *const HookDesc, *mut Handle) -> Status>,
    pub unregister_hook: Option<Unregister>,
    pub read_log: Option<unsafe extern "C" fn(Ctx, u64, Option<LogFn>, Ctx, *mut u64) -> Status>,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DrawApi {
    pub size: u32,
    pub ctx: Ctx,
    pub viewport_width: f32,
    pub viewport_height: f32,
    pub draw_rect: Option<unsafe extern "C" fn(Ctx, f32, f32, f32, f32, f32, f32, f32, f32, f32)>,
    pub draw_rect_outline:
        Option<unsafe extern "C" fn(Ctx, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32)>,
    pub draw_line: Option<unsafe extern "C" fn(Ctx, f32, f32, f32, f32, f32, f32, f32, f32, f32)>,
    pub draw_text: Option<unsafe extern "C" fn(Ctx, f32, f32, View, f32, f32, f32, f32, f32, i32)>,
    pub measure_text: Option<unsafe extern "C" fn(Ctx, View, f32, *mut f32, *mut f32)>,
    pub draw_text_px:
        Option<unsafe extern "C" fn(Ctx, f32, f32, View, f32, i32, f32, f32, f32, f32, i32)>,
    pub measure_text_px: Option<unsafe extern "C" fn(Ctx, View, f32, i32, *mut f32, *mut f32)>,
    pub draw_rect_gradient: Option<
        unsafe extern "C" fn(Ctx, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32, i32),
    >,
    pub push_clip_rect: Option<unsafe extern "C" fn(Ctx, f32, f32, f32, f32)>,
    pub pop_clip_rect: Option<unsafe extern "C" fn(Ctx)>,
    pub create_canvas: Option<unsafe extern "C" fn(Ctx, u32, u32) -> u32>,
    pub update_canvas: Option<unsafe extern "C" fn(Ctx, u32, *const u8, usize, u32) -> i32>,
    pub draw_canvas:
        Option<unsafe extern "C" fn(Ctx, u32, f32, f32, f32, f32, f32, f32, f32, f32) -> i32>,
    pub destroy_canvas: Option<unsafe extern "C" fn(Ctx, u32)>,
    pub draw_game_backdrop:
        Option<unsafe extern "C" fn(Ctx, u32, f32, f32, f32, f32, f32, f32, f32, f32) -> i32>,
}

// Private extension proposals only. Require a versioned capability and the complete
// tail before reading any appended slot. A higher minor alone never implies this ABI.
pub const MOUSE_CAP: &str = "viui.register_mouse.v1";
pub const MESH_CAP: &str = "viui.draw_mesh.v1";
/// Output x/y, current button mask, signed wheel delta in 120ths.
pub type MouseFn = unsafe extern "C" fn(Ctx, f32, f32, u32, i32);
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MouseApi {
    pub host: HostApi,
    pub register_mouse: Option<Register<Option<MouseFn>>>,
    pub unregister_mouse: Option<Unregister>,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MeshApi {
    pub draw: DrawApi,
    pub draw_mesh:
        Option<unsafe extern "C" fn(Ctx, u32, *const MeshVertex, usize, *const u32, usize) -> i32>,
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of};
    macro_rules! layout {
 ($name:ty,$size:literal,$align:literal,$($field:ident=$offset:literal),+)=>{{
 assert_eq!((size_of::<$name>(),align_of::<$name>()),($size,$align));
 $(assert_eq!(offset_of!($name,$field),$offset,stringify!($field));)+
 }};
}
    #[test]
    fn x64_layouts() {
        layout!(View, 16, 8, data = 0, len = 8);
        layout!(Handle, 8, 4, id = 0, generation = 4);
        layout!(
            TargetImage,
            40,
            8,
            size = 0,
            coff_timestamp = 4,
            base_address = 8,
            image_size = 16,
            build = 24
        );
        layout!(
            NativeCtx,
            304,
            8,
            size = 0,
            arg_count = 4,
            return_count = 8,
            flags = 12,
            args = 16,
            returns = 272
        );
        layout!(
            HookDesc,
            48,
            8,
            size = 0,
            flags = 4,
            target_rva = 8,
            detour = 16,
            original = 24,
            expected = 32,
            expected_len = 40,
            reserved = 44
        );
        layout!(
            PluginInfo,
            56,
            8,
            size = 0,
            abi_major = 4,
            abi_minor = 6,
            name = 8,
            version = 24,
            author = 40
        );
        layout!(
            PauseCommand,
            32,
            8,
            size = 0,
            kind = 4,
            event_rva = 8,
            router = 16,
            event = 24
        );
        layout!(
            PauseEntryDesc,
            64,
            8,
            size = 0,
            flags = 4,
            label = 8,
            on_select = 24,
            on_command = 32,
            user = 40,
            icon_kind = 48,
            icon_index = 52,
            icon_key = 56
        );
        layout!(
            HostApi,
            240,
            8,
            size = 0,
            abi_major = 4,
            abi_minor = 6,
            ctx = 8,
            log = 16,
            register_tick = 24,
            unregister_tick = 32,
            query_capability = 40,
            register_ui = 48,
            unregister_ui = 56,
            invoke_native = 64,
            invoke_interface = 72,
            resolve_native_name = 80,
            is_menu_open = 88,
            target_image = 96,
            subscribe_event = 104,
            unsubscribe_event = 112,
            emit_event = 120,
            register_script = 128,
            unregister_script = 136,
            script_wait = 144,
            register_hud = 152,
            unregister_hud = 160,
            register_key = 168,
            unregister_key = 176,
            register_pause_entry = 184,
            unregister_pause_entry = 192,
            set_pause_page_active = 200,
            return_to_pause_entry = 208,
            register_hook = 216,
            unregister_hook = 224,
            read_log = 232
        );
        layout!(
            DrawApi,
            144,
            8,
            size = 0,
            ctx = 8,
            viewport_width = 16,
            viewport_height = 20,
            draw_rect = 24,
            draw_rect_outline = 32,
            draw_line = 40,
            draw_text = 48,
            measure_text = 56,
            draw_text_px = 64,
            measure_text_px = 72,
            draw_rect_gradient = 80,
            push_clip_rect = 88,
            pop_clip_rect = 96,
            create_canvas = 104,
            update_canvas = 112,
            draw_canvas = 120,
            destroy_canvas = 128,
            draw_game_backdrop = 136
        );
        layout!(
            MouseApi,
            256,
            8,
            host = 0,
            register_mouse = 240,
            unregister_mouse = 248
        );
        layout!(MeshApi, 152, 8, draw = 0, draw_mesh = 144);
        layout!(
            MeshVertex,
            32,
            4,
            x = 0,
            y = 4,
            u = 8,
            v = 12,
            r = 16,
            g = 20,
            b = 24,
            a = 28
        );
    }
}

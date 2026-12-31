/// Indexed 2D triangle-mesh vertex in output pixels with normalized UV and straight RGBA color.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeshVertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// A surface can only be used during the synchronous draw callback.
pub struct Overlay<'frame> {
    pub width: f32,
    pub height: f32,
    backend: &'frame dyn DrawBackend,
}
impl<'frame> Overlay<'frame> {
    pub fn new(backend: &'frame dyn DrawBackend) -> Self {
        Self {
            width: backend.width(),
            height: backend.height(),
            backend,
        }
    }
}
impl<'frame> std::ops::Deref for Overlay<'frame> {
    type Target = dyn DrawBackend + 'frame;
    fn deref(&self) -> &Self::Target {
        self.backend
    }
}

pub trait DrawBackend {
    fn width(&self) -> f32;
    fn height(&self) -> f32;
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4], radius: f32);
    fn outline(&self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4], radius: f32, thickness: f32);
    fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, color: [f32; 4], thickness: f32);
    fn circle(&self, cx: f32, cy: f32, radius: f32, color: [f32; 4], thickness: f32);
    fn triangle(&self, x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32, color: [f32; 4]);
    fn rect_gradient(&self, x: f32, y: f32, w: f32, h: f32, corners: &[[f32; 4]; 4]);
    fn text(&self, x: f32, y: f32, text: &str, scale: f32, color: [f32; 4], align: i32);
    fn measure(&self, text: &str, scale: f32) -> (f32, f32);
    fn push_clip(&self, x: f32, y: f32, w: f32, h: f32);
    fn pop_clip(&self);
    fn image(&self, path: &str, x: f32, y: f32, w: f32, h: f32, tint: [f32; 4]) -> bool;
    fn image_release(&self, path: &str) -> bool;
    fn image_load_memory(&self, key: u64, encoded: &[u8]) -> Option<(u32, u32)>;
    fn image_draw_memory(
        &self,
        key: u64,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        tint: [f32; 4],
        additive: bool,
    ) -> bool;
    fn canvas_create(&self, width: u32, height: u32) -> Option<u32>;
    fn canvas_update(&self, id: u32, rgba: &[u8], stride_bytes: u32) -> bool;
    fn canvas_update_rect(
        &self,
        id: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
        stride_bytes: u32,
    ) -> bool;
    fn canvas_destroy(&self, id: u32);
    fn draw_mesh(&self, canvas_id: u32, vertices: &[MeshVertex], indices: &[u32]);
}

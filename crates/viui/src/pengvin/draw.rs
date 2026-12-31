use pengvin_mod::overlay as sdk;
use viui_core::host::draw::{DrawBackend, MeshVertex};
pub struct Surface<'a>(pub &'a sdk::Overlay);

// Both vertex types are repr(C). Check the complete layout before lending the slice.
const _: () = {
    assert!(size_of::<MeshVertex>() == size_of::<sdk::MeshVertex>());
    assert!(align_of::<MeshVertex>() == align_of::<sdk::MeshVertex>());
    macro_rules! check { ($($f:ident),*) => { $(assert!(std::mem::offset_of!(MeshVertex,$f) == std::mem::offset_of!(sdk::MeshVertex,$f));)* }; }
    check!(x, y, u, v, r, g, b, a);
};
impl DrawBackend for Surface<'_> {
    fn width(&self) -> f32 {
        self.0.width
    }
    fn height(&self) -> f32 {
        self.0.height
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4], radius: f32) {
        self.0.rect(x, y, w, h, color, radius)
    }
    fn outline(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
        radius: f32,
        thickness: f32,
    ) {
        self.0.outline(x, y, w, h, color, radius, thickness)
    }
    fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, color: [f32; 4], thickness: f32) {
        self.0.line(x1, y1, x2, y2, color, thickness)
    }
    fn circle(&self, cx: f32, cy: f32, radius: f32, color: [f32; 4], thickness: f32) {
        self.0.circle(cx, cy, radius, color, thickness)
    }
    fn triangle(&self, x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32, color: [f32; 4]) {
        self.0.triangle(x0, y0, x1, y1, x2, y2, color)
    }
    fn rect_gradient(&self, x: f32, y: f32, w: f32, h: f32, corners: &[[f32; 4]; 4]) {
        self.0.rect_gradient(x, y, w, h, corners)
    }
    fn text(&self, x: f32, y: f32, text: &str, scale: f32, color: [f32; 4], align: i32) {
        self.0.text(x, y, text, scale, color, align)
    }
    fn measure(&self, text: &str, scale: f32) -> (f32, f32) {
        self.0.measure(text, scale)
    }
    fn push_clip(&self, x: f32, y: f32, w: f32, h: f32) {
        self.0.push_clip(x, y, w, h)
    }
    fn pop_clip(&self) {
        self.0.pop_clip()
    }
    fn image(&self, path: &str, x: f32, y: f32, w: f32, h: f32, tint: [f32; 4]) -> bool {
        self.0.image(path, x, y, w, h, tint)
    }
    fn image_release(&self, path: &str) -> bool {
        self.0.image_release(path)
    }
    fn image_load_memory(&self, key: u64, encoded: &[u8]) -> Option<(u32, u32)> {
        self.0.image_load_memory(key, encoded)
    }
    fn image_draw_memory(
        &self,
        key: u64,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        tint: [f32; 4],
        additive: bool,
    ) -> bool {
        self.0.image_draw_memory(key, x, y, w, h, tint, additive)
    }
    fn canvas_create(&self, width: u32, height: u32) -> Option<u32> {
        self.0.canvas_create(width, height)
    }
    fn canvas_update(&self, id: u32, rgba: &[u8], stride_bytes: u32) -> bool {
        self.0.canvas_update(id, rgba, stride_bytes)
    }
    fn canvas_update_rect(
        &self,
        id: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
        stride_bytes: u32,
    ) -> bool {
        self.0
            .canvas_update_rect(id, x, y, w, h, rgba, stride_bytes)
    }
    fn canvas_destroy(&self, id: u32) {
        self.0.canvas_destroy(id)
    }
    fn draw_mesh(&self, canvas_id: u32, vertices: &[MeshVertex], indices: &[u32]) {
        // SAFETY: identical fields and layout checked above. The host borrows only for this call.
        let vertices =
            unsafe { std::slice::from_raw_parts(vertices.as_ptr().cast(), vertices.len()) };
        self.0.draw_mesh(canvas_id, vertices, indices)
    }
}

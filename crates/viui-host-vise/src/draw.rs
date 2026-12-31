//! The draw table belongs to a single HUD invocation. Cache contains only
//! pixels and IDs, never a host function or draw context.
use crate::{
    abi::*,
    raster::{self, Bounds, Pixels},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    mem::offset_of,
};
use viui_core::host::draw::{DrawBackend, MeshVertex as V};
type Color = [f32; 4];
type Slot = (u32, u32, u32); // id, width, height

// Core handles stay stable even when the overlay invalidates a device resource.
struct Texture {
    pixels: Pixels,
    device: Cell<Option<u32>>,
}
#[derive(Default)]
pub(crate) struct Cache {
    next: u32,
    textures: HashMap<u32, Texture>,
    files: HashMap<String, u32>,
    memory: HashMap<u64, u32>,
    scratch: Vec<Slot>,
}
pub struct Frame<'a> {
    api: DrawApi,
    mesh: Option<MeshApi>,
    cache: RefCell<&'a mut Cache>,
    clips: RefCell<Vec<Bounds>>,
    spare: RefCell<Vec<Slot>>,
}
impl<'a> Frame<'a> {
    pub(crate) unsafe fn new(
        raw: *const DrawApi,
        mesh: bool,
        cache: &'a mut Cache,
    ) -> Option<Self> {
        if raw.is_null() {
            return None;
        }
        let size = unsafe { raw.cast::<u32>().read() } as usize;
        if size < offset_of!(DrawApi, draw_rect) {
            return None;
        }
        // Copy only whole fields. A truncated optional pointer is absent.
        let mut api = DrawApi::default();
        macro_rules! read_fields{
            ($($name:ident),*)=>{$(
                if size>=offset_of!(DrawApi,$name)+size_of_val(&api.$name){
                    api.$name=unsafe{(&raw const (*raw).$name).read()};
                }
            )*};
        }
        read_fields!(
            size,
            ctx,
            viewport_width,
            viewport_height,
            draw_rect,
            draw_rect_outline,
            draw_line,
            draw_text,
            measure_text,
            draw_text_px,
            measure_text_px,
            draw_rect_gradient,
            push_clip_rect,
            pop_clip_rect,
            create_canvas,
            update_canvas,
            draw_canvas,
            destroy_canvas,
            draw_game_backdrop
        );
        if [api.viewport_width, api.viewport_height]
            .iter()
            .any(|&v| !v.is_finite() || v <= 0.)
        {
            return None;
        }
        let ext =
            (mesh && size >= size_of::<MeshApi>()).then(|| unsafe { raw.cast::<MeshApi>().read() });
        let spare = RefCell::new(std::mem::take(&mut cache.scratch));
        Some(Self {
            api,
            mesh: ext,
            cache: RefCell::new(cache),
            clips: RefCell::default(),
            spare,
        })
    }
    pub fn backdrop(&self, preset: u32, [x, y, w, h]: Bounds, [r, g, b, a]: Color) -> bool {
        self.api
            .draw_game_backdrop
            .is_some_and(|f| unsafe { f(self.api.ctx, preset, x, y, w, h, r, g, b, a) } != 0)
    }
    fn clip(&self) -> Bounds {
        self.clips
            .borrow()
            .last()
            .copied()
            .unwrap_or([0., 0., self.width(), self.height()])
    }
    fn create(&self, w: u32, h: u32) -> Option<u32> {
        self.api.destroy_canvas?;
        self.api.update_canvas?;
        self.api.draw_canvas?;
        let id = unsafe { self.api.create_canvas?(self.api.ctx, w, h) };
        (id != 0).then_some(id)
    }
    fn upload(&self, id: u32, p: &Pixels) -> bool {
        self.api.update_canvas.is_some_and(
            |f| unsafe { f(self.api.ctx, id, p.bytes.as_ptr(), p.bytes.len(), p.w * 4) } != 0,
        )
    }
    fn blit(&self, id: u32, [x, y, w, h]: Bounds, [r, g, b, a]: Color) -> bool {
        self.api
            .draw_canvas
            .is_some_and(|f| unsafe { f(self.api.ctx, id, x, y, w, h, r, g, b, a) } != 0)
    }
    fn destroy(&self, id: u32) {
        if let Some(f) = self.api.destroy_canvas {
            unsafe { f(self.api.ctx, id) }
        }
    }
    pub(crate) fn retire_scratch(&self) {
        for (id, _, _) in self.spare.borrow_mut().drain(..) {
            self.destroy(id)
        }
    }
    fn submit(&self, x: u32, y: u32, p: Pixels) {
        let reused = {
            let mut spare = self.spare.borrow_mut();
            spare
                .iter()
                .position(|&(_, w, h)| (w, h) == (p.w, p.h))
                .map(|i| spare.swap_remove(i).0)
        };
        let draw = |id| {
            self.upload(id, &p)
                && self.blit(id, [x as f32, y as f32, p.w as f32, p.h as f32], [1.; 4])
        };
        let id = if let Some(id) = reused.filter(|&id| draw(id)) {
            id
        } else {
            if let Some(id) = reused {
                self.destroy(id)
            }
            let Some(id) = self.create(p.w, p.h) else {
                return;
            };
            if !draw(id) {
                self.destroy(id);
                return;
            }
            id
        };
        // Submitted staging buffers cannot be recycled until the next HUD.
        self.cache.borrow_mut().scratch.push((id, p.w, p.h));
    }
    fn insert(&self, pixels: Pixels, upload: bool) -> Option<u32> {
        let mut cache = self.cache.borrow_mut();
        let key = cache.next.checked_add(1)?;
        let device = self.create(pixels.w, pixels.h)?;
        if upload && !self.upload(device, &pixels) {
            self.destroy(device);
            return None;
        }
        cache.next = key;
        cache.textures.insert(
            key,
            Texture {
                pixels,
                device: Cell::new(Some(device)),
            },
        );
        Some(key)
    }
    fn load(&self, encoded: &[u8]) -> Option<Slot> {
        let p = decode(encoded)?;
        let (w, h) = (p.w, p.h);
        Some((self.insert(p, true)?, w, h))
    }
    fn device(&self, texture: &Texture) -> Option<u32> {
        if let Some(id) = texture.device.get() {
            return Some(id);
        }
        let p = &texture.pixels;
        let id = self.create(p.w, p.h)?;
        if !self.upload(id, p) {
            self.destroy(id);
            return None;
        }
        texture.device.set(Some(id));
        Some(id)
    }
    fn invalidate(&self, t: &Texture) {
        if let Some(id) = t.device.take() {
            self.destroy(id)
        }
    }
    fn draw_image(&self, key: u32, rect: Bounds, tint: Color) -> bool {
        let cache = self.cache.borrow();
        let Some(t) = cache.textures.get(&key) else {
            return false;
        };
        let Some(id) = self.device(t) else {
            return false;
        };
        if self.blit(id, rect, tint) {
            return true;
        }
        self.invalidate(t);
        false
    }
    // Called with a valid HUD table on menu takeover or a draining frame.
    pub(crate) fn release_device(&self) {
        if self.api.destroy_canvas.is_none() {
            return;
        }
        self.retire_scratch();
        let mut cache = self.cache.borrow_mut();
        for (id, _, _) in cache.scratch.drain(..) {
            self.destroy(id)
        }
        for texture in cache.textures.values() {
            self.invalidate(texture)
        }
    }
}
impl Drop for Frame<'_> {
    fn drop(&mut self) {
        while !self.clips.get_mut().is_empty() {
            self.pop_clip()
        }
        if self.api.destroy_canvas.is_some() {
            self.retire_scratch()
        } else {
            self.cache.get_mut().scratch.append(self.spare.get_mut())
        }
    }
}
fn decode(bytes: &[u8]) -> Option<Pixels> {
    if bytes.starts_with(b"\x89PNG") {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let mut p = Pixels::new(reader.info().width, reader.info().height)?;
        let mut buf = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        if (info.width, info.height) != (p.w, p.h) {
            return None;
        }
        for (dst, s) in p
            .bytes
            .chunks_exact_mut(4)
            .zip(buf.chunks_exact(info.color_type.samples()))
        {
            dst.copy_from_slice(&match s {
                [g] => [*g, *g, *g, 255],
                [g, a] => [*g, *g, *g, *a],
                [r, g, b] => [*r, *g, *b, 255],
                [r, g, b, a] => [*r, *g, *b, *a],
                _ => return None,
            })
        }
        return Some(p);
    }
    use resvg::{tiny_skia, usvg};
    let mut opts = usvg::Options::default();
    opts.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_str(std::str::from_utf8(bytes).ok()?, &opts).ok()?;
    let size = tree.size().to_int_size();
    let (w, h) = (size.width(), size.height());
    Pixels::len(w, h)?;
    let mut pix = tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut pix.as_mut());
    let mut bytes = pix.take();
    for p in bytes.chunks_exact_mut(4) {
        let alpha = p[3] as u32;
        if alpha > 0 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some(Pixels { w, h, bytes })
}
pub(crate) fn vertex(x: f32, y: f32, [r, g, b, a]: Color) -> V {
    V {
        x,
        y,
        r,
        g,
        b,
        a,
        ..Default::default()
    }
}
impl DrawBackend for Frame<'_> {
    fn width(&self) -> f32 {
        self.api.viewport_width
    }
    fn height(&self) -> f32 {
        self.api.viewport_height
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, [r, g, b, a]: Color, radius: f32) {
        if let Some(f) = self.api.draw_rect {
            unsafe { f(self.api.ctx, x, y, w, h, r, g, b, a, radius) }
        }
    }
    fn outline(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        [r, g, b, a]: Color,
        radius: f32,
        thickness: f32,
    ) {
        if let Some(f) = self.api.draw_rect_outline {
            unsafe { f(self.api.ctx, x, y, w, h, r, g, b, a, radius, thickness) }
        }
    }
    fn line(&self, x: f32, y: f32, x1: f32, y1: f32, [r, g, b, a]: Color, thickness: f32) {
        if let Some(f) = self.api.draw_line {
            unsafe { f(self.api.ctx, x, y, x1, y1, r, g, b, a, thickness) }
        }
    }
    fn triangle(&self, x: f32, y: f32, x1: f32, y1: f32, x2: f32, y2: f32, c: Color) {
        self.draw_mesh(
            0,
            &[vertex(x, y, c), vertex(x1, y1, c), vertex(x2, y2, c)],
            &[0, 1, 2],
        )
    }
    fn circle(&self, x: f32, y: f32, radius: f32, c: Color, thickness: f32) {
        if !radius.is_finite() || radius <= 0. || !thickness.is_finite() {
            return;
        }
        let n = (radius.sqrt() * 6.).clamp(12., 256.) as u32;
        let inner = if thickness <= 0. {
            0.
        } else {
            (radius - thickness).max(0.)
        };
        let mut v = Vec::new();
        let mut indices = Vec::new();
        for i in 0..n {
            let (s, t) = (std::f32::consts::TAU * i as f32 / n as f32).sin_cos();
            for r in [radius, inner] {
                v.push(vertex(x + t * r, y + s * r, c))
            }
            let (j, k) = (2 * i, 2 * ((i + 1) % n));
            indices.extend([j, k, k + 1, j, k + 1, j + 1]);
        }
        self.draw_mesh(0, &v, &indices)
    }
    fn rect_gradient(&self, x: f32, y: f32, w: f32, h: f32, c: &[Color; 4]) {
        let horizontal = c[0] == c[3] && c[1] == c[2];
        let vertical = c[0] == c[1] && c[2] == c[3];
        if (horizontal || vertical)
            && let Some(f) = self.api.draw_rect_gradient
        {
            let [r, g, b, a] = c[0];
            let [r1, g1, b1, a1] = c[2];
            unsafe {
                f(
                    self.api.ctx,
                    x,
                    y,
                    w,
                    h,
                    r,
                    g,
                    b,
                    a,
                    r1,
                    g1,
                    b1,
                    a1,
                    i32::from(!horizontal),
                )
            }
        } else {
            self.draw_mesh(
                0,
                &[
                    vertex(x, y, c[0]),
                    vertex(x + w, y, c[1]),
                    vertex(x + w, y + h, c[2]),
                    vertex(x, y + h, c[3]),
                ],
                &[0, 1, 2, 0, 2, 3],
            )
        }
    }
    fn text(&self, x: f32, y: f32, text: &str, scale: f32, [r, g, b, a]: Color, align: i32) {
        let s = View::from_str_ref(text);
        if let Some(f) = self.api.draw_text_px {
            unsafe { f(self.api.ctx, x, y, s, scale * 18., 0, r, g, b, a, align) }
        } else if let Some(f) = self.api.draw_text {
            unsafe { f(self.api.ctx, x, y, s, scale, r, g, b, a, align) }
        }
    }
    fn measure(&self, text: &str, scale: f32) -> (f32, f32) {
        let (mut w, mut h) = (0., 0.);
        let s = View::from_str_ref(text);
        if let Some(f) = self.api.measure_text_px {
            unsafe { f(self.api.ctx, s, scale * 18., 0, &mut w, &mut h) }
        } else if let Some(f) = self.api.measure_text {
            unsafe { f(self.api.ctx, s, scale, &mut w, &mut h) }
        }
        (w, h)
    }
    fn push_clip(&self, x: f32, y: f32, w: f32, h: f32) {
        let clip = raster::intersect(self.clip(), [x, y, x + w, y + h]);
        self.clips.borrow_mut().push(clip);
        if let (Some(f), Some(_)) = (self.api.push_clip_rect, self.api.pop_clip_rect) {
            unsafe { f(self.api.ctx, x, y, w, h) }
        }
    }
    fn pop_clip(&self) {
        if self.clips.borrow_mut().pop().is_some()
            && let (Some(_), Some(f)) = (self.api.push_clip_rect, self.api.pop_clip_rect)
        {
            unsafe { f(self.api.ctx) }
        }
    }
    fn image(&self, path: &str, x: f32, y: f32, w: f32, h: f32, tint: Color) -> bool {
        let old = self.cache.borrow().files.get(path).copied();
        let id = if let Some(id) = old {
            id
        } else {
            let Ok(bytes) = std::fs::read(path) else {
                return false;
            };
            let Some((id, _, _)) = self.load(&bytes) else {
                return false;
            };
            self.cache.borrow_mut().files.insert(path.into(), id);
            id
        };
        if self.draw_image(id, [x, y, w, h], tint) {
            true
        } else {
            self.image_release(path);
            false
        }
    }
    fn image_release(&self, path: &str) -> bool {
        let id = self.cache.borrow_mut().files.remove(path);
        if let Some(id) = id {
            self.canvas_destroy(id);
            true
        } else {
            false
        }
    }
    fn image_load_memory(&self, key: u64, bytes: &[u8]) -> Option<(u32, u32)> {
        let (id, w, h) = self.load(bytes)?;
        let old = self.cache.borrow_mut().memory.insert(key, id);
        if let Some(old) = old {
            self.canvas_destroy(old)
        }
        Some((w, h))
    }
    fn image_draw_memory(
        &self,
        key: u64,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        tint: Color,
        additive: bool,
    ) -> bool {
        if additive {
            return false;
        }
        let id = self.cache.borrow().memory.get(&key).copied();
        id.is_some_and(|id| self.draw_image(id, [x, y, w, h], tint))
    }
    fn canvas_create(&self, w: u32, h: u32) -> Option<u32> {
        self.insert(Pixels::new(w, h)?, false)
    }
    fn canvas_update(&self, id: u32, rgba: &[u8], stride: u32) -> bool {
        let Some((w, h)) = self
            .cache
            .borrow()
            .textures
            .get(&id)
            .map(|t| (t.pixels.w, t.pixels.h))
        else {
            return false;
        };
        self.canvas_update_rect(id, 0, 0, w, h, rgba, stride)
    }
    fn canvas_update_rect(
        &self,
        id: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
        stride: u32,
    ) -> bool {
        let mut cache = self.cache.borrow_mut();
        let Some(p) = cache.textures.get_mut(&id) else {
            return false;
        };
        if !p.pixels.patch([x, y, w, h], rgba, stride) {
            return false;
        }
        if let Some(device) = p.device.get() {
            if self.upload(device, &p.pixels) {
                return true;
            }
            self.invalidate(p);
        }
        self.device(p).is_some()
    }
    fn canvas_destroy(&self, id: u32) {
        if let Some(t) = self.cache.borrow_mut().textures.remove(&id) {
            self.invalidate(&t)
        }
    }
    fn draw_mesh(&self, id: u32, v: &[V], indices: &[u32]) {
        let cache = self.cache.borrow();
        let texture = cache.textures.get(&id);
        if id != 0 && texture.is_none() {
            return;
        }
        if let Some(f) = self.mesh.and_then(|m| m.draw_mesh)
            && (self.clips.borrow().is_empty()
                || self.api.push_clip_rect.is_some() && self.api.pop_clip_rect.is_some())
            && raster::valid(v, indices)
            && let Some(device) = match texture {
                Some(t) => self.device(t),
                None => Some(0),
            }
            && unsafe {
                f(
                    self.api.ctx,
                    device,
                    v.as_ptr(),
                    v.len(),
                    indices.as_ptr(),
                    indices.len(),
                )
            } != 0
        {
            return;
        }
        let result = raster::render(v, indices, texture.map(|t| &t.pixels), self.clip());
        drop(cache);
        if let Some((x, y, p)) = result {
            self.submit(x, y, p)
        }
    }
}

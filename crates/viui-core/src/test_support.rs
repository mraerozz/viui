use crate::host::{draw::*, events::*};
use std::cell::RefCell;
use std::sync::Mutex;
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) struct TempDir(PathBuf);

impl TempDir {
    /// Leave the directory absent for tests that exercise first-run creation.
    pub(crate) fn uncreated(prefix: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}_{}_{seq}", std::process::id()));
        if let Err(err) = fs::remove_dir_all(&path) {
            assert_eq!(err.kind(), ErrorKind::NotFound, "cleaning {path:?}: {err}");
        }
        Self(path)
    }

    pub(crate) fn new(prefix: &str) -> Self {
        let dir = Self::uncreated(prefix);
        fs::create_dir(dir.path()).unwrap();
        dir
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
pub struct Calls {
    pub creates: Vec<(u32, u32)>,
    pub uploads: Vec<(u32, u32, u32, u32)>,
    pub destroys: Vec<u32>,
    pub quads: Vec<[MeshVertex; 4]>,
    pub images: usize,
    pub texts: Vec<(String, crate::render::Rect)>,
    pub fills: Vec<(crate::render::Rect, [f32; 4])>,
    pub meshes: Vec<(u32, usize, Vec<u32>)>,
    pub circles: Vec<(f32, f32, [f32; 4], f32)>,
}
thread_local! { pub static CALLS: RefCell<Calls> = RefCell::default(); }
pub struct Recorder {
    pub char_width: f32,
    pub line_height: f32,
    scale_width: bool,
}
impl Recorder {
    pub const fn new(char_width: f32, line_height: f32) -> Self {
        Self {
            char_width,
            line_height,
            scale_width: false,
        }
    }
    pub const fn scaled(char_width: f32, line_height: f32) -> Self {
        Self { char_width, line_height, scale_width: true }
    }
}
pub fn test_overlay() -> Overlay<'static> {
    CALLS.set(Calls::default());
    static DEFAULT: Recorder = Recorder::new(0., 0.);
    Overlay::new(&DEFAULT)
}
impl DrawBackend for Recorder {
    fn width(&self) -> f32 {
        1280.
    }
    fn height(&self) -> f32 {
        720.
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4], _radius: f32) {
        CALLS.with_borrow_mut(|c| c.fills.push((crate::render::Rect::new(x, y, w, h), color)));
    }
    fn outline(
        &self,
        _x: f32,
        _y: f32,
        _w: f32,
        _h: f32,
        _color: [f32; 4],
        _radius: f32,
        _thickness: f32,
    ) {
    }
    fn line(&self, _x1: f32, _y1: f32, _x2: f32, _y2: f32, _color: [f32; 4], _thickness: f32) {}
    fn circle(&self, cx: f32, cy: f32, _radius: f32, color: [f32; 4], thickness: f32) {
        CALLS.with_borrow_mut(|c| c.circles.push((cx, cy, color, thickness)));
    }
    fn triangle(
        &self,
        _x0: f32,
        _y0: f32,
        _x1: f32,
        _y1: f32,
        _x2: f32,
        _y2: f32,
        _color: [f32; 4],
    ) {
    }
    fn rect_gradient(&self, _x: f32, _y: f32, _w: f32, _h: f32, _corners: &[[f32; 4]; 4]) {}
    fn text(&self, x: f32, y: f32, text: &str, scale: f32, _color: [f32; 4], align: i32) {
        let (w, h) = self.measure(text, scale);
        let rect = crate::render::Rect::new(x - w * align as f32 * 0.5, y, w, h);
        CALLS.with_borrow_mut(|c| c.texts.push((text.to_owned(), rect)));
    }
    fn measure(&self, text: &str, scale: f32) -> (f32, f32) {
        (
            text.len() as f32 * self.char_width * if self.scale_width { scale } else { 1. },
            self.line_height * scale,
        )
    }
    fn push_clip(&self, _x: f32, _y: f32, _w: f32, _h: f32) {}
    fn pop_clip(&self) {}
    fn image(&self, _path: &str, _x: f32, _y: f32, _w: f32, _h: f32, _tint: [f32; 4]) -> bool {
        CALLS.with_borrow_mut(|c| c.images += 1);
        true
    }
    fn image_release(&self, _path: &str) -> bool {
        Default::default()
    }
    fn image_load_memory(&self, _key: u64, _encoded: &[u8]) -> Option<(u32, u32)> {
        Default::default()
    }
    fn image_draw_memory(
        &self,
        _key: u64,
        _x: f32,
        _y: f32,
        _w: f32,
        _h: f32,
        _tint: [f32; 4],
        _additive: bool,
    ) -> bool {
        Default::default()
    }
    fn canvas_create(&self, width: u32, height: u32) -> Option<u32> {
        CALLS.with_borrow_mut(|c| c.creates.push((width, height)));
        Some(1)
    }
    fn canvas_update(&self, _id: u32, _rgba: &[u8], _stride_bytes: u32) -> bool {
        Default::default()
    }
    fn canvas_update_rect(
        &self,
        _id: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
        stride_bytes: u32,
    ) -> bool {
        CALLS.with_borrow_mut(|c| c.uploads.push((x, y, w, h)));
        stride_bytes == w * 4 && rgba.len() == (w * h * 4) as usize
    }
    fn canvas_destroy(&self, id: u32) {
        CALLS.with_borrow_mut(|c| c.destroys.push(id));
    }
    fn draw_mesh(&self, canvas_id: u32, vertices: &[MeshVertex], indices: &[u32]) {
        CALLS.with_borrow_mut(|c| {
            c.meshes.push((canvas_id, vertices.len(), indices.to_vec()));
            if indices.len() == 6
                && let Ok(quad) = vertices.try_into()
            {
                c.quads.push(quad);
            }
        });
    }
}
#[derive(Default)]
pub struct RecordingBus(pub Mutex<Vec<String>>);
impl EventBackend for RecordingBus {
    fn subscribe(&self, topic: &str, _: EventFn, _: usize) -> Option<Subscription> {
        let mut calls = self.0.lock().unwrap();
        calls.push(topic.into());
        Some(Subscription(calls.len() as u64))
    }
    fn unsubscribe(&self, _: Subscription) -> bool {
        true
    }
    fn emit(&self, topic: &str, _: &str, _: u32) -> bool {
        self.0.lock().unwrap().push(topic.into());
        true
    }
}

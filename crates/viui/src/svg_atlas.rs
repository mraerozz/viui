//! Pack-local vector assets, rasterized on demand into one streaming canvas.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use pengvin_mod::overlay::{MeshVertex, Overlay};
use resvg::{tiny_skia, usvg};

use crate::render::Rect;

const SVG_ATLAS_W: u32 = 2048;
const SVG_ATLAS_H: u32 = 1024;
const GUTTER: u32 = 2;
const BUCKETS: [u32; 10] = [24, 32, 48, 64, 96, 128, 192, 256, 384, 512];

pub type SvgSheet = HashMap<String, String>;

/// Convert tiny-skia's premultiplied pixels to the overlay's straight RGBA8.
pub fn unpremultiply_rgba(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        let a = u32::from(px[3]);
        match a {
            0 => px.fill(0),
            255 => {}
            _ => {
                for channel in &mut px[..3] {
                    *channel = ((u32::from(*channel) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
}

pub fn parse_svg_symbol_sheet(xml: &str) -> Result<SvgSheet, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    if !root.has_tag_name("svg") {
        return Err("expected an svg root".into());
    }
    let mut defs = String::new();
    for child in root.children().filter(|n| n.has_tag_name("defs")) {
        defs.push_str(&xml[child.range()]);
    }

    // Keep original escaping, shared styles and presentation attributes. A symbol
    // needs a visible group wrapper because a bare <symbol> is never painted.
    let attributes = |node: roxmltree::Node<'_, '_>| {
        let mut attrs = String::new();
        for attr in node.attributes() {
            if attr.namespace().is_none()
                && !matches!(attr.name(), "viewBox" | "id" | "width" | "height")
            {
                attrs.push(' ');
                attrs.push_str(&xml[attr.range()]);
            }
        }
        attrs
    };
    let root_attrs = attributes(root);
    let mut sheet = SvgSheet::new();
    for node in root.descendants().filter(|n| n.is_element()) {
        let is_group = node.has_tag_name("g")
            && node
                .parent()
                .is_some_and(|p| p == root || p.has_tag_name("defs"));
        if !is_group && !node.has_tag_name("symbol") {
            continue;
        }
        let Some(id) = node.attribute("id").filter(|id| !id.is_empty()) else {
            continue;
        };
        let view_box = node
            .attribute_node("viewBox")
            .or_else(|| root.attribute_node("viewBox"))
            .map(|attr| &xml[attr.range()])
            .unwrap_or("viewBox=\"0 0 24 24\"");
        let mut body = String::new();
        for child in node.children() {
            body.push_str(&xml[child.range()]);
        }
        let attrs = attributes(node);
        sheet.insert(id.to_owned(), format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" {view_box}{root_attrs}>{defs}<g{attrs}>{body}</g></svg>"#
        ));
    }
    Ok(sheet)
}

pub fn rasterize_svg_rgba(svg_xml: &str, max_dim: u32) -> Option<(Vec<u8>, u32, u32)> {
    let mut options = usvg::Options::default();
    // The default image resolver can read arbitrary file paths, even with no resources_dir.
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_str(svg_xml, &options).ok()?;
    let size = tree.size();
    let limit = max_dim.clamp(1, 512);
    let scale = limit as f32 / size.width().max(size.height());
    let w = (size.width() * scale).round().clamp(1.0, limit as f32) as u32;
    let h = (size.height() * scale).round().clamp(1.0, limit as f32) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut rgba = pixmap.take();
    unpremultiply_rgba(&mut rgba);
    Some((rgba, w, h))
}

pub fn station_slug(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    for run in name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        if !slug.is_empty() {
            slug.push('_');
        }
        slug.push_str(run);
    }
    slug.make_ascii_lowercase();
    slug
}

fn pack_path(dir: &Path, rel: &str) -> Option<PathBuf> {
    let path = Path::new(rel);
    if dir.as_os_str().is_empty()
        || rel.is_empty()
        || rel.contains(['\0', '\\'])
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let root = dir.canonicalize().ok()?;
    let file = root.join(path).canonicalize().ok()?;
    file.starts_with(root).then_some(file)
}

pub(crate) fn pack_file(dir: &Path, rel: &str) -> Option<PathBuf> {
    pack_path(dir, rel).filter(|path| path.is_file())
}

#[derive(Debug, Hash, Eq, PartialEq)]
enum Source {
    Icon(String),
    Logo(String),
    File(String),
}

#[derive(Hash, Eq, PartialEq)]
struct AtlasKey {
    source: Source,
    bucket: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct AtlasRect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

#[derive(Default)]
pub struct SvgAtlasCache {
    cache_dir: Option<PathBuf>,
    cached: HashSet<u32>,
    invalidated: HashSet<u32>,
    pack_gen: u64,
    pack_dir: PathBuf,
    icon_sheet: Option<SvgSheet>,
    radio_sheet: Option<SvgSheet>,
    radio_overrides: HashMap<String, String>,
    radio_files: HashSet<String>,
    atlas_id: Option<u32>,
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
    entries: HashMap<AtlasKey, AtlasRect>,
    warned: HashSet<String>,
}

impl SvgAtlasCache {
    pub fn with_cache(cache_dir: Option<PathBuf>, hashes: impl Iterator<Item = u32>) -> Self {
        Self { cache_dir, cached: hashes.collect(), ..Self::default() }
    }

    pub fn set_cached(&mut self, hash: u32, exists: bool) {
        if exists {
            self.cached.insert(hash);
        } else {
            self.cached.remove(&hash);
        }
        self.invalidated.insert(hash);
    }

    pub fn sync_pack(
        &mut self,
        surface: &Overlay,
        pack_dir: &Path,
        pack_gen: u64,
        icon_atlas_rel: Option<&str>,
        radio_atlas_rel: Option<&str>,
    ) {
        if let Some(dir) = &self.cache_dir {
            for hash in self.invalidated.drain() {
                if let Some(path) = dir.join(format!("{hash:08x}.png")).to_str() {
                    surface.image_release(path);
                }
            }
        }
        if self.pack_gen == pack_gen && self.pack_dir == pack_dir {
            return;
        }
        if let Some(id) = self.atlas_id.take() {
            surface.canvas_destroy(id);
        }
        let read = |rel: &str| fs::read_to_string(pack_file(pack_dir, rel)?).ok();
        let sheet = |rel: &str| parse_svg_symbol_sheet(&read(rel)?)
            .inspect_err(|err| eprintln!("viui: invalid sheet {rel}: {err}")).ok();
        let radio_atlas_rel = radio_atlas_rel.unwrap_or("assets/radio/logos.svg");
        let sheet_name = radio_atlas_rel.strip_prefix("assets/radio/");
        // Index names once so missing station logos don't cause disk probes every frame.
        let radio_files = pack_path(pack_dir, "assets/radio")
            .and_then(|path| fs::read_dir(path).ok())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|file| {
                Some(file.as_str()) != sheet_name
                    && (file.ends_with(".svg") || file.ends_with(".png"))
            })
            .collect();
        *self = Self {
            cache_dir: self.cache_dir.take(),
            cached: std::mem::take(&mut self.cached),
            pack_gen,
            pack_dir: pack_dir.to_owned(),
            icon_sheet: sheet(icon_atlas_rel.unwrap_or("assets/icons.svg")),
            radio_sheet: sheet(radio_atlas_rel),
            radio_overrides: read("assets/radio/logos.toml")
                .and_then(|s| toml::from_str(&s).ok())
                .unwrap_or_default(),
            radio_files,
            ..Self::default()
        };
    }

    pub fn icon_ids(&self) -> impl Iterator<Item = &String> {
        self.icon_sheet.iter().flat_map(|sheet| sheet.keys())
    }

    // Populate the smallest icon bucket without submitting a mesh.
    pub fn prewarm_icon(&mut self, surface: &Overlay, id: &str) -> bool {
        let key = AtlasKey { source: Source::Icon(id.to_owned()), bucket: BUCKETS[0] };
        self.ensure_entry(surface, key).is_some()
    }

    pub fn icon_count(&self) -> usize {
        self.icon_sheet.as_ref().map_or(0, SvgSheet::len)
    }

    pub fn radio_logo_count(&self) -> usize {
        self.radio_sheet.as_ref().map_or(0, SvgSheet::len)
    }

    pub fn has_icon(&self, id: &str) -> bool {
        self.icon_svg(id).is_some()
    }

    fn icon_svg(&self, id: &str) -> Option<&str> {
        self.icon_sheet.as_ref().and_then(|sheet| sheet.get(id)).map(String::as_str)
            .or_else(|| crate::help_markup::builtin_icon_svg(if id == "focus" { "special" } else { id }))
    }

    fn has_symbol(&self, id: &str) -> bool {
        self.radio_sheet
            .as_ref()
            .is_some_and(|s| s.contains_key(id))
    }

    fn radio_sources(&self, hash: u32, name: &str) -> Vec<Source> {
        if self.radio_sheet.is_none()
            && self.radio_files.is_empty()
            && self.radio_overrides.is_empty()
        {
            return Vec::new();
        }
        let key = format!("st_{hash:08x}");
        let slug = station_slug(name);
        let mut sources = Vec::new();
        for id in [&key, &slug] {
            if let Some(target) = self.radio_overrides.get(id) {
                if self.has_symbol(target) {
                    sources.push(Source::Logo(target.clone()));
                } else if target.ends_with(".svg") || target.ends_with(".png") {
                    // Bare file names are relative to logos.toml, paths to the pack root.
                    let rel = if target.contains('/') {
                        target.clone()
                    } else {
                        format!("assets/radio/{target}")
                    };
                    sources.push(Source::File(rel));
                }
            }
        }
        for id in [key.as_str(), slug.as_str(), "default"] {
            if self.has_symbol(id) {
                sources.push(Source::Logo(id.to_owned()));
            }
        }
        if !self.radio_files.is_empty() {
            let hex = format!("{hash:08x}");
            for ext in ["svg", "png"] {
                for stem in [&hex, &slug] {
                    let file = format!("{stem}.{ext}");
                    if !stem.is_empty() && self.radio_files.contains(&file) {
                        sources.push(Source::File(format!("assets/radio/{file}")));
                    }
                }
            }
        }
        sources
    }

    pub fn has_radio_logo(&self, hash: u32, name: &str) -> bool {
        (self.cache_dir.is_some() && self.cached.contains(&hash)) || self.radio_sources(hash, name)
            .into_iter()
            .any(|source| match source {
                Source::File(path) => pack_file(&self.pack_dir, &path).is_some(),
                _ => true,
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_radio_logo(
        &mut self,
        surface: &Overlay,
        hash: u32,
        name: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        tint: [f32; 4],
    ) -> bool {
        if ![x, y, w, h].into_iter().all(f32::is_finite) || w <= 0.0 || h <= 0.0 {
            return false;
        }
        if self.cached.contains(&hash)
            && let Some(dir) = &self.cache_dir
            && let Some(path) = dir.join(format!("{hash:08x}.png")).to_str()
            && surface.image(path, x, y, w, h, [1., 1., 1., tint[3]])
        {
            return true;
        }
        let rect = Rect::new(x, y, w, h);
        self.radio_sources(hash, name)
            .into_iter()
            .any(|source| match source {
                Source::File(path) if path.ends_with(".png") => pack_file(&self.pack_dir, &path)
                    .is_some_and(|file| {
                        file.to_str()
                            .is_some_and(|abs| surface.image(abs, x, y, w, h, tint))
                    }),
                Source::File(path) => self.draw_svg(surface, &path, x, y, w, h, tint),
                _ => self.draw(surface, source, rect, tint),
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_icon(
        &mut self,
        surface: &Overlay,
        id: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        tint: [f32; 4],
    ) -> bool {
        self.draw(
            surface,
            Source::Icon(id.to_owned()),
            Rect::new(x, y, w, h),
            tint,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_svg(
        &mut self,
        surface: &Overlay,
        rel_path: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        tint: [f32; 4],
    ) -> bool {
        rel_path.ends_with(".svg")
            && self.draw(
                surface,
                Source::File(rel_path.to_owned()),
                Rect::new(x, y, w, h),
                tint,
            )
    }

    fn rasterize(&self, key: &AtlasKey) -> Option<(Vec<u8>, u32, u32)> {
        let file;
        let xml = match &key.source {
            Source::Icon(id) => self.icon_svg(id)?,
            Source::Logo(id) => self.radio_sheet.as_ref()?.get(id)?,
            Source::File(rel) => {
                file = fs::read_to_string(pack_file(&self.pack_dir, rel)?).ok()?;
                &file
            }
        };
        rasterize_svg_rgba(xml, key.bucket)
    }

    fn next_rect(&self, w: u32, h: u32) -> Option<AtlasRect> {
        let (x, y) = if self.shelf_x + w > SVG_ATLAS_W {
            (0, self.shelf_y + self.shelf_h + GUTTER)
        } else {
            (self.shelf_x, self.shelf_y)
        };
        (y + h <= SVG_ATLAS_H).then_some(AtlasRect { x, y, w, h })
    }

    fn warn_once(&mut self, source: &Source, reason: &str) {
        if self.warned.len() < 32 {
            let message = format!("{source:?}: {reason}");
            if self.warned.insert(message.clone()) {
                eprintln!("viui: {message}");
            }
        }
    }

    fn ensure_entry(&mut self, surface: &Overlay, key: AtlasKey) -> Option<(u32, AtlasRect)> {
        if let Some(&rect) = self.entries.get(&key) {
            return Some((self.atlas_id?, rect));
        }
        let Some((rgba, w, h)) = self.rasterize(&key) else {
            self.warn_once(&key.source, "missing symbol or invalid SVG");
            return None;
        };
        let rect = self.next_rect(w, h).or_else(|| {
            if let Some(id) = self.atlas_id.take() {
                surface.canvas_destroy(id);
            }
            self.entries.clear();
            self.shelf_x = 0;
            self.shelf_y = 0;
            self.shelf_h = 0;
            self.next_rect(w, h)
        })?;
        if self.atlas_id.is_none() {
            self.atlas_id = surface.canvas_create(SVG_ATLAS_W, SVG_ATLAS_H);
        }
        let Some(id) = self.atlas_id else {
            self.warn_once(&key.source, "atlas creation failed");
            return None;
        };
        if !surface.canvas_update_rect(id, rect.x, rect.y, w, h, &rgba, w * 4) {
            self.warn_once(&key.source, "atlas upload failed");
            return None;
        }
        // Commit the shelf only after the host accepts the pixels.
        self.shelf_x = rect.x + w + GUTTER;
        self.shelf_h = if rect.y == self.shelf_y {
            self.shelf_h.max(h)
        } else {
            h
        };
        self.shelf_y = rect.y;
        self.entries.insert(key, rect);
        Some((id, rect))
    }

    fn draw(&mut self, surface: &Overlay, source: Source, dest: Rect, tint: [f32; 4]) -> bool {
        let Rect { x, y, w, h } = dest;
        if ![x, y, w, h].into_iter().all(f32::is_finite) || w <= 0.0 || h <= 0.0 {
            return false;
        }
        let bucket = BUCKETS
            .into_iter()
            .find(|&n| n as f32 >= w.max(h))
            .unwrap_or(512);
        let Some((id, rect)) = self.ensure_entry(surface, AtlasKey { source, bucket }) else {
            return false;
        };
        let u0 = rect.x as f32 / SVG_ATLAS_W as f32;
        let v0 = rect.y as f32 / SVG_ATLAS_H as f32;
        let u1 = (rect.x + rect.w) as f32 / SVG_ATLAS_W as f32;
        let v1 = (rect.y + rect.h) as f32 / SVG_ATLAS_H as f32;
        let [r, g, b, a] = tint;
        let vertex = |x, y, u, v| MeshVertex {
            x,
            y,
            u,
            v,
            r,
            g,
            b,
            a,
        };
        let vertices = [
            vertex(x, y, u0, v0),
            vertex(x + w, y, u1, v0),
            vertex(x + w, y + h, u1, v1),
            vertex(x, y + h, u0, v1),
        ];
        surface.draw_mesh(id, &vertices, &[0, 1, 2, 0, 2, 3]);
        true
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pengvin_mod::Utf8;
    use std::cell::RefCell;

    #[test]
    fn straight_alpha_recovers_color_and_clears_transparent_pixels() {
        let mut pixels = [17, 34, 85, 85, 0, 0, 0, 0, 3, 5, 7, 0, 10, 20, 30, 255];
        unpremultiply_rgba(&mut pixels);
        assert_eq!(
            pixels,
            [51, 102, 255, 85, 0, 0, 0, 0, 0, 0, 0, 0, 10, 20, 30, 255]
        );
    }

    #[test]
    fn extract_symbols_and_direct_groups_with_shared_defs_and_view_boxes() {
        let xml = r##"<svg viewBox="0 0 40 20" fill="url(#ink)">
            <defs>
              <linearGradient id="ink"><stop stop-color="white"/></linearGradient>
              <g id="mark"><rect width="40" height="20"/></g>
            </defs>
            <symbol id="round" viewBox="0 0 10 10"><circle cx="5" cy="5" r="5"/></symbol>
            <g id="wide" transform="translate(2 0)">
              <g id="inner"><rect width="20" height="20"/></g>
            </g>
        </svg>"##;
        let sheet = parse_svg_symbol_sheet(xml).unwrap();
        assert_eq!(sheet.len(), 3);
        assert!(sheet["wide"].contains("translate(2 0)"));
        for (id, h) in [("wide", 48), ("round", 96), ("mark", 48)] {
            assert!(sheet[id].contains("<linearGradient"));
            let (rgba, w, height) = rasterize_svg_rgba(&sheet[id], 96).unwrap();
            assert_eq!((w, height), (96, h));
            assert!(rgba.chunks_exact(4).any(|p| p == [255; 4]));
        }
        assert!(parse_svg_symbol_sheet("<svg>").is_err());
        assert!(parse_svg_symbol_sheet("<other/>").is_err());
        assert!(rasterize_svg_rgba("<broken>", 8).is_none());
        assert_eq!(rasterize_svg_rgba(&sheet["wide"], 0).unwrap().1, 1);
        assert_eq!(rasterize_svg_rgba(&sheet["round"], 900).unwrap().1, 512);
    }

    #[test]
    fn every_starter_symbol_rasterizes() {
        let icons = [
            "pistol",
            "rifle",
            "shotgun",
            "smg",
            "sniper",
            "melee",
            "throwable",
            "medkit",
            "armor",
            "radio",
            "vehicle",
            "settings",
            "star",
            "diamond",
        ];
        let logos = ["default", "st_53504f54", "off"];
        for (xml, ids) in [
            (
                include_str!("../../../addons/viui-pack-ink-blade/packs/ink-blade/assets/icons.svg"),
                &icons[..],
            ),
            (
                include_str!("../../../addons/viui-pack-survival-cross/packs/survival-cross/assets/icons.svg"),
                &icons[..],
            ),
            (
                include_str!("../../../addons/viui-pack-ink-blade/packs/ink-blade/assets/radio/logos.svg"),
                &logos[..],
            ),
            (
                include_str!("../../../addons/viui-pack-survival-cross/packs/survival-cross/assets/radio/logos.svg"),
                &logos[..],
            ),
        ] {
            let sheet = parse_svg_symbol_sheet(xml).unwrap();
            assert_eq!(sheet.len(), ids.len());
            for &id in ids {
                let (rgba, w, h) = rasterize_svg_rgba(&sheet[id], 24).unwrap();
                assert_eq!((w, h, rgba.len()), (24, 24, 24 * 24 * 4));
                assert!(rgba.chunks_exact(4).any(|p| p[3] != 0), "{id}");
                assert!(
                    rgba.chunks_exact(4)
                        .all(|p| p[3] == 0 || p[..3] == [255; 3]),
                    "{id}"
                );
            }
        }
    }

    #[test]
    fn slug_folds_only_ascii_runs() {
        assert_eq!(station_slug("Wave 103.5 FM"), "wave_103_5_fm");
        assert_eq!(station_slug("  A --_ βB /  C!!"), "a_b_c");
        assert!(station_slug("★").is_empty());
    }

    #[test]
    fn pack_paths_reject_absolute_parent_and_escaping_symlinks() {
        let root = std::env::temp_dir().join(format!("viui_paths_{}", std::process::id()));
        let dir = root.join("pack");
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(dir.join("ok.svg"), "").unwrap();
        fs::write(root.join("outside.svg"), "").unwrap();
        assert!(pack_file(&dir, "ok.svg").is_some());
        assert!(pack_file(&dir, "assets/../ok.svg").is_none());
        assert!(pack_file(&dir, "../outside.svg").is_none());
        assert!(pack_file(&dir, dir.join("ok.svg").to_str().unwrap()).is_none());
        assert!(pack_file(&dir, "..\\outside.svg").is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, dir.join("link")).unwrap();
            assert!(pack_file(&dir, "link/outside.svg").is_none());
        }
        fs::remove_dir_all(root).unwrap();
    }

    // Exercise the real Overlay wrappers without a host or GPU.
    #[derive(Default)]
    struct Calls {
        creates: Vec<(u32, u32)>,
        uploads: Vec<(u32, u32, u32, u32)>,
        destroys: Vec<u32>,
        quads: Vec<[MeshVertex; 4]>,
        images: usize,
    }

    thread_local! {
        static CALLS: RefCell<Calls> = RefCell::default();
    }

    pub(crate) fn test_overlay() -> Overlay {
        macro_rules! stub {
            ($($arg:ty),* $(; $out:ty)?) => {{
                extern "C" fn unused($(_: $arg),*) $(-> $out)? { Default::default() }
                unused
            }};
        }
        extern "C" fn create(_: usize, w: u32, h: u32) -> u32 {
            CALLS.with_borrow_mut(|calls| calls.creates.push((w, h)));
            1
        }
        extern "C" fn update(
            _: usize,
            _: u32,
            x: u32,
            y: u32,
            w: u32,
            h: u32,
            _: *const u8,
            len: usize,
            stride: u32,
        ) -> i32 {
            CALLS.with_borrow_mut(|calls| calls.uploads.push((x, y, w, h)));
            i32::from(stride == w * 4 && len == (w * h * 4) as usize)
        }
        extern "C" fn destroy(_: usize, id: u32) {
            CALLS.with_borrow_mut(|calls| calls.destroys.push(id));
        }
        unsafe extern "C" fn mesh(
            _: usize,
            _: u32,
            verts: *const MeshVertex,
            n: usize,
            _: *const u32,
            count: usize,
        ) {
            if n == 4 && count == 6 {
                // SAFETY: draw_mesh supplies n initialized vertices for this call.
                let quad = unsafe { *verts.cast::<[MeshVertex; 4]>() };
                CALLS.with_borrow_mut(|calls| calls.quads.push(quad));
            }
        }
        extern "C" fn image(
            _: usize,
            _: Utf8,
            _: f32,
            _: f32,
            _: f32,
            _: f32,
            _: f32,
            _: f32,
            _: f32,
            _: f32,
        ) -> i32 {
            CALLS.with_borrow_mut(|calls| calls.images += 1);
            1
        }
        CALLS.set(Calls::default());
        Overlay {
            size: std::mem::size_of::<Overlay>() as u32,
            ctx: 0,
            width: 1280.0,
            height: 720.0,
            canvas_create: create,
            canvas_update_rect: update,
            canvas_destroy: destroy,
            draw_mesh: mesh,
            image,
            rect: stub!(usize, f32, f32, f32, f32, f32, f32, f32, f32, f32),
            outline: stub!(usize, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32),
            line: stub!(usize, f32, f32, f32, f32, f32, f32, f32, f32, f32),
            text: stub!(usize, f32, f32, Utf8, f32, f32, f32, f32, f32, i32),
            measure: stub!(usize, Utf8, f32, *mut f32, *mut f32),
            push_clip: stub!(usize, f32, f32, f32, f32),
            pop_clip: stub!(usize),
            canvas_update: stub!(usize,u32,*const u8,usize,u32; i32),
            canvas_draw: stub!(usize,u32,f32,f32,f32,f32,f32,f32,f32,f32; i32),
            image_add: image,
            image_release: stub!(usize,Utf8; i32),
            image_load_memory: stub!(usize,u64,*const u8,usize,*mut u32,*mut u32; i32),
            image_draw_memory: stub!(usize,u64,f32,f32,f32,f32,f32,f32,f32,f32,i32; i32),
            image_release_memory: stub!(usize,u64; i32),
            canvas_draw_add: stub!(usize,u32,f32,f32,f32,f32,f32,f32,f32,f32; i32),
            circle: stub!(usize, f32, f32, f32, f32, f32, f32, f32, f32),
            triangle: stub!(usize, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32),
            rect_gradient: stub!(usize, f32, f32, f32, f32, *const [f32; 4]),
        }
    }

    #[test]
    fn help_symbols_fall_back_only_when_pack_symbol_is_missing() {
        let surface = test_overlay();
        let mut cache = SvgAtlasCache::default();
        for id in ["fuel", "health", "stamina", "focus"] {
            assert!(cache.has_icon(id));
            assert!(cache.draw_icon(&surface, id, 0., 0., 23., 23., [1.; 4]));
        }
        assert!(!cache.draw_icon(&surface, "unlisted", 0., 0., 23., 23., [1.; 4]));
        let custom = crate::help_markup::builtin_icon_svg("bath").unwrap();
        cache.icon_sheet = Some(SvgSheet::from([("fuel".into(), custom.into())]));
        assert_eq!(cache.icon_svg("fuel"), Some(custom));
    }

    #[test]
    fn one_canvas_reuses_buckets_and_resets_on_reload() {
        let surface = test_overlay();
        let mut cache = SvgAtlasCache::default();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../addons/viui-pack-ink-blade/packs/ink-blade");
        cache.sync_pack(&surface, &dir, 1, None, None);
        assert_eq!((cache.icon_count(), cache.radio_logo_count()), (14, 3));
        for w in [18.0, 24.0, 25.0] {
            assert!(cache.draw_icon(&surface, "radio", 4.0, 5.0, w, w, [0.5; 4]));
        }
        cache.sync_pack(&surface, &dir, 1, None, None);
        assert!(cache.draw_radio_logo(&surface, 0, "Off", 0.0, 0.0, 18.0, 18.0, [1.0; 4]));
        cache.sync_pack(&surface, &dir, 2, Some("../invalid.svg"), None);
        assert_eq!(cache.icon_count(), 0);
        assert!(cache.entries.is_empty());
        CALLS.with_borrow(|c| {
            assert_eq!(c.creates, [(2048, 1024)]);
            assert_eq!(c.destroys, [1]);
            assert_eq!(
                c.uploads,
                [(0, 0, 24, 24), (26, 0, 32, 32), (60, 0, 24, 24)]
            );
            assert_eq!(c.quads.len(), 4);
            let v = c.quads[2][2];
            assert_eq!(
                (v.x, v.y, v.u, v.v),
                (29.0, 30.0, 58.0 / 2048.0, 32.0 / 1024.0)
            );
            assert_eq!([v.r, v.g, v.b, v.a], [0.5; 4]);
        });
    }

    #[test]
    fn shelves_wrap_and_recycle_without_a_second_live_canvas() {
        let surface = test_overlay();
        let mut cache = SvgAtlasCache::default();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../addons/viui-pack-survival-cross/packs/survival-cross");
        cache.sync_pack(&surface, &dir, 1, None, None);
        for id in ["star", "diamond", "radio", "armor", "medkit"] {
            assert!(cache.draw_icon(&surface, id, 0., 0., 384., 384., [1.; 4]));
        }
        assert!(cache.draw_icon(&surface, "vehicle", 0., 0., 512., 512., [1.; 4]));
        assert!(cache.draw_icon(&surface, "rifle", 0., 0., 512., 512., [1.; 4]));
        assert!(cache.draw_icon(&surface, "shotgun", 0., 0., 512., 512., [1.; 4]));
        assert!(cache.draw_icon(&surface, "pistol", 0., 0., 512., 512., [1.; 4]));
        assert_eq!(cache.entries.len(), 1);
        CALLS.with_borrow(|c| {
            assert_eq!(c.creates.len(), 2);
            assert_eq!(c.destroys, [1]);
            assert_eq!(c.uploads[5], (0, 386, 512, 512));
            assert_eq!(c.uploads[8], (0, 0, 512, 512));
        });
    }

    #[test]
    fn radio_priority_and_standalone_fallbacks() {
        let surface = test_overlay();
        let mut cache = SvgAtlasCache::default();
        let dir = std::env::temp_dir().join(format!("viui_stations_{}", std::process::id()));
        let radio = dir.join("assets/radio");
        fs::create_dir_all(&radio).unwrap();
        fs::write(
            radio.join("logos.toml"),
            "st_00000042 = 'alt'\nwave = 'special.svg'",
        )
        .unwrap();
        fs::write(
            radio.join("custom.svg"),
            r#"<svg><symbol id="alt"/><symbol id="st_00000042"/>
            <g id="wave"/><symbol id="default"/></svg>"#,
        )
        .unwrap();
        for name in ["00000042.svg", "wave.svg", "00000042.png", "wave.png"] {
            fs::write(radio.join(name), "broken").unwrap();
        }
        cache.sync_pack(&surface, &dir, 1, None, Some("assets/radio/custom.svg"));
        let paths = cache.radio_sources(0x42, "Wave");
        assert_eq!(
            paths,
            [
                Source::Logo("alt".into()),
                Source::File("assets/radio/special.svg".into()),
                Source::Logo("st_00000042".into()),
                Source::Logo("wave".into()),
                Source::Logo("default".into()),
                Source::File("assets/radio/00000042.svg".into()),
                Source::File("assets/radio/wave.svg".into()),
                Source::File("assets/radio/00000042.png".into()),
                Source::File("assets/radio/wave.png".into()),
            ]
        );
        cache.sync_pack(&surface, &dir, 2, None, None);
        assert!(cache.has_radio_logo(0x42, "Wave"));
        assert!(!cache.has_radio_logo(1, "Missing"));
        assert!(cache.draw_radio_logo(&surface, 0x42, "Wave", 0., 0., 18., 18., [1.; 4]));
        CALLS.with_borrow(|c| assert_eq!(c.images, 1));
        fs::write(radio.join("wave.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 2"><rect width="4" height="2"/></svg>"#).unwrap();
        assert!(cache.draw_radio_logo(&surface, 0x42, "Wave", 0., 0., 18., 18., [1.; 4]));
        cache.cache_dir = Some(dir.clone());
        cache.cached.insert(0x42);
        assert!(cache.draw_radio_logo(&surface, 0x42, "Wave", 0., 0., 18., 18., [1.; 4]));
        CALLS.with_borrow(|c| {
            assert_eq!(c.images, 2);
            assert_eq!(c.uploads, [(0, 0, 24, 12)]);
        });
        fs::remove_dir_all(dir).unwrap();
    }
}

//! Passive title-plane crops. Native transparency is already composited by the host.
use crate::render::Rect;
use crate::state::RadioSnapshot;
use crate::svg_atlas::SvgAtlasCache;
use crate::vehicle_menu::{VehicleMenuSnapshot, VehicleMenuTab, valid_rect};
use crate::host::{Host, LogLevel};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    hash: u32,
    texture: u64,
    generation: u64,
    node: usize,
    crop: [u32; 4],
}

fn crop(r: Rect, (w, h): (u32, u32)) -> Option<[u32; 4]> {
    if !valid_rect(r) {
        return None;
    }
    let axis = |p: f32, len: f32, limit: u32| {
        let start = (p.ceil() as u32).min(limit).saturating_add(4);
        let end = ((p + len).floor() as u32).min(limit).saturating_sub(4);
        end.checked_sub(start)
            .filter(|&n| n > 0)
            .map(|n| (start, n))
    };
    let (x, width) = axis(r.x, r.w, w)?;
    let (y, height) = axis(r.y, r.h, h)?;
    Some([x, y, width, height])
}

fn target(menu: &VehicleMenuSnapshot, radio: &RadioSnapshot, extent: (u32, u32)) -> Option<Target> {
    if menu.tab != VehicleMenuTab::Radio {
        return None;
    }
    let id = menu.centered_cell?;
    let c = menu
        .cells
        .iter()
        .find(|c| c.id == id && c.centered && c.texture_key != 0)?;
    let r = c.effective_rect;
    let v = menu.viewport;
    if !v.contains(r.x, r.y) || !v.contains(r.x + r.w, r.y + r.h) {
        return None;
    }
    // Even matching playing and tuned hashes cannot identify a browsing carousel cell.
    let hash = menu.carousel_station(radio)?;
    Some(Target {
        hash,
        texture: c.texture_key,
        generation: menu.generation,
        node: c.node_ptr,
        crop: crop(menu.screen(r, extent.0 as f32, extent.1 as f32), extent)?,
    })
}

fn valid_pixels(w: u32, h: u32, rgba: &[u8]) -> bool {
    if (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        != Some(rgba.len())
    {
        return false;
    }
    let mut visible = rgba.chunks_exact(4).filter(|p| p[3] > 8);
    let Some(first) = visible.next() else {
        return false;
    };
    visible.any(|p| (0..3).any(|i| p[i].abs_diff(first[i]) > 6))
}

const MASK_VERSION: &str = "circle_v1";

fn apply_circular_mask(w: u32, h: u32, rgba: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let side = w.min(h);
    if side == 0 || (w as usize).checked_mul(h as usize)?.checked_mul(4)? != rgba.len() {
        return None;
    }
    let (left, top) = ((w - side) / 2, (h - side) / 2);
    let radius = side as f32 * 0.5;
    let mut out = Vec::with_capacity(side as usize * side as usize * 4);
    for y in 0..side {
        let dy = y as f32 + 0.5 - radius;
        for x in 0..side {
            let dx = x as f32 + 0.5 - radius;
            // Keep the one-pixel transition inside the circle.
            let coverage = (radius.max(1.) - dx.hypot(dy)).clamp(0., 1.);
            let i = ((y + top) as usize * w as usize + (x + left) as usize) * 4;
            out.extend_from_slice(&rgba[i..i + 3]);
            out.push((rgba[i + 3] as f32 * coverage).round() as u8);
        }
    }
    Some((side, side, out))
}

fn write_png(dir: &Path, t: Target, rgba: Vec<u8>) -> io::Result<()> {
    let [_, _, w, h] = t.crop;
    let (w, h, rgba) = apply_circular_mask(w, h, &rgba)
        .filter(|(w, h, data)| valid_pixels(*w, *h, data))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "empty or invalid logo crop"))?;
    fs::create_dir_all(dir)?;
    let path = dir.join(format!("{:08x}.png", t.hash));
    let tmp = path.with_extension(format!("png.{}.tmp", std::process::id()));
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.add_text_chunk("texture".into(), t.texture.to_string())?;
    encoder.add_text_chunk("mask_version".into(), MASK_VERSION.into())?;
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&rgba)?;
    writer.finish()?;
    // A stale temporary symlink must never redirect a write outside the cache.
    use std::io::Write;
    let mut file = File::create_new(&tmp)?;
    if let Err(e) = file.write_all(&bytes) {
        fs::remove_file(&tmp)?;
        return Err(e);
    }
    drop(file);
    if let Err(e) = fs::rename(&tmp, path) {
        fs::remove_file(&tmp)?;
        return Err(e);
    }
    Ok(())
}

fn read_valid_cached_texture(path: &Path) -> Option<u64> {
    let mut reader = png::Decoder::new(BufReader::new(File::open(path).ok()?))
        .read_info()
        .ok()?;
    let info = reader.info();
    let (w, h) = (info.width, info.height);
    if w == 0
        || w != h
        || info.color_type != png::ColorType::Rgba
        || info.bit_depth != png::BitDepth::Eight
        || info.animation_control.is_some()
    {
        return None;
    }
    let text = &info.uncompressed_latin1_text;
    if !text
        .iter()
        .any(|t| t.keyword == "mask_version" && t.text == MASK_VERSION)
    {
        return None;
    }
    let texture = text
        .iter()
        .find(|t| t.keyword == "texture")?
        .text
        .parse()
        .ok()?;
    let size = reader.output_buffer_size()?;
    if size > png::Limits::default().bytes {
        return None;
    }
    let mut buf = vec![0; size];
    reader.next_frame(&mut buf).ok()?;
    reader.finish().ok()?;
    valid_pixels(w, h, &buf).then_some(texture)
}

pub struct RadioLogos {
    dir: PathBuf,
    cached: BTreeMap<u32, Option<u64>>,
    checked: Option<Instant>,
    previous: Option<Target>,
    pending: Option<(u32, Target)>,
    seq: u32,
    requested: Option<Instant>,
    writing: Option<(Target, JoinHandle<io::Result<()>>)>,
}

impl RadioLogos {
    pub fn new(dir: PathBuf) -> Self {
        let mut cached = BTreeMap::new();
        if let Ok(files) = fs::read_dir(&dir) {
            for file in files.flatten() {
                let path = file.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str())
                    && let Some(hex) = name.strip_suffix(".png")
                    && let Ok(hash) = u32::from_str_radix(hex, 16)
                    && hex == format!("{hash:08x}")
                    && path.is_file()
                    && let Some(tex) = read_valid_cached_texture(&path)
                {
                    cached.insert(hash, Some(tex));
                }
            }
        }
        Self {
            dir,
            cached,
            checked: None,
            previous: None,
            pending: None,
            seq: 0,
            requested: None,
            writing: None,
        }
    }

    pub fn atlas(&self) -> SvgAtlasCache {
        SvgAtlasCache::with_cache(Some(self.dir.clone()), self.cached.keys().copied())
    }

    pub fn finish(&mut self, atlas: &mut SvgAtlasCache) -> io::Result<()> {
        if let Some((t, job)) = self.writing.take() {
            job.join()
                .map_err(|_| io::Error::other("logo worker failed"))??;
            self.cached.insert(t.hash, Some(t.texture));
            atlas.set_cached(t.hash, true);
        }
        Ok(())
    }

    pub fn command(
        &mut self,
        host: &Host,
        atlas: &mut SvgAtlasCache,
        action: &str,
    ) -> Result<String, String> {
        if !matches!(action, "clear" | "status") {
            return Err("expected status or clear".into());
        }
        self.finish(atlas).map_err(|e| e.to_string())?;
        if action == "clear" {
            if self.pending.take().is_some() && let Some(gpu) = host.capture() {
                gpu.card_grab_request_cropped(0, None);
            }
            self.previous = None;
            for hash in self.cached.keys().copied().collect::<Vec<_>>() {
                if let Err(e) = fs::remove_file(self.dir.join(format!("{hash:08x}.png")))
                    && e.kind() != io::ErrorKind::NotFound
                {
                    return Err(e.to_string());
                }
                self.cached.remove(&hash);
                atlas.set_cached(hash, false);
            }
        }
        let hashes: Vec<_> = self.cached.keys().map(|h| format!("{h:08x}")).collect();
        Ok(serde_json::json!({"count":hashes.len(),"hashes":hashes}).to_string())
    }

    pub fn tick(
        &mut self,
        host: &Host,
        menu: Option<&VehicleMenuSnapshot>,
        radio: &RadioSnapshot,
        atlas: &mut SvgAtlasCache,
    ) {
        if self
            .writing
            .as_ref()
            .is_some_and(|(_, job)| job.is_finished())
            && let Err(e) = self.finish(atlas)
        {
            host.log(LogLevel::Warn, &format!("viui: logo capture: {e}"))
        }
        let Some(gpu) = host.capture() else { return };
        let current = menu.and_then(|m| target(m, radio, gpu.card_grab_last_extent()?));
        let stable = current == self.previous;
        self.previous = current;
        let age = self.requested.map(|s| s.elapsed()).unwrap_or(Duration::MAX);
        if let Some((seq, t)) = self.pending {
            if current != Some(t) || age > Duration::from_secs(2) {
                gpu.card_grab_request_cropped(0, None);
                self.pending = None;
            } else if gpu.card_grab_has_ready()
                && let Some((id, w, h, actual, rgba)) = gpu.card_grab_take_cropped()
                && id == seq
            {
                self.pending = None;
                if actual == Some(t.crop) && [w, h] == t.crop[2..] && valid_pixels(w, h, &rgba) {
                    let dir = self.dir.clone();
                    match thread::Builder::new().spawn(move || write_png(&dir, t, rgba)) {
                        Ok(job) => self.writing = Some((t, job)),
                        Err(err) => host.log(LogLevel::Warn, &format!("viui: logo worker unavailable ({err})")),
                    }
                }
            }
            return;
        }
        let Some(t) = current else { return };
        if !stable {
            self.checked = None;
        }
        if !stable || self.writing.is_some() || age < Duration::from_millis(350) {
            return;
        }
        if self
            .cached
            .get(&t.hash)
            .is_some_and(|key| key.is_none_or(|k| k == t.texture))
        {
            if self
                .checked
                .is_some_and(|s| s.elapsed() < Duration::from_secs(2))
            {
                return;
            }
            self.checked = Some(Instant::now());
            if self.dir.join(format!("{:08x}.png", t.hash)).is_file() {
                return;
            }
            self.cached.remove(&t.hash);
            atlas.set_cached(t.hash, false);
        }
        self.seq = self.seq.wrapping_add(1).max(1);
        self.pending = Some((self.seq, t));
        self.requested = Some(Instant::now());
        gpu.card_grab_request_cropped(self.seq, Some(t.crop));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clamped_inset() {
        assert_eq!(
            crop(Rect::new(-8., 3., 100., 99.), (60, 70)),
            Some([4, 7, 52, 59])
        );
        assert_eq!(crop(Rect::new(0., 0., 8., 60.), (60, 70)), None);
        assert_eq!(crop(Rect::new(f32::NAN, 0., 20., 60.), (60, 70)), None);
        assert!(!valid_pixels(2, 2, &[255; 16]));
        assert!(!valid_pixels(2, 2, &[0; 16]));
        assert!(!valid_pixels(2, 2, &[1; 12]));
    }
    #[test]
    fn only_a_unique_settled_catalog_station_can_be_captured() {
        let mut menu = crate::vehicle_menu::tests::snapshot(VehicleMenuTab::Radio);
        let mut radio = RadioSnapshot::default();
        let extent = (1280, 720);
        assert!(target(&menu, &radio, extent).is_none());
        let station = crate::state::RadioStationEntry {
            hash: 42,
            name: menu.title.clone(),
            index: 6,
        };
        radio.stations.push(station.clone());
        radio.playing_hash = Some(42);
        radio.tuned_hash = Some(42);
        assert!(target(&menu, &radio, extent).is_none());
        menu.carousel_hash = Some(42);
        menu.title = "Translated name".into();
        let t = target(&menu, &radio, extent).unwrap();
        assert_eq!(t.hash, 42);
        assert_eq!(t.crop, [608, 28, 64, 64]);
        menu.cells[menu.centered_cell.unwrap() - 1].texture_key += 1;
        assert_ne!(target(&menu, &radio, extent), Some(t));
        radio.stations.push(station);
        assert!(target(&menu, &radio, extent).is_none());
        radio.stations.pop();
        menu.centered_cell = None;
        assert!(target(&menu, &radio, extent).is_none());
    }

    #[test]
    fn circular_mask_crops_both_axes_and_preserves_source_alpha() {
        for (w, h) in [(7, 5), (5, 7)] {
            let pixels: Vec<_> = (0..w * h).flat_map(|i| [i as u8, 4, 8, 121]).collect();
            let (width, height, out) = apply_circular_mask(w, h, &pixels).unwrap();
            assert_eq!((width, height), (5, 5));
            for i in [0, 4, 20, 24] {
                assert_eq!(out[i * 4 + 3], 0);
            }
            assert_eq!(&out[48..52], &[17, 4, 8, 121]);
            assert_eq!(out[4], if w == 7 { 2 } else { 6 });
            assert!((1..121).contains(&out[7]));
        }
        assert!(apply_circular_mask(0, 0, &[]).is_none());
        assert!(apply_circular_mask(3, 3, &[0; 35]).is_none());
    }

    #[test]
    fn rejects_unmasked_and_corrupt_frames() {
        let temp = crate::test_support::TempDir::new("viui-invalid");
        let path = temp.path().join("invalid.png");
        for version in [None, Some("legacy"), Some(MASK_VERSION)] {
            let mut bytes = Vec::new();
            let mut enc = png::Encoder::new(&mut bytes, 2, 2);
            enc.set_color(png::ColorType::Rgba);
            enc.add_text_chunk("texture".into(), "123".into()).unwrap();
            if let Some(v) = version {
                enc.add_text_chunk("mask_version".into(), v.into()).unwrap();
            }
            let mut writer = enc.write_header().unwrap();
            writer
                .write_image_data(&[0, 0, 0, 255, 255, 255, 255, 255].repeat(2))
                .unwrap();
            writer.finish().unwrap();
            if version == Some(MASK_VERSION) {
                let idat = bytes.windows(4).position(|w| w == b"IDAT").unwrap();
                bytes[idat + 4] ^= 0xff;
            }
            fs::write(&path, bytes).unwrap();
            assert_eq!(read_valid_cached_texture(&path), None);
        }
    }

    #[test]
    fn round_trip() {
        let temp = crate::test_support::TempDir::uncreated("viui-logos");
        let dir = temp.path().to_path_buf();
        let t = Target {
            hash: 42,
            texture: 123,
            generation: 1,
            node: 0,
            crop: [0, 0, 2, 2],
        };
        let pixels = [0, 0, 0, 255, 255, 255, 255, 255].repeat(2);
        write_png(&dir, t, pixels.clone()).unwrap();
        let cache = RadioLogos::new(dir.clone());
        assert_eq!(cache.cached[&42], Some(123));
        assert!(cache.atlas().has_radio_logo(42, ""));
        let path = dir.join("0000002a.png");
        let mut reader = png::Decoder::new(BufReader::new(File::open(&path).unwrap()))
            .read_info()
            .unwrap();
        let mut bytes = [0; 16];
        reader.next_frame(&mut bytes).unwrap();
        assert_eq!(
            bytes.as_slice(),
            apply_circular_mask(2, 2, &pixels).unwrap().2
        );
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}

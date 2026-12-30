//! Hybrid GPU Overlay + dirty-cached RGBA8 canvas widget renderer.
//!
//! Uses PengVIn 0.3.1's GPU-accelerated `Overlay` primitives (rounded rects, outlines, 4-corner
//! gradients, circles, clip rects) for sleek modern panels, plus optional `ab_glyph` TTF rasterization
//! cached onto streaming RGBA8 canvases when a theme pack supplies a custom `.ttf`/`.otf` font.

use std::collections::HashMap;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use pengvin_mod::overlay::{MeshVertex, Overlay};

use crate::theme::{ColorRgba, ResolvedTheme};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn from_array(a: [f32; 4]) -> Self {
        Self {
            x: a[0],
            y: a[1],
            w: a[2],
            h: a[3],
        }
    }

    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

pub(crate) const DISPLAY: &str = "__viui_display__";
const DISPLAY_BYTES: &[u8] = include_bytes!("../packs/survival-cross/assets/NotoSans-CondensedMedium.ttf");

fn font_px(px: f32) -> u32 {
    px.round().clamp(10.0, 120.0) as u32
}

const FONT_ATLAS_W: u32 = 2048;
const FONT_ATLAS_H: u32 = 1024;

#[derive(Clone, Copy)]
struct AtlasGlyphRect {
    x: u32,
    y: u32,
    // Logical extents stay invariant when atlas resolution changes.
    w: u32,
    h: u32,
    samples: u32,
}

/// Single shelf-packed RGBA8 atlas text renderer for custom theme pack `.ttf`/`.otf` fonts.
/// Keeps total GPU canvas usage to 1 canvas so image/brush packs never hit `MAX_CANVASES = 64`.
pub struct CustomFontCache {
    display: FontVec,
    font: Option<FontVec>,
    prewarmed: Vec<FontVec>,
    named_fonts: HashMap<String, FontVec>,
    atlas_id: Option<u32>,
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
    repack: bool,
    compact: bool,
    repacked_last_frame: bool,
    labels: HashMap<(String, String, u32), AtlasGlyphRect>,
}

impl Default for CustomFontCache {
    fn default() -> Self {
        Self {
            display: FontVec::try_from_vec(DISPLAY_BYTES.to_vec()).expect("bundled display face"),
            font: None,
            prewarmed: Vec::new(),
            named_fonts: HashMap::new(),
            atlas_id: None,
            shelf_x: 0,
            shelf_y: 0,
            shelf_h: 0,
            repack: false,
            compact: false,
            repacked_last_frame: false,
            labels: HashMap::new(),
        }
    }
}

impl CustomFontCache {
    #[cfg(test)]
    pub(crate) fn has_display_label(&self, label: &str, size: f32) -> bool {
        self.labels.contains_key(&(DISPLAY.into(), label.into(), font_px(size)))
    }

    /// Updates the loaded TTF font whenever the active pack changes, releasing the atlas canvas.
    pub fn reset_pack(&mut self, surface: &Overlay, bytes: Option<&[u8]>) {
        self.prewarmed.clear();
        if let Some(id) = self.atlas_id.take() {
            surface.canvas_destroy(id);
        }
        self.labels.clear();
        self.repack = false;
        self.compact = false;
        self.repacked_last_frame = false;
        self.named_fonts.clear();
        self.shelf_x = 0;
        self.shelf_y = 0;
        self.shelf_h = 0;
        self.font = bytes.and_then(|b| FontVec::try_from_vec(b.to_vec()).ok());
    }

    // Luau chooses aliases at runtime. Match the actual bytes so a pack can use any
    // alias without accidentally binding a different file with the same name.
    pub fn prewarm(&mut self, bytes: Vec<u8>) -> bool {
        if self.named_fonts.values().any(|font| font.font_data() == bytes) {
            return true;
        }
        let Ok(font) = FontVec::try_from_vec(bytes) else {
            return false;
        };
        self.prewarmed.push(font);
        true
    }

    /// Loads or replaces a named TTF/OTF font alias (used by Luau `viui.fonts.load`).
    pub fn load_named_font(&mut self, alias: &str, bytes: &[u8]) -> bool {
        if alias == DISPLAY {
            return false;
        }
        if self.named_fonts.contains_key(alias) {
            return true;
        }
        let font = if let Some(i) = self.prewarmed.iter().position(|f| f.font_data() == bytes) {
            self.prewarmed.swap_remove(i)
        } else if let Ok(font) = FontVec::try_from_vec(bytes.to_vec()) {
            font
        } else {
            return false;
        };
        self.named_fonts.insert(alias.to_owned(), font);
        true
    }

    /// Returns `true` if `alias` is already loaded.
    pub fn has_named_font(&self, alias: &str) -> bool {
        self.named_fonts.contains_key(alias)
    }

    fn face(&self, alias: &str) -> Option<&FontVec> {
        if alias == DISPLAY {
            Some(&self.display)
        } else {
            self.named_fonts.get(alias).or(self.font.as_ref())
        }
    }

    /// Distance from a Display quad's left edge to its first visible stroke.
    /// Include the same logical padding as layout_line at both atlas densities.
    pub fn display_bearing(&self, label: &str, size: f32) -> f32 {
        let scale = self.display.as_scaled(font_px(size) as f32);
        label
            .chars()
            .next()
            .map_or(0., |c| 2. + scale.h_side_bearing(scale.glyph_id(c)))
    }

    // Never recycle pixels referenced by meshes already submitted this frame.
    // If even 1x cannot fit, use the host fallback until the next frame and
    // repack at logical resolution on the same canvas.
    pub fn begin_frame(&mut self) {
        let full = std::mem::take(&mut self.repack);
        // If a single frame exceeds even the compact atlas, keep the
        // resident labels and use the host fallback until demand subsides.
        if full && !self.repacked_last_frame {
            self.labels.clear();
            self.shelf_x = 0;
            self.shelf_y = 0;
            self.shelf_h = 0;
            self.compact = true;
        }
        self.repacked_last_frame = full;
    }

    fn place(&self, alias: &str, w: u32, h: u32) -> Option<AtlasGlyphRect> {
        let supersample = alias == DISPLAY && !self.compact;
        for samples in (1..=if supersample { 2 } else { 1 }).rev() {
            let (width, height) = (w * samples + 2, h * samples + 2);
            if width > FONT_ATLAS_W {
                continue;
            }
            let (x, y) = if self.shelf_x + width > FONT_ATLAS_W {
                (0, self.shelf_y + self.shelf_h + 2)
            } else {
                (self.shelf_x, self.shelf_y)
            };
            // Leave a quarter of the atlas for late, dynamic labels at 1x.
            let limit = if samples == 2 {
                FONT_ATLAS_H * 3 / 4
            } else {
                FONT_ATLAS_H
            };
            if y + height <= limit {
                return Some(AtlasGlyphRect { x, y, w, h, samples });
            }
        }
        None
    }

    /// Measures text width and height using the named TTF font (or fallback overlay font).
    pub fn measure_named(
        &self,
        surface: &Overlay,
        alias: &str,
        text: &str,
        px_height: f32,
    ) -> (f32, f32) {
        let Some(font) = self.face(alias) else {
            let scale = (px_height / 18.0).clamp(0.45, 4.0);
            return surface.measure(text, scale);
        };
        let (w, h) = layout_line(font, text, font_px(px_height) as f32, |_| {});
        (w as f32, h as f32)
    }

    /// Draws `text` aligned (`0` = left, `1` = center, `2` = right) with a named TTF font.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_aligned(
        &mut self,
        surface: &Overlay,
        alias: &str,
        x: f32,
        y: f32,
        text: &str,
        px_height: f32,
        color: ColorRgba,
        align: i32,
    ) {
        if text.is_empty() {
            return;
        }
        let Some(font) = self.face(alias) else {
            let scale = (px_height / 18.0).clamp(0.45, 4.0);
            surface.text(x, y, text, scale, color.to_array(), align);
            return;
        };

        let key_px = font_px(px_height);
        let key = (alias.to_owned(), text.to_owned(), key_px);
        if !self.labels.contains_key(&key) {
            let (w, h) = layout_line(font, text, key_px as f32, |_| {});
            if let Some(rect) = self.place(alias, w, h) {
                let rgba = rasterize_ttf_line(font, text, key_px as f32, rect.samples);
                let (width, height) = (w * rect.samples, h * rect.samples);
                if self.atlas_id.is_none() {
                    self.atlas_id = surface.canvas_create(FONT_ATLAS_W, FONT_ATLAS_H);
                }
                if let Some(id) = self.atlas_id
                    && surface.canvas_update_rect(id, rect.x, rect.y, width, height, &rgba, width * 4)
                {
                    if rect.y != self.shelf_y {
                        self.shelf_h = 0;
                    }
                    self.shelf_y = rect.y;
                    self.shelf_x = rect.x + width + 2;
                    self.shelf_h = self.shelf_h.max(height);
                    self.labels.insert(key.clone(), rect);
                }
            } else {
                self.repack = true;
            }
        }

        if let (Some(atlas_id), Some(&rect)) = (self.atlas_id, self.labels.get(&key)) {
            let draw_x = match align {
                1 => x - rect.w as f32 * 0.5,
                2 => x - rect.w as f32,
                _ => x,
            };
            let u0 = rect.x as f32 / FONT_ATLAS_W as f32;
            let v0 = rect.y as f32 / FONT_ATLAS_H as f32;
            let u1 = (rect.x + rect.w * rect.samples) as f32 / FONT_ATLAS_W as f32;
            let v1 = (rect.y + rect.h * rect.samples) as f32 / FONT_ATLAS_H as f32;
            let c = color.to_array();
            let verts = [
                MeshVertex { x: draw_x, y, u: u0, v: v0, r: c[0], g: c[1], b: c[2], a: c[3] },
                MeshVertex { x: draw_x + rect.w as f32, y, u: u1, v: v0, r: c[0], g: c[1], b: c[2], a: c[3] },
                MeshVertex { x: draw_x + rect.w as f32, y: y + rect.h as f32, u: u1, v: v1, r: c[0], g: c[1], b: c[2], a: c[3] },
                MeshVertex { x: draw_x, y: y + rect.h as f32, u: u0, v: v1, r: c[0], g: c[1], b: c[2], a: c[3] },
            ];
            surface.draw_mesh(atlas_id, &verts, &[0, 1, 2, 0, 2, 3]);
        } else {
            let scale = (px_height / 18.0).clamp(0.45, 4.0);
            surface.text(x, y, text, scale, color.to_array(), align);
        }
    }

    /// Draws `text` using the pack's custom TTF font if loaded, otherwise falls back to PengVIn's
    /// GPU overlay font.
    pub fn draw_heading(
        &mut self,
        surface: &Overlay,
        x: f32,
        y: f32,
        text: &str,
        px_height: f32,
        color: ColorRgba,
    ) {
        self.draw_text_aligned(surface, "__default__", x, y, text, px_height, color, 0);
    }
}

// Include the same padding, kerning and rounded bounds for measuring and uploading.
fn layout_line(font: &FontVec, text: &str, px: f32, mut emit: impl FnMut(ab_glyph::Glyph)) -> (u32, u32) {
    let scale = PxScale::from(px);
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent();
    let line_h = (scaled.ascent() - scaled.descent()).ceil().max(px) as u32 + 4;

    let mut caret = 2.0_f32;
    let mut prev = None;

    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            caret += scaled.kern(p, gid);
        }
        let g = gid.with_scale_and_position(scale, ab_glyph::point(caret, ascent + 2.0));
        caret += scaled.h_advance(gid);
        prev = Some(gid);
        emit(g);
    }

    let w = (caret.ceil() as u32 + 4).clamp(4, 1024);
    let h = line_h.clamp(4, 128);
    (w, h)
}

fn rasterize_ttf_line(font: &FontVec, text: &str, px: f32, samples: u32) -> Vec<u8> {
    let mut glyphs = Vec::with_capacity(text.len());
    let (w, h) = layout_line(font, text, px, |mut g| {
        let factor = samples as f32;
        g.scale.x *= factor;
        g.scale.y *= factor;
        g.position.x *= factor;
        g.position.y *= factor;
        glyphs.push(g);
    });
    let (w, h) = (w * samples, h * samples);
    let mut rgba = vec![0u8; (w * h * 4) as usize];

    for g in glyphs {
        if let Some(outlined) = font.outline_glyph(g) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| {
                let px_x = bounds.min.x as i32 + gx as i32;
                let px_y = bounds.min.y as i32 + gy as i32;
                if px_x >= 0 && px_y >= 0 && (px_x as u32) < w && (px_y as u32) < h {
                    let idx = ((px_y as u32 * w + px_x as u32) * 4) as usize;
                    let a = (cov.clamp(0.0, 1.0) * 255.0).round() as u8;
                    if a > rgba[idx + 3] {
                        rgba[idx] = 255;
                        rgba[idx + 1] = 255;
                        rgba[idx + 2] = 255;
                        rgba[idx + 3] = a;
                    }
                }
            });
        }
    }

    rgba
}

/// Draws a sleek panel card with drop shadow, rounded fill, top accent gradient strip, and header.
pub fn draw_panel_shell(
    surface: &Overlay,
    fonts: &mut CustomFontCache,
    rect: Rect,
    title: &str,
    subtitle: &str,
    theme: &ResolvedTheme,
) {
    draw_panel_shell_ex(surface, fonts, rect, title, subtitle, theme, true);
}

/// Draws a panel header/shell, optionally omitting the opaque background card, shadow, and border
/// when `show_bg` is `false` (frameless mode).
pub fn draw_panel_shell_ex(
    surface: &Overlay,
    fonts: &mut CustomFontCache,
    rect: Rect,
    title: &str,
    subtitle: &str,
    theme: &ResolvedTheme,
    show_bg: bool,
) {
    if show_bg {
        let r = theme.corner_radius;
        // Soft outer drop shadow.
        surface.rect(
            rect.x + 3.0,
            rect.y + 5.0,
            rect.w,
            rect.h,
            [0.0, 0.0, 0.0, 0.42],
            r + 2.0,
        );
        // Main panel card.
        surface.rect(rect.x, rect.y, rect.w, rect.h, theme.surface_bg.to_array(), r);
        // Subtle header gradient band.
        let grad = [
            theme.accent.with_alpha(0.22).to_array(),
            theme.accent.with_alpha(0.04).to_array(),
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
        ];
        surface.rect_gradient(rect.x + 1.0, rect.y + 1.0, (rect.w - 2.0).max(0.0), 48.0, &grad);
        // Border.
        surface.outline(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            theme.surface_border.to_array(),
            r,
            1.25,
        );
    }

    // Top accent bar.
    surface.rect(
        rect.x + 10.0,
        rect.y + 1.0,
        (rect.w - 20.0).max(0.0),
        2.5,
        theme.accent.to_array(),
        1.2,
    );

    if !show_bg {
        fonts.draw_heading(
            surface,
            rect.x + 15.5,
            rect.y + 12.5,
            title,
            18.0,
            ColorRgba::new(0.0, 0.0, 0.0, 0.80),
        );
    }
    fonts.draw_heading(surface, rect.x + 14.0, rect.y + 11.0, title, 18.0, theme.text_primary);
    if !subtitle.is_empty() {
        if !show_bg {
            surface.text(
                rect.x + rect.w - 12.5,
                rect.y + 15.5,
                subtitle,
                0.78,
                [0.0, 0.0, 0.0, 0.80],
                2,
            );
        }
        surface.text(
            rect.x + rect.w - 14.0,
            rect.y + 14.0,
            subtitle,
            0.78,
            theme.text_muted.to_array(),
            2,
        );
    }
    surface.line(
        rect.x + 12.0,
        rect.y + 39.0,
        rect.x + rect.w - 12.0,
        rect.y + 39.0,
        theme.surface_border.with_alpha(if show_bg { 0.75 } else { 0.45 }).to_array(),
        1.0,
    );
}

/// Draws a rounded interactive button with active/hover/disabled states.
pub fn draw_button(
    surface: &Overlay,
    rect: Rect,
    label: &str,
    active: bool,
    hovered: bool,
    enabled: bool,
    theme: &ResolvedTheme,
) {
    let r = (theme.corner_radius * 0.65).clamp(4.0, 12.0);
    let bg = if !enabled {
        theme.surface_alt.with_alpha(0.35)
    } else if active {
        if hovered {
            theme.accent.with_alpha(0.38)
        } else {
            theme.accent.with_alpha(0.24)
        }
    } else if hovered {
        theme.accent_soft
    } else {
        theme.surface_alt
    };
    let border = if !enabled {
        theme.surface_border.with_alpha(0.35)
    } else if active || hovered {
        theme.accent
    } else {
        theme.surface_border
    };
    let text_col = if !enabled {
        theme.text_muted.with_alpha(0.55)
    } else if active {
        theme.text_primary
    } else {
        theme.text_primary.with_alpha(0.92)
    };

    surface.rect(rect.x, rect.y, rect.w, rect.h, bg.to_array(), r);
    surface.outline(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        border.to_array(),
        r,
        if active || hovered { 1.4 } else { 1.0 },
    );

    // Small status indicator pip on the left when active.
    if active && enabled {
        surface.circle(
            rect.x + 10.0,
            rect.y + rect.h * 0.5,
            3.5,
            theme.accent.to_array(),
            0.0,
        );
    }

    surface.text(
        rect.x + rect.w * 0.5 + if active { 4.0 } else { 0.0 },
        rect.y + rect.h * 0.5 - 7.5,
        label,
        0.84,
        text_col.to_array(),
        1,
    );
}

/// Draws a labeled horizontal slider track (`norm` in `0.0..=1.0`).
pub fn draw_slider(
    surface: &Overlay,
    rect: Rect,
    label: &str,
    value_text: &str,
    norm: f32,
    hovered: bool,
    fill_color: ColorRgba,
    theme: &ResolvedTheme,
) {
    let t = norm.clamp(0.0, 1.0);
    surface.text(
        rect.x,
        rect.y,
        label,
        0.80,
        theme.text_muted.to_array(),
        0,
    );
    surface.text(
        rect.x + rect.w,
        rect.y,
        value_text,
        0.80,
        theme.text_primary.to_array(),
        2,
    );

    let track_y = rect.y + 18.0;
    let track_h = 8.0;
    surface.rect(
        rect.x,
        track_y,
        rect.w,
        track_h,
        theme.surface_alt.to_array(),
        4.0,
    );
    let fill_w = (rect.w * t).max(if t > 0.0 { 6.0 } else { 0.0 });
    if fill_w > 0.0 {
        surface.rect(rect.x, track_y, fill_w, track_h, fill_color.to_array(), 4.0);
    }
    let knob_x = rect.x + rect.w * t;
    let knob_r = if hovered { 7.0 } else { 5.5 };
    surface.circle(knob_x, track_y + track_h * 0.5, knob_r, theme.text_primary.to_array(), 0.0);
    surface.circle(knob_x, track_y + track_h * 0.5, knob_r, fill_color.to_array(), 1.5);
}

/// Draws a color swatch square.
pub fn draw_swatch(
    surface: &Overlay,
    rect: Rect,
    color: ColorRgba,
    selected: bool,
    hovered: bool,
    theme: &ResolvedTheme,
) {
    surface.rect(rect.x, rect.y, rect.w, rect.h, color.to_array(), 5.0);
    let border = if selected {
        theme.text_primary
    } else if hovered {
        theme.accent
    } else {
        theme.surface_border
    };
    surface.outline(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        border.to_array(),
        5.0,
        if selected { 2.2 } else { 1.1 },
    );
}

/// Draws a subtle themed pointer reticle when editing HUD boxes.
pub fn draw_editor_cursor(surface: &Overlay, x: f32, y: f32, theme: &ResolvedTheme) {
    surface.circle(x, y, 5.0, theme.accent.with_alpha(0.30).to_array(), 0.0);
    surface.circle(x, y, 5.0, theme.accent.to_array(), 1.5);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PackPrewarmer, svg_atlas::{SvgAtlasCache, tests::test_overlay}, theme::PackManager};

    #[test]
    fn display_is_independent_of_pack_fonts_and_has_tabular_digits() {
        let surface = test_overlay();
        let mut cache = CustomFontCache::default();
        assert!(!cache.load_named_font(DISPLAY, DISPLAY_BYTES));
        assert!(cache.load_named_font(&format!("luau:{DISPLAY}"), DISPLAY_BYTES));
        cache.reset_pack(&surface, None);
        assert!(cache.named_fonts.is_empty());
        for digit in '0'..='9' {
            assert_eq!(cache.measure_named(&surface, DISPLAY, &digit.to_string(), 40.0),
                       cache.measure_named(&surface, DISPLAY, "0", 40.0));
        }
    }

    #[test]
    fn measured_dimensions_match_atlas_at_clamps_and_fractional_sizes() {
        let surface = test_overlay();
        let mut cache = CustomFontCache::default();
        for size in [1.0, 17.7, 85.0, 200.0] {
            let measured = cache.measure_named(&surface, DISPLAY, "Resume", size);
            cache.draw_text_aligned(&surface, DISPLAY, 0., 0., "Resume", size,
                ColorRgba::new(1., 1., 1., 1.), 0);
            let r = cache.labels[&(DISPLAY.into(), "Resume".into(), font_px(size))];
            assert_eq!(measured, (r.w as f32, r.h as f32));
        }
    }

    #[test]
    fn display_supersampling_respects_shelves_and_preserves_live_quads() {
        let surface = test_overlay();
        let mut cache = CustomFontCache::default();
        for label in ["Resume", "Save Game", "SETTINGS", "WEAPONS"] {
            cache.draw_text_aligned(
                &surface,
                DISPLAY,
                0.,
                0.,
                label,
                56.,
                ColorRgba::new(1., 1., 1., 1.),
                0,
            );
            let r = cache.labels[&(DISPLAY.into(), label.into(), 56)];
            assert_eq!(r.samples, 2);
            assert!(r.x + 2 * r.w <= FONT_ATLAS_W && r.y + 2 * r.h <= FONT_ATLAS_H);
            let rgba = rasterize_ttf_line(&cache.display, label, 56., 2);
            assert_eq!(rgba.len(), (r.w * r.h * 16) as usize);
            assert!(rgba.chunks_exact(4).any(|p| p[3] == 255));
        }
        assert_eq!(cache.place(DISPLAY, 1024, 128).unwrap().samples, 1);
        assert_eq!(cache.place("pack", 90, 30).unwrap().samples, 1);
        cache.shelf_y = FONT_ATLAS_H - 80;
        assert_eq!(cache.place(DISPLAY, 90, 40).unwrap().samples, 1);
        cache.shelf_y = FONT_ATLAS_H;
        cache.draw_text_aligned(
            &surface,
            DISPLAY,
            0.,
            0.,
            "Extra",
            34.,
            ColorRgba::new(1., 1., 1., 1.),
            0,
        );
        assert!(cache.repack && cache.has_display_label("Resume", 56.));
        let id = cache.atlas_id;
        cache.begin_frame();
        assert_eq!(cache.atlas_id, id);
        assert!(cache.labels.is_empty());
        assert_eq!(cache.place(DISPLAY, 90, 40).unwrap().samples, 1);
        cache.draw_text_aligned(
            &surface,
            DISPLAY,
            0.,
            0.,
            "Resident",
            34.,
            ColorRgba::new(1., 1., 1., 1.),
            0,
        );
        cache.repack = true;
        cache.begin_frame();
        assert!(cache.has_display_label("Resident", 34.));
    }

    #[test]
    fn palette_and_layout_edits_keep_font_and_svg_resources() {
        let root = std::env::temp_dir().join(format!("viui_cache_{}", std::process::id()));
        let mut packs = PackManager::new(root);
        let mut prewarm = PackPrewarmer::default();
        let mut atlas = SvgAtlasCache::default();
        let surface = test_overlay();
        let mut sync = |packs: &PackManager| {
            let p = packs.active_pack();
            atlas.sync_pack(&surface, &p.dir, packs.generation(), None, None);
            prewarm.sync(&surface, &p.manifest.id, packs.generation(), &p.dir, &atlas)
        };
        assert!(sync(&packs));
        let generation = packs.generation();
        packs.active_pack_mut().theme.accent = "#ABCDEFFF".into();
        packs.active_pack_mut().layout.snap_step = 4.;
        packs.save_active_pack().unwrap();
        assert_eq!(packs.generation(), generation);
        assert!(!sync(&packs));
        assert!(packs.select_next_pack());
        assert!(sync(&packs));
    }
}

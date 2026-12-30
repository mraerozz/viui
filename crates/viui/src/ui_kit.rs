//! Shared drawing and sizing for the built-in Pause, Settings and Quick Select views.
use std::borrow::Cow;

use crate::render::{CustomFontCache, DISPLAY, Rect};
use crate::theme::{ColorRgba, ResolvedTheme};
use pengvin_mod::overlay::{MeshVertex, Overlay};

#[derive(Clone, Copy)]
pub struct EditorialGrid {
    pub scale: f32,
    pub content_x: f32,
    pub content_w: f32,
}

impl EditorialGrid {
    pub fn new(vw: f32, vh: f32) -> Self {
        let scale = (vh / 720.).clamp(0.75, 2.5);
        let content_w = (vw - 128. * scale)
            .min(1152. * scale)
            .max(640.0_f32.min(vw - 32.));
        Self {
            scale,
            content_x: (vw - content_w) * 0.5,
            content_w,
        }
    }

    pub fn dismissal(self, vh: f32) -> Rect {
        let footer = self.footer(vh);
        let w = 144. * self.scale;
        Rect::new(footer.x + footer.w - w, footer.y, w, footer.h)
    }

    pub fn footer(self, vh: f32) -> Rect {
        Rect::new(
            self.content_x,
            vh - 70. * self.scale,
            self.content_w,
            36. * self.scale,
        )
    }
}

pub enum Scrim {
    Pause { reading_edge: f32 },
    Settings,
    Wheel,
}

pub fn draw_directional_scrim(ov: &Overlay, theme: &ResolvedTheme, style: Scrim) {
    let (w, h) = (ov.width, ov.height);
    let color = |a| theme.surface_bg.with_alpha(a).to_array();
    if let Scrim::Pause { reading_edge } = style {
        let stops = pause_stops(w, reading_edge);
        for &[(x, a), (end, b)] in stops.array_windows() {
            if end > x {
                ov.rect_gradient(x, 0., end - x, h, &[color(a), color(b), color(b), color(a)]);
            }
        }
        return;
    }
    // A continuous vertex mesh avoids stacked translucent rings. Keep the wheel's
    // mid-radius clear because its native image nodes are behind the GPU overlay.
    const N: u32 = 24;
    let mut vertices = Vec::with_capacity(((N + 1) * (N + 1)) as usize);
    let mut indices = Vec::with_capacity((N * N * 6) as usize);
    for y in 0..=N {
        for x in 0..=N {
            let (u, v) = (x as f32 / N as f32, y as f32 / N as f32);
            let d = ((u - 0.5) * w / h.max(1.)).hypot(v - 0.5);
            let a = match style {
                Scrim::Settings => 0.96 - 0.09 * d.min(1.) - 0.34 * (d - 0.87).clamp(0., 1.),
                Scrim::Wheel => {
                    let radial = 0.66 * ((d - 0.31) * 4.5).clamp(0., 1.);
                    // Protect the centered switcher and bottom bindings in bright scenes.
                    let edge = ((v - 0.5).abs() - 0.31) * 15.;
                    let scene = radial.max(edge.clamp(0., 0.87) * (1. - (u - 0.5).abs() * 0.45));
                    // Taper the scrim gently across bottom-left medicine shortcuts.
                    let foot = ((v - 0.75) * 12.).clamp(0., 1.) * ((0.45 - u) * 10.).clamp(0., 1.);
                    scene * (1. - 0.35 * foot)
                }
                Scrim::Pause { .. } => unreachable!(),
            };
            let [r, g, b, a] = color(a);
            vertices.push(MeshVertex {
                x: u * w,
                y: v * h,
                u: 0.,
                v: 0.,
                r,
                g,
                b,
                a,
            });
            if x < N && y < N {
                let i = y * (N + 1) + x;
                let j = i + N + 1;
                indices.extend_from_slice(&[i, i + 1, j + 1, i, j + 1, j]);
            }
        }
    }
    ov.draw_mesh(0, &vertices, &indices);
}

// Round shared boundaries once. On wide screens the reading edge can be well
// inside the scene, and a second pane must still keep its full protection.
fn pause_stops(w: f32, reading_edge: f32) -> [(f32, f32); 5] {
    let edge = reading_edge.round().min(w);
    let fade = (w * 0.44).max(edge + w * 0.075).round().min(w);
    [
        (0., 0.95),
        (edge, 0.94),
        ((edge + (fade - edge) * 0.45).round(), 0.46),
        (fade, 0.14),
        (w, 0.08),
    ]
}

pub fn wash(t: &ResolvedTheme) -> ColorRgba {
    let c = t.surface_alt;
    ColorRgba::new(c.r + 0.047, c.g + 0.047, c.b + 0.043, 1.)
}

pub fn disabled(t: &ResolvedTheme) -> ColorRgba {
    let c = t.text_muted;
    ColorRgba::new(c.r * 0.88, c.g * 0.88, c.b * 0.88, 1.)
}

pub const BONE: ColorRgba = ColorRgba::new(242. / 255., 239. / 255., 232. / 255., 1.);
const INK: ColorRgba = ColorRgba::new(17. / 255., 17. / 255., 16. / 255., 1.);
const RECESSED: ColorRgba = ColorRgba::new(31. / 255., 31. / 255., 29. / 255., 1.);
const PARENT_INK: ColorRgba = ColorRgba::new(216. / 255., 213. / 255., 205. / 255., 1.);
pub(crate) const ACTIVE_ROW: ColorRgba = ColorRgba::new(52. / 255., 50. / 255., 44. / 255., 1.);
const HOVER_ROW: ColorRgba = ColorRgba::new(1., 1., 1., 7. / 255.);
const SAND: ColorRgba = ColorRgba::new(214. / 255., 183. / 255., 125. / 255., 1.);
const CONTROL: ColorRgba = ColorRgba::new(137. / 255., 134. / 255., 126. / 255., 1.);

fn wayfinding_quad(r: Rect, c: ColorRgba) -> [MeshVertex; 4] {
    let cut = (r.h * 0.32).min(r.w * 0.5);
    [
        (r.x, r.y),
        (r.x + r.w, r.y),
        (r.x + r.w - cut, r.y + r.h),
        (r.x, r.y + r.h),
    ]
    .map(|(x, y)| MeshVertex {
        x,
        y,
        u: 0.,
        v: 0.,
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    })
}

pub fn draw_wayfinding_bar(ov: &Overlay, r: Rect, color: ColorRgba) {
    ov.draw_mesh(0, &wayfinding_quad(r, color), &[0, 1, 2, 0, 2, 3]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailState {
    Focused,
    Parent,
    Idle,
    Subdued,
    Disabled,
}

impl RailState {
    fn colors(self, t: &ResolvedTheme) -> (Option<ColorRgba>, ColorRgba) {
        match self {
            Self::Focused => (Some(BONE), INK),
            Self::Parent => (Some(RECESSED), PARENT_INK),
            Self::Idle => (None, t.text_primary),
            Self::Subdued => (None, t.text_primary.with_alpha(0.45)),
            Self::Disabled => (None, disabled(t)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LeftRail {
    pub bounds: Rect,
    pub scale: f32,
}

impl LeftRail {
    pub fn new(grid: EditorialGrid, h: f32) -> Self {
        let scale = grid.scale.min(h / 720.).min(grid.content_w / 850.);
        let y = (h - 720. * scale) * 0.5 + 104. * scale;
        Self {
            bounds: Rect::new(grid.content_x, y, 224. * scale, 386. * scale),
            scale,
        }
    }

    pub fn pitch(self) -> f32 {
        48. * self.scale
    }
    pub fn inset(self) -> f32 {
        14. * self.scale
    }

    pub fn row(self, i: usize) -> Rect {
        let r = self.bounds;
        // Round the origin and common height separately so fractional pitches
        // never change the bar height. The stripe shares both mesh endpoints.
        let y = (r.y + self.pitch() * i as f32).round();
        Rect::new(r.x, y, r.w, (40. * self.scale).round())
    }

    pub fn draw(
        self,
        ov: &Overlay,
        fonts: &mut CustomFontCache,
        t: &ResolvedTheme,
        r: Rect,
        label: &str,
        state: RailState,
        hero: bool,
    ) {
        let (bar, ink) = state.colors(t);
        if let Some(fill) = bar {
            draw_wayfinding_bar(ov, r, fill);
            if state == RailState::Parent {
                ov.rect(r.x.round(), r.y, 2., r.h, SAND.to_array(), 0.);
            }
        }
        let text = Rect::new(
            r.x + self.inset(),
            r.y,
            r.w - self.inset() * 2. - 6. * self.scale,
            r.h,
        );
        let px = if hero { 56. } else { 34. } * self.scale;
        let width = fonts.measure_named(ov, DISPLAY, label, px).0.max(1.);
        let size = (px * (text.w / width).min(1.)).max(23. * self.scale);
        let bearing = fonts.display_bearing(label, size);
        let aligned = Rect {
            x: text.x - bearing,
            w: text.w + bearing,
            ..text
        };
        display(ov, fonts, aligned, label, size, ink, 0);
    }
}

pub fn draw_hairline(ov: &Overlay, x: f32, y: f32, width: f32, t: &ResolvedTheme) {
    ov.rect(x.round(), y.round(), width, 1., t.surface_border.to_array(), 0.);
}

pub fn draw_setting_row(ov: &Overlay, row: Rect, focused: bool, hover: bool) {
    if focused || hover {
        let fill = if focused { ACTIVE_ROW } else { HOVER_ROW };
        ov.rect(row.x, row.y, row.w, row.h, fill.to_array(), 0.);
        if focused {
            ov.rect(row.x, row.y, 3., row.h, BONE.to_array(), 0.);
        }
    }
}

pub fn draw_left_accent_rail(ov: &Overlay, r: Rect, t: &ResolvedTheme) {
    ov.rect(r.x, r.y, 2., r.h, t.accent.to_array(), 0.);
}

pub fn ellipsize(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> Cow<'_, str> {
    if measure(text) <= width {
        return Cow::Borrowed(text);
    }
    // The host atlas has an ASCII period but no ellipsis glyph.
    let mut clipped = String::with_capacity(text.len() + 3);
    if measure("...") > width {
        return Cow::Borrowed("");
    }
    let (mut lo, mut hi) = (0, text.len());
    while lo < hi {
        let mid = text.ceil_char_boundary(lo + (hi - lo).div_ceil(2));
        clipped.clear();
        clipped.push_str(&text[..mid]);
        clipped.push_str("...");
        if measure(&clipped) <= width {
            lo = mid;
        } else {
            hi = text.floor_char_boundary(mid - 1);
        }
    }
    clipped.clear();
    clipped.push_str(&text[..lo]);
    clipped.push_str("...");
    Cow::Owned(clipped)
}

// The host measures a line box including '[' and the descender of 'g'.
// Inter switches atlases above 1.05x. Allow for the measured ink of
// mixed-case rows and the shorter utility caps in the resulting atlas.
fn ink_scale(base: f32, target: f32, coverage: f32) -> f32 {
    (target / (if base > 0. { base } else { 16. } * coverage)).clamp(0.25, 16.)
}

pub fn body_scale(ov: &Overlay, height: f32) -> f32 {
    let s = EditorialGrid::new(ov.width, ov.height).scale;
    let coverage = if height <= 13.5 * s { 0.72 } else { 0.90 };
    ink_scale(ov.measure("Hg", 1.).1, height, coverage)
}

pub fn figure_scale(ov: &Overlay, height: f32) -> f32 {
    ink_scale(ov.measure("Hg", 1.).1, height, 0.76)
}

fn anchor(r: Rect, align: i32) -> f32 {
    r.x + r.w * align as f32 * 0.5
}

pub fn body(ov: &Overlay, r: Rect, label: &str, px: f32, c: ColorRgba, align: i32) {
    if label.is_empty() || r.w <= 0. {
        return;
    }
    let scale = body_scale(ov, px);
    let normalized;
    let label = if label.contains('—') {
        normalized = label.replace('—', "–");
        &normalized
    } else {
        label
    };
    let text = ellipsize(label, r.w, |s| ov.measure(s, scale).0);
    let h = ov.measure(&text, scale).1;
    ov.text(
        anchor(r, align),
        r.y + (r.h - h) * 0.5,
        &text,
        scale,
        c.to_array(),
        align,
    );
}

pub fn display(
    ov: &Overlay,
    fonts: &mut CustomFontCache,
    r: Rect,
    label: &str,
    px: f32,
    c: ColorRgba,
    align: i32,
) {
    let text = ellipsize(label, r.w.min(1023.), |s| {
        fonts.measure_named(ov, DISPLAY, s, px).0
    });
    let h = fonts.measure_named(ov, DISPLAY, &text, px).1;
    fonts.draw_text_aligned(
        ov,
        DISPLAY,
        anchor(r, align),
        r.y + (r.h - h) * 0.5,
        &text,
        px,
        c,
        align,
    );
}

const KEY_PX: f32 = 13.5;

pub fn draw_keycap(ov: &Overlay, r: Rect, key: &str, s: f32, t: &ResolvedTheme) {
    ov.outline(
        r.x,
        r.y,
        r.w,
        r.h,
        t.text_muted.with_alpha(0.58).to_array(),
        1.,
        1.,
    );
    // These arrow glyphs are absent from both Inter atlas styles.
    let (dx, dy) = match key {
        "↑" => (0., -1.),
        "↓" => (0., 1.),
        "←" => (-1., 0.),
        "→" => (1., 0.),
        _ => return body(ov, r, key, KEY_PX * s, t.text_primary, 1),
    };
    let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
    let (tip_x, tip_y) = (x + dx * 5. * s, y + dy * 5. * s);
    let c = t.text_primary.to_array();
    ov.line(x - dx * 5. * s, y - dy * 5. * s, tip_x, tip_y, c, 1.4 * s);
    for side in [-1., 1.] {
        ov.line(
            tip_x,
            tip_y,
            x + dy * 4. * s * side,
            y - dx * 4. * s * side,
            c,
            1.4 * s,
        );
    }
}

/// Returns each shortcut's actual hit area. A pair of bindings shares a single label.
pub fn draw_footer_legend<const N: usize>(
    ov: &Overlay,
    r: Rect,
    s: f32,
    t: &ResolvedTheme,
    entries: [(&str, &str, &str); N],
) -> [Rect; N] {
    draw_hairline(ov, r.x, r.y - 7. * s, r.w, t);
    let pitch = r.w / N as f32;
    std::array::from_fn(|i| {
        let cell = Rect::new(r.x + i as f32 * pitch, r.y, pitch, r.h);
        draw_shortcut(ov, cell, s, t, entries[i]);
        cell
    })
}

pub fn draw_shortcut(
    ov: &Overlay,
    cell: Rect,
    s: f32,
    t: &ResolvedTheme,
    (first, second, label): (&str, &str, &str),
) {
    let mut x = cell.x;
    for key in [first, second] {
        if key.is_empty() {
            continue;
        }
        let w = (ov.measure(key, body_scale(ov, KEY_PX * s)).0 + 12. * s).max(24. * s);
        draw_keycap(
            ov,
            Rect::new(x, cell.y + (cell.h - 23. * s) * 0.5, w, 23. * s),
            key,
            s,
            t,
        );
        x += w + 5. * s;
    }
    let label_rect = Rect::new(x + 3. * s, cell.y, (cell.x + cell.w - x - 8. * s).max(0.), cell.h);
    body(ov, label_rect, label, 13. * s, t.text_muted, 0);
}

fn toggle_geometry(r: Rect, s: f32, on: bool) -> (Rect, Rect) {
    let track = Rect::new(r.x + r.w - 34. * s, r.y + r.h * 0.5 - 8. * s, 34. * s, 16. * s);
    let thumb = Rect::new(
        track.x + if on { 21. } else { 3. } * s,
        track.y + 3. * s,
        10. * s,
        10. * s,
    );
    (track, thumb)
}

pub fn draw_toggle(ov: &Overlay, r: Rect, s: f32, on: bool, enabled: bool, t: &ResolvedTheme) {
    let (track, thumb) = toggle_geometry(r, s, on);
    let edge = if !enabled {
        disabled(t)
    } else if on {
        SAND
    } else {
        CONTROL
    };
    ov.rect(track.x, track.y, track.w, track.h, INK.to_array(), 3. * s);
    ov.outline(
        track.x,
        track.y,
        track.w,
        track.h,
        edge.to_array(),
        3. * s,
        1.5 * s,
    );
    if on {
        ov.rect(
            thumb.x,
            thumb.y,
            thumb.w,
            thumb.h,
            if enabled { BONE } else { edge }.to_array(),
            1. * s,
        );
    } else {
        ov.outline(
            thumb.x,
            thumb.y,
            thumb.w,
            thumb.h,
            edge.to_array(),
            1. * s,
            2. * s,
        );
    }
}

const SLIDER_READOUT: f32 = 48.;

/// The returned track also defines the pointer mapping, excluding the numeric readout.
pub fn draw_editorial_slider(
    ov: &Overlay,
    r: Rect,
    s: f32,
    t: &ResolvedTheme,
    norm: f32,
    value: &str,
    enabled: bool,
) -> Rect {
    let readout = (SLIDER_READOUT * s).min(r.w * 0.43);
    let track = Rect::new(r.x + 5. * s, r.y, (r.w - readout - 16. * s).max(1.), r.h);
    let cy = r.y + r.h * 0.5;
    let x = track.x + norm.clamp(0., 1.) * track.w;
    let c = if enabled { t.text_primary } else { disabled(t) };
    let half = 1.5 * s;
    ov.rect(
        track.x,
        cy - half - 1.,
        track.w,
        2. * half + 2.,
        INK.to_array(),
        0.,
    );
    ov.rect(track.x, cy - half, track.w, 2. * half, CONTROL.to_array(), 0.);
    ov.rect(
        track.x,
        cy - half,
        x - track.x,
        2. * half,
        if enabled { SAND } else { c }.to_array(),
        0.,
    );
    let d = 5.5 * s;
    let thumb = if enabled { BONE } else { c };
    ov.triangle(x - d, cy, x, cy - d, x + d, cy, thumb.to_array());
    ov.triangle(x - d, cy, x + d, cy, x, cy + d, thumb.to_array());
    body(
        ov,
        Rect::new(r.x + r.w - readout, r.y, readout, r.h),
        value,
        14. * s,
        c,
        2,
    );
    track
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[test]
    fn bounded_grid_keeps_the_same_reading_width_on_ultrawide() {
        for (w, h, s, x) in [
            (1280., 720., 1., 64.),
            (1920., 1080., 1.5, 96.),
            (2560., 1440., 2., 128.),
            (3440., 1440., 2., 568.),
        ] {
            let g = EditorialGrid::new(w, h);
            assert_eq!((g.content_x, g.content_w, g.scale), (x, 1152. * s, s));
            assert_eq!(g.content_x * 2. + g.content_w, w);
        }
    }

    #[test]
    fn rail_colors_geometry_and_visible_sizes_are_shared() {
        let t = crate::theme::ThemePack::editorial().resolve();
        assert_eq!(RailState::Focused.colors(&t), (Some(BONE), INK));
        assert_eq!(RailState::Parent.colors(&t), (Some(RECESSED), PARENT_INK));
        assert_eq!(RailState::Subdued.colors(&t).1.a, 0.45);
        let mut ov = crate::svg_atlas::tests::test_overlay();
        let mut fonts = CustomFontCache::default();
        for (w, h) in [(1280., 720.), (1920., 1080.), (2560., 1440.), (3440., 1440.)] {
            ov.width = w;
            ov.height = h;
            let grid = EditorialGrid::new(w, h);
            let rail = LeftRail::new(grid, h);
            let s = rail.scale;
            assert_eq!(rail.bounds.x, grid.content_x);
            assert_eq!(rail.row(1).y - rail.row(0).y, 48. * s);
            for (label, state) in [
                ("Resume", RailState::Focused),
                ("Accessibility", RailState::Parent),
                ("Save Game", RailState::Focused),
                ("Gameplay", RailState::Parent),
            ] {
                let hero = label == "Resume";
                rail.draw(&ov, &mut fonts, &t, rail.row(0), label, state, hero);
                assert!(fonts.has_display_label(label, if hero { 56. } else { 34. } * s));
            }
            assert!((body_scale(&ov, 14. * s) * 16. * 0.90 / s - 14.).abs() < 0.1);
            assert!((body_scale(&ov, 12. * s) * 16. * 0.72 / s - 12.).abs() < 0.1);
            let stops = pause_stops(w, rail.bounds.x + rail.bounds.w);
            assert!(stops[1].1 >= 0.92 && stops[3].0 <= w * 0.45 && stops[3].1 <= 0.15);
            assert!(stops.windows(2).all(|p| p[0].1 > p[1].1 && p[0].0 < p[1].0));
        }
    }

    #[test]
    fn focused_setting_owns_the_only_bright_stripe_and_hover_stays_quiet() {
        thread_local! {
            static FILLS: std::cell::RefCell<Vec<(Rect, [f32; 4])>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        extern "C" fn record(
            _: usize, x: f32, y: f32, w: f32, h: f32, r: f32, g: f32, b: f32, a: f32, _: f32,
        ) {
            FILLS.with_borrow_mut(|fills| fills.push((Rect::new(x, y, w, h), [r, g, b, a])));
        }
        let mut ov = crate::svg_atlas::tests::test_overlay();
        ov.rect = record;
        let t = crate::theme::ThemePack::editorial().resolve();
        let mut fonts = CustomFontCache::default();
        let row = Rect::new(312., 146., 566., 44.);
        draw_setting_row(&ov, row, false, false);
        assert!(FILLS.take().is_empty());
        draw_setting_row(&ov, row, false, true);
        assert_eq!(FILLS.take(), [(row, HOVER_ROW.to_array())]);
        for hover in [true, false] {
            draw_setting_row(&ov, row, true, hover);
            assert_eq!(FILLS.take(), [
                (row, ACTIVE_ROW.to_array()),
                (Rect { w: 3., ..row }, BONE.to_array()),
            ]);
        }
        assert!(luminance(ACTIVE_ROW) > 2. * luminance(RECESSED));
        for (w, h) in [(1230., 692.), (1366., 768.), (1920., 1080.), (3440., 1440.)] {
            let rail = LeftRail::new(EditorialGrid::new(w, h), h);
            let parent = rail.row(2);
            assert_eq!(parent.h, rail.row(0).h);
            assert_eq!((parent.y.fract(), parent.h.fract()), (0., 0.));
            rail.draw(&ov, &mut fonts, &t, parent, "Gameplay", RailState::Parent, false);
            let stripe = Rect { x: parent.x.round(), w: 2., ..parent };
            assert_eq!(FILLS.take(), [(stripe, SAND.to_array())]);
            assert_eq!(wayfinding_quad(parent, RECESSED)[3].y, stripe.y + stripe.h);
        }
    }

    #[test]
    fn one_indexed_quad_covers_the_entire_fractional_bar() {
        thread_local! {
            static BARS: std::cell::RefCell<Vec<(u32, usize, Vec<u32>)>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        extern "C" fn record(
            _: usize,
            id: u32,
            _: *const MeshVertex,
            n: usize,
            indices: *const u32,
            len: usize,
        ) {
            // SAFETY: Overlay::draw_mesh lends the index slice for this callback.
            let indices = unsafe { std::slice::from_raw_parts(indices, len) };
            BARS.with_borrow_mut(|bars| bars.push((id, n, indices.to_vec())));
        }
        let mut ov = crate::svg_atlas::tests::test_overlay();
        ov.draw_mesh = record;
        let r = Rect::new(12.375, 4.25, 218.5, 39.5);
        draw_wayfinding_bar(&ov, r, BONE);
        assert_eq!(BARS.take(), [(0, 4, vec![0, 1, 2, 0, 2, 3])]);
        let q = wayfinding_quad(r, BONE);
        assert_eq!(q.len(), 4);
        assert_eq!(
            q.map(|v| (v.x, v.y)),
            [
                (r.x, r.y),
                (r.x + r.w, r.y),
                (r.x + r.w - r.h * 0.32, r.y + r.h),
                (r.x, r.y + r.h)
            ]
        );
    }

    pub(crate) fn luminance(c: ColorRgba) -> f32 {
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }

    #[test]
    fn visible_ink_matches_host_atlas_metrics_at_720p() {
        // At 720p Inter's base line box is 14px. The next atlas has a
        // 13px Esc, 14px Q, 15px utility and 18px mixed-case row at 1.333x.
        let mut ov = crate::svg_atlas::tests::test_overlay();
        extern "C" fn line_box(_: usize, _: pengvin_mod::Utf8, scale: f32, _: *mut f32, h: *mut f32) {
            // SAFETY: Overlay::measure supplies a writable f32 for the line height.
            unsafe {
                *h = 14. * scale;
            }
        }
        ov.measure = line_box;
        let visible = |size, ink| body_scale(&ov, size) * ink / 1.333;
        assert!((11.0..=12.8).contains(&visible(12., 13.)));
        assert!((11.0..=12.8).contains(&visible(12., 14.)));
        assert!((12.0..=15.0).contains(&visible(13., 15.)));
        assert!((13.0..=15.1).contains(&visible(14., 18.)));
    }

    #[test]
    fn slider_and_toggle_contrast_survives_the_focus_wash() {
        let t = crate::theme::ThemePack::editorial().resolve();
        for bg in [INK, t.surface_alt, wash(&t)] {
            for c in [CONTROL, SAND, BONE] {
                assert!((luminance(c) + 0.05) / (luminance(bg) + 0.05) >= 3.5);
            }
        }
        let r = Rect::new(0., 0., 224., 40.);
        let (track, off) = toggle_geometry(r, 1., false);
        let (_, on) = toggle_geometry(r, 1., true);
        assert!(off.x + off.w < track.x + track.w * 0.5 && on.x > track.x + track.w * 0.5);
        assert!((44.0..=52.).contains(&SLIDER_READOUT));
    }

    #[test]
    fn ellipsis_respects_measured_unicode_boundaries() {
        let measure = |s: &str| s.chars().count() as f32;
        assert_eq!(ellipsize("Ångström", 6., measure), "Ång...");
        assert_eq!(ellipsize("短", 0., measure), "");
    }
}

//! Pixel-center rasterization in output coordinates. RGBA storage is straight
//! alpha. Only source-over composition uses premultiplied components.
use viui_core::host::draw::MeshVertex as V;

pub type Bounds = [f32; 4]; // left, top, right, bottom
pub fn intersect(a: Bounds, b: Bounds) -> Bounds {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}
pub fn valid(vertices: &[V], indices: &[u32]) -> bool {
    !indices.is_empty()
        && indices.len().is_multiple_of(3)
        && indices.iter().all(|&i| (i as usize) < vertices.len())
        && vertices.iter().all(|v| {
            [v.x, v.y, v.u, v.v, v.r, v.g, v.b, v.a]
                .into_iter()
                .all(f32::is_finite)
        })
}
#[derive(Clone, Debug)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub bytes: Vec<u8>,
}
impl Pixels {
    pub fn len(w: u32, h: u32) -> Option<usize> {
        let n = w.checked_mul(h)?.checked_mul(4)?;
        (n > 0 && n <= 64 * 1024 * 1024).then_some(n as usize)
    }
    pub fn new(w: u32, h: u32) -> Option<Self> {
        let len = Self::len(w, h)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        bytes.resize(len, 0);
        Some(Self { w, h, bytes })
    }
    pub fn patch(&mut self, [x, y, w, h]: [u32; 4], src: &[u8], stride: u32) -> bool {
        if w == 0
            || h == 0
            || x.checked_add(w).is_none_or(|n| n > self.w)
            || y.checked_add(h).is_none_or(|n| n > self.h)
        {
            return false;
        }
        let row = (w * 4) as usize;
        let stride = stride as usize;
        if stride < row || (h as usize - 1) * stride + row > src.len() {
            return false;
        }
        for j in 0..h as usize {
            let offset = (((y + j as u32) * self.w + x) * 4) as usize;
            self.bytes[offset..offset + row].copy_from_slice(&src[j * stride..j * stride + row]);
        }
        true
    }
    fn sample(&self, u: f64, v: f64) -> [f64; 4] {
        let axis = |t: f64, n: u32| {
            let p = (t * n as f64 - 0.5).clamp(0., (n - 1) as f64);
            let i = p as u32;
            (i, (i + 1).min(n - 1), p.fract())
        };
        let (x, x1, a) = axis(u, self.w);
        let (y, y1, b) = axis(v, self.h);
        std::array::from_fn(|k| {
            let at = |i, j| f64::from(self.bytes[((j * self.w + i) * 4u32) as usize + k]);
            let line = |j| at(x, j) * (1. - a) + at(x1, j) * a;
            (line(y) * (1. - b) + line(y1) * b) / 255.
        })
    }
}
fn over(dst: &mut [u8], src: [f64; 4]) {
    let remaining = dst[3] as f64 / 255. * (1. - src[3]);
    let alpha = src[3] + remaining;
    if alpha == 0. {
        return;
    }
    for i in 0..3 {
        dst[i] = ((src[i] * 255. * src[3] + dst[i] as f64 * remaining) / alpha).round() as u8;
    }
    dst[3] = (alpha * 255.).round() as u8;
}
fn edge(a: V, b: V, x: f64, y: f64) -> f64 {
    (b.x as f64 - a.x as f64) * (y - a.y as f64) - (b.y as f64 - a.y as f64) * (x - a.x as f64)
}
fn covered(a: V, b: V, e: f64) -> bool {
    e > 0. || (e == 0. && (b.y < a.y || (b.y == a.y && b.x > a.x)))
}
fn bounds(vertices: impl Iterator<Item = V>, clip: Bounds) -> [u32; 4] {
    let b = vertices.fold(
        [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ],
        |b, v| [b[0].min(v.x), b[1].min(v.y), b[2].max(v.x), b[3].max(v.y)],
    );
    intersect(b, clip).map(|p| (p - 0.5).ceil() as u32)
}
/// Returns only the dirty rectangle. Pixels on shared edges belong to exactly
/// one triangle, including when a submission reverses winding.
pub fn render(
    vertices: &[V],
    indices: &[u32],
    texture: Option<&Pixels>,
    clip: Bounds,
) -> Option<(u32, u32, Pixels)> {
    if !valid(vertices, indices) || !clip.into_iter().all(f32::is_finite) {
        return None;
    }
    let [x, y, right, bottom] = bounds(indices.iter().map(|&i| vertices[i as usize]), clip);
    let mut out = Pixels::new(right.checked_sub(x)?, bottom.checked_sub(y)?)?;
    let mut touched = false;
    for tri in indices.chunks_exact(3) {
        let a = vertices[tri[0] as usize];
        let mut b = vertices[tri[1] as usize];
        let mut c = vertices[tri[2] as usize];
        let area = edge(a, b, c.x.into(), c.y.into());
        if area == 0. {
            continue;
        }
        if area < 0. {
            std::mem::swap(&mut b, &mut c)
        }
        let [left, top, r, d] = bounds([a, b, c].into_iter(), clip);
        for j in top..d {
            for i in left..r {
                let (px, py) = (i as f64 + 0.5, j as f64 + 0.5);
                let (s, t, u) = (edge(b, c, px, py), edge(c, a, px, py), edge(a, b, px, py));
                if !covered(b, c, s) || !covered(c, a, t) || !covered(a, b, u) {
                    continue;
                }
                let mix = |p: f32, q: f32, r: f32| {
                    (s * p as f64 + t * q as f64 + u * r as f64) / area.abs()
                };
                let mut color = [
                    mix(a.r, b.r, c.r),
                    mix(a.g, b.g, c.g),
                    mix(a.b, b.b, c.b),
                    mix(a.a, b.a, c.a),
                ]
                .map(|v| v.clamp(0., 1.));
                if let Some(tex) = texture {
                    let rgba = tex.sample(mix(a.u, b.u, c.u), mix(a.v, b.v, c.v));
                    for k in 0..4 {
                        color[k] *= rgba[k]
                    }
                }
                let pos = (((j - y) * out.w + (i - x)) * 4) as usize;
                over(&mut out.bytes[pos..pos + 4], color);
                touched = true;
            }
        }
    }
    touched.then_some((x, y, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::vertex;
    const FULL: Bounds = [0., 0., 2., 2.];
    const QUAD: [u32; 6] = [0, 1, 2, 0, 2, 3];
    fn quad(c: [f32; 4]) -> [V; 4] {
        [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].map(|(u, v)| V {
            u,
            v,
            ..vertex(2. * u, 2. * v, c)
        })
    }
    #[test]
    fn pixel_center_barycentrics_and_winding() {
        let v = [
            vertex(0., 0., [1., 0., 0., 1.]),
            vertex(2., 0., [0., 1., 0., 1.]),
            vertex(0., 2., [0., 0., 1., 1.]),
        ];
        for i in [[0, 1, 2], [0, 2, 1]] {
            let (_, _, p) = render(&v, &i, None, FULL).unwrap();
            assert_eq!(
                p.bytes,
                [128, 64, 64, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
            );
        }
    }
    #[test]
    fn shared_edge_has_no_gap_or_double_blend() {
        let v = quad([1., 0., 0., 0.5]);
        for i in [QUAD, [2, 1, 0, 3, 2, 0], [0, 1, 3, 3, 1, 2]] {
            assert_eq!(
                render(&v, &i, None, FULL).unwrap().2.bytes,
                [255, 0, 0, 128].repeat(4)
            );
        }
    }
    #[test]
    fn texture_uv_bilinear_and_modulation() {
        let tex = Pixels {
            w: 2,
            h: 2,
            bytes: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        };
        let mut v = quad([0.5, 1., 1., 0.5]);
        assert_eq!(
            render(&v, &QUAD, Some(&tex), FULL).unwrap().2.bytes,
            [
                128, 0, 0, 128, 0, 255, 0, 128, 0, 0, 255, 128, 128, 255, 255, 128
            ]
        );
        for p in &mut v {
            p.u = 0.5;
            p.v = 0.5;
        }
        assert_eq!(
            render(&v, &QUAD, Some(&tex), FULL).unwrap().2.bytes,
            [64, 128, 128, 128].repeat(4)
        );
        assert_eq!(tex.sample(-1., 4.), [0., 0., 1., 1.]);
    }
    #[test]
    fn translucent_overlap_is_straight_rgba() {
        let mut v = quad([1., 0., 0., 0.5]).to_vec();
        v.extend(quad([0., 0., 1., 0.5]));
        let (_, _, p) = render(&v, &[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7], None, FULL).unwrap();
        assert_eq!(p.bytes, [85, 0, 170, 192].repeat(4));
    }
    #[test]
    fn fractional_clip_bounds_and_offscreen_cull() {
        let v = quad([1.; 4]);
        let (x, y, p) = render(&v, &QUAD, None, [0.51, 0.5, 2., 1.5]).unwrap();
        assert_eq!((x, y, p.w, p.h), (1, 0, 1, 1));
        assert_eq!(p.bytes, [255; 4]);
        assert!(render(&v, &QUAD, None, [3., 3., 5., 5.]).is_none());
        assert!(render(&v, &QUAD, None, [f32::NAN; 4]).is_none());
    }
    #[test]
    fn empty_degenerate_invalid_and_oversize_inputs() {
        let mut v = quad([1.; 4]);
        for indices in [&[][..], &[0, 1], &[0, 1, 4], &[0, 2, 2]] {
            assert!(render(&v, indices, None, FULL).is_none());
        }
        v[0].u = f32::INFINITY;
        assert!(render(&v, &QUAD, None, FULL).is_none());
        assert!(Pixels::new(0, 1).is_none());
        assert!(Pixels::new(u32::MAX, 2).is_none());
        assert!(Pixels::new(16384, 16384).is_none());
    }
}

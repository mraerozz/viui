//! Snapshot-driven Help page. Host routing is separate.
#![allow(dead_code)]
use crate::fwui_hooks::HelpSnapshot;
use crate::help_markup::{HelpIconAtlas, HelpRun, parse_help_markup};
use crate::input::PointerFrame;
use crate::render::{CustomFontCache, Rect, draw_button};
use crate::theme::ResolvedTheme;
use pengvin_mod::overlay::Overlay;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpUiAction {
    #[default]
    None,
    Select {
        cat: u32,
        ord: u32,
    },
    Back,
    ToggleCustom,
}
#[derive(Default, Debug)]
pub struct CustomHelpOutput {
    pub action: HelpUiAction,
    pub hovered: bool,
}

#[derive(Default)]
struct Scroll {
    position: f32,
    target: f32,
}
impl Scroll {
    fn update(&mut self, delta: f32, height: f32, viewport: f32) -> f32 {
        let max = (height - viewport).max(0.);
        self.target = (self.target - delta).clamp(0., max);
        self.position = (self.position + (self.target - self.position) * 0.32).clamp(0., max);
        if (self.position - self.target).abs() < 0.3 {
            self.position = self.target
        }
        self.position
    }
}
pub struct CustomHelpMenu {
    pub enabled: bool,
    atlas: HelpIconAtlas,
    rail: Scroll,
    body: Scroll,
    article: Option<(u32, i32, i32)>,
}
impl Default for CustomHelpMenu {
    fn default() -> Self {
        Self {
            enabled: true,
            atlas: Default::default(),
            rail: Default::default(),
            body: Default::default(),
            article: None,
        }
    }
}
fn help_layout_rects(sw: f32, sh: f32) -> [Rect; 3] {
    let w = sw - 64.;
    let rail = w * 0.29;
    [
        Rect::new(32., 28., w, 60.),
        Rect::new(32., 100., rail, sh - 124.),
        Rect::new(46. + rail, 100., w - rail - 14., sh - 124.),
    ]
}
fn category(cat: u32) -> HelpUiAction {
    HelpUiAction::Select { cat, ord: 0 }
}
fn article(primary: i32, ord: u32) -> HelpUiAction {
    match u32::try_from(primary) {
        Ok(cat) => HelpUiAction::Select { cat, ord },
        Err(_) => HelpUiAction::None,
    }
}

// Binary search on character boundaries so localized labels and long words stay valid UTF-8.
fn prefix_len(s: &Overlay, text: &str, width: f32, scale: f32) -> usize {
    if s.measure(text, scale).0 <= width {
        return text.len();
    }
    let mut low = 0;
    let mut high = text.len();
    while low < high {
        let mid = text.ceil_char_boundary(low + (high - low).div_ceil(2));
        if s.measure(&text[..mid], scale).0 <= width {
            low = mid
        } else {
            high = text.floor_char_boundary(mid - 1)
        }
    }
    low
}
pub(crate) fn fit_label(s: &Overlay, text: &str, width: f32, scale: f32) -> String {
    if s.measure(text, scale).0 <= width {
        return text.into();
    }
    let space = width - s.measure("...", scale).0;
    if space < 0. {
        return String::new();
    }
    format!("{}...", &text[..prefix_len(s, text, space, scale)])
}
pub(crate) fn split_to_width<'a>(
    s: &Overlay,
    mut text: &'a str,
    width: f32,
    scale: f32,
) -> Vec<&'a str> {
    let mut pieces = Vec::new();
    while !text.is_empty() {
        let n = prefix_len(s, text, width, scale).max(text.ceil_char_boundary(1));
        let end = if n == text.len() {
            n
        } else {
            text[..n].rfind(' ').filter(|i| *i > 0).unwrap_or(n)
        };
        pieces.push(&text[..end]);
        text = text[end..].trim_start();
    }
    pieces
}
enum Inline<'a> {
    Word(&'a str),
    Key(&'a str),
    Icon(&'static str, &'a str),
}
const LINE: f32 = 32.;
const SCALE: f32 = 0.88;
fn typeset<'a>(
    s: &Overlay,
    paragraphs: &'a [Vec<HelpRun>],
    width: f32,
) -> (Vec<(Rect, Inline<'a>)>, f32) {
    let mut pieces = Vec::new();
    let mut y = 0.;
    let space = s.measure(" ", SCALE).0.max(4.);
    for runs in paragraphs {
        let mut x = 0.;
        let mut gap = 0.;
        let mut place = |piece: Inline<'a>, w: f32, whitespace: bool| {
            if whitespace {
                gap = space;
                return;
            }
            if x > 0. && x + gap + w > width {
                x = 0.;
                y += LINE;
            }
            if x > 0. {
                x += gap
            }
            pieces.push((Rect::new(x, y, w, 26.), piece));
            x += w;
            gap = 0.;
        };
        for run in runs {
            match run {
                HelpRun::Text(t) => {
                    for token in t.split_inclusive(' ') {
                        let word = token.trim_end();
                        for part in split_to_width(s, word, width, SCALE) {
                            place(Inline::Word(part), s.measure(part, SCALE).0, false);
                        }
                        if token.ends_with(' ') {
                            place(Inline::Word(""), 0., true);
                        }
                    }
                }
                HelpRun::Keycap(k) => place(
                    Inline::Key(k),
                    (s.measure(k, 0.78).0 + 20.).min(width),
                    false,
                ),
                HelpRun::Icon { icon_id, label, .. } => {
                    place(Inline::Icon(icon_id, label), 30., false)
                }
            }
        }
        y += LINE + 6.;
    }
    (pieces, y)
}

pub(crate) fn keyboard_select(snap: &HelpSnapshot, vk: u8) -> Option<(u32, u32)> {
    use pengvin_mod::input::{VK_Q, VK_E, VK_UP, VK_DOWN};
    let cat = u32::try_from(snap.primary_index).ok()?;
    let cur = snap.categories.iter().position(|c| c.source_index == cat)?;
    let n = snap.categories.len();
    match vk {
        VK_Q => Some((snap.categories[(cur + n - 1) % n].source_index, 0)),
        VK_E => Some((snap.categories[(cur + 1) % n].source_index, 0)),
        VK_UP | VK_DOWN => {
            let articles = snap.sections.iter().flat_map(|sec| &sec.articles);
            let ord = if vk == VK_UP {
                articles.rev().find(|a| (a.ordinal as i32) < snap.secondary_index)
            } else {
                articles.into_iter().find(|a| a.ordinal as i32 > snap.secondary_index)
            }?;
            Some((cat, ord.ordinal))
        }
        _ => None,
    }
}

impl CustomHelpMenu {
    pub fn stock_pill_rect(sw: f32) -> Rect {
        Rect::new(sw - 148., 10., 134., 30.)
    }
    pub fn render_stock_pill(s: &Overlay, p: PointerFrame, t: &ResolvedTheme) -> CustomHelpOutput {
        let r = Self::stock_pill_rect(s.width);
        let hovered = r.contains(p.x, p.y);
        draw_button(s, r, "VIUI Help", true, hovered, true, t);
        CustomHelpOutput {
            hovered,
            action: if hovered && p.left_pressed {
                HelpUiAction::ToggleCustom
            } else {
                HelpUiAction::None
            },
        }
    }
    pub fn release_resources(&mut self, s: &Overlay) {
        self.atlas.release(s);
    }
    pub fn render_and_interact(
        &mut self,
        keys: crate::luau_runtime::MenuKeys,
        s: &Overlay,
        fonts: &mut CustomFontCache,
        p: PointerFrame,
        t: &ResolvedTheme,
        snap: &HelpSnapshot,
        raw_description: Option<&str>,
    ) -> CustomHelpOutput {
        let [bar, rail, pane] = help_layout_rects(s.width, s.height);
        let over = |r: Rect| r.contains(p.x, p.y);
        let mut out = CustomHelpOutput {
            hovered: [bar, rail, pane].into_iter().any(over),
            ..Default::default()
        };
        let key = (snap.title_hash, snap.secondary_index, snap.primary_index);
        let changed = self.article != Some(key);
        if changed {
            if self.article.map(|a| a.2) != Some(snap.primary_index) {
                self.rail = Scroll::default();
            }
            self.body = Scroll::default();
            self.article = Some(key);
        }
        s.rect(
            0.,
            0.,
            s.width,
            s.height,
            t.surface_bg.with_alpha(0.96).to_array(),
            0.,
        );
        for r in [bar, rail, pane] {
            s.rect(
                r.x,
                r.y,
                r.w,
                r.h,
                t.surface_alt.with_alpha(0.62).to_array(),
                10.,
            );
            s.outline(r.x, r.y, r.w, r.h, t.surface_border.to_array(), 10., 1.);
        }
        fonts.draw_heading(s, bar.x + 16., bar.y + 9., "HELP", 18., t.accent);
        s.text(bar.x + 16., bar.y + 34., "[Q] [E]", 0.74, t.text_muted.to_array(), 0);
        let back = Rect::new(bar.x + bar.w - 122., bar.y + 13., 110., 34.);
        let stock = Rect::new(back.x - 122., back.y, 112., 34.);
        for (r, label, action) in [
            (back, "Back [Esc]", HelpUiAction::Back),
            (stock, "Stock Help", HelpUiAction::ToggleCustom),
        ] {
            draw_button(s, r, label, false, over(r), true, t);
            if over(r) && p.left_pressed {
                out.action = action;
            }
        }
        let x = bar.x + 86.;
        let step = (stock.x - x - 8.) / snap.categories.len().max(1) as f32;
        for (i, c) in snap.categories.iter().enumerate() {
            let r = Rect::new(x + i as f32 * step, back.y, (step - 6.).max(0.), 34.);
            let label = fit_label(s, &c.label, r.w - 14., 0.78);
            let active = c.source_index as i32 == snap.primary_index;
            draw_button(s, r, "", active, over(r), true, t);
            let center = r.x + r.w * 0.5 + if active { 7. } else { 0. };
            s.text(center, r.y + 10., &label, 0.78, t.text_primary.to_array(), 1);
            if over(r) && p.left_pressed {
                out.action = category(c.source_index);
            }
        }

        let inner = Rect::new(rail.x + 12., rail.y + 10., rail.w - 24., rail.h - 20.);
        let height = snap
            .sections
            .iter()
            .map(|sec| 32. + sec.articles.len() as f32 * 42.)
            .sum();
        if changed {
            let mut top = 0.;
            for sec in &snap.sections {
                top += 32.;
                for article in &sec.articles {
                    if article.ordinal as i32 == snap.secondary_index {
                        self.rail.target = self.rail.target.min(top).max(top + 42. - inner.h);
                    }
                    top += 42.;
                }
            }
        }
        let delta = if over(rail) { p.wheel as f32 * 60. } else { 0. };
        let mut y = inner.y - self.rail.update(delta, height, inner.h);
        s.push_clip(inner.x, inner.y, inner.w, inner.h);
        for sec in &snap.sections {
            s.text(
                inner.x + 6.,
                y + 8.,
                &fit_label(s, &sec.label, inner.w - 12., 0.76),
                0.76,
                t.accent.to_array(),
                0,
            );
            y += 32.;
            for a in &sec.articles {
                let r = Rect::new(inner.x, y, inner.w, 36.);
                y += 42.;
                if y < inner.y || r.y > inner.y + inner.h {
                    continue;
                }
                let hovered = over(inner) && over(r);
                draw_button(
                    s,
                    r,
                    &fit_label(s, &a.label, r.w - 32., 0.84),
                    a.ordinal as i32 == snap.secondary_index,
                    hovered,
                    true,
                    t,
                );
                if hovered && p.left_pressed {
                    out.action = article(snap.primary_index, a.ordinal);
                }
            }
        }
        s.pop_clip();
        let body = Rect::new(pane.x + 24., pane.y + 76., pane.w - 48., pane.h - 96.);
        s.text(
            body.x,
            pane.y + 21.,
            &fit_label(s, &snap.title, body.w, 1.16),
            1.16,
            t.text_primary.to_array(),
            0,
        );
        s.rect(
            body.x,
            pane.y + 56.,
            body.w,
            1.,
            t.surface_border.to_array(),
            0.,
        );
        let paragraphs = parse_help_markup(
            raw_description
                .filter(|v| !v.is_empty())
                .unwrap_or(&snap.description),
        );
        let (pieces, total) = typeset(s, &paragraphs, body.w);
        let delta = if over(pane) { p.wheel as f32 * 72. } else { 0. };
        let offset = self.body.update(delta + 72. * (i32::from(keys.left) - i32::from(keys.right)) as f32, total, body.h);
        s.push_clip(body.x, body.y, body.w, body.h);
        for (r, piece) in pieces {
            let x = body.x + r.x;
            let y = body.y + r.y - offset;
            if y + r.h < body.y || y > body.y + body.h {
                continue;
            }
            match piece {
                Inline::Word(word) => s.text(x, y + 5., word, SCALE, t.text_primary.to_array(), 0),
                Inline::Key(k) => {
                    s.rect(x, y, r.w, r.h, t.surface_alt.to_array(), 6.);
                    s.outline(x, y, r.w, r.h, t.surface_border.to_array(), 6., 1.);
                    s.text(
                        x + r.w / 2.,
                        y + 6.,
                        &fit_label(s, k, r.w - 10., 0.78),
                        0.78,
                        t.text_primary.to_array(),
                        1,
                    );
                }
                Inline::Icon(id, label) => {
                    s.rect(x, y, r.w, r.h, t.accent.with_alpha(0.16).to_array(), 7.);
                    if !self.atlas.draw_icon(s, id, x + 5., y + 3., 20., t.accent) {
                        let initial = label.chars().next().unwrap_or('?').to_string();
                        s.text(x + 15., y + 5., &initial, SCALE, t.accent.to_array(), 1);
                    }
                }
            }
        }
        s.pop_clip();
        for (r, h, offset) in [(inner, height, self.rail.position), (body, total, offset)] {
            if h > r.h {
                s.rect(
                    r.x + r.w + 5.,
                    r.y + offset * r.h / h,
                    3.,
                    r.h * r.h / h,
                    t.accent.to_array(),
                    1.5,
                );
            }
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit_label_truncates_with_ascii_dots() {
        unsafe extern "C" fn measure(
            _: usize, text: pengvin_mod::Utf8, _: f32, width: *mut f32, _: *mut f32,
        ) {
            unsafe { *width = text.len as f32 };
        }
        let mut surface = crate::svg_atlas::tests::test_overlay();
        surface.measure = measure;
        let label = fit_label(&surface, "Long category", 7., 0.78);
        assert_eq!(label, "Long...");
        assert!(!label.contains('\u{2026}'));
    }

    #[test]
    fn layout_and_pill_fit() {
        let [top, left, right] = help_layout_rects(1280., 720.);
        assert!(top.y + top.h <= left.y && left.x + left.w <= right.x);
        for r in [top, left, right, CustomHelpMenu::stock_pill_rect(1280.)] {
            assert!(r.x >= 0. && r.y >= 0. && r.x + r.w <= 1280. && r.y + r.h <= 720.);
        }
    }
    #[test]
    fn keyboard_categories_wrap_and_articles_stop_at_bounds() {
        use pengvin_mod::input::{VK_Q, VK_E, VK_UP, VK_DOWN};
        use crate::fwui_hooks::{HelpArticleSnapshot, HelpSectionSnapshot, HelpCategorySnapshot};
        let mut snap = HelpSnapshot {
            primary_index: 3,
            categories: [3, 5, 9].map(|source_index| HelpCategorySnapshot { source_index, ..Default::default() }).into(),
            sections: [0, 1].map(|ordinal| HelpSectionSnapshot {
                articles: vec![HelpArticleSnapshot { ordinal, ..Default::default() }], ..Default::default()
            }).into(),
            ..Default::default()
        };
        assert_eq!(keyboard_select(&snap, VK_Q), Some((9, 0)));
        assert_eq!(keyboard_select(&snap, VK_E), Some((5, 0)));
        assert_eq!(keyboard_select(&snap, VK_UP), None);
        assert_eq!(keyboard_select(&snap, VK_DOWN), Some((3, 1)));
        snap.secondary_index = 1;
        assert_eq!(keyboard_select(&snap, VK_DOWN), None);
        assert_eq!(keyboard_select(&snap, VK_UP), Some((3, 0)));
    }

    #[test]
    fn selection_uses_source_indices() {
        assert_eq!(category(9), HelpUiAction::Select { cat: 9, ord: 0 });
        assert_eq!(article(9, 27), HelpUiAction::Select { cat: 9, ord: 27 });
        assert_eq!(article(-1, 7), HelpUiAction::None);
    }
    #[test]
    fn scroll_clamps_on_resize_and_wheel() {
        let mut scroll = Scroll::default();
        assert_eq!(scroll.update(100., 900., 500.), 0.);
        for _ in 0..30 {
            scroll.update(-500., 900., 500.);
        }
        assert_eq!(scroll.position, 400.);
        assert_eq!(scroll.update(0., 400., 500.), 0.);
    }
}

//! Snapshot-driven Help page. Host routing is separate.
#![allow(dead_code)]
use crate::fwui_hooks::HelpSnapshot;
use crate::help_markup::{HelpIconAtlas, HelpRun, parse_help_markup};
use crate::input::PointerFrame;
use crate::render::{CustomFontCache, Rect, draw_button};
use crate::theme::ResolvedTheme;
use crate::ui_kit::{
    BONE, EditorialGrid, LeftRail, RailState, Scrim, body as ui_body, display,
    draw_directional_scrim, draw_footer_legend, draw_hairline, draw_setting_row, draw_shortcut,
    draw_wayfinding_bar, wash,
};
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
const LINE: f32 = 28.;
const SCALE: f32 = 1.0;
fn typeset<'a>(
    s: &Overlay,
    paragraphs: &'a [Vec<HelpRun>],
    width: f32,
    sc: f32,
) -> (Vec<(Rect, Inline<'a>)>, f32) {
    let mut pieces = Vec::new();
    let mut y = 0.;
    let space = s.measure(" ", SCALE).0.max(4.);
    let key_px = 13.5 * sc;
    let ks = crate::ui_kit::body_scale(s, key_px);
    for runs in paragraphs {
        if runs.is_empty() {
            continue;
        }
        let mut x = 0.;
        let mut gap = 0.;
        let mut place = |piece: Inline<'a>, w: f32, h: f32, whitespace: bool| {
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
            pieces.push((Rect::new(x, y, w, h), piece));
            x += w;
            gap = 0.;
        };
        for run in runs {
            match run {
                HelpRun::Text(t) => {
                    for token in t.split_inclusive(' ') {
                        let word = token.trim_end();
                        for part in split_to_width(s, word, width, SCALE) {
                            place(Inline::Word(part), s.measure(part, SCALE).0, 26., false);
                        }
                        if token.ends_with(' ') {
                            place(Inline::Word(""), 0., 26., true);
                        }
                    }
                }
                HelpRun::Keycap(k) => {
                    place(
                        Inline::Key(k),
                        (s.measure(k, ks).0 + 20. * sc).min(width),
                        26. * sc,
                        false,
                    );
                }
                HelpRun::Icon { icon_id, label, .. } => {
                    place(Inline::Icon(icon_id, label), 30., 26., false)
                }
            }
        }
        y += LINE + 14. * sc;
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
        let grid = EditorialGrid::new(s.width, s.height);
        let left_rail = LeftRail::new(grid, s.height);
        let sc = left_rail.scale;
        let header_y = ((s.height - 720. * sc) * 0.5 + 40. * sc).round();
        let footer = grid.footer(s.height);
        let hint = grid.dismissal(s.height);
        let content_top = left_rail.bounds.y;
        let content_h = (footer.y - content_top - 26. * sc).max(120. * sc);

        let articles_x = left_rail.bounds.x + left_rail.bounds.w + 24. * sc;
        let articles_w = (268. * sc).min(grid.content_w * 0.25);
        let rail = Rect::new(articles_x, content_top, articles_w, content_h);
        let pane_x = rail.x + rail.w + 36. * sc;
        let pane_w = (grid.content_x + grid.content_w - pane_x).max(260. * sc);
        let pane = Rect::new(pane_x, content_top, pane_w, content_h);
        let over = |r: Rect| r.contains(p.x, p.y);
        let mut out = CustomHelpOutput {
            hovered: over(left_rail.bounds) || over(rail) || over(pane),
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

        draw_directional_scrim(s, t, Scrim::Settings);
        display(
            s,
            fonts,
            Rect::new(grid.content_x, header_y, 240. * sc, 42. * sc),
            "HELP",
            34. * sc,
            t.text_primary,
            0,
        );
        let stock = Rect::new(grid.content_x + grid.content_w - 110. * sc, header_y + 4. * sc, 110. * sc, 34. * sc);
        if over(stock) {
            draw_wayfinding_bar(s, stock, wash(t));
            if p.left_pressed {
                out.action = HelpUiAction::ToggleCustom;
            }
        }
        ui_body(s, stock, "Stock UI", 14. * sc, if over(stock) { t.text_primary } else { t.text_muted }, 1);

        // Unified Left Navigation Rail for Help categories (matches Pause / Settings / PengVIn)
        for (i, c) in snap.categories.iter().enumerate() {
            let r = left_rail.row(i);
            if r.y + r.h > footer.y - 12. * sc {
                break;
            }
            let active = c.source_index as i32 == snap.primary_index;
            let state = if active {
                RailState::Focused
            } else if over(r) {
                RailState::Parent
            } else {
                RailState::Idle
            };
            left_rail.draw(s, fonts, t, r, &c.label, state, false);
            if !active && over(r) && p.left_pressed {
                out.action = category(c.source_index);
            }
        }

        // Article list column
        let inner = Rect::new(rail.x, rail.y, rail.w, rail.h);
        let height: f32 = snap
            .sections
            .iter()
            .map(|sec| 32. * sc + sec.articles.len() as f32 * 40. * sc)
            .sum();
        if changed {
            let mut top = 0.;
            for sec in &snap.sections {
                top += 32. * sc;
                for a in &sec.articles {
                    if a.ordinal as i32 == snap.secondary_index {
                        self.rail.target = self.rail.target.min(top).max(top + 40. * sc - inner.h);
                    }
                    top += 40. * sc;
                }
            }
        }
        let delta = if over(rail) { p.wheel as f32 * 60. } else { 0. };
        let mut y = inner.y - self.rail.update(delta, height, inner.h);
        s.push_clip(inner.x, inner.y, inner.w, inner.h);
        for sec in &snap.sections {
            if y >= inner.y - 1. && y + 26. * sc <= inner.y + inner.h + 1. {
                ui_body(s, Rect::new(inner.x + 8. * sc, y, inner.w - 16. * sc, 26. * sc), &sec.label, 12. * sc, t.accent, 0);
            }
            y += 32. * sc;
            for a in &sec.articles {
                let r = Rect::new(inner.x, y, inner.w, 36. * sc);
                y += 40. * sc;
                if r.y < inner.y - 1. || r.y + r.h > inner.y + inner.h + 1. {
                    continue;
                }
                let active = a.ordinal as i32 == snap.secondary_index;
                let hovered = over(inner) && over(r);
                draw_setting_row(s, r, active, hovered);
                ui_body(s, Rect::new(r.x + 12. * sc, r.y, r.w - 20. * sc, r.h), &a.label, 14. * sc, if active { BONE } else { t.text_primary }, 0);
                if hovered && p.left_pressed {
                    out.action = article(snap.primary_index, a.ordinal);
                }
            }
        }
        s.pop_clip();

        // Publication reader pane (55-70ch measure)
        s.rect(pane.x - 18. * sc, pane.y, 1., pane.h, t.surface_border.to_array(), 0.);
        let measure_w = pane.w.min(480. * sc);
        display(
            s,
            fonts,
            Rect::new(pane.x, pane.y, measure_w, 40. * sc),
            &snap.title,
            30. * sc,
            t.text_primary,
            0,
        );
        draw_hairline(s, pane.x, pane.y + 44. * sc, measure_w, t);
        let body_rect = Rect::new(pane.x, pane.y + 60. * sc, measure_w, (pane.h - 60. * sc).max(40. * sc));
        let paragraphs = parse_help_markup(
            raw_description
                .filter(|v| !v.is_empty())
                .unwrap_or(&snap.description),
        );
        let (pieces, total) = typeset(s, &paragraphs, body_rect.w, sc);
        let delta = if over(pane) { p.wheel as f32 * 72. } else { 0. };
        let offset = self.body.update(delta + 72. * (i32::from(keys.left) - i32::from(keys.right)) as f32, total, body_rect.h);
        s.push_clip(body_rect.x, body_rect.y, body_rect.w, body_rect.h);
        for (r, piece) in pieces {
            let x = body_rect.x + r.x;
            let y = body_rect.y + r.y - offset;
            if y + r.h < body_rect.y || y > body_rect.y + body_rect.h {
                continue;
            }
            match piece {
                Inline::Word(word) => s.text(x, y + 4., word, SCALE, t.text_primary.to_array(), 0),
                Inline::Key(k) => {
                    let key_px = 13.5 * sc;
                    let ks = crate::ui_kit::body_scale(s, key_px);
                    s.rect(x, y, r.w, r.h, t.surface_alt.to_array(), 1.);
                    s.outline(x, y, r.w, r.h, t.text_muted.with_alpha(0.65).to_array(), 1., 1.);
                    ui_body(
                        s,
                        Rect::new(x + 4. * sc, y, (r.w - 8. * sc).max(0.), r.h),
                        &fit_label(s, k, (r.w - 8. * sc).max(0.), ks),
                        key_px,
                        t.text_primary,
                        1,
                    );
                }
                Inline::Icon(id, label) => {
                    s.rect(x, y, r.w, r.h, t.accent.with_alpha(0.16).to_array(), 4.);
                    if !self.atlas.draw_icon(s, id, x + 5., y + 3., 20., t.accent) {
                        let initial = label.chars().next().unwrap_or('?').to_string();
                        s.text(x + 15., y + 5., &initial, SCALE, t.accent.to_array(), 1);
                    }
                }
            }
        }
        s.pop_clip();
        for (r, h, offset) in [(inner, height, self.rail.position), (body_rect, total, offset)] {
            if h > r.h {
                s.rect(
                    r.x + r.w + 8. * sc,
                    r.y + offset * r.h / h,
                    2.,
                    (r.h * r.h / h).max(24. * sc),
                    t.text_muted.to_array(),
                    1.,
                );
            }
        }

        draw_footer_legend(
            s,
            Rect { w: hint.x - footer.x, ..footer },
            sc,
            t,
            [("Q", "E", "Category"), ("↑", "↓", "Article"), ("", "", "")],
        );
        draw_hairline(s, hint.x, hint.y - 7. * sc, hint.w, t);
        if over(hint) {
            draw_wayfinding_bar(s, hint, wash(t));
            if p.left_pressed {
                out.action = HelpUiAction::Back;
            }
        }
        draw_shortcut(s, hint, sc, t, ("Esc", "", "Back"));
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

//! Built-in presentation for the live alert manager and Photo exit prompts.
use crate::fwui_hooks::AlertModalSnapshot;
use crate::input::PointerFrame;
use crate::render::{CustomFontCache, Rect, draw_button};
use crate::theme::ResolvedTheme;
use pengvin_mod::overlay::Overlay;

#[derive(Default, Debug, PartialEq, Eq)]
pub enum AlertUiAction {
    #[default]
    None,
    Respond(bool),
    ToggleCustom,
}

#[derive(Default)]
pub struct CustomAlertOutput {
    pub action: AlertUiAction,
    pub hovered: bool,
}

pub struct CustomAlertModal {
    pub enabled: bool,
}

impl Default for CustomAlertModal {
    fn default() -> Self {
        Self { enabled: true }
    }
}

fn is_destructive_alert(alert: &AlertModalSnapshot) -> bool {
    let title = alert.title.to_lowercase();
    alert.is_photo_exit()
        || [
            "exit",
            "quit",
            "new game",
            "delete",
            "restart",
            "overwrite",
            "reset",
        ]
        .iter()
        .any(|term| title.contains(term))
}

fn fit(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> String {
    let mut line = text.to_owned();
    if measure(text) > width {
        while !line.is_empty() && measure(&format!("{line}...")) > width {
            line.pop();
        }
        line.push_str("...");
    }
    line
}

fn wrap(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            if !line.is_empty() {
                if measure(&format!("{line} {word}")) <= width {
                    line.push(' ');
                    line.push_str(word);
                    continue;
                }
                lines.push(std::mem::take(&mut line));
            }
            if measure(word) <= width {
                line.push_str(word);
            } else {
                for ch in word.chars() {
                    line.push(ch);
                    if line.len() > ch.len_utf8() && measure(&line) > width {
                        line.pop();
                        lines.push(std::mem::take(&mut line));
                        line.push(ch);
                    }
                }
            }
        }
        lines.push(line);
    }
    lines
}

const TITLE_STEP: f32 = 32.0;
const BODY_STEP: f32 = 22.0;
const CHROME: f32 = 156.0;

fn modal_rect(sw: f32, sh: f32, titles: usize, bodies: usize) -> Rect {
    let w = (sw - 48.0).clamp(0.0, 680.0);
    let h = (CHROME + titles as f32 * TITLE_STEP + bodies as f32 * BODY_STEP)
        .min((sh - 112.0).max(0.0));
    Rect::new((sw - w) * 0.5, (sh - h) * 0.5, w, h)
}

fn button_rects(card: Rect, dual: bool) -> (Rect, Option<Rect>) {
    let w = ((card.w - 76.0) * 0.5).clamp(0.0, 224.0);
    let mid = card.x + card.w * 0.5;
    let y = card.y + card.h - 94.0;
    let x = if dual { mid - w - 6.0 } else { mid - w * 0.5 };
    (
        Rect::new(x, y, w, 44.0),
        dual.then(|| Rect::new(mid + 6.0, y, w, 44.0)),
    )
}

impl CustomAlertModal {
    pub fn stock_pill_rect(sw: f32) -> Rect {
        Rect::new((sw - 196.0).max(16.0), 14.0, 182.0, 32.0)
    }

    fn pill(
        surface: &Overlay,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        label: &str,
    ) -> CustomAlertOutput {
        let rect = Self::stock_pill_rect(surface.width);
        let hovered = rect.contains(pointer.x, pointer.y);
        draw_button(surface, rect, label, true, hovered, true, theme);
        CustomAlertOutput {
            hovered,
            action: if hovered && pointer.left_pressed {
                AlertUiAction::ToggleCustom
            } else {
                AlertUiAction::None
            },
        }
    }

    pub fn render_stock_pill(
        surface: &Overlay,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
    ) -> CustomAlertOutput {
        Self::pill(surface, pointer, theme, "VIUI Modal")
    }

    pub fn render_and_interact(
        &self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        pointer: PointerFrame,
        theme: &ResolvedTheme,
        alert: &AlertModalSnapshot,
    ) -> CustomAlertOutput {
        if !alert.can_render() {
            return CustomAlertOutput::default();
        }
        let (sw, sh) = (surface.width, surface.height);
        let width = modal_rect(sw, sh, 0, 0).w - 64.0;
        let mut title = wrap(&alert.title, width, |s| {
            fonts.measure_named(surface, "", s, 25.0).0
        });
        let mut body = wrap(&alert.body, width, |s| surface.measure(s, 0.94).0);
        let card = modal_rect(sw, sh, title.len(), body.len());
        let available = (card.h - CHROME).max(0.0);
        // Reserve room for the description even when the heading is unusually long.
        let title_limit =
            ((available - (body.len().min(2) as f32 * BODY_STEP)) / TITLE_STEP) as usize;
        if title.len() > title_limit {
            title.truncate(title_limit);
            if let Some(last) = title.last_mut() {
                *last = fit(&format!("{last}..."), width, |s| {
                    fonts.measure_named(surface, "", s, 25.0).0
                });
            }
        }
        let body_limit = ((available - title.len() as f32 * TITLE_STEP) / BODY_STEP) as usize;
        if body.len() > body_limit {
            body.truncate(body_limit);
            if let Some(last) = body.last_mut() {
                *last = fit(&format!("{last}..."), width, |s| surface.measure(s, 0.94).0);
            }
        }

        let mut colors = *theme;
        if is_destructive_alert(alert) {
            colors.accent = theme.danger;
        }
        let Rect { x, y, w, h } = card;
        let radius = theme.corner_radius;
        surface.rect(
            0.0,
            0.0,
            sw,
            sh,
            theme.surface_bg.with_alpha(0.76).to_array(),
            0.0,
        );
        surface.rect(x + 3.0, y + 6.0, w, h, [0.0, 0.0, 0.0, 0.36], radius);
        surface.rect(x, y, w, h, theme.surface_bg.to_array(), radius);
        surface.outline(x, y, w, h, theme.surface_border.to_array(), radius, 1.25);
        surface.rect(x + 32.0, y, w - 64.0, 4.0, colors.accent.to_array(), 2.0);
        let mut top = y + 26.0;
        for line in title {
            fonts.draw_text_aligned(
                surface,
                "",
                x + 32.0,
                top,
                &line,
                25.0,
                theme.text_primary,
                0,
            );
            top += TITLE_STEP;
        }
        top += 10.0;
        for line in body {
            surface.text(x + 32.0, top, &line, 0.94, theme.text_primary.to_array(), 0);
            top += BODY_STEP;
        }

        let mut output = Self::pill(surface, pointer, theme, "Stock Modal");
        let (confirm, cancel) = button_rects(card, alert.has_cancel);
        let mut button = |rect: Rect, label: &str, fallback: &str, primary: bool| {
            let text = if label.trim().is_empty() {
                fallback
            } else {
                label
            };
            let label = fit(text, rect.w - 38.0, |s| surface.measure(s, 0.84).0);
            let hover = rect.contains(pointer.x, pointer.y);
            draw_button(surface, rect, &label, primary, hover, true, &colors);
            output.hovered |= hover;
            if hover && pointer.left_pressed {
                output.action = AlertUiAction::Respond(primary);
            }
        };
        button(confirm, &alert.confirm_label, "Confirm", true);
        if let Some(rect) = cancel {
            button(rect, &alert.cancel_label, "Cancel", false);
        }
        let hint = if alert.is_photo_exit() {
            "Enter / Esc    Native controls"
        } else if alert.has_cancel {
            "Enter   Confirm       Esc   Cancel"
        } else {
            "Enter   Confirm"
        };
        surface.text(
            sw * 0.5,
            y + h - 32.0,
            hint,
            0.78,
            theme.text_muted.to_array(),
            1,
        );
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fwui_hooks::AlertHandle;

    fn inside(outer: Rect, inner: Rect) {
        assert!(outer.contains(inner.x, inner.y));
        assert!(outer.contains(inner.x + inner.w, inner.y + inner.h));
    }

    #[test]
    fn short_and_wrapped_bodies_fit() {
        let screen = Rect::new(0.0, 0.0, 1280.0, 720.0);
        let mut heights = Vec::new();
        for text in ["Ready".to_owned(), "Long description ".repeat(120)] {
            let lines = wrap(&text, 616.0, |s| s.len() as f32 * 9.0);
            let card = modal_rect(screen.w, screen.h, 1, lines.len());
            inside(screen, card);
            assert!(card.y > 46.0);
            heights.push(card.h);
        }
        assert!(heights[0] < heights[1]);
        assert_eq!(
            wrap("日本語", 2.0, |s| s.chars().count() as f32),
            ["日本", "語"]
        );
    }

    #[test]
    fn fit_truncates_with_ascii_dots() {
        let label = fit("Long alert", 7., |s| s.len() as f32);
        assert_eq!(label, "Long...");
        assert!(!label.contains('\u{2026}'));
    }

    #[test]
    fn buttons_fit_and_single_is_centered() {
        let card = modal_rect(1280.0, 720.0, 1, 2);
        let (first, second) = button_rects(card, true);
        let second = second.unwrap();
        inside(card, first);
        inside(card, second);
        assert!(first.x + first.w < second.x);
        let (single, none) = button_rects(card, false);
        assert!(none.is_none());
        inside(card, single);
        assert_eq!(single.x + single.w * 0.5, 640.0);
    }

    #[test]
    fn cancel_new_game_only_responds_to_the_covering_alert() {
        let surface = crate::svg_atlas::tests::test_overlay();
        let alert = AlertModalSnapshot {
            title: "New Game".into(), body: "Continue?".into(), active: true, has_cancel: true,
            button_hashes: [1, 2, 0, 0, 0],
            ..Default::default()
        };
        let mut drawer = crate::PauseDrawer::default();
        let covered = drawer.reconcile(crate::PauseDrawerObservation::Covered, true, std::time::Instant::now());
        let cancel = button_rects(modal_rect(surface.width, surface.height, 1, 1), true).1.unwrap();
        let output = CustomAlertModal::default().render_and_interact(
            &surface, &mut CustomFontCache::default(),
            PointerFrame { x: cancel.x + 10., y: cancel.y + 10., left_pressed: true, ..Default::default() },
            &crate::theme::ThemePack::default().resolve(), &alert,
        );
        assert_eq!(output.action, AlertUiAction::Respond(false));
        assert!(covered.owned && covered.yielding);
    }

    #[test]
    fn destructive_titles_and_photo_exit() {
        let mut alert = AlertModalSnapshot::default();
        for title in [
            "Exit Game",
            "Delete Save",
            "QUIT",
            "New Game",
            "Restart",
            "Overwrite",
            "Reset",
        ] {
            alert.title = title.into();
            assert!(is_destructive_alert(&alert));
        }
        alert.title = "Notice".into();
        assert!(!is_destructive_alert(&alert));
        alert.handle = AlertHandle::PhotoExit(7);
        assert!(is_destructive_alert(&alert));
    }

    #[test]
    fn pill_fits_top_right() {
        inside(
            Rect::new(1080.0, 0.0, 200.0, 52.0),
            CustomAlertModal::stock_pill_rect(1280.0),
        );
    }
}

//! Independent GPU-rendered Modular HUD Widgets.
//!
//! Each widget reads its own `HudElementLayout` entry in `layout.toml` so players can move,
//! resize, anchor, or hide Health/Armor/Focus/Stamina, Wallet/Bank, and Weapon/Ammo completely
//! independently of the native 3D minimap.

use std::f32::consts::TAU;
use std::sync::OnceLock;
use std::time::Instant;

use crate::host::draw::Overlay;

use crate::fwui_hooks::PromptBarEntry;
use crate::layout::HudLayout;
use crate::render::{CustomFontCache, Rect};
use crate::state::HudTelemetrySnapshot;
use crate::theme::{ColorRgba, MinimapFrameStyle, ResolvedTheme, WantedIconStyle};

static ANIM_EPOCH: OnceLock<Instant> = OnceLock::new();

fn anim_secs() -> f32 {
    ANIM_EPOCH.get_or_init(Instant::now).elapsed().as_secs_f32()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HudDisplayMode {
    /// Mirrors the game's contextual visibility (hidden on loading/cutscenes/idle, reveals on
    /// damage, sprint, weapon draw, cash change, or pressing the player's bound HUD key).
    #[default]
    Dynamic,
    /// Always render VIUI modular HUD widgets during active gameplay.
    AlwaysOn,
    /// Completely disable VIUI modular HUD widgets and restore vanilla HUD.
    Off,
}

impl HudDisplayMode {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Dynamic => "dynamic",
            Self::AlwaysOn => "always_on",
            Self::Off => "off",
        }
    }

    pub fn snapshot(self, data: &HudTelemetrySnapshot) -> viui_sdk::HudStateSnapshot {
        let shown = |dynamic| self == Self::AlwaysOn || (self == Self::Dynamic && dynamic);
        viui_sdk::HudStateSnapshot {
            mode: self.wire_name().into(),
            show_health: shown(data.show_health_dynamic),
            show_armor: shown(data.show_armor_dynamic),
            show_focus: shown(data.show_focus_dynamic),
            show_stamina: shown(data.show_stamina_bar),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dynamic => "Dynamic",
            Self::AlwaysOn => "Always",
            Self::Off => "OFF",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Dynamic => Self::AlwaysOn,
            Self::AlwaysOn => Self::Off,
            Self::Off => Self::Dynamic,
        }
    }
}

pub struct ModularHud {
    pub mode: HudDisplayMode,
}

impl Default for ModularHud {
    fn default() -> Self {
        Self {
            mode: HudDisplayMode::Dynamic,
        }
    }
}

impl ModularHud {
    pub fn is_active(&self) -> bool {
        self.mode != HudDisplayMode::Off
    }
}

// Use the nearest edge of each gradient band to stay inside the quarter circle.
fn vignette_bands(rect: Rect, radius: f32, mut emit: impl FnMut([Rect; 4], f32, f32)) {
    let Rect { x, y, w, h } = rect;
    let depth = w.min(h) * 0.14;
    let mut d = 0.0_f32;
    while d < depth {
        let next = if d < radius { (d + 1.0).min(depth) } else { depth };
        let inset = if d < radius {
            radius - (d * (2.0 * radius - d)).sqrt()
        } else {
            0.0
        };
        let size = next - d;
        emit([
            Rect::new(x + inset, y + d, w - 2.0 * inset, size),
            Rect::new(x + inset, y + h - next, w - 2.0 * inset, size),
            Rect::new(x + d, y + inset, size, h - 2.0 * inset),
            Rect::new(x + w - next, y + inset, size, h - 2.0 * inset),
        ], 1.0 - d / depth, 1.0 - next / depth);
        d = next;
    }
}

/// Draw around the native viewport in surface pixels. The sampled dimensions already
/// include expansion and editor scaling, so never apply a second expansion factor.
pub fn draw_minimap_frame(surface: &Overlay, rect: Rect, theme: &ResolvedTheme, _expanded: bool) {
    let cfg = theme.minimap_frame;
    if !cfg.style.is_enabled() {
        return;
    }
    let x = rect.x - cfg.padding;
    let y = rect.y - cfg.padding;
    let w = rect.w + 2.0 * cfg.padding;
    let h = rect.h + 2.0 * cfg.padding;
    let short = w.min(h);
    if ![x, y, w, h].into_iter().all(f32::is_finite) || short < 2.0 {
        return;
    }
    let t = cfg.thickness.min(short * 0.2);
    let radius = cfg.corner_radius.min(short * 0.5);
    let border = cfg.border_color;
    let accent = cfg.accent_color;
    let stroke = |inset: f32, color: ColorRgba, thickness: f32| {
        if short > 2.0 * inset + thickness {
            surface.outline(
                x + inset,
                y + inset,
                w - 2.0 * inset,
                h - 2.0 * inset,
                color.to_array(),
                (radius - inset).max(0.0),
                thickness,
            );
        }
    };
    match cfg.style {
        MinimapFrameStyle::None => {}
        MinimapFrameStyle::Clean => {
            stroke(-1.0, ColorRgba::new(0.0, 0.0, 0.0, 0.72), 1.0);
            stroke(0.0, border, t);
        }
        MinimapFrameStyle::Brackets => {
            stroke(t, border.with_alpha(0.45), 1.0);
            let len = cfg.corner_length.max(t).min((short - 2.0 * t) * 0.5);
            let color = accent.to_array();
            for (cx, dx) in [(x, 1.0), (x + w, -1.0)] {
                for (cy, dy) in [(y, 1.0), (y + h, -1.0)] {
                    surface.rect(
                        cx.min(cx + dx * len),
                        cy.min(cy + dy * t),
                        len,
                        t,
                        color,
                        0.0,
                    );
                    if len > t {
                        surface.rect(
                            cx.min(cx + dx * t),
                            (cy + dy * t).min(cy + dy * len),
                            t,
                            len - t,
                            color,
                            0.0,
                        );
                    }
                }
            }
            if cfg.accent_ticks {
                let tick = (len * 0.4).max(t);
                for ty in [y, y + h - tick] {
                    surface.rect(x + (w - t) * 0.5, ty, t, tick, color, 0.0);
                }
                for tx in [x, x + w - tick] {
                    surface.rect(tx, y + (h - t) * 0.5, tick, t, color, 0.0);
                }
            }
        }
        MinimapFrameStyle::DoubleBevel => {
            stroke(0.0, border, t);
            stroke(t + 2.0, accent.with_alpha(0.55), 1.0);
            let dot = (t * 0.65).max(1.0).min(short * 0.1);
            let offset = (t + 1.0 + radius * 0.3).min(short * 0.5 - dot);
            for cx in [x + offset, x + w - offset] {
                for cy in [y + offset, y + h - offset] {
                    surface.circle(cx, cy, dot, accent.to_array(), 0.0);
                }
            }
        }
        MinimapFrameStyle::NeonGlow => {
            for (distance, alpha) in [(6.0, 0.12), (4.0, 0.3), (2.0, 0.6)] {
                let scale = (short / 24.0).min(1.0);
                stroke(-distance * scale, accent.with_alpha(alpha * cfg.glow_strength), 2.0 * scale);
            }
            stroke(0.0, accent, t);
        }
        MinimapFrameStyle::VignetteMask => {
            vignette_bands(Rect::new(x, y, w, h), radius, |bands, outer, inner| {
                let a = [0.0, 0.0, 0.0, cfg.inner_vignette * outer];
                let b = [0.0, 0.0, 0.0, cfg.inner_vignette * inner];
                let gradients = [[a, a, b, b], [b, b, a, a], [a, b, b, a], [b, a, a, b]];
                for (band, colors) in bands.into_iter().zip(gradients) {
                    if band.w > 0.0 && band.h > 0.0 {
                        surface.rect_gradient(band.x, band.y, band.w, band.h, &colors);
                    }
                }
            });
            stroke(0.0, border, t);
        }
    }
}

/// Formats an integer dollar amount with thousands commas (e.g. `1234567 -> "$1,234,567"`).
pub fn format_dollars(amount: i64) -> String {
    let neg = amount < 0;
    let digits = amount.unsigned_abs().to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3 + 2);
    if neg {
        out.push('-');
    }
    out.push('$');
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

impl ModularHud {
    pub fn render(
        &self,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        layout: &HudLayout,
        theme: &ResolvedTheme,
        hud: &HudTelemetrySnapshot,
        editor_preview: bool,
        wanted_icon_path: Option<&str>,
        live_minimap_norm: Option<[f32; 4]>,
    ) {
        if self.mode == HudDisplayMode::Off {
            return;
        }
        if !editor_preview && (!hud.ready || !hud.gameplay_active) {
            return;
        }

        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);

        // Use clean placeholder telemetry only when editing layout outside gameplay.
        let sample;
        let data = if hud.ready {
            hud
        } else {
            sample = HudTelemetrySnapshot {
                ready: true,
                gameplay_active: true,
                is_sprinting: true,
                show_health_dynamic: true,
                show_armor_dynamic: true,
                show_focus_dynamic: true,
                show_vitals_dynamic: true,
                show_stamina_bar: true,
                show_money_dynamic: true,
                show_weapon_dynamic: true,
                health: 175,
                max_health: 200,
                armor: 60.0,
                stamina: 85.0,
                max_stamina: 100.0,
                focus_meter: 80.0,
                focus_active: false,
                cash: 12_450,
                bank: 245_000,
                active_weapon_name: "Sidearm".to_owned(),
                active_weapon_unarmed: false,
                active_ammo_total: 48,
                active_max_clip: 12,
                ..Default::default()
            };
            &sample
        };

        let show_money =
            editor_preview || self.mode == HudDisplayMode::AlwaysOn || data.show_money_dynamic;
        let show_weapon = editor_preview || !data.active_weapon_unarmed;
        let show_wanted = theme.wanted_style.is_custom()
            && (editor_preview || data.wanted_level > 0 || data.wanted_witnesses);

        let visible_bars: Vec<VitalBar> = vital_bars(data, theme, self.mode, editor_preview)
            .filter(|bar| layout.find(bar.id).is_some_and(|elem| elem.visible))
            .collect();
        let compact_count = visible_bars.len();
        let bar_h = (0.018 * sh).max(13.0);
        let gap = 3.0_f32;
        let (anchor_x, bottom_y) = match live_minimap_norm {
            Some([mx, my, mw, mh]) if mx < 0.45 && mw > 0.05 => (
                ((mx + mw) * sw + 10.0).max(0.200 * sw),
                ((my + mh) * sh).min(0.955 * sh),
            ),
            _ => (0.200 * sw, 0.955 * sh),
        };
        let bar_w = (0.145 * sw).clamp(160.0, 230.0);

        for (compact_idx, bar) in visible_bars.into_iter().enumerate() {
            if let Some(elem) = layout.find(bar.id).filter(|elem| elem.visible) {
                let rect = if !elem.is_modified() && !editor_preview {
                    // Bottom-up compaction: active bars stack upward flush to the minimap corner
                    // with no floating gaps and zero overlap with vehicle/street banners above.
                    let row_from_bottom = compact_count - 1 - compact_idx;
                    let y = bottom_y - bar_h - row_from_bottom as f32 * (bar_h + gap);
                    Rect::new(anchor_x, y, bar_w, bar_h)
                } else {
                    Rect::from_array(elem.screen_rect_px(sw, sh))
                };
                let show_bg = elem.effective_background(theme.hud_widget_backgrounds);
                draw_vital_bar(surface, rect, theme, bar, show_bg);
            }
        }

        if show_wanted
            && let Some(elem) = layout.find("hud_wanted")
            && elem.visible
        {
            let rect = Rect::from_array(elem.screen_rect_px(sw, sh));
            let show_bg = elem.effective_background(theme.hud_widget_backgrounds);
            draw_wanted_widget(surface, rect, theme, data, editor_preview, show_bg, wanted_icon_path);
        }

        if show_money
            && let Some(elem) = layout.find("hud_money")
            && elem.visible
        {
            let rect = Rect::from_array(elem.screen_rect_px(sw, sh));
            let show_bg = elem.effective_background(theme.hud_widget_backgrounds);
            draw_money_widget(surface, fonts, rect, theme, data, show_bg);
        }

        if show_weapon
            && let Some(elem) = layout.find("hud_weapon")
            && elem.visible
        {
            let rect = Rect::from_array(elem.screen_rect_px(sw, sh));
            let show_bg = elem.effective_background(theme.hud_widget_backgrounds);
            draw_weapon_widget(surface, fonts, rect, theme, data, show_bg);
        }
    }
}

struct VitalBar {
    id: &'static str,
    tag: &'static str,
    ratio: f32,
    color: [f32; 4],
    highlighted: bool,
}

fn vital_bars(
    data: &HudTelemetrySnapshot,
    theme: &ResolvedTheme,
    mode: HudDisplayMode,
    editor_preview: bool,
) -> impl Iterator<Item = VitalBar> {
    let always_or_edit = editor_preview || mode == HudDisplayMode::AlwaysOn;
    let show_health = always_or_edit || data.show_health_dynamic;
    let show_armor = always_or_edit || data.show_armor_dynamic;
    let show_focus = always_or_edit || data.show_focus_dynamic;
    let show_stamina = always_or_edit || data.show_stamina_bar;
    let hp_ratio = if data.max_health > 0 {
        (data.health as f32 / data.max_health as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let arm_ratio = (data.armor / 100.0).clamp(0.0, 1.0);
    let stm_ratio = if data.max_stamina > 0.0 {
        (data.stamina / data.max_stamina).clamp(0.0, 1.0)
    } else {
        (data.stamina / 100.0).clamp(0.0, 1.0)
    };
    let foc_ratio = (data.focus_meter / 100.0).clamp(0.0, 1.0);

    let editorial = theme.corner_radius <= 2.0;
    let hp_col = if hp_ratio < 0.25 {
        theme.danger.to_array()
    } else if editorial {
        theme.success.to_array()
    } else {
        [0.18, 0.88, 0.54, 0.96]
    };
    let arm_col = if editorial {
        [0.49, 0.69, 0.84, 0.96]
    } else {
        [0.24, 0.72, 1.0, 0.96]
    };
    let stm_col = if editorial {
        crate::ui_kit::BONE.to_array()
    } else {
        [0.46, 0.92, 0.96, 0.95]
    };
    let foc_col = if data.focus_active || editorial {
        theme.accent.to_array()
    } else {
        [1.0, 0.74, 0.24, 0.95]
    };

    [
        (show_health, "hud_health", "HP", hp_ratio, hp_col, false),
        (show_armor, "hud_armor", "ARM", arm_ratio, arm_col, false),
        (show_focus, "hud_focus", "FOC", foc_ratio, foc_col, data.focus_active),
        (show_stamina, "hud_stamina", "STM", stm_ratio, stm_col, false),
    ]
    .into_iter()
    .filter_map(|(show, id, tag, ratio, color, highlighted)| {
        show.then_some(VitalBar { id, tag, ratio, color, highlighted })
    })
}

fn draw_vital_bar(
    surface: &Overlay,
    rect: Rect,
    theme: &ResolvedTheme,
    bar: VitalBar,
    show_bg: bool,
) {
    let editorial = theme.corner_radius <= 2.0;
    let r = if editorial {
        1.0
    } else {
        (theme.corner_radius * 0.7).min(12.0).min(rect.h * 0.5)
    };
    if show_bg {
        let border = if bar.highlighted { theme.accent } else { theme.surface_border.with_alpha(0.85) };
        surface.rect(rect.x, rect.y, rect.w, rect.h, theme.surface_bg.with_alpha(0.90).to_array(), r);
        surface.outline(
            rect.x, rect.y, rect.w, rect.h, border.to_array(), r,
            if bar.highlighted { 1.6 } else { 1.0 },
        );
    } else if editorial {
        // Continuous matte scrim backing keeps labels and fills legible on both bright and dark scenes.
        surface.rect(rect.x, rect.y, rect.w, rect.h, [14. / 255., 14. / 255., 13. / 255., 0.90], 1.0);
        surface.outline(rect.x, rect.y, rect.w, rect.h, [0.0, 0.0, 0.0, 0.92], 1.0, 1.0);
    }

    let size = (rect.h / 20.0).min(0.78).min(rect.w / 110.0);
    let pad = if editorial { 6.0 } else { 10.0 * size };
    let x = rect.x + pad;
    let label_w = if editorial { 44.0 } else { (44.0 * size).max(34.0) };
    let bar_x = x + label_w;
    let w = (rect.w - pad * 2.0 - label_w).max(16.0);
    let h = if editorial { (rect.h - 5.0).max(7.0) } else { (rect.h * 0.58).max(5.0) };
    let y = rect.y + (rect.h - h) * 0.5;
    let bar_r = if editorial { 1.0 } else { h * 0.45 };
    let (label, track) = if show_bg {
        (theme.text_muted, theme.surface_alt.with_alpha(0.92).to_array())
    } else if editorial {
        (crate::ui_kit::BONE, [34. / 255., 33. / 255., 31. / 255., 1.0])
    } else {
        (theme.text_primary.with_alpha(0.94), [0.05, 0.05, 0.05, 0.68])
    };
    if editorial {
        crate::ui_kit::body(
            surface,
            Rect::new(x, rect.y, (label_w - 4.0).max(12.0), rect.h),
            bar.tag,
            12.0,
            label,
            0,
        );
    } else {
        let text_y = rect.y + (rect.h - 18.0 * size) * 0.5;
        if !show_bg {
            surface.text(x + size, text_y + size, bar.tag, size, [0.0, 0.0, 0.0, 0.85], 0);
        }
        surface.text(x, text_y, bar.tag, size, label.to_array(), 0);
    }
    surface.rect(bar_x, y, w, h, track, bar_r);
    if !show_bg {
        let outline_col = if editorial {
            // #8E8A82 gives 5.66:1 vs #0E0E0D backing and 4.70:1 vs #22211F track.
            [142. / 255., 138. / 255., 130. / 255., 1.0]
        } else {
            [0.0, 0.0, 0.0, 0.95]
        };
        surface.outline(bar_x, y, w, h, outline_col, bar_r, 1.0);
    }
    if bar.ratio > 0.0 {
        if editorial && !show_bg {
            let fw = ((w - 2.0) * bar.ratio).max(0.0);
            if fw > 0.0 {
                surface.rect(bar_x + 1.0, y + 1.0, fw, (h - 2.0).max(2.0), bar.color, 0.0);
            }
        } else {
            surface.rect(bar_x, y, w * bar.ratio, h, bar.color, bar_r);
        }
    }
}

fn draw_money_widget(
    surface: &Overlay,
    fonts: &mut CustomFontCache,
    rect: Rect,
    theme: &ResolvedTheme,
    hud: &HudTelemetrySnapshot,
    show_bg: bool,
) {
    if rect.w <= 2.0 || rect.h <= 2.0 {
        return;
    }
    let editorial = theme.corner_radius <= 2.0;
    let r = if editorial { 1.5 } else { (theme.corner_radius * 0.55).min(10.0) };
    let accent_emerald = if editorial {
        theme.success
    } else {
        ColorRgba::new(0.18, 0.88, 0.54, 0.96)
    };
    let bar_w = if show_bg { 3.0 } else { 2.5 };
    surface.push_clip(rect.x, rect.y, rect.w, rect.h);
    surface.rect(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        theme.surface_bg.with_alpha(if show_bg { 0.90 } else { 0.72 }).to_array(),
        r,
    );
    surface.outline(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        theme.surface_border.with_alpha(if show_bg { 0.85 } else { 0.42 }).to_array(),
        r,
        1.0,
    );
    surface.rect(
        rect.x,
        rect.y,
        bar_w,
        rect.h,
        accent_emerald.to_array(),
        0.0,
    );

    let pad_l = bar_w + 10.0;
    let pad_r = 11.0;
    let inner_w = (rect.w - pad_l - pad_r).max(0.0);
    let draw_row = |ov: &Overlay,
                    fonts: &mut CustomFontCache,
                    row_y: f32,
                    row_h: f32,
                    pip: ColorRgba,
                    label: &str,
                    amount: i64,
                    amount_col: ColorRgba| {
        let pip_sz = (row_h * 0.19).clamp(4.0, 6.0);
        let pip_x = rect.x + pad_l;
        let pip_y = row_y + (row_h - pip_sz) * 0.5;
        ov.rect(pip_x, pip_y, pip_sz, pip_sz, pip.to_array(), if editorial { 0.0 } else { 1.0 });

        let lbl_scale = (row_h * 0.022).clamp(0.48, 0.72);
        let (lw, lh) = ov.measure(label, lbl_scale);
        ov.text(
            pip_x + pip_sz + 7.0,
            row_y + (row_h - lh.max(10.0)) * 0.5,
            label,
            lbl_scale,
            theme.text_muted.to_array(),
            0,
        );

        let val_x = pip_x + pip_sz + 7.0 + lw + 10.0;
        let val_w = (rect.x + rect.w - pad_r - val_x).max(0.0);
        if val_w == 0.0 {
            return;
        }
        let val_rect = Rect::new(val_x, row_y, val_w, row_h);
        let val_str = format_dollars(amount);
        let val_px = (row_h * 0.60).clamp(13.0, 22.0);
        ov.push_clip(val_rect.x, val_rect.y, val_rect.w, val_rect.h);
        if editorial {
            let width = |px| fonts.measure_named(ov, crate::render::DISPLAY, &val_str, px).0;
            let mut px = val_px;
            let w = width(px);
            if w > val_w {
                // Display uses whole-pixel atlas entries with fixed padding.
                px = (px * val_w / w).round().max(10.0);
                while px > 10.0 && width(px) > val_w {
                    px -= 1.0;
                }
            }
            crate::ui_kit::display(ov, fonts, val_rect, &val_str, px, amount_col, 2);
        } else {
            let mut val_scale = (val_px / 18.0).clamp(0.60, 1.25);
            let (mut vw, mut vh) = ov.measure(&val_str, val_scale);
            // Recheck the fitted width because changing scale can switch host font atlases.
            for _ in 0..2 {
                if vw <= val_w || val_scale <= 0.55 {
                    break;
                }
                val_scale = (val_scale * (val_w - 1.0) / vw).max(0.55);
                (vw, vh) = ov.measure(&val_str, val_scale);
            }
            ov.text(
                val_rect.x + val_rect.w,
                val_rect.y + (val_rect.h - vh.max(12.0)) * 0.5,
                &val_str,
                val_scale,
                amount_col.to_array(),
                2,
            );
        }
        ov.pop_clip();
    };

    if hud.bank > 0 {
        let row_h = rect.h * 0.5;
        let bank_col = if editorial {
            crate::ui_kit::BONE
        } else {
            theme.text_primary
        };
        let cash_col = if hud.cash > 0 {
            accent_emerald
        } else {
            theme.text_primary.with_alpha(0.82)
        };
        draw_row(surface, fonts, rect.y, row_h, theme.accent, "BUCKME", hud.bank, bank_col);
        surface.rect(
            rect.x + pad_l,
            rect.y + row_h - 0.5,
            inner_w,
            1.0,
            theme.surface_border.with_alpha(0.32).to_array(),
            0.0,
        );
        draw_row(surface, fonts, rect.y + row_h, row_h, accent_emerald, "CASH", hud.cash, cash_col);
    } else {
        draw_row(surface, fonts, rect.y, rect.h, accent_emerald, "CASH", hud.cash, theme.text_primary);
    }
    surface.pop_clip();
}

fn draw_weapon_widget(
    surface: &Overlay,
    fonts: &mut CustomFontCache,
    rect: Rect,
    theme: &ResolvedTheme,
    hud: &HudTelemetrySnapshot,
    show_bg: bool,
) {
    let editorial = theme.corner_radius <= 2.0;
    let r = (theme.corner_radius * 0.7).min(12.0);
    if show_bg {
        surface.rect(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            theme.surface_bg.with_alpha(0.88).to_array(),
            r,
        );
        surface.outline(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            theme.surface_border.with_alpha(0.85).to_array(),
            r,
            1.0,
        );
        surface.rect(
            rect.x,
            rect.y + 8.0,
            3.0,
            (rect.h - 16.0).max(8.0),
            theme.accent.to_array(),
            0.0,
        );
    }

    let title = if hud.active_weapon_name.is_empty() {
        "Unarmed"
    } else {
        hud.active_weapon_name.as_str()
    };
    let shadow = ColorRgba::new(0.0, 0.0, 0.0, 0.84);
    let h_sz = (rect.h * 0.28).clamp(13.0, 20.0);
    if editorial {
        if !show_bg {
            crate::ui_kit::display(surface, fonts, Rect::new(rect.x + 13.5, rect.y + rect.h * 0.12 + 1.5, rect.w - 24.0, h_sz + 6.0), title, h_sz + 4.0, shadow, 0);
        }
        crate::ui_kit::display(surface, fonts, Rect::new(rect.x + 12.0, rect.y + rect.h * 0.12, rect.w - 24.0, h_sz + 6.0), title, h_sz + 4.0, theme.text_primary, 0);
    } else {
        if !show_bg {
            fonts.draw_heading(surface, rect.x + 13.5, rect.y + rect.h * 0.14 + 1.5, title, h_sz, shadow);
        }
        fonts.draw_heading(
            surface,
            rect.x + 12.0,
            rect.y + rect.h * 0.14,
            title,
            h_sz,
            theme.text_primary,
        );
    }

    let ammo_line = if hud.active_weapon_unarmed {
        "UNARMED".to_owned()
    } else if hud.active_ammo_total >= 0 && hud.active_max_clip > 0 {
        format!("AMMO {}  |  CLIP {}", hud.active_ammo_total, hud.active_max_clip)
    } else if hud.active_ammo_total >= 0 {
        format!("AMMO {}", hud.active_ammo_total)
    } else {
        "EQUIPPED".to_owned()
    };
    if !show_bg {
        surface.text(rect.x + 13.5, rect.y + rect.h * 0.56 + 1.5, &ammo_line, 0.68, shadow.to_array(), 0);
    }
    surface.text(
        rect.x + 12.0,
        rect.y + rect.h * 0.56,
        &ammo_line,
        0.68,
        if hud.active_weapon_unarmed {
            theme.text_muted.to_array()
        } else {
            theme.accent.to_array()
        },
        0,
    );
}

fn draw_wanted_widget(
    surface: &Overlay,
    rect: Rect,
    theme: &ResolvedTheme,
    hud: &HudTelemetrySnapshot,
    editor_preview: bool,
    show_bg: bool,
    wanted_icon_path: Option<&str>,
) {
    let r = (theme.corner_radius * 0.7).min(12.0);
    if show_bg {
        surface.rect(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            theme.surface_bg.with_alpha(0.84).to_array(),
            r,
        );
        surface.outline(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            theme.surface_border.with_alpha(0.85).to_array(),
            r,
            1.0,
        );
    }

    let (level, max_level, evading) = if editor_preview && hud.wanted_level == 0 {
        (3, 5, false)
    } else {
        (
            hud.wanted_level.clamp(0, 6),
            hud.max_wanted_level.clamp(1, 6),
            hud.wanted_evading,
        )
    };

    let t = anim_secs();
    let active_col = if evading {
        let wave = 0.5 + 0.5 * (t * 4.2).sin();
        theme.wanted_active_color.with_alpha(0.25 + 0.70 * wave)
    } else if level > 0 {
        // Crisp red/blue police alternation (~3.2 Hz).
        if ((t * 3.2) as i32) % 2 == 0 {
            theme.wanted_active_color
        } else {
            theme.wanted_flash_color
        }
    } else {
        theme.wanted_active_color
    };
    let inactive_col = ColorRgba::new(0.12, 0.14, 0.18, 0.42);
    let shadow_col = [0.0, 0.0, 0.0, 0.78];

    let has_status = hud.wanted_witnesses || evading || hud.wanted_pursuers > 0;
    let icon_area_h = if has_status { (rect.h * 0.64).max(16.0) } else { rect.h - 4.0 };
    let icon_sz = (icon_area_h * 0.82).clamp(14.0, (rect.w - 16.0) / max_level as f32 - 4.0);
    let gap = (icon_sz * 0.24).clamp(4.0, 10.0);
    let total_w = max_level as f32 * icon_sz + (max_level.saturating_sub(1) as f32) * gap;
    let start_x = rect.x + rect.w - 8.0 - total_w;
    let cy = rect.y + icon_area_h * 0.5 + 2.0;

    for i in 0..max_level {
        let slot_x = start_x + i as f32 * (icon_sz + gap);
        let cx = slot_x + icon_sz * 0.5;
        let is_lit = i < level;
        let col = if is_lit { active_col.to_array() } else { inactive_col.to_array() };

        if let Some(path) = wanted_icon_path {
            surface.image(path, slot_x + 1.5, cy - icon_sz * 0.5 + 1.5, icon_sz, icon_sz, shadow_col);
            surface.image(path, slot_x, cy - icon_sz * 0.5, icon_sz, icon_sz, col);
        } else {
            draw_wanted_vector_icon(surface, theme.wanted_style, cx, cy, icon_sz * 0.48, col, shadow_col);
        }
    }

    if has_status {
        let status = if hud.wanted_witnesses && level == 0 {
            "WITNESS".to_owned()
        } else if evading {
            "EVADING".to_owned()
        } else if hud.wanted_pursuers > 0 {
            format!("PURSUIT  ({})", hud.wanted_pursuers)
        } else {
            String::new()
        };
        if !status.is_empty() {
            let sy = rect.y + icon_area_h + 1.0;
            surface.text(rect.x + rect.w - 7.0, sy + 1.0, &status, 0.56, shadow_col, 2);
            surface.text(rect.x + rect.w - 8.0, sy, &status, 0.56, active_col.to_array(), 2);
        }
    }
}

fn draw_wanted_vector_icon(
    surface: &Overlay,
    style: WantedIconStyle,
    cx: f32,
    cy: f32,
    radius: f32,
    col: [f32; 4],
    shadow: [f32; 4],
) {
    match style {
        WantedIconStyle::Stars => {
            draw_star(surface, cx + 1.2, cy + 1.4, radius, radius * 0.42, shadow);
            draw_star(surface, cx, cy, radius, radius * 0.42, col);
        }
        WantedIconStyle::Diamonds => {
            draw_diamond(surface, cx + 1.2, cy + 1.4, radius * 0.92, shadow);
            draw_diamond(surface, cx, cy, radius * 0.92, col);
        }
        WantedIconStyle::Chevrons => {
            let w = radius * 0.95;
            let h = radius * 0.52;
            for dy in [-radius * 0.28, radius * 0.22] {
                surface.line(cx - w + 1.0, cy + dy + h + 1.0, cx + 1.0, cy + dy - h * 0.3 + 1.0, shadow, 2.8);
                surface.line(cx + 1.0, cy + dy - h * 0.3 + 1.0, cx + w + 1.0, cy + dy + h + 1.0, shadow, 2.8);
                surface.line(cx - w, cy + dy + h, cx, cy + dy - h * 0.3, col, 2.4);
                surface.line(cx, cy + dy - h * 0.3, cx + w, cy + dy + h, col, 2.4);
            }
        }
        WantedIconStyle::Bars => {
            let bw = radius * 1.75;
            let bh = (radius * 0.72).max(5.0);
            surface.rect(cx - bw * 0.5 + 1.2, cy - bh * 0.5 + 1.4, bw, bh, shadow, 2.0);
            surface.rect(cx - bw * 0.5, cy - bh * 0.5, bw, bh, col, 2.0);
            surface.outline(cx - bw * 0.5, cy - bh * 0.5, bw, bh, [0.0, 0.0, 0.0, 0.65], 2.0, 1.0);
        }
        WantedIconStyle::Badges => {
            draw_hex(surface, cx + 1.2, cy + 1.4, radius * 0.95, shadow);
            draw_hex(surface, cx, cy, radius * 0.95, col);
            surface.circle(cx, cy, radius * 0.32, [1.0, 1.0, 1.0, col[3] * 0.85], 0.0);
        }
        WantedIconStyle::Vanilla => {}
    }
}

fn draw_star(surface: &Overlay, cx: f32, cy: f32, outer_r: f32, inner_r: f32, col: [f32; 4]) {
    let mut pts = [(0.0_f32, 0.0_f32); 10];
    for (i, pt) in pts.iter_mut().enumerate() {
        let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * (TAU / 10.0);
        let r = if i % 2 == 0 { outer_r } else { inner_r };
        *pt = (cx + angle.cos() * r, cy + angle.sin() * r);
    }
    for i in 0..10 {
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[(i + 1) % 10];
        surface.triangle(cx, cy, x1, y1, x2, y2, col);
    }
}

fn draw_diamond(surface: &Overlay, cx: f32, cy: f32, r: f32, col: [f32; 4]) {
    surface.triangle(cx, cy - r, cx + r * 0.78, cy, cx - r * 0.78, cy, col);
    surface.triangle(cx - r * 0.78, cy, cx + r * 0.78, cy, cx, cy + r, col);
}

fn draw_hex(surface: &Overlay, cx: f32, cy: f32, r: f32, col: [f32; 4]) {
    let mut pts = [(0.0_f32, 0.0_f32); 6];
    for (i, pt) in pts.iter_mut().enumerate() {
        let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * (TAU / 6.0);
        *pt = (cx + angle.cos() * r, cy + angle.sin() * r);
    }
    for i in 0..6 {
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[(i + 1) % 6];
        surface.triangle(cx, cy, x1, y1, x2, y2, col);
    }
}

struct PromptPill<'a> {
    rect: Rect,
    scale: f32,
    label: String,
    label_size: (f32, f32),
    // Badge widths include padding. Heights are the measured text heights.
    badges: Vec<(&'a str, f32, f32)>,
}

fn plan_prompt_pills(
    entries: &[PromptBarEntry],
    rect: Rect,
    sw: f32,
    sh: f32,
    measure: impl Fn(&str, f32) -> (f32, f32),
) -> Vec<PromptPill<'_>> {
    let left = rect.x.max(8.0).ceil();
    let right = (rect.x + rect.w).min(sw - 8.0).floor();
    let width = right - left;
    let scale = (sh / 1080.0).clamp(0.75, 2.0);
    let height = (36.0 * scale).clamp(26.0, 56.0);
    if width <= 0.0 || sh < height + 16.0 {
        return Vec::new();
    }
    let mut x = right;
    let mut y = (rect.y + (rect.h - height) * 0.5).clamp(8.0, sh - height - 8.0);
    let mut pills = Vec::with_capacity(entries.len());
    for entry in entries.iter().rev() {
        let mut s = scale;
        let mut label = entry.label.to_ascii_uppercase();
        let mut badges = Vec::with_capacity(entry.keys.len());
        let (pill_w, label_size) = loop {
            badges.clear();
            let mut fixed = 24.0 * s;
            for (i, key) in entry.keys.iter().enumerate() {
                let (kw, kh) = measure(key, 0.84 * s);
                let badge_w = kw.max(16.0 * s) + 14.0 * s;
                fixed += badge_w + if i == 0 { 9.0 * s } else { 5.0 * s };
                badges.push((key.as_str(), badge_w, kh));
            }
            let mut size = measure(&label, 0.94 * s);
            if fixed + size.0 > width {
                let minimum = fixed + measure("...", 0.94 * s).0;
                if minimum > width && s > 0.01 {
                    // Re-measure at the smaller scale: the host rounds glyphs to pixels.
                    s *= (width / minimum).min(0.9);
                    continue;
                }
                let mut lo = 0;
                let mut hi = label.len();
                while lo < hi {
                    let mid = label.ceil_char_boundary((lo + hi).div_ceil(2));
                    let candidate = format!("{}...", &label[..mid]);
                    if fixed + measure(&candidate, 0.94 * s).0 <= width {
                        lo = mid;
                    } else {
                        hi = label.floor_char_boundary(mid - 1);
                    }
                }
                label.truncate(lo);
                label.push_str("...");
                size = measure(&label, 0.94 * s);
            }
            break ((fixed + size.0).max(56.0 * s).min(width), size);
        };
        if x - pill_w < left && x != right {
            x = right;
            y -= height + 6.0 * scale;
        }
        let px = (x - pill_w).max(left);
        pills.push(PromptPill {
            rect: Rect::new(px, y, pill_w, height),
            scale: s,
            label,
            label_size,
            badges,
        });
        x = px - 12.0 * scale;
    }
    // A widget dragged to the top edge may need the whole stack nudged down.
    if y < 8.0 {
        for pill in &mut pills {
            pill.rect.y += 8.0 - y;
        }
        pills.retain(|p| p.rect.y + height <= sh - 8.0);
    }
    pills
}

// Pills wrap upward from the configured bar, so its editor rect alone cannot predict
// a collision. Keep the stack together below the legend when it fits.
fn clear_wheel_footer(pills: &mut [PromptPill<'_>], footer: Rect, sh: f32) {
    let (Some(first), Some(last)) = (pills.first(), pills.last()) else { return };
    let top = last.rect.y;
    let bottom = first.rect.y + first.rect.h;
    let gap = 6. * first.scale;
    let below = footer.y + footer.h + gap;
    let above = footer.y - 2. * gap;
    if top >= below || bottom <= above {
        return;
    }
    let shift = if bottom + (below - top) <= sh - 8. {
        below - top
    } else {
        above - bottom
    };
    for pill in pills {
        pill.rect.y += shift;
    }
}

/// Renders the themed bottom-right instructional prompts bar directly from `PromptsBarSnapshot`.
pub fn render_prompts_bar(
    surface: &Overlay,
    layout: &HudLayout,
    theme: &ResolvedTheme,
    prompts: &crate::fwui_hooks::PromptsBarSnapshot,
    editor_open: bool,
    wheel_footer: Option<Rect>,
) {
    let sw = surface.width;
    let sh = surface.height;
    let (rect, show_bg) = if let Some(elem) = layout.find("hud_prompts") {
        if !elem.visible && !editor_open {
            return;
        }
        (
            Rect::from_array(elem.screen_rect_px(sw, sh)),
            elem.effective_background(theme.hud_widget_backgrounds),
        )
    } else {
        (
            Rect::new(sw * 0.58, sh * 0.915, sw * 0.40, sh * 0.055),
            theme.hud_widget_backgrounds,
        )
    };

    let preview_entries;
    let entries = if prompts.entries.is_empty() && editor_open {
        preview_entries = [
            PromptBarEntry {
                label: "DROP".to_owned(),
                keys: vec!["BKSP".to_owned()],
                ..Default::default()
            },
            PromptBarEntry {
                label: "PUT ON".to_owned(),
                keys: vec!["E".to_owned()],
                ..Default::default()
            },
        ];
        &preview_entries[..]
    } else {
        &prompts.entries[..]
    };
    if entries.is_empty() {
        return;
    }

    let editorial = theme.corner_radius <= 2.0;
    let shadow_col = [0.0, 0.0, 0.0, 0.84];
    let r = (theme.corner_radius * 0.55).min(10.0);
    let mut pills = plan_prompt_pills(entries, rect, sw, sh, |text, scale| surface.measure(text, scale));
    if let Some(footer) = wheel_footer {
        clear_wheel_footer(&mut pills, footer, sh);
    }
    for pill in pills {
        let Rect {
            x: px,
            y: py,
            w: pill_w,
            h: pill_h,
        } = pill.rect;
        let s = pill.scale;
        let lbl_scale = 0.94 * s;
        let key_scale = 0.84 * s;
        let lbl = pill.label;
        let (lbl_w, lbl_h) = pill.label_size;
        // Even a rect narrower than the host's minimum glyph size must stay bounded.
        surface.push_clip(px, py, pill_w, pill_h);
        if show_bg {
            surface.rect(
                px,
                py,
                pill_w,
                pill_h,
                theme.surface_bg.with_alpha(0.88).to_array(),
                r,
            );
            surface.outline(
                px,
                py,
                pill_w,
                pill_h,
                theme.surface_border.with_alpha(0.78).to_array(),
                r,
                1.0,
            );
        }

        let tx = px + 12.0 * s;
        let ty = py + (pill_h - lbl_h.max(14.0 * s)) * 0.5;
        if !show_bg {
            surface.text(tx + 1.2, ty + 1.2, &lbl, lbl_scale, shadow_col, 0);
        }
        surface.text(tx, ty, &lbl, lbl_scale, theme.text_primary.to_array(), 0);

        let mut kx = tx + lbl_w + 9.0 * s;
        for (k, badge_w, kh) in pill.badges {
            let badge_h = (pill_h - 8.0 * s).max(20.0);
            let by = py + (pill_h - badge_h) * 0.5;
            if editorial {
                surface.rect(kx, by, badge_w, badge_h, [17. / 255., 17. / 255., 16. / 255., 0.88], 1.0);
                surface.outline(kx, by, badge_w, badge_h, theme.text_muted.with_alpha(0.62).to_array(), 1.0, 1.0);
                surface.text(kx + badge_w * 0.5, by + (badge_h - kh.max(12.0 * s)) * 0.5, k, key_scale, crate::ui_kit::BONE.to_array(), 1);
            } else {
                surface.rect(
                    kx,
                    by,
                    badge_w,
                    badge_h,
                    theme.surface_alt.with_alpha(0.95).to_array(),
                    4.0,
                );
                surface.outline(
                    kx,
                    by,
                    badge_w,
                    badge_h,
                    theme.accent.with_alpha(0.85).to_array(),
                    4.0,
                    1.0,
                );
                surface.text(
                    kx + badge_w * 0.5,
                    by + (badge_h - kh.max(12.0 * s)) * 0.5,
                    k,
                    key_scale,
                    theme.accent.to_array(),
                    1,
                );
            }
            kx += badge_w + 5.0 * s;
        }
        surface.pop_clip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_hud_wire_modes_and_visibility() {
        let data = HudTelemetrySnapshot { show_health_dynamic: true, ..Default::default() };
        let off = HudDisplayMode::Off.snapshot(&data);
        assert_eq!(off.mode, "off");
        assert!(!off.show_health);
        let dynamic = HudDisplayMode::Dynamic.snapshot(&data);
        assert_eq!(dynamic.mode, "dynamic");
        assert!(dynamic.show_health && !dynamic.show_armor);
        let always = HudDisplayMode::AlwaysOn.snapshot(&data);
        assert_eq!(always.mode, "always_on");
        assert!(always.show_health && always.show_armor && always.show_focus && always.show_stamina);
    }


    #[test]
    fn stamina_and_vitals_follow_separate_dynamic_flags() {
        let theme = crate::theme::ThemePack::default().resolve();
        let bars = |hp, arm, foc, stm, mode, preview| {
            let data = HudTelemetrySnapshot {
                show_health_dynamic: hp,
                show_armor_dynamic: arm,
                show_focus_dynamic: foc,
                show_vitals_dynamic: hp || arm || foc,
                show_stamina_bar: stm,
                ..Default::default()
            };
            vital_bars(&data, &theme, mode, preview).map(|bar| bar.id).collect::<Vec<_>>()
        };
        let dynamic = HudDisplayMode::Dynamic;
        assert!(bars(false, false, false, false, dynamic, false).is_empty());
        assert_eq!(bars(false, false, false, true, dynamic, false), ["hud_stamina"]);
        assert_eq!(bars(true, false, false, false, dynamic, false), ["hud_health"]);
        assert_eq!(bars(false, true, false, false, dynamic, false), ["hud_armor"]);
        assert_eq!(bars(false, false, true, false, dynamic, false), ["hud_focus"]);
        assert_eq!(bars(true, false, true, true, dynamic, false), ["hud_health", "hud_focus", "hud_stamina"]);
        let all = ["hud_health", "hud_armor", "hud_focus", "hud_stamina"];
        assert_eq!(bars(false, false, false, false, dynamic, true), all);
        assert_eq!(bars(false, false, false, false, HudDisplayMode::AlwaysOn, false), all);
    }

    #[test]
    fn vignette_bands_stay_inside_normal_and_expanded_rounded_frames() {
        for (w, h) in [(278., 155.), (540., 324.), (24., 16.)] {
            let frame = Rect::new(13., 27., w, h);
            for r in [0., 8., h * 0.5] {
                let mut last = 1.0;
                vignette_bands(frame, r, |bands, outer, inner| {
                    assert_eq!(last, outer);
                    assert!(inner < outer && inner >= 0.);
                    last = inner;
                    if outer == 1.0 {
                        assert_eq!(bands[0].x, frame.x + r);
                        assert_eq!(bands[2].y, frame.y + r);
                    }
                    for band in bands {
                        for x in [band.x, band.x + band.w] {
                            for y in [band.y, band.y + band.h] {
                                let dx = ((x - frame.x - w * 0.5).abs() - (w * 0.5 - r)).max(0.);
                                let dy = ((y - frame.y - h * 0.5).abs() - (h * 0.5 - r)).max(0.);
                                assert!(dx.hypot(dy) <= r + 0.001);
                            }
                        }
                    }
                });
                assert_eq!(last, 0.);
            }
        }
    }

    fn prompt(label: &str, keys: &[&str]) -> PromptBarEntry {
        PromptBarEntry {
            label: label.to_owned(),
            keys: keys.iter().map(|k| k.to_string()).collect(),
            ..Default::default()
        }
    }

    fn measure_prompt(text: &str, scale: f32) -> (f32, f32) {
        (text.chars().count() as f32 * 12.0 * scale, 18.0 * scale)
    }

    fn assert_prompt_bounds(pills: &[PromptPill<'_>], rect: Rect) {
        for pill in pills {
            let r = pill.rect;
            assert!(r.x >= rect.x.max(8.0) && r.x + r.w <= (rect.x + rect.w).min(1272.0));
            assert!(r.y >= 8.0 && r.y + r.h <= 712.0);
            let mut used = pill.label_size.0 + 24.0 * pill.scale;
            for (i, &(_, w, _)) in pill.badges.iter().enumerate() {
                used += w + if i == 0 { 9.0 } else { 5.0 } * pill.scale;
            }
            assert!(used <= r.w + 0.001);
        }
        for pair in pills.windows(2) {
            let (right, next) = (pair[0].rect, pair[1].rect);
            assert!(next.y + next.h < right.y || (next.y == right.y && next.x + next.w < right.x));
        }
    }

    #[test]
    fn four_prompts_wrap_upward_as_whole_units_at_720p() {
        let entries = [
            prompt("WEAR STYLE", &["1", "2"]),
            prompt("DROP", &["BKSP"]),
            prompt("STOW LONGARMS", &["E"]),
            prompt("TAKE AMMO PACK", &["F"]),
        ];
        let rect = Rect::new(742.0, 659.0, 512.0, 40.0);
        let pills = plan_prompt_pills(&entries, rect, 1280.0, 720.0, measure_prompt);
        assert_eq!(pills.len(), 4);
        assert_eq!(pills[0].rect.y, pills[1].rect.y);
        assert!(pills[3].rect.y < pills[0].rect.y);
        assert_eq!(pills[3].label, "WEAR STYLE");
        assert_eq!(
            pills[3].badges.iter().map(|b| b.0).collect::<Vec<_>>(),
            ["1", "2"]
        );
        assert_prompt_bounds(&pills, rect);
    }

    #[test]
    fn wrapped_prompts_clear_the_wheel_legend_at_720p() {
        let ov = crate::svg_atlas::tests::test_overlay();
        let footer = crate::weapon_panel::wheel_footer(&ov);
        let rect = Rect::from_array(HudLayout::default().find("hud_prompts").unwrap()
            .screen_rect_px(ov.width, ov.height));
        for count in [1, 2, 4] {
            let entries = vec![prompt("Long instructional prompt", &["E"]); count];
            let mut pills = plan_prompt_pills(&entries, rect, ov.width, ov.height, measure_prompt);
            assert_eq!(pills.len(), count);
            clear_wheel_footer(&mut pills, footer, ov.height);
            assert_prompt_bounds(&pills, rect);
            for pill in pills {
                assert!(pill.rect.y > footer.y + footer.h || pill.rect.y + pill.rect.h < footer.y);
            }
        }
    }

    #[test]
    fn prompt_label_fits_localized_text_and_narrow_editor_edges() {
        let entries = [prompt(
            "Übergröße für Ausrüstungsgegenstände",
            &["SHIFT/CTRL", "E"],
        )];
        for rect in [
            Rect::new(1100.0, 700.0, 280.0, 40.0),
            Rect::new(-20.0, 0.0, 88.0, 20.0),
        ] {
            let pills = plan_prompt_pills(&entries, rect, 1280.0, 720.0, measure_prompt);
            assert_eq!(pills.len(), 1);
            assert!(pills[0].label.ends_with("..."));
            assert_eq!(pills[0].badges.len(), 2);
            assert_prompt_bounds(&pills, rect);
        }
        let outside = Rect::new(1280.0, 40.0, 100.0, 30.0);
        assert!(plan_prompt_pills(&entries, outside, 1280.0, 720.0, measure_prompt).is_empty());
    }

    #[test]
    fn hud_display_mode_cycles_cleanly() {
        assert_eq!(HudDisplayMode::Dynamic.next(), HudDisplayMode::AlwaysOn);
        assert_eq!(HudDisplayMode::AlwaysOn.next(), HudDisplayMode::Off);
        assert_eq!(HudDisplayMode::Off.next(), HudDisplayMode::Dynamic);
        assert_eq!(HudDisplayMode::Dynamic.label(), "Dynamic");
    }

    #[test]
    fn minimum_money_widget_fits_large_amounts_with_and_without_bank() {
        use crate::test_support::{CALLS, Recorder};
        use crate::theme::ThemePack;

        let recorder = Recorder::scaled(10., 18.);
        let ov = Overlay::new(&recorder);
        let mut element = HudLayout::default().find("hud_money").unwrap().clone();
        element.scale = 0.01;
        let rect = Rect::from_array(element.screen_rect_px(ov.width, ov.height));
        assert_eq!((rect.w, rect.h), (156., 44.));
        for (editorial, theme) in [(true, ThemePack::editorial().resolve()), (false, ThemePack::default().resolve())] {
            for bank in [0, 999_999_999] {
                let hud = HudTelemetrySnapshot { bank, cash: 999_999_999, ..Default::default() };
                let mut fonts = CustomFontCache::default();
                CALLS.take();
                draw_money_widget(&ov, &mut fonts, rect, &theme, &hud, true);
                let calls = CALLS.take();
                let rows = if bank == 0 { 1 } else { 2 };
                assert_eq!(calls.quads.len(), if editorial { rows } else { 0 });
                assert_eq!(calls.texts.len(), if editorial { rows } else { rows * 2 });
                if editorial {
                    assert!((10..=22).any(|px| fonts.has_display_label("$999,999,999", px as f32)));
                }
                for i in 0..rows {
                    let (label, bounds) = &calls.texts[if editorial { i } else { i * 2 }];
                    assert_eq!(label, if i + 1 == rows { "CASH" } else { "BUCKME" });
                    let (left, right) = if editorial {
                        let quad = calls.quads[i];
                        (quad[0].x, quad[1].x)
                    } else {
                        let (amount, value) = &calls.texts[i * 2 + 1];
                        assert_eq!(amount, "$999,999,999");
                        (value.x, value.x + value.w)
                    };
                    assert!(left >= bounds.x + bounds.w + 10. - 0.001, "{label}: {bounds:?} vs {left}");
                    assert!(left < right && (right - (rect.x + rect.w - 11.)).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn format_dollars_inserts_commas_and_handles_signs() {
        assert_eq!(format_dollars(0), "$0");
        assert_eq!(format_dollars(42), "$42");
        assert_eq!(format_dollars(1250), "$1,250");
        assert_eq!(format_dollars(1_234_567), "$1,234,567");
        assert_eq!(format_dollars(-50), "-$50");
        assert_eq!(format_dollars(-1000), "-$1,000");
    }
}

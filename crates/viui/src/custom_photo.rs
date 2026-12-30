//! Theme-aware Photo Studio panel. Camera input stays native outside the panel.
use crate::fwui_hooks::PhotoTelemetrySnapshot;
use crate::input::PointerFrame;
use crate::render::{CustomFontCache, Rect, draw_button};
use crate::theme::{ColorRgba, ResolvedTheme};
use crate::ui_kit::{BONE, display, draw_hairline, draw_setting_row, draw_wayfinding_bar, wash};
use pengvin_mod::overlay::Overlay;

#[derive(Default, Debug, PartialEq)]
pub enum PhotoUiAction {
    #[default]
    None,
    SelectTab(u32),
    SelectRow(u32),
    StepRow {
        row: u32,
        delta: i32,
    },
    SetFrac {
        row: u32,
        frac: f32,
    },
    ActivateRow(u32),
    Command(&'static str),
    ToggleCustom,
}
#[derive(Default)]
pub struct CustomPhotoOutput {
    pub action: PhotoUiAction,
    pub capture_zone: Option<Rect>,
    pub hovered: bool,
}
#[derive(Default)]
struct Interaction {
    drag: Option<u32>,
    hold: Option<(u32, i32, f32)>,
    first: usize,
    tab: Option<u32>,
    selected: Option<i32>,
}
pub struct CustomPhotoMenu {
    pub enabled: bool,
    state: Interaction,
}
impl Default for CustomPhotoMenu {
    fn default() -> Self {
        Self {
            enabled: true,
            state: Interaction::default(),
        }
    }
}

fn sanitize_stock_text(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains(['\u{0192}', '‹', '›']) {
        std::borrow::Cow::Owned(
            text.chars()
                .map(|c| match c {
                    '\u{0192}' => 'f',
                    '‹' => '<',
                    '›' => '>',
                    other => other,
                })
                .collect(),
        )
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

fn label(
    s: &Overlay,
    _f: &mut CustomFontCache,
    r: Rect,
    text: &str,
    px: f32,
    color: ColorRgba,
    center: bool,
) {
    let text = sanitize_stock_text(text);
    let target = px.max(13.5);
    s.push_clip(r.x, r.y, r.w, r.h);
    crate::ui_kit::body(
        s,
        r,
        &text,
        target,
        color,
        i32::from(center),
    );
    s.pop_clip();
}

fn lines(s: &Overlay, f: &CustomFontCache, text: &str, w: f32) -> Vec<String> {
    let mut result = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let next = format!("{line} {word}");
        if !line.is_empty() && f.measure_named(s, "sans", &next, 14.).0 > w {
            result.push(line);
            line = word.into();
        } else {
            line = next.trim_start().into();
        }
    }
    if !line.is_empty() {
        result.push(line);
    }
    result
}

impl CustomPhotoMenu {
    pub fn stock_pill_rect(sw: f32) -> Rect {
        Rect::new((sw - 196.).max(16.), 14., 182., 32.)
    }
    pub fn render_stock_pill(s: &Overlay, p: PointerFrame, t: &ResolvedTheme) -> CustomPhotoOutput {
        let r = Self::stock_pill_rect(s.width);
        let hovered = r.contains(p.x, p.y);
        draw_button(s, r, "VIUI Photo", true, hovered, true, t);
        CustomPhotoOutput {
            hovered,
            capture_zone: Some(r),
            action: if hovered && p.left_pressed {
                PhotoUiAction::ToggleCustom
            } else {
                PhotoUiAction::None
            },
        }
    }
    pub fn reset_interaction(&mut self) {
        self.state = Interaction::default();
    }
    pub fn is_dragging(&self) -> bool {
        self.state.drag.is_some()
    }

    pub fn render_and_interact(
        &mut self,
        s: &Overlay,
        f: &mut CustomFontCache,
        p: PointerFrame,
        dt: f32,
        t: &ResolvedTheme,
        photo: &PhotoTelemetrySnapshot,
    ) -> CustomPhotoOutput {
        use PhotoUiAction::{
            ActivateRow, Command, SelectRow, SelectTab, SetFrac, StepRow, ToggleCustom,
        };
        if photo.ui_hidden || self.state.tab != Some(photo.active_tab) {
            self.reset_interaction();
        }
        if photo.ui_hidden {
            return CustomPhotoOutput::default();
        }
        self.state.tab = Some(photo.active_tab);
        if !p.left_down || p.left_released || p.left_pressed {
            self.state.drag = None;
            self.state.hold = None;
        }
        let (sw, sh) = (s.width, s.height);
        let (x, y, w, h) = (
            18.,
            18.,
            (sw * 0.285).clamp(344., 404.),
            (sh - 36.).min(684.),
        );
        let panel = Rect::new(x, y, w, h);
        let mut out = CustomPhotoOutput {
            hovered: panel.contains(p.x, p.y),
            capture_zone: Some(panel),
            ..Default::default()
        };
        let (left, right, inner, bottom) = (x + 12., x + w - 12., w - 24., y + h);
        let accent = t.accent.to_array();
        let bg = t.surface_bg.with_alpha(0.90).to_array();
        s.rect(x, y, w, h, bg, 0.);
        s.outline(x, y, w, h, t.surface_border.to_array(), 0., 1.);
        let button = |f: &mut CustomFontCache, r: Rect, text: &str, active: bool, enabled: bool| {
            let hot = enabled && r.contains(p.x, p.y);
            if active {
                if r.w >= 110. {
                    draw_wayfinding_bar(s, r, BONE);
                } else {
                    s.rect(r.x, r.y, r.w, r.h, BONE.to_array(), 0.);
                }
            } else if hot {
                s.rect(r.x, r.y, r.w, r.h, wash(t).to_array(), 0.);
            }
            let text_pad = if active && r.w >= 110. { 12. } else { 4. };
            label(
                s,
                f,
                Rect::new(r.x + 2., r.y, (r.w - text_pad).max(0.), r.h),
                text,
                14.,
                if active {
                    t.surface_bg
                } else if enabled {
                    t.text_primary
                } else {
                    t.text_muted
                },
                true,
            );
            hot && p.left_pressed
        };
        display(
            s,
            f,
            Rect::new(left, y + 6., inner - 179., 34.),
            "PHOTO STUDIO",
            26.,
            t.text_primary,
            0,
        );
        for (offset, width, text, action) in [
            (174., 94., "Stock Photo", ToggleCustom),
            (75., 35., "< Q", Command("prev_tab")),
            (35., 35., "E >", Command("next_tab")),
        ] {
            if button(
                f,
                Rect::new(right - offset, y + 9., width, 30.),
                text,
                false,
                true,
            ) {
                out.action = action;
            }
        }
        let tw = inner / 5.;
        for (i, text) in ["Camera", "Effects", "Lighting", "Vehicle", "Overlays"]
            .into_iter()
            .enumerate()
        {
            let tx = left + i as f32 * tw;
            let active = i as u32 == photo.active_tab;
            if button(f, Rect::new(tx, y + 47., tw - 2., 30.), text, active, true) {
                out.action = SelectTab(i as u32);
            }
            if active {
                s.rect(tx, y + 77., tw - 2., 2., accent, 1.);
            }
        }

        draw_hairline(s, left, y + 79., inner, t);
        let top = y + 89.;
        let visible = (((bottom - 121. - top) / 54.) as usize).max(1);
        let list = Rect::new(left, top, inner, visible as f32 * 54.);
        let first = &mut self.state.first;
        if self.state.selected != Some(photo.selected_row) {
            self.state.selected = Some(photo.selected_row);
            if let Some(i) = photo
                .rows
                .iter()
                .position(|row| row.index as i32 == photo.selected_row)
            {
                *first = (*first).clamp((i + 1).saturating_sub(visible), i);
            }
        }
        if list.contains(p.x, p.y) && self.state.drag.is_none() {
            let ticks = if p.wheel.unsigned_abs() >= 120 {
                p.wheel / 120
            } else {
                p.wheel
            };
            *first = first.saturating_add_signed(-(ticks as isize));
        }
        *first = (*first).min(photo.rows.len().saturating_sub(visible));
        let hold = self.state.hold.take();
        let drag = self.state.drag.take();
        for (i, row) in photo.rows.iter().skip(*first).take(visible).enumerate() {
            let ry = top + i as f32 * 54.;
            let idx = row.index;
            let hot = !row.disabled && Rect::new(left, ry, inner, 50.).contains(p.x, p.y);
            let focused = row.selected
                || photo.selected_row == idx as i32
                || (photo.selected_row < 0 && !photo.description.is_empty() && i == 0 && *first == 0);
            let ink = if row.disabled {
                t.text_muted
            } else {
                t.text_primary
            };
            draw_setting_row(s, Rect::new(left, ry, inner, 50.), focused, hot);
            let slider = row.kind == "slider";
            let cy = if slider { ry + 4. } else { ry + 11. };
            let mut end = right - 6.;
            if hot && p.left_pressed {
                out.action = if row.selected && row.kind == "slot" {
                    ActivateRow(idx)
                } else {
                    SelectRow(idx)
                };
            }
            match row.kind {
                "slider" | "enum" => {
                    if !slider {
                        label(
                            s,
                            f,
                            Rect::new(end - 42., cy, 42., 28.),
                            &format!("{}/{}", row.enum_index, row.enum_count),
                            13.,
                            ink,
                            true,
                        );
                        end -= 44.;
                    }
                    let width = if slider { 116. } else { 140. };
                    label(
                        s,
                        f,
                        Rect::new(end - width + 27., cy, width - 54., 28.),
                        &row.value,
                        14.,
                        ink,
                        true,
                    );
                    for (bx, text, delta) in [(end - width, "<", -1), (end - 25., ">", 1)] {
                        let r = Rect::new(bx, cy, 25., 28.);
                        if button(f, r, text, false, !row.disabled) {
                            out.action = StepRow { row: idx, delta };
                            if p.left_down {
                                self.state.hold = Some((idx, delta, 0.32));
                            }
                        } else if hot
                            && r.contains(p.x, p.y)
                            && let Some((id, d, mut delay)) = hold
                            && id == idx
                            && d == delta
                        {
                            delay -= dt;
                            if delay <= 0. {
                                out.action = StepRow { row: idx, delta };
                                delay += 0.055;
                            }
                            self.state.hold = Some((idx, delta, delay));
                        }
                    }
                    end -= width;
                    if slider {
                        let track = Rect::new(left + 10., ry + 33., inner - 20., 17.);
                        let mut frac = row.meter_frac.clamp(0., 1.);
                        if !row.disabled
                            && ((p.left_pressed && track.contains(p.x, p.y)) || drag == Some(idx))
                        {
                            frac = ((p.x - track.x) / track.w).clamp(0., 1.);
                            out.action = SetFrac { row: idx, frac };
                            if p.left_down {
                                self.state.drag = Some(idx);
                            }
                        }
                        let start = row.meter_start_frac.clamp(0., 1.);
                        // Opaque inactive track (#85817A) ensures >= 3:1 contrast against matte panel.
                        let track_inactive = [133. / 255., 129. / 255., 122. / 255., 1.0];
                        s.rect(
                            track.x,
                            ry + 39.,
                            track.w,
                            4.,
                            track_inactive,
                            0.,
                        );
                        s.rect(
                            track.x + track.w * start.min(frac),
                            ry + 39.,
                            track.w * (frac - start).abs(),
                            4.,
                            accent,
                            0.,
                        );
                        s.circle(track.x + track.w * frac, ry + 41., 5., accent, 0.);
                    }
                }
                "toggle" => {
                    end -= 60.;
                    if button(
                        f,
                        Rect::new(end, cy, 60., 28.),
                        if row.toggle_on { "ON" } else { "OFF" },
                        row.toggle_on,
                        !row.disabled,
                    ) {
                        out.action = StepRow {
                            row: idx,
                            delta: if row.toggle_on { -1 } else { 1 },
                        };
                    }
                }
                _ => {
                    end -= 96.;
                    label(
                        s,
                        f,
                        Rect::new(end, cy, 96., 28.),
                        &row.value,
                        14.,
                        ink,
                        true,
                    );
                }
            }
            label(
                s,
                f,
                Rect::new(left + 10., cy, end - left - 16., 28.),
                &row.label,
                16.,
                ink,
                false,
            );
        }
        if photo.rows.len() > visible {
            let unit = list.h / photo.rows.len() as f32;
            s.rect(
                right + 3.,
                top + *first as f32 * unit,
                3.,
                visible as f32 * unit,
                accent,
                1.,
            );
        }
        for (i, line) in lines(s, f, &photo.description, inner)
            .iter()
            .take(3)
            .enumerate()
        {
            label(
                s,
                f,
                Rect::new(left, bottom - 121. + 18. * i as f32, inner, 18.),
                line,
                14.,
                t.text_muted,
                false,
            );
        }
        // Prompt label IDs identify presentation only. Save and Back require physical input.
        let prompt = |id, fallback: &'static str| {
            photo.prompts.iter().find(|p| p.node_id == Some(id))
                .map_or(fallback, |p| p.label.as_str())
        };
        let bw = (inner - 6.) / 2.;
        for (i, (text, name)) in [
            (prompt(0xdc99_eada_e8ea_183f, "Enter"), None),
            (prompt(0xdca9_a448_e8ea_183f, "Restore"), Some("restore")),
            (prompt(0x5ae2_2b8e_e8ea_183f, "Hide UI"), Some("hide_ui")),
            (prompt(0x2d37_6de9_e8ea_183f, "Esc"), None),
        ]
        .into_iter()
        .enumerate()
        {
            if button(
                f,
                Rect::new(
                    left + (i % 2) as f32 * (bw + 6.),
                    bottom - 72. + (i / 2) as f32 * 34.,
                    bw,
                    30.,
                ),
                text,
                i == 0,
                name.is_some(),
            ) && let Some(name) = name {
                out.action = Command(name);
            }
        }
        let available = sw - right - 58.;
        if available > 80. {
            let entries: Vec<(&str, &str, &str)> = photo
                .prompts
                .iter()
                .map(|v| (v.key.as_str(), "", v.label.as_str()))
                .collect();
            if !entries.is_empty() {
                let mut total_w = 16.0_f32;
                let widths: Vec<f32> = entries
                    .iter()
                    .map(|(k, _, lbl)| {
                        let kw = if k.is_empty() {
                            0.
                        } else {
                            (s.measure(k, crate::ui_kit::body_scale(s, 13.5)).0 + 12.).max(24.) + 6.
                        };
                        let lw = s.measure(lbl, crate::ui_kit::body_scale(s, 13.5)).0 + 12.;
                        kw + lw
                    })
                    .collect();
                total_w += widths.iter().sum::<f32>();
                let bar_w = total_w.min(available);
                let bar_h = 34.;
                let bx = sw - bar_w - 18.;
                let by = sh - bar_h - 18.;
                s.rect(bx, by, bar_w, bar_h, bg, 0.);
                s.outline(bx, by, bar_w, bar_h, t.surface_border.to_array(), 0., 1.);
                let mut cx = bx + 10.;
                s.push_clip(bx, by, bar_w, bar_h);
                for (entry, cw) in entries.into_iter().zip(widths) {
                    if cx + cw > bx + bar_w + 2. {
                        break;
                    }
                    crate::ui_kit::draw_shortcut(s, Rect::new(cx, by + 2., cw, bar_h - 4.), 1.0, t, entry);
                    cx += cw;
                }
                s.pop_clip();
            }
            if photo.toast_visible && !photo.toast_text.is_empty() {
                let width =
                    (s.measure(&photo.toast_text, crate::ui_kit::body_scale(s, 14.5)).0 + 28.)
                        .min(available);
                let tx = right + 30. + (available - width) / 2.;
                s.rect(tx, y, width, 36., bg, 0.);
                s.outline(tx, y, width, 36., t.surface_border.to_array(), 0., 1.);
                label(
                    s,
                    f,
                    Rect::new(tx + 8., y, width - 16., 36.),
                    &photo.toast_text,
                    14.5,
                    t.text_primary,
                    true,
                );
            }
        }
        if self.is_dragging() {
            out.capture_zone = Some(Rect::new(0., 0., sw, sh));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PhotoUiAction::*;
    fn frame(
        menu: &mut CustomPhotoMenu,
        x: f32,
        y: f32,
        pressed: bool,
        down: bool,
        dt: f32,
        tab: u32,
        hidden: bool,
    ) -> CustomPhotoOutput {
        menu.render_and_interact(
            &crate::svg_atlas::tests::test_overlay(),
            &mut CustomFontCache::default(),
            PointerFrame {
                x,
                y,
                left_down: down,
                left_pressed: pressed,
                left_released: !down,
                ..Default::default()
            },
            dt,
            &crate::theme::ThemePack::vice_midnight().resolve(),
            &PhotoTelemetrySnapshot {
                active: true,
                ui_hidden: hidden,
                active_tab: tab,
                rows: vec![crate::fwui_hooks::PhotoRowSnapshot {
                    kind: "slider",
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
    }
    #[test]
    fn sanitize_replaces_missing_stock_glyphs() {
        assert_eq!(sanitize_stock_text("ƒ/16.5").as_ref(), "f/16.5");
        assert_eq!(sanitize_stock_text("‹ Q  E ›").as_ref(), "< Q  E >");
        assert_eq!(sanitize_stock_text("100%").as_ref(), "100%");
    }

    #[test]
    fn stock_pill_bounds() {
        assert_eq!(
            CustomPhotoMenu::stock_pill_rect(1280.),
            Rect::new(1084., 14., 182., 32.)
        );
    }
    #[test]
    fn drag_captures_screen_and_clamps() {
        let mut m = CustomPhotoMenu::default();
        for (x, pressed, want) in [(200.4, true, 0.5), (-1., false, 0.), (900., false, 1.)] {
            let out = frame(&mut m, x, 148., pressed, true, 0., 0, false);
            assert_eq!(out.capture_zone, Some(Rect::new(0., 0., 1280., 720.)));
            assert!(matches!(out.action,SetFrac{row:0,frac} if (frac-want).abs()<0.001));
        }
        assert_eq!(
            frame(&mut m, 900., 148., false, false, 0., 0, false).action,
            None
        );
        assert!(!m.is_dragging());
    }
    #[test]
    fn repeat_stops_on_release_or_tab_change() {
        let mut m = CustomPhotoMenu::default();
        let mut click =
            |press, down, dt, tab| frame(&mut m, 355., 125., press, down, dt, tab, false).action;
        let step = || StepRow { row: 0, delta: 1 };
        assert_eq!(click(true, true, 0., 0), step());
        assert_eq!(click(false, true, 0.31, 0), None);
        assert_eq!(click(false, true, 0.011, 0), step());
        assert_eq!(click(false, true, 0.055, 0), step());
        assert_eq!(click(false, false, 1., 0), None);
        assert_eq!(click(true, true, 0., 0), step());
        assert_eq!(click(false, true, 1., 1), None);
    }
    #[test]
    fn hidden_clears_interaction() {
        let mut m = CustomPhotoMenu::default();
        for y in [148., 125.] {
            frame(&mut m, 355., y, true, true, 0., 0, false);
            assert!(m.is_dragging() || m.state.hold.is_some());
            assert!(
                frame(&mut m, 355., y, false, true, 1., 0, true)
                    .capture_zone
                    .is_none()
            );
            assert!(!m.is_dragging() && m.state.hold.is_none());
        }
    }
}

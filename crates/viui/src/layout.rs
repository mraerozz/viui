//! Declarative HUD & panel layout definitions, snap math, and Scaleform viewport transforms.

use serde::{Deserialize, Serialize};

/// Verified Scaleform movie hashes from PengVIn's `MOVIE_TABLE_RVA`.
pub const HASH_HUD: u32 = 0x944F_A9D9;
pub const HASH_MINIMAP: u32 = 0x3D88_F3F5;

/// Screen anchor point for responsive positioning across aspect ratios.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl Anchor {
    pub const ALL: [Anchor; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::CenterLeft,
        Self::Center,
        Self::CenterRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    fn wire_name(self) -> &'static str {
        match self {
            Self::TopLeft => "top_left",
            Self::TopCenter => "top_center",
            Self::TopRight => "top_right",
            Self::CenterLeft => "center_left",
            Self::Center => "center",
            Self::CenterRight => "center_right",
            Self::BottomLeft => "bottom_left",
            Self::BottomCenter => "bottom_center",
            Self::BottomRight => "bottom_right",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top-Left",
            Self::TopCenter => "Top-Center",
            Self::TopRight => "Top-Right",
            Self::CenterLeft => "Center-Left",
            Self::Center => "Center",
            Self::CenterRight => "Center-Right",
            Self::BottomLeft => "Bottom-Left",
            Self::BottomCenter => "Bottom-Center",
            Self::BottomRight => "Bottom-Right",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&a| a == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }
}

/// Which underlying UI target an editable layout entry controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ElementTarget {
    /// Controls a live Scaleform movie via `Scaleform::MovieImpl::SetViewport`.
    ScaleformMovie { hash: u32 },
    /// Controls a native VIUI overlay panel (such as the Vehicle Control Panel).
    CustomPanel,
    /// Reserved for direct per-node `fwuiObjectBase` overrides.
    FwuiNode { node_id: u64 },
}

/// One movable/resizable/hideable UI element persisted in `layout.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HudElementLayout {
    pub id: String,
    pub label: String,
    pub target: ElementTarget,
    #[serde(default = "default_true")]
    pub visible: bool,
    /// Horizontal offset as a fraction of viewport width (`-0.5..=0.5`, `0.0` = stock).
    #[serde(default)]
    pub offset_x: f32,
    /// Vertical offset as a fraction of viewport height (`-0.5..=0.5`, `0.0` = stock).
    #[serde(default)]
    pub offset_y: f32,
    /// Uniform scale multiplier (`0.45..=2.0`, `1.0` = stock).
    #[serde(default = "default_scale")]
    pub scale: f32,
    #[serde(default)]
    pub anchor: Anchor,
    /// Normalized `[x, y, w, h]` reference rectangle in `0.0..=1.0` screen coordinates used by
    /// the live drag/resize HUD editor and custom panels.
    #[serde(default = "default_box")]
    pub editor_box: [f32; 4],
    /// Optional per-element background card override (`None` = inherit theme default:
    /// `theme.hud_widget_backgrounds` for HUD widgets, `true` for interactive panels/tips).
    #[serde(default)]
    pub show_background: Option<bool>,
}

fn default_true() -> bool {
    true
}
fn default_scale() -> f32 {
    1.0
}
fn default_box() -> [f32; 4] {
    [0.1, 0.1, 0.2, 0.2]
}

const VITALS: [(&str, &str); 4] = [
    ("hud_health", "Health Bar"),
    ("hud_armor", "Armor Bar"),
    ("hud_focus", "Focus Meter"),
    ("hud_stamina", "Stamina Bar"),
];

fn vital_box(row: usize) -> [f32; 4] {
    // Sit flush to the right of the minimap, bottom-aligned so vehicle/street banners above
    // the radar never collide with dynamic vital bars.
    [0.200, 0.870 + row as f32 * 0.021, 0.140, 0.018]
}

impl HudElementLayout {
    pub fn is_vital(&self) -> bool {
        VITALS.iter().any(|&(id, _)| self.id == id)
    }

    pub fn is_hud_widget(&self) -> bool {
        self.is_vital()
            || matches!(self.id.as_str(), "hud_money" | "hud_weapon" | "hud_wanted" | "hud_prompts")
    }

    pub fn effective_background(&self, hud_default: bool) -> bool {
        self.show_background
            .unwrap_or_else(|| if self.is_hud_widget() { hud_default } else { true })
    }

    pub fn reset_transform(&mut self) {
        if let Some(row) = VITALS.iter().position(|&(id, _)| self.id == id) {
            self.editor_box = vital_box(row);
        }
        self.visible = true;
        self.offset_x = 0.0;
        self.offset_y = 0.0;
        self.scale = 1.0;
        self.show_background = None;
    }

    pub fn is_modified(&self) -> bool {
        !self.visible
            || self.offset_x.abs() > 0.0005
            || self.offset_y.abs() > 0.0005
            || (self.scale - 1.0).abs() > 0.002
    }

    /// Computes the current screen-space rectangle `[x, y, w, h]` in output pixels for the editor
    /// gizmo and for rendering `CustomPanel`s identically (pixel-for-pixel alignment).
    pub fn screen_rect_px(&self, screen_w: f32, screen_h: f32) -> [f32; 4] {
        let base_w = self.editor_box[2] * screen_w;
        let base_h = self.editor_box[3] * screen_h;
        let (min_w, min_h) = match self.id.as_str() {
            "vehicle_panel" => (270.0_f32, 290.0_f32),
            "radio_panel" => (440.0_f32, 360.0_f32),
            "weapon_panel" => (460.0_f32, 118.0_f32),
            _ if self.is_vital() => (64.0_f32, 1.0_f32),
            "hud_money" => (156.0_f32, 44.0_f32),
            "hud_weapon" => (176.0_f32, 56.0_f32),
            "hud_wanted" => (150.0_f32, 32.0_f32),
            "hud_prompts" => (180.0_f32, 32.0_f32),
            "hud_help_tips" => (220.0_f32, 72.0_f32),
            "hud_calls" => (220.0_f32, 68.0_f32),
            "hud_sms" => (220.0_f32, 68.0_f32),
            _ => (64.0_f32, 40.0_f32),
        };
        let w = (base_w * self.scale).clamp(min_w.min(screen_w), screen_w);
        let h = (base_h * self.scale).clamp(min_h.min(screen_h), screen_h);

        let base_cx = (self.editor_box[0] + self.editor_box[2] * 0.5) * screen_w;
        let base_cy = (self.editor_box[1] + self.editor_box[3] * 0.5) * screen_h;
        let cx = base_cx + self.offset_x * screen_w;
        let cy = base_cy + self.offset_y * screen_h;

        let x = (cx - w * 0.5).clamp(0.0, (screen_w - w).max(0.0));
        let y = (cy - h * 0.5).clamp(0.0, (screen_h - h).max(0.0));
        [x, y, w, h]
    }

    /// Sets offset cleanly from an accumulated drag origin so grid snapping never stalls small
    /// per-frame mouse deltas at high FPS.
    pub fn set_drag_from_origin(
        &mut self,
        origin_offset: [f32; 2],
        total_dx_px: f32,
        total_dy_px: f32,
        screen_w: f32,
        screen_h: f32,
        snap_step: Option<f32>,
    ) {
        if screen_w <= 1.0 || screen_h <= 1.0 {
            return;
        }
        let mut ox = (origin_offset[0] + total_dx_px / screen_w).clamp(-0.95, 0.95);
        let mut oy = (origin_offset[1] + total_dy_px / screen_h).clamp(-0.95, 0.95);
        if let Some(step) = snap_step
            && step > 0.001
        {
            ox = (ox / step).round() * step;
            oy = (oy / step).round() * step;
        }
        self.offset_x = ox;
        self.offset_y = oy;
    }

    /// Applies a pixel drag delta, clamping to screen bounds and optionally snapping to grid.
    #[cfg(test)]
    pub fn apply_drag_px(
        &mut self,
        dx_px: f32,
        dy_px: f32,
        screen_w: f32,
        screen_h: f32,
        snap_step: Option<f32>,
    ) {
        if screen_w <= 1.0 || screen_h <= 1.0 {
            return;
        }
        let mut ox = (self.offset_x + dx_px / screen_w).clamp(-0.95, 0.95);
        let mut oy = (self.offset_y + dy_px / screen_h).clamp(-0.95, 0.95);
        if let Some(step) = snap_step
            && step > 0.001
        {
            ox = (ox / step).round() * step;
            oy = (oy / step).round() * step;
        }
        self.offset_x = ox;
        self.offset_y = oy;
    }

    /// Resize bars from the bottom right independently of the wheel/slider scale.
    /// Other elements keep their original uniform resize behavior.
    pub fn apply_resize_px(&mut self, dx_px: f32, dy_px: f32, screen_w: f32, screen_h: f32) {
        if self.is_vital() {
            let [x, y, w, h] = self.screen_rect_px(screen_w, screen_h);
            let width = (w + dx_px).clamp(64.0, (screen_w - x).max(64.0));
            let height = (h + dy_px).clamp(4.0, (screen_h - y).max(4.0));
            self.scale = self.scale.clamp(0.45, 2.0);
            let bw = width / (screen_w * self.scale);
            let bh = height / (screen_h * self.scale);
            self.editor_box = [
                (x + width * 0.5) / screen_w - self.offset_x - bw * 0.5,
                (y + height * 0.5) / screen_h - self.offset_y - bh * 0.5,
                bw,
                bh,
            ];
            return;
        }
        let base_w = (self.editor_box[2] * screen_w).max(80.0);
        let base_h = (self.editor_box[3] * screen_h).max(60.0);
        let delta = 0.5 * (dx_px / base_w + dy_px / base_h);
        self.scale = (self.scale + delta).clamp(0.45, 2.0);
    }
}

/// Complete layout configuration stored in `packs/<id>/layout.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HudLayout {
    #[serde(default = "default_true")]
    pub snap_enabled: bool,
    #[serde(default = "default_snap_step")]
    pub snap_step: f32,
    #[serde(default = "default_elements")]
    pub elements: Vec<HudElementLayout>,
}

fn default_snap_step() -> f32 {
    0.01
}

fn default_elements() -> Vec<HudElementLayout> {
    let mut elements = vec![
        HudElementLayout {
            id: "minimap".into(),
            label: "Minimap & Radar".into(),
            target: ElementTarget::ScaleformMovie { hash: HASH_MINIMAP },
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::BottomLeft,
            editor_box: [0.022, 0.72, 0.165, 0.235],
            show_background: None,
        },
        HudElementLayout {
            id: "hud".into(),
            label: "In-Game HUD Layer".into(),
            target: ElementTarget::ScaleformMovie { hash: HASH_HUD },
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::TopRight,
            editor_box: [0.76, 0.03, 0.21, 0.16],
            show_background: None,
        },
    ];
    elements.extend(VITALS.iter().enumerate().map(|(row, &(id, label))| HudElementLayout {
        id: id.into(),
        label: label.into(),
        target: ElementTarget::CustomPanel,
        visible: true,
        offset_x: 0.0,
        offset_y: 0.0,
        scale: 1.0,
        anchor: Anchor::BottomLeft,
        editor_box: vital_box(row),
        show_background: None,
    }));
    elements.extend([
        HudElementLayout {
            id: "hud_wanted".into(),
            label: "HUD: Wanted Stars & Info".into(),
            target: ElementTarget::CustomPanel,
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::TopRight,
            editor_box: [0.815, 0.024, 0.160, 0.044],
            show_background: None,
        },
        HudElementLayout {
            id: "hud_help_tips".into(),
            label: "HUD: Help Tips & Hints".into(),
            target: ElementTarget::FwuiNode {
                node_id: 0x1EDE_6271_99DE_B9C4,
            },
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::TopLeft,
            editor_box: [0.017, 0.026, 0.225, 0.165],
            show_background: None,
        },
        HudElementLayout {
            id: "hud_money".into(),
            label: "HUD: Wallet & Bank".into(),
            target: ElementTarget::CustomPanel,
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::TopRight,
            editor_box: [0.805, 0.078, 0.170, 0.068],
            show_background: None,
        },
        HudElementLayout {
            id: "hud_weapon".into(),
            label: "HUD: Weapon & Ammo".into(),
            target: ElementTarget::CustomPanel,
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::TopRight,
            editor_box: [0.805, 0.156, 0.170, 0.088],
            show_background: None,
        },
        HudElementLayout {
            id: "hud_prompts".into(),
            label: "HUD: Prompts Bar".into(),
            target: ElementTarget::CustomPanel,
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::BottomRight,
            editor_box: [0.58, 0.915, 0.40, 0.055],
            show_background: None,
        },
        HudElementLayout {
            id: "hud_calls".into(),
            label: "HUD: Incoming Calls".into(),
            target: ElementTarget::FwuiNode {
                node_id: 0x3E2D_9D4B_99DE_B9C4,
            },
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::BottomRight,
            editor_box: [0.758, 0.72, 0.22, 0.22],
            show_background: None,
        },
        HudElementLayout {
            id: "hud_sms".into(),
            label: "HUD: SMS & Feed".into(),
            target: ElementTarget::FwuiNode {
                node_id: 0xA08A_1439_99DE_B9C4,
            },
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::BottomLeft,
            editor_box: [0.022, 0.50, 0.22, 0.14],
            show_background: None,
        },
        HudElementLayout {
            id: "vehicle_panel".into(),
            label: "Vehicle Control Panel".into(),
            target: ElementTarget::CustomPanel,
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::CenterRight,
            editor_box: [0.73, 0.24, 0.24, 0.45],
            show_background: None,
        },
        HudElementLayout {
            id: "radio_panel".into(),
            label: "PC Radio Interface".into(),
            target: ElementTarget::CustomPanel,
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::Center,
            editor_box: [0.28, 0.16, 0.44, 0.62],
            show_background: None,
        },
        HudElementLayout {
            id: "weapon_panel".into(),
            label: "PC Weapon Hotbar".into(),
            target: ElementTarget::CustomPanel,
            visible: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            anchor: Anchor::BottomCenter,
            editor_box: [0.22, 0.80, 0.56, 0.14],
            show_background: None,
        },
    ]);
    elements
}

impl Default for HudLayout {
    fn default() -> Self {
        Self {
            snap_enabled: true,
            snap_step: default_snap_step(),
            elements: default_elements(),
        }
    }
}

impl HudLayout {
    pub fn state_snapshots(&self) -> Vec<viui_sdk::LayoutElementSnapshot> {
        self.elements
            .iter()
            .map(|e| viui_sdk::LayoutElementSnapshot {
                id: e.id.clone(),
                visible: e.visible,
                anchor: e.anchor.wire_name().into(),
                offset_x: e.offset_x,
                offset_y: e.offset_y,
                scale: e.scale,
                editor_box: e.editor_box,
                show_background: e.show_background,
            })
            .collect()
    }

    pub fn find(&self, id: &str) -> Option<&HudElementLayout> {
        self.elements.iter().find(|e| e.id == id)
    }

    /// Split the old card around its transformed center before adding missing defaults.
    /// Existing individual entries always win, including in partially migrated packs.
    pub fn merge_defaults(&mut self) {
        let legacy = self.find("hud_vitals").cloned();
        self.elements.retain(|e| e.id != "hud_vitals");
        for mut elem in default_elements() {
            if self.find(&elem.id).is_some() {
                continue;
            }
            if let Some(old) = &legacy
                && let Some(row) = VITALS.iter().position(|&(id, _)| elem.id == id)
            {
                let [x, y, w, h] = old.editor_box;
                let scale = old.scale.clamp(0.45, 2.0);
                let height = (h * scale).clamp(0.02, 1.0);
                let top = (y + h * 0.5 + old.offset_y - height * 0.5).clamp(0.0, 1.0 - height);
                let step = height / VITALS.len() as f32;
                let row_h = step * 0.9 / scale;
                elem.editor_box = [
                    x,
                    top + (row as f32 + 0.5) * step - row_h * 0.5 - old.offset_y,
                    w,
                    row_h,
                ];
                elem.offset_x = old.offset_x;
                elem.offset_y = old.offset_y;
                elem.scale = scale;
                elem.anchor = old.anchor;
                elem.visible = old.visible;
                elem.show_background = old.show_background;
            }
            self.elements.push(elem);
        }
    }

    pub fn reset_all(&mut self) {
        for elem in &mut self.elements {
            elem.reset_transform();
        }
    }

    pub fn set_all_backgrounds(&mut self, enabled: bool) {
        for elem in &mut self.elements {
            if elem.is_hud_widget()
                || matches!(elem.target, ElementTarget::CustomPanel)
                || elem.id == "hud_help_tips"
            {
                elem.show_background = Some(enabled);
            }
        }
    }

    pub fn clear_hud_background_overrides(&mut self) {
        for elem in &mut self.elements {
            if elem.is_hud_widget() {
                elem.show_background = None;
            }
        }
    }
}

/// Binary layout matching `Scaleform::Viewport` passed to `Scaleform::MovieImpl::SetViewport`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SfViewport {
    pub buf_w: i32,
    pub buf_h: i32,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub scissor_l: i32,
    pub scissor_t: i32,
    pub scissor_w: i32,
    pub scissor_h: i32,
    pub flags: u32,
    pub scale: f32,
    pub aspect: f32,
}

/// Applies a `HudElementLayout` transform (hide / move / resize) to a Scaleform movie viewport.
pub fn transform_sf_viewport(
    orig: SfViewport,
    elem: &HudElementLayout,
    pivot_norm: Option<[f32; 2]>,
) -> SfViewport {
    let mut vp = orig;
    if !elem.visible {
        // Move outside the render target & collapse scissor cleanly without dividing by zero.
        vp.left = vp.buf_w.max(1920) + 4096;
        vp.top = vp.buf_h.max(1080) + 4096;
        vp.scissor_l = 0;
        vp.scissor_t = 0;
        vp.scissor_w = 0;
        vp.scissor_h = 0;
        return vp;
    }

    if vp.width <= 0 || vp.height <= 0 || vp.buf_w <= 0 || vp.buf_h <= 0 {
        return vp;
    }

    let s = elem.scale.clamp(0.45, 2.0);
    let [px, py] = pivot_norm.unwrap_or([
        elem.editor_box[0] + elem.editor_box[2] * 0.5,
        elem.editor_box[1] + elem.editor_box[3] * 0.5,
    ]);
    let scaled = (s - 1.0).abs() > 0.002;
    let moved = elem.offset_x.abs() > 0.0005 || elem.offset_y.abs() > 0.0005;

    if scaled || moved {
        let new_w = if scaled {
            ((orig.width as f32) * s).round().clamp(320.0, 16384.0) as i32
        } else {
            orig.width
        };
        let new_h = if scaled {
            ((orig.height as f32) * s).round().clamp(180.0, 16384.0) as i32
        } else {
            orig.height
        };
        vp.left = orig.left
            .saturating_add(
                (px * (orig.width as f32 - new_w as f32) + elem.offset_x * orig.buf_w as f32).round() as i32,
            );
        vp.top = orig.top
            .saturating_add(
                (py * (orig.height as f32 - new_h as f32) + elem.offset_y * orig.buf_h as f32).round() as i32,
            );
        vp.width = new_w;
        vp.height = new_h;
        if vp.scissor_w > 0 && vp.scissor_h > 0 {
            // Keep scissor wide enough so moved/enlarged HUD/minimap widgets aren't clipped off.
            vp.scissor_l = 0;
            vp.scissor_t = 0;
            vp.scissor_w = vp.buf_w;
            vp.scissor_h = vp.buf_h;
        }
    }

    vp
}

/// Applies a `HudElementLayout` transform to the native 3D minimap normalized rect
/// passed to `CMapWindow::SetNormalizedViewport` (`0x183_3CE0`).
#[cfg(test)]
pub fn transform_minimap_norm_rect(
    orig_pos: [f32; 4],
    orig_size: [f32; 4],
    elem: &HudElementLayout,
) -> ([f32; 4], [f32; 4]) {
    if !elem.visible {
        return ([2.0, 2.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0]);
    }
    let s = elem.scale.clamp(0.45, 2.0);
    let nw = (orig_size[0] * s).clamp(0.05, 0.72);
    let nh = (orig_size[1] * s).clamp(0.05, 0.72);
    let cx = orig_pos[0] + orig_size[0] * 0.5 + elem.offset_x;
    let cy = orig_pos[1] + orig_size[1] * 0.5 + elem.offset_y;
    let nx = (cx - nw * 0.5).clamp(0.0, (1.0 - nw).max(0.0));
    let ny = (cy - nh * 0.5).clamp(0.0, (1.0 - nh).max(0.0));
    (
        [nx, ny, orig_pos[2], orig_pos[3]],
        [nw, nh, orig_size[2], orig_size[3]],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_layout_exports_only_public_fields() {
        let mut layout = HudLayout::default();
        let e = &mut layout.elements[0];
        e.target = ElementTarget::FwuiNode { node_id: 0x1234 };
        e.anchor = Anchor::BottomRight;
        e.show_background = Some(false);
        let snapshots = layout.state_snapshots();
        assert_eq!(snapshots.len(), layout.elements.len());
        let e = &layout.elements[0];
        assert_eq!(serde_json::to_value(&snapshots[0]).unwrap(), serde_json::json!({
            "id": e.id, "visible": e.visible, "anchor": "bottom_right",
            "offset_x": e.offset_x, "offset_y": e.offset_y, "scale": e.scale,
            "editor_box": e.editor_box, "show_background": false
        }));
    }


    #[test]
    fn hidden_movie_viewport_collapses_scissor_and_moves_offscreen() {
        let base = SfViewport {
            buf_w: 2560,
            buf_h: 1440,
            left: 0,
            top: 0,
            width: 2560,
            height: 1440,
            scissor_l: 0,
            scissor_t: 0,
            scissor_w: 2560,
            scissor_h: 1440,
            flags: 0,
            scale: 1.0,
            aspect: 1.0,
        };
        let mut elem = HudLayout::default().elements[0].clone();
        elem.visible = false;
        let out = transform_sf_viewport(base, &elem, None);
        assert!(out.left > base.buf_w);
        assert_eq!(out.scissor_w, 0);
        assert_eq!(out.scissor_h, 0);
    }

    #[test]
    fn drag_and_resize_update_offsets_with_snap() {
        let mut elem = HudLayout::default().elements[0].clone();
        elem.apply_drag_px(256.0, -144.0, 2560.0, 1440.0, Some(0.05));
        assert!((elem.offset_x - 0.10).abs() < 0.001);
        assert!((elem.offset_y + 0.10).abs() < 0.001);
        elem.apply_resize_px(100.0, 50.0, 2560.0, 1440.0);
        assert!(elem.scale > 1.0);
    }

    #[test]
    fn default_layout_contains_independent_hud_widgets() {
        let layout = HudLayout::default();
        for id in [
            "minimap",
            "hud",
            "hud_health",
            "hud_armor",
            "hud_focus",
            "hud_stamina",
            "hud_wanted",
            "hud_help_tips",
            "hud_money",
            "hud_weapon",
            "hud_prompts",
            "hud_calls",
            "hud_sms",
            "vehicle_panel",
            "radio_panel",
            "weapon_panel",
        ] {
            assert!(layout.find(id).is_some(), "missing default layout element {id}");
        }
        assert!(!layout.find("hud_health").unwrap().effective_background(false));
        assert!(layout.find("hud_health").unwrap().effective_background(true));
        assert!(layout.find("vehicle_panel").unwrap().effective_background(false));
        assert!(layout.find("hud_help_tips").unwrap().effective_background(false));
    }

    #[test]
    fn minimap_norm_rect_and_sf_viewport_align_on_same_pivot() {
        let mut elem = HudLayout::default().elements[0].clone();
        elem.offset_x = 0.25;
        elem.offset_y = -0.30;
        elem.scale = 1.25;

        let orig_pos = [0.02, 0.72, 0.0, 0.0];
        let orig_size = [0.16, 0.22, 0.0, 0.0];
        let pivot = [
            orig_pos[0] + orig_size[0] * 0.5,
            orig_pos[1] + orig_size[1] * 0.5,
        ];

        let (npos, nsize) = transform_minimap_norm_rect(orig_pos, orig_size, &elem);
        assert!((nsize[0] - 0.20).abs() < 0.001);
        assert!((nsize[1] - 0.275).abs() < 0.001);
        let new_cx = npos[0] + nsize[0] * 0.5;
        let new_cy = npos[1] + nsize[1] * 0.5;
        assert!((new_cx - (pivot[0] + elem.offset_x)).abs() < 0.001);
        assert!((new_cy - (pivot[1] + elem.offset_y)).abs() < 0.001);

        let base = SfViewport {
            buf_w: 1280,
            buf_h: 720,
            left: 0,
            top: 0,
            width: 1280,
            height: 720,
            scissor_l: 0,
            scissor_t: 0,
            scissor_w: 1280,
            scissor_h: 720,
            flags: 0,
            scale: 1.0,
            aspect: 1.0,
        };
        let inset = SfViewport { left: 80, top: 40, width: 800, height: 400, ..base };
        let scaled = transform_sf_viewport(inset, &elem, Some([0.25, 0.5]));
        assert_eq!((scaled.left, scaled.top), (80 - 50 + 320, 40 - 50 - 216));
        let sf = transform_sf_viewport(base, &elem, Some(pivot));
        assert_eq!(sf.width, 1600);
        assert_eq!(sf.height, 900);
        let sf_pivot_x = sf.left as f32 + pivot[0] * sf.width as f32;
        let sf_pivot_y = sf.top as f32 + pivot[1] * sf.height as f32;
        assert!((sf_pivot_x - new_cx * 1280.0).abs() < 1.5);
        assert!((sf_pivot_y - new_cy * 720.0).abs() < 1.5);

        elem.visible = false;
        let (hpos, hsize) = transform_minimap_norm_rect(orig_pos, orig_size, &elem);
        assert!(hpos[0] > 1.0 && hsize[0] == 0.0 && hsize[1] == 0.0);
    }
}

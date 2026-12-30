//! Vehicle quick-select projection and validated main-page actions.
use crate::input::PointerFrame;
use crate::radio_library::LibraryCommand;
use crate::state::{RadioCommand, RadioSnapshot};
use pengvin_mod::overlay::Overlay;

use crate::fwui_hooks::{NativeArtwork, NativeArtworkAnchor};
use crate::render::{CustomFontCache, Rect};
use crate::theme::{ColorRgba, ResolvedTheme};

pub const TAB_NODES: [u32; 3] = [0xa43d_a9d0, 0x7207_4564, 0x7f74_e03f];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Tab(u32),
    Select(usize, Option<u32>), // one-based cell handle and optional known station hash
    Primary,
}

pub const MAIN_PAGE: u32 = 0x9a00_ef05;
pub const EPISODES_PAGE: u32 = 0x392e_6ccb;
pub const WEAPON_PAGE: u32 = 0x8a0c_3ae7;
// Verified live DP-2 HUD_QUICK_SELECT stack: ['0x8d96deb4', '0x36dd2479'] in-vehicle weapon/items wheel.
pub const VEHICLE_WEAPON_PAGE: u32 = 0x36dd_2479;
pub const CAROUSEL_IMAGE: u32 = 0xfdfa_48e7;
pub const EPISODE_MARKER: u32 = 0xfa5f_3f5f;

pub const fn is_weapon_page(page: Option<u32>) -> bool {
    matches!(page, Some(WEAPON_PAGE | VEHICLE_WEAPON_PAGE))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuickSelectOwner {
    #[default]
    Native,
    Weapon,
    Vehicle,
}

impl QuickSelectOwner {
    pub fn classify(page: Option<u32>, in_vehicle: bool, weapon_ready: bool, vehicle_ready: bool) -> Self {
        match page {
            Some(WEAPON_PAGE | VEHICLE_WEAPON_PAGE) if weapon_ready => Self::Weapon,
            Some(MAIN_PAGE | EPISODES_PAGE) if in_vehicle && vehicle_ready => Self::Vehicle,
            _ => Self::Native,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Weapon => "weapon",
            Self::Vehicle => "vehicle",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VehicleMenuTab {
    Vehicle,
    Radio,
    OnDemand,
    Episodes,
}

impl VehicleMenuTab {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vehicle => "vehicle",
            Self::Radio => "radio",
            Self::OnDemand => "on_demand",
            Self::Episodes => "episodes",
        }
    }
}

#[derive(Clone, Debug)]
pub struct VehicleMenuSnapshot {
    pub generation: u64,
    pub page_hash: u32,
    pub tab: VehicleMenuTab,
    pub stage_w: f32,
    pub stage_h: f32,
    pub title: String,
    pub detail: String,
    pub artist: Option<String>,
    pub elapsed: Option<String>,
    pub duration: Option<String>,
    pub primary_action: String,
    pub secondary_action: Option<String>,
    pub viewport: Rect,
    pub list_rect: Rect,
    pub cells: Vec<CarouselCell>,
    pub centered_cell: Option<usize>,
    /// Only a native carousel binding may identify the highlighted station.
    pub carousel_hash: Option<u32>,
    pub episodes: Vec<EpisodeRow>,
    pub vehicle: Option<VehicleMetadata>,
}

#[derive(Clone, Debug)]
pub struct CarouselCell {
    pub id: usize,
    pub widget_hash: u32,
    pub(crate) node_ptr: usize,
    pub texture_key: u64,
    pub raw_rect: Rect,
    pub effective_rect: Rect,
    pub intersects_viewport: bool,
    pub centered: bool,
}

#[derive(Clone, Debug)]
pub struct EpisodeRow {
    pub label: String,
    pub active: bool,
    pub(crate) marker_node_ptr: Option<usize>,
    pub marker_rect: Option<Rect>,
}

#[derive(Clone, Debug, Default)]
pub struct VehicleMetadata {
    pub make: String,
    pub model: String,
    pub access_label: String,
    pub access_value: String,
    pub sell_label: String,
    pub sell_value: String,
}

/// Only chain-visible text and marker widgets from the same locked scene.
#[derive(Default)]
pub(crate) struct Widget {
    pub path: (u32, u32, u32),
    pub node: usize,
    pub parent: usize,
    pub grandparent: usize,
    pub rect: Rect,
    pub text: String,
}

#[derive(Default)]
pub(crate) struct Scene {
    pub tab_focus: [Option<[u8; 2]>; 3],
    pub root: Rect,
    pub viewport: Rect,
    pub list: Rect,
    pub widgets: Vec<Widget>,
    pub images: Vec<Image>,
}

pub(crate) struct Image {
    pub node: usize,
    pub hash: u32,
    pub texture: u64,
    pub rect: Rect,
}

pub(crate) fn valid_rect(r: Rect) -> bool {
    r.w > 0. && r.h > 0. && [r.x, r.y, r.x + r.w, r.y + r.h].iter().all(|v| v.is_finite())
}

fn intersects(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

fn unique<T>(mut iter: impl Iterator<Item = T>) -> Option<T> {
    let first = iter.next()?;
    iter.next().is_none().then_some(first)
}

impl Scene {
    fn widget(&self, path: (u32, u32, u32)) -> Option<&Widget> {
        unique(self.widgets.iter().filter(|w| w.path == path))
    }

    fn label(&self, path: (u32, u32, u32)) -> Option<String> {
        let s = crate::fwui_hooks::decode_markup(&self.widget(path)?.text, false);
        (!s.is_empty()).then_some(s)
    }

    pub(crate) fn active_tab(&self) -> Option<VehicleMenuTab> {
        use VehicleMenuTab::*;
        let [Some(a), Some(b), Some(c)] = self.tab_focus else { return None };
        let flags = [a, b, c];
        for byte in [1, 0] {
            if flags.iter().any(|f| f[byte] != 0) {
                return unique([Vehicle, Radio, OnDemand].into_iter().enumerate()
                    .filter_map(|(i, tab)| (flags[i][byte] == 1).then_some(tab)));
            }
        }
        None
    }

    fn metadata(&self) -> Option<VehicleMetadata> {
        let make = self.label((0x925a_a010, 0x6687_1865, 0x3248_26a4)).unwrap_or_default();
        let model = self.label((0xdc30_e44e, 0x6687_1865, 0x3248_26a4)).unwrap_or_default();
        let row = |gp| {
            let Some(label) = self.widget((0x20ff_0bc7, 0x90cb_9607, gp)) else { return Default::default() };
            let values = self.widgets.iter().filter(|w| w.path == (0xccaa_ccb8, 0x5aaa_836f, 0x90cb_9607));
            let value = unique(values.clone().filter(|w| w.grandparent == label.parent))
                .or_else(|| unique(values.filter(|w| w.rect.y == label.rect.y)));
            (
                crate::fwui_hooks::decode_markup(&label.text, false),
                value.map(|w| crate::fwui_hooks::decode_markup(&w.text, false)).unwrap_or_default(),
            )
        };
        let (access_label, access_value) = row(0x2ccc_7c13);
        let (sell_label, sell_value) = row(0x60c0_e3fb);
        if make.is_empty() && model.is_empty() && access_label.is_empty() && sell_label.is_empty() {
            return None;
        }
        Some(VehicleMetadata { make, model, access_label, access_value, sell_label, sell_value })
    }

    fn episode_rows(&self) -> Vec<EpisodeRow> {
        let mut labels: Vec<_> = self
            .widgets
            .iter()
            .filter(|w| {
                matches!(w.path, (0x20ff_0bc7, 0xadc9_6cb3, _)) && !w.text.is_empty() && valid_rect(w.rect)
            })
            .collect();
        labels.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y));
        labels
            .into_iter()
            .map(|label| {
                let marker =
                    self.widgets.iter().find(|w| w.path.0 == EPISODE_MARKER && w.parent == label.parent);
                EpisodeRow {
                    label: crate::fwui_hooks::decode_markup(&label.text, false),
                    active: marker.is_some(),
                    marker_node_ptr: marker.map(|m| m.node),
                    marker_rect: marker.map(|m| m.rect),
                }
            })
            .collect()
    }

    pub fn extract(&self, page_hash: u32, generation: u64) -> Option<VehicleMenuSnapshot> {
        use VehicleMenuTab::*;
        let tab = match page_hash {
            MAIN_PAGE => self.active_tab()?,
            EPISODES_PAGE => Episodes,
            _ => return None,
        };
        let primary_action = self.label((0x20ff_0bc7, 0x7757_a19b, 0x81c4_a93b))?;
        let secondary_action = match tab {
            OnDemand => Some(self.label((0x20ff_0bc7, 0x6fe9_db26, 0x9275_af90))?),
            Episodes => Some(self.label((0x20ff_0bc7, 0x5f79_9f7e, 0x9275_af90))?),
            _ => None,
        };
        let mut episodes = Vec::new();
        let (title, detail) = if tab == Episodes {
            episodes = self.episode_rows();
            if episodes.is_empty() {
                return None;
            }
            Default::default()
        } else {
            (
                self.label((0xf73e_c61a, 0xdc74_b993, 0x76e2_d186))?,
                self.label((0x9809_dd82, 0xe4a1_59d5, 0xdc74_b993)).unwrap_or_default(),
            )
        };
        let v = self.viewport;
        if ![self.root, v, self.list].into_iter().all(valid_rect)
            || v.x <= self.root.x
            || v.x + v.w >= self.root.x + self.root.w
            || !self.root.contains(v.x, v.y)
            || !self.root.contains(v.x + v.w, v.y + v.h)
        {
            return None;
        }
        let mut cells = Vec::with_capacity(self.images.len());
        for (i, img) in self.images.iter().enumerate() {
            if self.images[..i].iter().any(|other| other.node == img.node) {
                return None;
            }
            let r = Rect::new(
                img.rect.x + self.list.x - v.x,
                img.rect.y + self.list.y - v.y,
                img.rect.w,
                img.rect.h,
            );
            if !valid_rect(r) {
                return None;
            }
            cells.push(CarouselCell {
                id: i + 1,
                widget_hash: img.hash,
                node_ptr: img.node,
                texture_key: img.texture,
                raw_rect: img.rect,
                effective_rect: r,
                intersects_viewport: intersects(r, v),
                centered: false,
            });
        }
        if !cells.iter().any(|c| c.intersects_viewport && c.texture_key != 0) {
            return None;
        }
        let centered_cell = unique(cells.iter().filter(|c| {
            let r = c.effective_rect;
            c.intersects_viewport && (r.x + r.w * 0.5 - (v.x + v.w * 0.5)).abs() <= 12.
        }))
        .map(|c| c.id);
        if let Some(id) = centered_cell {
            cells[id - 1].centered = true;
        }
        Some(VehicleMenuSnapshot {
            generation,
            page_hash,
            tab,
            stage_w: self.root.w,
            stage_h: self.root.h,
            title,
            detail,
            artist: self.label((0x9cd9_cb41, 0xe4a1_59d5, 0xdc74_b993)),
            elapsed: self.label((0x7f8a_27bf, 0x2760_fce9, 0xdc74_b993)),
            duration: self.label((0x75d4_3148, 0x2760_fce9, 0xdc74_b993)),
            primary_action,
            secondary_action,
            viewport: v,
            list_rect: self.list,
            cells,
            centered_cell,
            carousel_hash: None,
            episodes,
            vehicle: self.metadata(),
        })
    }
}

pub(crate) fn station_position(radio: &RadioSnapshot, hash: Option<u32>) -> Option<usize> {
    let hash = hash.filter(|&h| h != 0)?;
    unique(radio.stations.iter().enumerate()
        .filter_map(|(i, station)| (station.hash == hash).then_some(i)))
}

impl VehicleMenuSnapshot {
    pub fn allows(&self, action: MenuAction) -> bool {
        self.page_hash == MAIN_PAGE && match action {
            MenuAction::Tab(i) => i < 3,
            MenuAction::Select(id, hash) => {
                (hash.is_none() || self.tab == VehicleMenuTab::Radio)
                    && id.checked_sub(1).and_then(|i| self.cells.get(i))
                        .is_some_and(|c| c.id == id && c.intersects_viewport)
            }
            MenuAction::Primary => !self.primary_action.is_empty(),
        }
    }

    fn action_rect(&self, w: f32, h: f32, index: usize) -> Rect {
        let v = self.screen(self.viewport, w, h);
        let s = (w / 1280.).min(h / 720.);
        let gap = 10. * s;
        let side = (156. * s).min(v.x.min(w - v.x - v.w) - 2. * gap);
        let dy = if self.secondary_action.is_some() { 36. } else { 18. };
        Rect::new(v.x + v.w + gap, v.y + v.h * 0.5 + (index as f32 * 36. - dy) * s, side, 31. * s)
    }

    fn fav_pill_rect(&self, w: f32, h: f32) -> Rect {
        let last = self.action_rect(w, h, usize::from(self.secondary_action.is_some()));
        let gap = 10. * (w / 1280.).min(h / 720.);
        Rect::new(last.x, last.y + last.h + gap, last.w, last.h)
    }

    pub fn favorite_action(&self, p: PointerFrame, w: f32, h: f32, radio: &RadioSnapshot) -> Option<RadioCommand> {
        (self.tab == VehicleMenuTab::Radio && p.left_pressed
            && self.fav_pill_rect(w, h).contains(p.x, p.y)
            && radio.current_song().is_some())
            .then_some(RadioCommand::Library(LibraryCommand::Favorite))
    }

    pub fn pointer_action(&self, p: crate::input::PointerFrame, w: f32, h: f32, stock: bool) -> Option<MenuAction> {
        if self.page_hash != MAIN_PAGE { return None; }
        let v = self.screen(self.viewport, w, h);
        if v.contains(p.x, p.y) {
            let visible = self.cells.iter().filter(|c| c.intersects_viewport);
            if p.left_pressed {
                return unique(visible.filter(|c| self.screen(c.effective_rect, w, h).contains(p.x, p.y)))
                    .map(|c| MenuAction::Select(c.id, None));
            }
            if p.wheel != 0 {
                let x = self.cells.get(self.centered_cell?.checked_sub(1)?)?.effective_rect.x;
                return visible.filter(|c| if p.wheel < 0 { c.effective_rect.x > x } else { c.effective_rect.x < x })
                    .min_by(|a, b| (a.effective_rect.x - x).abs().total_cmp(&(b.effective_rect.x - x).abs()))
                    .map(|c| MenuAction::Select(c.id, None));
            }
        }
        if stock && p.left_pressed {
            let s = (w / 1280.).min(h / 720.);
            let gap = 10. * s;
            let side = (156. * s).min(v.x.min(w - v.x - v.w) - 2. * gap);
            for i in 0..3 {
                if Rect::new(v.x - gap - side, v.y + i as f32 * v.h / 3., side, v.h / 3.).contains(p.x, p.y) {
                    return Some(MenuAction::Tab(i));
                }
            }
            if self.action_rect(w, h, 0).contains(p.x, p.y) {
                return Some(MenuAction::Primary);
            }
        }
        None
    }

    pub fn selection_station(&self, action: MenuAction, radio: &RadioSnapshot) -> Option<u32> {
        let MenuAction::Select(id, known) = action else { return None };
        if !self.allows(action) || self.tab != VehicleMenuTab::Radio { return None; }
        let bound = self.carousel_hash.filter(|_| self.centered_cell == Some(id));
        if bound.is_some() && known.is_some() && bound != known { return None; }
        station_position(radio, bound.or(known)).map(|i| radio.stations[i].hash)
    }

    pub fn carousel_station(&self, radio: &RadioSnapshot) -> Option<u32> {
        if self.tab != VehicleMenuTab::Radio || self.centered_cell.is_none() {
            return None;
        }
        station_position(radio, self.carousel_hash).map(|i| radio.stations[i].hash)
    }

    pub fn same_scene(&self, old: &Self) -> bool {
        self.page_hash == old.page_hash
            && self.tab == old.tab
            && self.cells.len() == old.cells.len()
            && self
                .cells
                .iter()
                .zip(&old.cells)
                .all(|(a, b)| a.node_ptr == b.node_ptr && a.widget_hash == b.widget_hash)
    }

    pub fn screen(&self, r: Rect, w: f32, h: f32) -> Rect {
        let (sx, sy) = (w / self.stage_w, h / self.stage_h);
        Rect::new(r.x * sx, r.y * sy, r.w * sx, r.h * sy)
    }

    pub fn anchor(&self, cell: &CarouselCell, kind: NativeArtwork, alpha: f32) -> Option<NativeArtworkAnchor> {
        if !valid_rect(self.list_rect)
            || !valid_rect(cell.raw_rect)
            || !cell.intersects_viewport
            || cell.texture_key == 0
            || !alpha.is_finite()
        {
            return None;
        }
        Some(NativeArtworkAnchor {
            kind,
            generation: self.generation,
            node_ptr: cell.node_ptr,
            expected_texture: Some(cell.texture_key),
            keep_native_transform: true,
            dest: self.screen(cell.effective_rect, 1., 1.),
            alpha: alpha.clamp(0., 1.),
        })
    }

    pub fn progress(&self) -> Option<f32> {
        fn seconds(s: &str) -> Option<f32> {
            s.split(':').try_fold(0_f32, |n, part| Some(n * 60. + part.parse::<u32>().ok()? as f32))
        }
        let end = seconds(self.duration.as_deref()?)?;
        let now = seconds(self.elapsed.as_deref()?)?;
        (end > 0.).then(|| (now / end).clamp(0., 1.))
    }
}

pub struct VehicleMenuRenderer;

impl VehicleMenuRenderer {
    pub fn render(
        ov: &Overlay,
        fonts: &mut CustomFontCache,
        t: &ResolvedTheme,
        m: &VehicleMenuSnapshot,
        pointer: PointerFrame,
        radio: &RadioSnapshot,
    ) -> Vec<NativeArtworkAnchor> {
        let (w, h) = (ov.width, ov.height);
        let v = m.screen(m.viewport, w, h);
        let s = (w / 1280.).min(h / 720.);
        let gap = 10. * s;
        let side = (156. * s).min(v.x.min(w - v.x - v.w) - 2. * gap);
        let corner = t.corner_radius.min(2.0);
        let card = |r: Rect, bg: ColorRgba| {
            ov.rect(r.x, r.y, r.w, r.h, bg.with_alpha(0.94).to_array(), corner);
            ov.outline(r.x, r.y, r.w, r.h, t.surface_border.to_array(), corner, s.max(1.));
        };
        let line = |r: Rect, text: &str, px: f32, color: ColorRgba| {
            if text.is_empty() {
                return;
            }
            let size = (px * s).max(12. * s);
            crate::ui_kit::body(ov, Rect::new(r.x + 6. * s, r.y, (r.w - 12. * s).max(0.), r.h), text, size, color, 1);
        };
        // Outline only. The native mask remains responsible for partial edge cells.
        ov.outline(
            v.x - 3. * s,
            v.y - 3. * s,
            v.w + 6. * s,
            v.h + 6. * s,
            t.surface_border.to_array(),
            corner,
            1.5 * s,
        );
        let mut anchors = Vec::new();
        for c in m.cells.iter().filter(|c| c.intersects_viewport) {
            if let Some(anchor) = m.anchor(c, NativeArtwork::CarouselIcon, 1.) {
                anchors.push(anchor);
            }
            let r = m.screen(c.effective_rect, w, h);
            if c.centered {
                ov.push_clip(v.x, v.y, v.w, v.h);
                ov.outline(
                    r.x - s,
                    r.y - s,
                    r.w + 2. * s,
                    r.h + 2. * s,
                    crate::ui_kit::BONE.to_array(),
                    corner,
                    2. * s,
                );
                ov.pop_clip();
            }
            if c.texture_key == 0 {
                ov.push_clip(v.x, v.y, v.w, v.h);
                line(r, if c.centered { &m.title } else { "-" }, 14., t.text_primary);
                ov.pop_clip();
            }
        }
        use VehicleMenuTab::*;
        let modes = Rect::new(v.x - gap - side, v.y, side, v.h);
        card(modes, t.surface_bg);
        for (i, (tab, label)) in
            [(Vehicle, "Vehicle"), (Radio, "Radio"), (OnDemand, "On Demand")].into_iter().enumerate()
        {
            let r = Rect::new(modes.x, v.y + i as f32 * v.h / 3., side, v.h / 3.);
            let active = tab == m.tab || (tab == OnDemand && m.tab == Episodes);
            crate::ui_kit::draw_setting_row(ov, r, active, false);
            crate::ui_kit::display(
                ov,
                fonts,
                Rect::new(r.x + 10. * s, r.y, (r.w - 16. * s).max(0.), r.h),
                label,
                19. * s,
                if active { crate::ui_kit::BONE } else { t.text_muted },
                0,
            );
        }
        for (i, text) in std::iter::once(&m.primary_action).chain(m.secondary_action.iter()).enumerate() {
            let r = m.action_rect(w, h, i);
            if i == 0 {
                crate::ui_kit::draw_wayfinding_bar(ov, r, crate::ui_kit::BONE);
                crate::ui_kit::body(ov, r, text, 14.5 * s, t.surface_bg, 1);
            } else {
                card(r, t.surface_bg);
                line(r, text, 14., t.text_primary);
            }
        }
        if m.tab == Radio {
            let r = m.fav_pill_rect(w, h);
            let current = radio.current_song();
            let can_fav = current.is_some();
            if current.is_some_and(|t| radio.library.favorites.contains(&t.id)) {
                crate::ui_kit::draw_wayfinding_bar(ov, r, crate::ui_kit::BONE);
                line(r, "* Favorited", 14., t.surface_bg);
            } else {
                card(r, if can_fav { t.surface_bg } else { t.surface_alt });
                if can_fav && r.contains(pointer.x, pointer.y) {
                    ov.outline(r.x, r.y, r.w, r.h, t.accent.to_array(), corner, s.max(1.));
                }
                line(r, "* Fav Song", 14., if can_fav { t.text_primary } else { t.text_muted });
            }
        }
        let y = v.y + v.h + gap;
        if m.tab == Episodes {
            let row = (32. * s).min((h - y - 56. * s) / m.episodes.len() as f32);
            card(Rect::new(v.x, y, v.w, 32. * s + row * m.episodes.len() as f32), t.surface_bg);
            crate::ui_kit::display(ov, fonts, Rect::new(v.x + 10. * s, y, v.w - 20. * s, 30. * s), "Episodes", 20. * s, t.accent, 0);
            for (i, e) in m.episodes.iter().enumerate() {
                let r = Rect::new(v.x, y + 30. * s + i as f32 * row, v.w, row);
                crate::ui_kit::draw_setting_row(ov, r, e.active, false);
                crate::ui_kit::draw_hairline(ov, r.x, r.y + r.h, r.w, t);
                if e.active
                    && let (Some(_), Some(marker)) = (e.marker_node_ptr, e.marker_rect)
                {
                    let size = m.screen(marker, w, h).h.min(r.h * 0.5);
                    ov.rect(r.x + 5. * s, r.y + (r.h - size) * 0.5, 3. * s, size, crate::ui_kit::BONE.to_array(), 0.);
                }
                line(r, &e.label, 14.5, if e.active { crate::ui_kit::BONE } else { t.text_primary });
            }
        } else {
            let extra = m.artist.is_some() || m.progress().is_some();
            card(Rect::new(v.x, y, v.w, if extra { 88. * s } else { 64. * s }), t.surface_bg);
            crate::ui_kit::display(ov, fonts, Rect::new(v.x + 10. * s, y + 3. * s, v.w - 20. * s, 30. * s), &m.title, 24. * s, t.text_primary, 1);
            line(Rect::new(v.x, y + 33. * s, v.w, 24. * s), &m.detail, 15., t.accent);
            if let (Some(progress), Some(elapsed), Some(duration)) = (m.progress(), &m.elapsed, &m.duration) {
                let edge = 64. * s;
                let bar = v.w - 2. * edge;
                ov.rect(v.x + edge, y + 69. * s, bar, 3. * s, [133. / 255., 129. / 255., 122. / 255., 0.85], 0.);
                ov.rect(v.x + edge, y + 69. * s, bar * progress, 3. * s, crate::ui_kit::BONE.to_array(), 0.);
                line(Rect::new(v.x, y + 60. * s, edge, 22. * s), elapsed, 13., t.text_muted);
                line(Rect::new(v.x + v.w - edge, y + 60. * s, edge, 22. * s), duration, 13., t.text_muted);
            } else if let Some(artist) = &m.artist {
                line(Rect::new(v.x, y + 59. * s, v.w, 22. * s), artist, 14., t.text_muted);
            }
        }
        if let Some(meta) = &m.vehicle {
            let r = Rect::new(w - 282. * s, h - 210. * s, 258. * s, 100. * s);
            card(r, t.surface_bg);
            crate::ui_kit::body(ov, Rect::new(r.x + 12. * s, r.y + 4. * s, r.w - 24. * s, 18. * s), &meta.make, 12. * s, t.accent, 0);
            crate::ui_kit::display(ov, fonts, Rect::new(r.x + 12. * s, r.y + 22. * s, r.w - 24. * s, 26. * s), &meta.model, 22. * s, crate::ui_kit::BONE, 0);
            crate::ui_kit::draw_hairline(ov, r.x + 12. * s, r.y + 50. * s, r.w - 24. * s, t);
            for (i, (label, value)) in
                [(&meta.access_label, &meta.access_value), (&meta.sell_label, &meta.sell_value)]
                    .into_iter()
                    .enumerate()
            {
                let ry = r.y + (52. + 22. * i as f32) * s;
                crate::ui_kit::body(ov, Rect::new(r.x + 12. * s, ry, (r.w - 24. * s) * 0.5, 22. * s), label, 12.5 * s, t.text_muted, 0);
                crate::ui_kit::body(ov, Rect::new(r.x + r.w * 0.5, ry, r.w * 0.5 - 12. * s, 22. * s), value, 12.5 * s, t.text_primary, 2);
            }
        }
        crate::radio_panel::draw_spectrum(ov, t, Rect::new(modes.x, v.y + v.h + gap, side, 36. * s), &radio.stock_spectrum());
        anchors
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use VehicleMenuTab::*;

    fn text(path: (u32, u32, u32), value: &str) -> Widget {
        Widget { path, text: value.into(), rect: Rect::new(0., 0., 100., 62.), ..Default::default() }
    }

    pub(crate) fn fixture(tab: VehicleMenuTab) -> Scene {
        let mut scene = Scene {
            tab_focus: [Vehicle, Radio, OnDemand].map(|t| Some([0, (t == tab) as u8])),
            root: Rect::new(0., 0., 3840., 2160.),
            viewport: Rect::new(1308., 64., 1224., 232.),
            list: Rect::new(1060., 64., 1720., 232.),
            widgets: vec![text(
                (0x20ff_0bc7, 0x7757_a19b, 0x81c4_a93b),
                if tab == Vehicle { "Toggle" } else { "Play" },
            )],
            images: (0..7)
                .map(|i| Image {
                    node: 0x10000 + i * 1024,
                    hash: i as u32,
                    texture: 10 + i as u64,
                    rect: Rect::new(1316. + 248. * i as f32, 72., 216., 216.),
                })
                .collect(),
        };
        let w = &mut scene.widgets;
        if tab == Episodes {
            w.push(text((0x20ff_0bc7, 0x5f79_9f7e, 0x9275_af90), "Back"));
            for i in [3, 1, 2] {
                w.push(Widget {
                    parent: i,
                    rect: Rect::new(0., 128. * i as f32, 736., 73.),
                    ..text((0x20ff_0bc7, 0xadc9_6cb3, 0), &format!("Episode #{i:02}"))
                });
            }
            w.push(Widget { parent: 1, node: 0x40000, ..text((EPISODE_MARKER, 0xadc9_6cb3, 0), "") });
            return scene;
        }
        for (t, gp) in [(Vehicle, 0xa43d_a9d0), (Radio, 0x7207_4564), (OnDemand, 0x7f74_e03f)] {
            let mut label = text((0x37ed_7580, 0xe109_b708, gp), t.name());
            if t == tab {
                label.rect.h = 73.;
            }
            w.push(label);
        }
        let title = match tab {
            Vehicle => "Underglow",
            Radio => "Alpha FM",
            _ => "Show Alpha",
        };
        w.extend([
            text((0xf73e_c61a, 0xdc74_b993, 0x76e2_d186), title),
            text((0x9809_dd82, 0xe4a1_59d5, 0xdc74_b993), "Off"),
            text((0x925a_a010, 0x6687_1865, 0x3248_26a4), "~COLOR_LIGHT~Progen~s~"),
            text((0xdc30_e44e, 0x6687_1865, 0x3248_26a4), "Sport Coupe"),
            Widget { parent: 8, ..text((0x20ff_0bc7, 0x90cb_9607, 0x2ccc_7c13), "Access") },
            Widget { parent: 9, ..text((0x20ff_0bc7, 0x90cb_9607, 0x60c0_e3fb), "Sell") },
            Widget { grandparent: 9, ..text((0xccaa_ccb8, 0x5aaa_836f, 0x90cb_9607), "$500") },
            Widget { grandparent: 8, ..text((0xccaa_ccb8, 0x5aaa_836f, 0x90cb_9607), "Registered ~BLIP_123~") },
        ]);
        if tab == OnDemand {
            w.push(text((0x20ff_0bc7, 0x6fe9_db26, 0x9275_af90), "View Episodes"));
        }
        scene
    }

    pub(crate) fn snapshot(tab: VehicleMenuTab) -> VehicleMenuSnapshot {
        fixture(tab).extract(if tab == Episodes { EPISODES_PAGE } else { MAIN_PAGE }, 7).unwrap()
    }

    #[test]
    fn favorite_pill_only_handles_current_song_on_radio() {
        let radio = crate::radio_panel::tests::playing_radio();
        for tab in [Radio, Vehicle] {
            let mut menu = snapshot(tab);
            for secondary in [None, Some("Secondary".into())] {
                menu.secondary_action = secondary;
                let r = menu.fav_pill_rect(1280., 720.);
                let mut p = PointerFrame { x: r.x + r.w / 2., y: r.y + r.h / 2., left_pressed: true, ..Default::default() };
                assert_eq!(menu.favorite_action(p, 1280., 720., &RadioSnapshot::default()), None);
                assert_eq!(menu.favorite_action(p, 1280., 720., &radio),
                    (tab == Radio).then_some(RadioCommand::Library(LibraryCommand::Favorite)));
                p.left_pressed = false;
                assert_eq!(menu.favorite_action(p, 1280., 720., &radio), None);
            }
        }
    }

    #[test]
    fn station_lookup_is_by_unique_receiver_hash_and_never_guesses_carousel_identity() {
        let menu = snapshot(Radio);
        let mut radio = RadioSnapshot {
            playing_hash: Some(33),
            tuned_hash: Some(44),
            ..Default::default()
        };
        for (index, hash) in [33, 44].into_iter().enumerate() {
            radio.stations.push(crate::state::RadioStationEntry {
                index: index as i32, hash, name: menu.title.clone(),
            });
        }
        assert_eq!(station_position(&radio, radio.playing_hash), Some(0));
        assert_eq!(station_position(&radio, radio.tuned_hash), Some(1));
        assert_eq!(station_position(&radio, None), None);
        assert_eq!(station_position(&radio, Some(0)), None);
        assert_eq!(menu.carousel_station(&radio), None);
        assert_eq!(menu.selection_station(MenuAction::Select(5, None), &radio), None);
        assert_eq!(menu.selection_station(MenuAction::Select(5, Some(44)), &radio), Some(44));
        assert_eq!(menu.selection_station(MenuAction::Select(5, Some(55)), &radio), None);
        radio.stations.push(radio.stations[0].clone());
        assert_eq!(station_position(&radio, Some(33)), None);
    }

    #[test]
    fn retained_closed_scenes_00_02_51_52_and_onfoot_qs_tab() {
        for tab in [Vehicle, Radio, Episodes, OnDemand] {
            let scene = fixture(tab);
            assert!(scene.extract(0x8d96_deb4, 1).is_none());
            assert_eq!(
                QuickSelectOwner::classify(Some(0x8d96_deb4), true, true, true),
                QuickSelectOwner::Native
            );
        }
        let mut empty = fixture(Vehicle);
        empty.images.clear();
        assert!(empty.extract(MAIN_PAGE, 1).is_none());
        assert_eq!(QuickSelectOwner::classify(Some(WEAPON_PAGE), false, true, false), QuickSelectOwner::Weapon);
        assert_eq!(QuickSelectOwner::classify(Some(VEHICLE_WEAPON_PAGE), true, true, false), QuickSelectOwner::Weapon);
    }

    #[test]
    fn vehicle_states_04_through_22_and_same_node_swap_12_13() {
        let mut scene = fixture(Vehicle);
        for (frames, title, detail, action) in [
            (&[4, 7, 16][..], "Headlights", "Automatic", "Turn Off"),
            (&[5, 11, 17], "Hazards", "Off", "Turn On"),
            (&[6, 20], "Engine", "On", "Turn Off"),
            (&[8, 9, 12, 18], "Underglow", "Off", "Toggle"),
            (&[10, 15, 21], "Window", "Open", "Roll Up"),
            (&[13, 19], "Underglow", "On", "Toggle"),
            (&[14], "Engine", "Off", "Turn On"),
            (&[22], "Headlights", "Off", "Turn On - Low"),
        ] {
            for frame in frames {
                scene.widgets[0].text = action.into();
                scene.widgets[4].text = title.into();
                scene.widgets[5].text = detail.into();
                let m = scene.extract(MAIN_PAGE, 1).unwrap();
                assert_eq!(
                    (m.title.as_str(), m.detail.as_str(), m.primary_action.as_str()),
                    (title, detail, action),
                    "frame {frame}"
                );
            }
        }
        let before = snapshot(Vehicle);
        let mut scene = fixture(Vehicle);
        scene.images[3].texture += 1;
        scene.widgets[5].text = "On".into();
        let after = scene.extract(MAIN_PAGE, 7).unwrap();
        let anchor = |m: &VehicleMenuSnapshot| m.anchor(&m.cells[3], NativeArtwork::CarouselIcon, 1.).unwrap();
        assert_eq!(anchor(&before).node_ptr, anchor(&after).node_ptr);
        assert_ne!(anchor(&before), anchor(&after));
        assert!(after.same_scene(&before));
        let meta = after.vehicle.unwrap();
        assert_eq!(meta.make, "Progen");
        assert_eq!(meta.access_value, "Registered");
        assert_eq!(meta.sell_value, "$500");
    }

    #[test]
    fn radio_25_26_selection_27_28_and_recycled_nodes_29_40() {
        let mut scene = fixture(Radio);
        assert!(scene.extract(MAIN_PAGE, 1).unwrap().artist.is_none());
        scene.widgets[5].text = "Track A".into();
        scene.widgets.push(text((0x9cd9_cb41, 0xe4a1_59d5, 0xdc74_b993), "Artist A"));
        let m = scene.extract(MAIN_PAGE, 1).unwrap();
        assert_eq!((m.detail.as_str(), m.artist.as_deref()), ("Track A", Some("Artist A")));
        for station in ["Beta FM", "Gamma FM"] {
            scene.widgets[4].text = station.into();
            assert_eq!(scene.extract(MAIN_PAGE, 1).unwrap().title, station);
        }
        let a = scene.extract(MAIN_PAGE, 1).unwrap();
        scene.images[3].node = 0x30000;
        let b = scene.extract(MAIN_PAGE, 2).unwrap();
        assert_eq!(a.cells[3].texture_key, b.cells[3].texture_key);
        assert_ne!(a.cells[3].node_ptr, b.cells[3].node_ptr);
        assert!(!b.same_scene(&a));
    }

    #[test]
    fn playback_30_31_and_42_43_44_uses_visible_time_only() {
        for time in [None, Some("00:00"), Some("00:04"), None, Some("00:05")] {
            let mut scene = fixture(OnDemand);
            if let Some(t) = time {
                scene.widgets[0].text = "Pause".into();
                scene.widgets[5].text = "Episode #01".into();
                scene.widgets.extend([
                    text((0x7f8a_27bf, 0x2760_fce9, 0xdc74_b993), t),
                    text((0x75d4_3148, 0x2760_fce9, 0xdc74_b993), "14:06"),
                ]);
            }
            let m = scene.extract(MAIN_PAGE, 1).unwrap();
            assert_eq!(m.elapsed.as_deref(), time);
            assert_eq!(m.duration.as_deref(), time.map(|_| "14:06"));
            assert_eq!(m.primary_action, if time.is_some() { "Pause" } else { "Play" });
            assert_eq!(m.progress().is_some(), time.is_some());
        }
    }

    #[test]
    fn episodes_49_50_sort_by_y_and_keep_marker_with_sibling() {
        let mut scene = fixture(Episodes);
        for action in ["Pause", "Play"] {
            scene.widgets[0].text = action.into();
            let m = scene.extract(EPISODES_PAGE, 1).unwrap();
            assert_eq!(m.primary_action, action);
            assert_eq!(m.secondary_action.as_deref(), Some("Back"));
            assert_eq!(
                m.episodes.iter().map(|e| (e.label.as_str(), e.active)).collect::<Vec<_>>(),
                [("Episode #01", true), ("Episode #02", false), ("Episode #03", false)]
            );
        }
        scene.widgets.retain(|w| w.path.1 != 0xadc9_6cb3);
        assert!(scene.extract(EPISODES_PAGE, 1).is_none());
    }

    #[test]
    fn vehicle_focus_requires_one_active_behavior_and_scroll_uses_visual_neighbor() {
        let mut scene = fixture(Vehicle);
        scene.tab_focus = [Some([0,0]), Some([0,0]), Some([1,0])];
        assert_eq!(scene.active_tab(), Some(OnDemand));
        scene.tab_focus[1] = None;
        assert_eq!(scene.active_tab(), None);
        let menu = snapshot(Radio);
        let p = crate::input::PointerFrame { x: 640., y: 50., wheel: -1, ..Default::default() };
        assert_eq!(menu.pointer_action(p, 1280., 720., true), Some(MenuAction::Select(5, None)));
        assert!(!menu.allows(MenuAction::Select(0, None)));
        assert!(!menu.allows(MenuAction::Tab(3)));
    }

    #[test]
    fn ambiguity_yields_native_but_scroll_does_not_invent_focus() {
        let mut scene = fixture(Radio);
        scene.widgets[1].rect.h = 99.;
        assert_eq!(scene.active_tab(), Some(Radio));
        scene.tab_focus[0] = Some([0, 1]);
        assert!(scene.extract(MAIN_PAGE, 1).is_none());
        scene.tab_focus[0] = Some([0, 0]);
        scene.list.x += 12.;
        assert_eq!(scene.extract(MAIN_PAGE, 1).unwrap().centered_cell, Some(4));
        scene.list.x += 45.;
        let scrolling = scene.extract(MAIN_PAGE, 1).unwrap();
        assert_eq!(scrolling.centered_cell, None);
        assert!(scrolling.cells[0].intersects_viewport);
        assert!(scrolling.cells.iter().all(|c| !c.centered));
        scene.list.x -= 57.;
        scene.images[2].rect = scene.images[3].rect;
        assert_eq!(scene.extract(MAIN_PAGE, 1).unwrap().centered_cell, None);
        scene.widgets.remove(0);
        assert!(scene.extract(MAIN_PAGE, 1).is_none());
    }

    #[test]
    fn stage_scaling_and_native_transform_survive_both_aspects() {
        for width in [3840., 5160.] {
            let mut scene = fixture(Vehicle);
            let shift = (width - scene.root.w) / 2.;
            scene.root.w = width;
            scene.viewport.x += shift;
            scene.list.x += shift;
            for img in &mut scene.images {
                img.rect.x += shift;
            }
            let m = scene.extract(MAIN_PAGE, 1).unwrap();
            let r = m.screen(m.cells[3].effective_rect, width / 3., 720.);
            assert!((r.x + r.w / 2. - width / 6.).abs() < 0.001);
            let mut ov = crate::svg_atlas::tests::test_overlay();
            ov.width = width / 3.;
            let anchors = VehicleMenuRenderer::render(
                &ov,
                &mut CustomFontCache::default(),
                &crate::theme::ThemePack::ink_blade().resolve(),
                &m,
                PointerFrame::default(),
                &RadioSnapshot::default(),
            );
            assert_eq!(anchors.len(), 5);
            assert!(anchors.iter().all(|a| a.keep_native_transform && a.expected_texture.is_some()));
        }
    }
}

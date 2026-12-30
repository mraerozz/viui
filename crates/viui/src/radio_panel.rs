//! PC Radio Interface (`Alt+R`) — large mouse-friendly station grid with persistent pinned
//! favorites, scroll wheel navigation, instant click-to-tune, track skip, and volume slider.

use std::fs;
use std::path::{Path, PathBuf};

use pengvin_mod::overlay::Overlay;
use serde::{Deserialize, Serialize};

use crate::input::PointerFrame;
use crate::layout::HudLayout;
use crate::render::{CustomFontCache, Rect, draw_button, draw_panel_shell_ex, draw_slider};
use crate::luau_runtime::MenuKeys;
use crate::state::{RadioCommand, RadioSnapshot, RadioStationEntry};
use crate::svg_atlas::SvgAtlasCache;
use crate::theme::ResolvedTheme;

impl RadioSnapshot {
    pub fn stock_spectrum(&self) -> [f32; 20] {
        if self.radio_on && !self.paused && self.spectrum.iter().any(|&v| v > 0.01) {
            self.spectrum
        } else {
            [0.06; 20]
        }
    }

    pub(crate) fn is_active_station(&self, station: &RadioStationEntry) -> bool {
        self.radio_on && if let Some(playing) = self.playing_hash {
            playing != 0 && station.hash == playing
        } else if self.active_hash != 0 {
            station.hash == self.active_hash
        } else {
            station.index == self.active_index
        }
    }

    pub(crate) fn active_station_name(&self) -> &str {
        if !self.radio_on {
            return "off";
        }
        self.stations.iter().find(|s| self.is_active_station(s)).map_or("", |s| s.name.as_str())
    }

    pub(crate) fn favorite_stations<'a>(
        &'a self,
        favorites: &[u32],
    ) -> impl Iterator<Item = &'a RadioStationEntry> {
        favorites.iter().filter_map(|hash| self.stations.iter().find(|s| s.hash == *hash))
    }
}

pub fn draw_spectrum(surface: &Overlay, theme: &ResolvedTheme, r: Rect, spectrum: &[f32; 20]) {
    let pitch = r.w / 20.;
    let bar_r = theme.corner_radius.min(1.0);
    for (i, &band) in spectrum.iter().enumerate() {
        let frac = band.clamp(0.06, 1.);
        let h = r.h * frac;
        let col = if frac > 0.65 {
            crate::ui_kit::BONE
        } else {
            theme.accent
        };
        surface.rect(r.x + pitch * i as f32, r.y + r.h - h, pitch * 0.72, h, col.to_array(), bar_r);
    }
}

/// Leave space for the active pip and clip long labels to the remaining tile.
#[allow(clippy::too_many_arguments)]
fn draw_station_tile(
    surface: &Overlay,
    atlas: &mut SvgAtlasCache,
    rect: Rect,
    hash: u32,
    name: &str,
    label: &str,
    active: bool,
    hovered: bool,
    theme: &ResolvedTheme,
) {
    let pinned = label.starts_with("* ");
    let clean_label = label.strip_prefix("* ").unwrap_or(label);
    crate::ui_kit::draw_setting_row(surface, rect, active, hovered);
    crate::ui_kit::draw_hairline(surface, rect.x, rect.y + rect.h, rect.w, theme);
    let mid_y = rect.y + rect.h * 0.5;
    let logo_x = rect.x + if active { 10.0 } else { 6.0 };
    let logo = atlas.draw_radio_logo(
        surface,
        hash,
        name,
        logo_x,
        mid_y - 9.0,
        18.0,
        18.0,
        theme.accent.to_array(),
    );
    let color = if active {
        crate::ui_kit::BONE
    } else {
        theme.text_primary
    };
    let text_x = if logo { logo_x + 24.0 } else { logo_x + 2.0 };
    let pin_w = if pinned { 16.0 } else { 4.0 };
    let text_w = (rect.x + rect.w - text_x - pin_w).max(0.0);
    crate::ui_kit::body(
        surface,
        Rect::new(text_x, rect.y, text_w, rect.h),
        clean_label,
        13.0,
        color,
        0,
    );
    if pinned {
        crate::ui_kit::body(
            surface,
            Rect::new(rect.x + rect.w - 16.0, rect.y, 12.0, rect.h),
            "*",
            14.0,
            theme.accent,
            2,
        );
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct FavoritesFile {
    favorites: Vec<u32>,
}

pub struct RadioPanel {
    pub open: bool,
    pub session: u32,
    favorites: Vec<u32>,
    fav_path: PathBuf,
    focus: Option<u32>,
    scroll_row: usize,
    dragging_vol: bool,
    dragging_seek: bool,
    last_sent_vol: Option<f32>,
}

/// Formats seconds as `m:ss` (clamping invalid/negative values to `0:00`).
pub fn format_mm_ss(seconds: f32) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    let mins = total / 60;
    let secs = total % 60;
    format!("{mins}:{secs:02}")
}

impl RadioPanel {
    pub fn new(data_dir: &Path) -> Self {
        let fav_path = data_dir.join("radio_favorites.toml");
        let favorites = fs::read_to_string(&fav_path)
            .ok()
            .and_then(|s| toml::from_str::<FavoritesFile>(&s).ok())
            .map(|f| f.favorites)
            .unwrap_or_default();
        Self {
            open: false,
            session: 0,
            favorites,
            fav_path,
            focus: None,
            scroll_row: 0,
            dragging_vol: false,
            dragging_seek: false,
            last_sent_vol: None,
        }
    }

    pub fn toggle(&mut self) -> bool {
        if self.open {
            self.close();
        } else {
            self.open = true;
            self.session = self.session.wrapping_add(1);
        }
        self.open
    }

    pub fn close(&mut self) {
        self.focus = None;
        self.open = false;
        self.dragging_vol = false;
        self.dragging_seek = false;
        self.last_sent_vol = None;
    }

    pub fn favorites(&self) -> &[u32] {
        &self.favorites
    }

    pub fn toggle_favorite(&mut self, hash: u32) -> bool {
        if hash == 0 {
            return false;
        }
        let pinned = if let Some(pos) = self.favorites.iter().position(|&h| h == hash) {
            self.favorites.remove(pos);
            false
        } else {
            if self.favorites.len() >= 8 {
                self.favorites.remove(0);
            }
            self.favorites.push(hash);
            true
        };
        self.save_favorites();
        pinned
    }

    fn save_favorites(&self) {
        if let Some(parent) = self.fav_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let payload = FavoritesFile {
            favorites: self.favorites.clone(),
        };
        if let Ok(text) = toml::to_string_pretty(&payload) {
            let tmp = self.fav_path.with_extension("toml.tmp");
            if fs::write(&tmp, text.as_bytes()).is_ok() {
                let _ = fs::rename(&tmp, &self.fav_path);
            }
        }
    }

    fn keyboard(&mut self, radio: &RadioSnapshot, keys: MenuKeys, cols: usize, visible: usize) -> Option<RadioCommand> {
        if keys.left || keys.right {
            let delta = if keys.left { -0.05 } else { 0.05 };
            return Some(RadioCommand::SetVolume((radio.volume + delta).clamp(0., 1.)));
        }
        if !(keys.tab_prev || keys.tab_next || keys.up || keys.down || keys.enter) { return None; }
        let stations = &radio.stations;
        let n = stations.len();
        if n == 0 { return None; }
        let active = stations.iter().position(|s| radio.is_active_station(s));
        let current = stations.iter().position(|s| Some(s.hash) == self.focus).or(active).unwrap_or(0);
        let idx = if keys.tab_next {
            active.map_or(0, |i| (i + 1) % n)
        } else if keys.tab_prev {
            (active.unwrap_or(0) + n - 1) % n
        } else if keys.up {
            current.saturating_sub(1)
        } else if keys.down {
            (current + 1).min(n - 1)
        } else { current };
        let station = &stations[idx];
        self.focus = Some(station.hash);
        self.scroll_row = self.scroll_row.min(idx / cols).max((idx / cols + 1).saturating_sub(visible));
        if keys.enter && radio.radio_on && active == Some(idx) {
            Some(RadioCommand::TogglePause)
        } else if keys.enter || keys.tab_next || keys.tab_prev {
            Some(RadioCommand::TuneStation { index: Some(station.index), hash: station.hash })
        } else { None }
    }

    pub fn render_and_interact(
        &mut self,
        keys: MenuKeys,
        surface: &Overlay,
        fonts: &mut CustomFontCache,
        svg_atlas: &mut SvgAtlasCache,
        pointer: PointerFrame,
        layout: &HudLayout,
        theme: &ResolvedTheme,
        radio: &RadioSnapshot,
        spectrum: &[f32; 20],
        interactive: bool,
    ) -> Option<RadioCommand> {
        if !self.open {
            return None;
        }
        if pointer.left_released {
            self.dragging_vol = false;
            self.dragging_seek = false;
            self.last_sent_vol = None;
        }

        let sw = surface.width.max(640.0);
        let sh = surface.height.max(360.0);
        let rect = if let Some(elem) = layout.find("radio_panel") {
            if !elem.visible {
                return None;
            }
            Rect::from_array(elem.screen_rect_px(sw, sh))
        } else {
            Rect::new((sw - 580.0) * 0.5, (sh - 460.0) * 0.5, 580.0, 460.0)
        };

        let pause_prefix = if radio.paused { "[PAUSED] " } else { "" };
        let active_label = if !radio.radio_on {
            "RADIO OFF  [F10]".to_owned()
        } else if !radio.now_playing.is_empty() {
            format!("{pause_prefix}{}  |  {}  [F10]", radio.now_playing, radio.stations.len())
        } else if let Some(st) = radio.stations.iter().find(|s| s.hash == radio.active_hash) {
            format!("{pause_prefix}{}  [F10]", st.name)
        } else {
            format!("{pause_prefix}{} Stations  [F10]", radio.stations.len())
        };
        let show_bg = layout
            .find("radio_panel")
            .is_none_or(|e| e.effective_background(theme.hud_widget_backgrounds));
        draw_panel_shell_ex(surface, fonts, rect, "PC RADIO TUNER", &active_label, theme, show_bg);

        let pad = 14.0;
        let ix = rect.x + pad;
        let iw = rect.w - pad * 2.0;
        let mut cy = rect.y + 48.0;
        let mut command = None;

        // 1. Pinned Favorites bar.
        crate::ui_kit::body(
            surface,
            Rect::new(ix, cy - 2.0, iw, 18.0),
            "PINNED FAVORITES  (Right-click to pin)",
            12.0,
            theme.text_muted,
            0,
        );
        cy += 18.0;

        let fav_entries: Vec<_> = radio.favorite_stations(&self.favorites).collect();

        if fav_entries.is_empty() {
            let empty_r = Rect::new(ix, cy, iw, 32.0);
            surface.rect(empty_r.x, empty_r.y, empty_r.w, empty_r.h, theme.surface_alt.with_alpha(0.35).to_array(), theme.corner_radius.min(2.0));
            surface.outline(empty_r.x, empty_r.y, empty_r.w, empty_r.h, theme.surface_border.to_array(), theme.corner_radius.min(2.0), 1.0);
            crate::ui_kit::body(
                surface,
                empty_r,
                "No pinned stations yet — right-click a station below to pin it here.",
                12.5,
                theme.text_muted,
                1,
            );
            cy += 42.0;
        } else {
            let cols = fav_entries.len().min(4);
            let gap = 7.0;
            let bw = (iw - gap * (cols as f32 - 1.0)) / cols as f32;
            for (i, station) in fav_entries.iter().take(4).enumerate() {
                let (hash, name) = (station.hash, &station.name);
                let r = Rect::new(ix + i as f32 * (bw + gap), cy, bw, 32.0);
                let hov = interactive && r.contains(pointer.x, pointer.y);
                let active = radio.is_active_station(station);
                draw_station_tile(
                    surface, svg_atlas, r, hash, name, &format!("* {name}"), active, hov, theme,
                );
                if interactive && hov {
                    if pointer.left_pressed {
                        command = Some(RadioCommand::TuneStation {
                            index: None,
                            hash,
                        });
                    } else if pointer.right_pressed {
                        self.toggle_favorite(hash);
                    }
                }
            }
            cy += 42.0;
        }

        // 2. Scrollable All-Stations grid.
        let footer_h = 96.0;
        let grid_h = (rect.y + rect.h - footer_h - cy).max(120.0);
        let cols = if iw >= 560.0 { 3 } else { 2 };
        let row_h = 34.0;
        let gap = 7.0;
        let visible_rows = ((grid_h + gap) / (row_h + gap)).floor().max(1.0) as usize;
        let total_rows = radio.stations.len().div_ceil(cols);
        let max_scroll = total_rows.saturating_sub(visible_rows);
        if interactive && command.is_none() {
            command = self.keyboard(radio, keys, cols, visible_rows);
        }

        if interactive && rect.contains(pointer.x, pointer.y) && pointer.wheel != 0 {
            if pointer.wheel > 0 {
                self.scroll_row = self.scroll_row.saturating_sub(1);
            } else {
                self.scroll_row = (self.scroll_row + 1).min(max_scroll);
            }
        }
        self.scroll_row = self.scroll_row.min(max_scroll);

        let total_stations = radio.stations.len();
        let range_start = if total_stations == 0 {
            0
        } else {
            self.scroll_row * cols + 1
        };
        let range_end = (self.scroll_row * cols + visible_rows * cols).min(total_stations);
        crate::ui_kit::body(
            surface,
            Rect::new(ix, cy - 2.0, iw, 18.0),
            &format!("ALL STATIONS ({total_stations})   {range_start}-{range_end} of {total_stations}"),
            12.0,
            theme.text_muted,
            0,
        );
        cy += 18.0;

        if radio.stations.is_empty() {
            surface.text(
                ix + iw * 0.5,
                cy + 40.0,
                "Waiting for unlocked radio stations...",
                0.82,
                theme.text_muted.to_array(),
                1,
            );
        } else {
            let bw = (iw - gap * (cols as f32 - 1.0)) / cols as f32;
            let start_idx = self.scroll_row * cols;
            let max_items = visible_rows * cols;
            for (slot, st) in radio.stations.iter().skip(start_idx).take(max_items).enumerate() {
                let col = slot % cols;
                let row = slot / cols;
                let r = Rect::new(
                    ix + col as f32 * (bw + gap),
                    cy + row as f32 * (row_h + gap),
                    bw,
                    row_h,
                );
                let hov = interactive && r.contains(pointer.x, pointer.y);
                if hov && (pointer.left_pressed || pointer.dx != 0. || pointer.dy != 0.) {
                    self.focus = Some(st.hash);
                }
                let active = radio.is_active_station(st);
                let pinned = self.favorites.contains(&st.hash);
                let label = if pinned {
                    format!("* {}", st.name)
                } else {
                    st.name.clone()
                };
                draw_station_tile(
                    surface, svg_atlas, r, st.hash, &st.name, &label, active, hov || self.focus == Some(st.hash), theme,
                );
                if interactive && hov {
                    if pointer.left_pressed {
                        command = Some(RadioCommand::TuneStation {
                            index: Some(st.index),
                            hash: st.hash,
                        });
                    } else if pointer.right_pressed {
                        self.toggle_favorite(st.hash);
                    }
                }
            }
        }

        // 3. Footer Row 1: Track progress / interactive seek bar.
        let prog_y = rect.y + rect.h - 86.0;
        surface.line(
            ix,
            prog_y - 6.0,
            ix + iw,
            prog_y - 6.0,
            theme.surface_border.with_alpha(0.75).to_array(),
            1.0,
        );
        let status_left = if radio.paused {
            "PAUSED"
        } else if !radio.now_playing.is_empty() {
            radio.now_playing.as_str()
        } else if radio.radio_on {
            "LIVE RADIO"
        } else {
            "RADIO OFF"
        };
        let has_logo = svg_atlas.draw_radio_logo(
            surface,
            if radio.radio_on { radio.active_hash } else { 0 },
            radio.active_station_name(),
            ix,
            prog_y - 2.0,
            26.0,
            26.0,
            theme.accent.to_array(),
        );
        let inset = if has_logo { 32.0 } else { 0.0 };
        let has_dur = radio.radio_on && radio.track_duration_s > 1.0;
        let eq_w = (iw * 0.21).min(146.);
        let eq_x = ix + iw - eq_w;
        draw_spectrum(surface, theme, Rect::new(eq_x, prog_y - 2., eq_w, 17.), spectrum);
        let mut label_width = iw - inset - eq_w - 8.;
        if has_dur {
            let ts = format!(
                "{} / {}",
                format_mm_ss(radio.track_time_s),
                format_mm_ss(radio.track_duration_s)
            );
            surface.text(eq_x - 8., prog_y - 1.0, &ts, 0.66, theme.text_muted.to_array(), 2);
            label_width -= surface.measure(&ts, 0.66).0 + 8.0;
        }
        crate::ui_kit::body(
            surface,
            Rect::new(ix + inset, prog_y - 4.0, label_width.max(0.0), 18.0),
            status_left,
            12.0,
            if radio.paused {
                theme.accent
            } else {
                theme.text_muted
            },
            0,
        );
        let bar_y = prog_y + 16.0;
        let bar_h = 4.0;
        let bar_r = Rect::new(ix + inset, bar_y, iw - inset, bar_h);
        surface.rect(bar_r.x, bar_r.y, bar_r.w, bar_r.h, [133. / 255., 129. / 255., 122. / 255., 0.85], 0.0);
        if has_dur {
            let frac = (radio.track_time_s / radio.track_duration_s).clamp(0.0, 1.0);
            let fill_w = (bar_r.w * frac).max(if frac > 0.005 { 3.0 } else { 0.0 });
            if fill_w > 0.0 {
                let fill_col = if radio.paused {
                    theme.text_muted.to_array()
                } else {
                    crate::ui_kit::BONE.to_array()
                };
                surface.rect(bar_r.x, bar_r.y, fill_w, bar_r.h, fill_col, 0.0);
            }
            if interactive {
                let seek_hit = Rect::new(bar_r.x - 4.0, bar_r.y - 8.0, bar_r.w + 8.0, 22.0);
                if pointer.left_pressed && seek_hit.contains(pointer.x, pointer.y) {
                    self.dragging_seek = true;
                    let norm = ((pointer.x - bar_r.x) / bar_r.w).clamp(0.0, 1.0);
                    command = Some(RadioCommand::SeekTrack(norm * radio.track_duration_s));
                } else if self.dragging_seek && pointer.left_released && bar_r.w > 1.0 {
                    let norm = ((pointer.x - bar_r.x) / bar_r.w).clamp(0.0, 1.0);
                    command = Some(RadioCommand::SeekTrack(norm * radio.track_duration_s));
                }
            }
        }

        // 4. Footer Row 2: Media transport controls + Volume slider.
        let fy = rect.y + rect.h - 50.0;
        let btn_gap = 6.0;
        let pwr_w = 86.0;
        let prev_w = 40.0;
        let rst_w = 44.0;
        let pause_w = 64.0;
        let next_w = 40.0;

        let mut bx = ix;
        let pwr_r = Rect::new(bx, fy, pwr_w, 32.0);
        bx += pwr_w + btn_gap;
        let prev_r = Rect::new(bx, fy, prev_w, 32.0);
        bx += prev_w + btn_gap;
        let rst_r = Rect::new(bx, fy, rst_w, 32.0);
        bx += rst_w + btn_gap;
        let pause_r = Rect::new(bx, fy, pause_w, 32.0);
        bx += pause_w + btn_gap;
        let skip_r = Rect::new(bx, fy, next_w, 32.0);
        bx += next_w + 12.0;

        let vol_w = (ix + iw - bx).max(96.0);
        let vol_r = Rect::new(bx, fy - 2.0, vol_w, 34.0);

        let pwr_hov = interactive && pwr_r.contains(pointer.x, pointer.y);
        let prev_hov = interactive && prev_r.contains(pointer.x, pointer.y);
        let rst_hov = interactive && rst_r.contains(pointer.x, pointer.y);
        let pause_hov = interactive && pause_r.contains(pointer.x, pointer.y);
        let skip_hov = interactive && skip_r.contains(pointer.x, pointer.y);
        let pwr_label = if radio.radio_on { "Radio: ON" } else { "Radio: OFF" };
        let pause_label = if radio.paused { "Play" } else { "Pause" };
        draw_button(surface, pwr_r, pwr_label, radio.radio_on, pwr_hov, true, theme);
        draw_button(surface, prev_r, "<<", false, prev_hov, radio.radio_on, theme);
        draw_button(surface, rst_r, "|<<", false, rst_hov, radio.radio_on, theme);
        draw_button(surface, pause_r, pause_label, radio.paused, pause_hov, radio.radio_on, theme);
        draw_button(surface, skip_r, ">>", false, skip_hov, radio.radio_on, theme);
        draw_slider(
            surface,
            vol_r,
            "Radio Volume",
            &format!("{:.0}%", radio.volume * 100.0),
            radio.volume,
            interactive && vol_r.contains(pointer.x, pointer.y),
            theme.accent,
            theme,
        );

        if interactive {
            if pointer.left_pressed && pwr_hov {
                command = Some(if radio.radio_on {
                    RadioCommand::TurnOff
                } else {
                    RadioCommand::TurnOn
                });
            } else if pointer.left_pressed && prev_hov && radio.radio_on {
                command = Some(RadioCommand::PrevTrack);
            } else if pointer.left_pressed && rst_hov && radio.radio_on {
                command = Some(RadioCommand::RestartTrack);
            } else if pointer.left_pressed && pause_hov && radio.radio_on {
                command = Some(RadioCommand::TogglePause);
            } else if pointer.left_pressed && skip_hov && radio.radio_on {
                command = Some(RadioCommand::SkipTrack);
            }
            let vol_hit = Rect::new(vol_r.x - 6.0, vol_r.y + 8.0, vol_r.w + 12.0, 26.0);
            if pointer.left_pressed && vol_hit.contains(pointer.x, pointer.y) {
                self.dragging_vol = true;
            }
            if self.dragging_vol && pointer.left_down && vol_r.w > 1.0 {
                let norm = ((pointer.x - vol_r.x) / vol_r.w).clamp(0.0, 1.0);
                let should_send = self
                    .last_sent_vol
                    .is_none_or(|prev| (norm - prev).abs() >= 0.015);
                if should_send {
                    self.last_sent_vol = Some(norm);
                    command = Some(RadioCommand::SetVolume(norm));
                }
            }
        }

        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_receiver_never_highlights_the_tuned_station_by_index() {
        let station = RadioStationEntry { index: 0, hash: 42, name: String::new() };
        let mut radio = RadioSnapshot {
            radio_on: true, active_index: 0, playing_hash: Some(0), tuned_hash: Some(42),
            ..Default::default()
        };
        assert!(!radio.is_active_station(&station));
        radio.playing_hash = Some(42);
        assert!(radio.is_active_station(&station));
    }

    #[test]
    fn keyboard_tunes_focus_wraps_and_clamps_volume() {
        let mut panel = RadioPanel::new(Path::new("."));
        let radio = RadioSnapshot {
            radio_on: true, active_hash: 1, volume: 0.98,
            stations: [1, 2, 3].map(|hash| RadioStationEntry { hash, index: hash as i32, name: String::new() }).into(),
            ..Default::default()
        };
        let mut press = |keys| panel.keyboard(&radio, keys, 1, 1);
        assert_eq!(press(MenuKeys { enter: true, ..Default::default() }), Some(RadioCommand::TogglePause));
        assert_eq!(press(MenuKeys { down: true, ..Default::default() }), None);
        let tune = |hash| Some(RadioCommand::TuneStation { index: Some(hash as i32), hash });
        assert_eq!(press(MenuKeys { enter: true, ..Default::default() }), tune(2));
        assert_eq!(press(MenuKeys { tab_next: true, ..Default::default() }), tune(2));
        assert_eq!(press(MenuKeys { tab_prev: true, ..Default::default() }), tune(3));
        assert_eq!(press(MenuKeys { right: true, ..Default::default() }), Some(RadioCommand::SetVolume(1.)));
        assert_eq!(panel.scroll_row, 2);
    }

    #[test]
    fn radio_favorites_persist_and_toggle() {
        let dir = std::env::temp_dir().join(format!("viui_radio_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        {
            let mut panel = RadioPanel::new(&dir);
            assert!(panel.toggle_favorite(0x8AA1_5692));
            assert_eq!(panel.favorites(), &[0x8AA1_5692]);
        }
        let mut reloaded = RadioPanel::new(&dir);
        assert_eq!(reloaded.favorites(), &[0x8AA1_5692]);
        assert!(!reloaded.toggle_favorite(0x8AA1_5692));
        assert!(reloaded.favorites().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stock_bars_follow_playback_and_raw_audio() {
        let mut radio = RadioSnapshot { radio_on: true, ..Default::default() };
        assert_eq!(radio.stock_spectrum(), [0.06; 20]);
        radio.spectrum[3] = 0.8;
        assert_eq!(radio.stock_spectrum(), radio.spectrum);
        radio.paused = true;
        assert_eq!(radio.stock_spectrum(), [0.06; 20]);
    }

    #[test]
    fn seek_midpoint_tracks_logo_inset_and_original_layout() {
        let surface = crate::svg_atlas::tests::test_overlay();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../addons/viui-pack-ink-blade/packs/ink-blade");
        let mut atlas = SvgAtlasCache::default();
        let layout = HudLayout::default();
        let panel_rect = Rect::from_array(
            layout
                .find("radio_panel")
                .unwrap()
                .screen_rect_px(surface.width, surface.height),
        );
        let radio = RadioSnapshot {
            radio_on: true,
            active_hash: 1,
            stations: vec![crate::state::RadioStationEntry {
                index: 0,
                hash: 1,
                name: "Wave".into(),
            }],
            track_duration_s: 120.0,
            ..RadioSnapshot::default()
        };
        let mut panel = RadioPanel::new(&dir);
        panel.open = true;
        for inset in [0.0, 32.0] {
            if inset > 0.0 {
                atlas.sync_pack(&surface, &dir, 1, None, None);
            }
            let pointer = PointerFrame {
                x: panel_rect.x + (panel_rect.w + inset) * 0.5,
                y: panel_rect.y + panel_rect.h - 67.0,
                left_pressed: true,
                ..PointerFrame::default()
            };
            let command = panel.render_and_interact(
                MenuKeys::default(),
                &surface,
                &mut CustomFontCache::default(),
                &mut atlas,
                pointer,
                &layout,
                &crate::theme::ThemePack::default().resolve(),
                &radio,
                &radio.spectrum,
                true,
            );
            assert!(
                matches!(command, Some(RadioCommand::SeekTrack(t)) if (t - radio.track_duration_s * 0.5).abs() < 0.001)
            );
        }
    }

    #[test]
    fn format_mm_ss_formats_track_timestamps() {
        assert_eq!(format_mm_ss(0.0), "0:00");
        assert_eq!(format_mm_ss(5.9), "0:05");
        assert_eq!(format_mm_ss(84.0), "1:24");
        assert_eq!(format_mm_ss(3661.0), "61:01");
        assert_eq!(format_mm_ss(-10.0), "0:00");
        assert_eq!(format_mm_ss(f32::NAN), "0:00");
    }
}

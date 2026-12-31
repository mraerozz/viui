//! Declarative folder-based theme & layout pack loader, saver, and mtime hot-reloader.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use viui_sdk::ThemeSnapshot;

use crate::layout::HudLayout;

const HOT_RELOAD_INTERVAL: Duration = Duration::from_millis(450);

/// Straight RGBA color in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorRgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl ColorRgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self {
            a: a.clamp(0.0, 1.0),
            ..self
        }
    }

    /// Parses `#RRGGBB` or `#RRGGBBAA` (leading `#` optional).
    pub fn from_hex(raw: &str) -> Option<Self> {
        let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
        if !s.is_ascii() {
            return None;
        }
        match s.len() {
            6 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                Some(Self::new(
                    f32::from(r) / 255.0,
                    f32::from(g) / 255.0,
                    f32::from(b) / 255.0,
                    1.0,
                ))
            }
            8 => {
                let r = u8::from_str_radix(&s[0..2], 16).ok()?;
                let g = u8::from_str_radix(&s[2..4], 16).ok()?;
                let b = u8::from_str_radix(&s[4..6], 16).ok()?;
                let a = u8::from_str_radix(&s[6..8], 16).ok()?;
                Some(Self::new(
                    f32::from(r) / 255.0,
                    f32::from(g) / 255.0,
                    f32::from(b) / 255.0,
                    f32::from(a) / 255.0,
                ))
            }
            _ => None,
        }
    }

    pub fn to_hex_rgba(self) -> String {
        let r = (self.r.clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (self.g.clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (self.b.clamp(0.0, 1.0) * 255.0).round() as u8;
        let a = (self.a.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }

    /// Converts to `fwui` `0xAABBGGRR` color word (`R` low byte, `A` high byte).
    pub fn to_abgr_u32(self) -> u32 {
        let r = (self.r.clamp(0.0, 1.0) * 255.0).round() as u32;
        let g = (self.g.clamp(0.0, 1.0) * 255.0).round() as u32;
        let b = (self.b.clamp(0.0, 1.0) * 255.0).round() as u32;
        let a = (self.a.clamp(0.0, 1.0) * 255.0).round() as u32;
        (a << 24) | (b << 16) | (g << 8) | r
    }

    /// Converts a desired tint color into a Scaleform subtractive `Cxform` `0xAABBGGRR` word.
    ///
    /// Scaleform's `Cxform` applies `out = clamp(pixel + (byte / 255.0 - 1.0), 0.0, 1.0)`:
    /// `0xFF` leaves a channel untouched; lower values darken/shift that channel.
    pub fn to_cxform_abgr(self, strength: f32) -> u32 {
        let s = strength.clamp(0.0, 1.0);
        let ch = |c: f32| -> u32 {
            // Blend between 1.0 (no shift) and a pleasant subtractive offset derived from `c`.
            let target = 0.45 + 0.55 * c.clamp(0.0, 1.0);
            let blended = 1.0 + (target - 1.0) * s;
            (blended.clamp(0.25, 1.0) * 255.0).round() as u32
        };
        let r = ch(self.r);
        let g = ch(self.g);
        let b = ch(self.b);
        0xFF00_0000 | (b << 16) | (g << 8) | r
    }
}

/// Metadata stored in `packs/<id>/pack.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackManifest {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
}

/// Built-in or custom icon style for the GPU-rendered Wanted indicator widget.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WantedIconStyle {
    #[default]
    Stars,
    Diamonds,
    Chevrons,
    Bars,
    Badges,
    Vanilla,
}

impl WantedIconStyle {
    pub const ALL: [WantedIconStyle; 6] = [
        Self::Stars,
        Self::Diamonds,
        Self::Chevrons,
        Self::Bars,
        Self::Badges,
        Self::Vanilla,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Stars => "Stars",
            Self::Diamonds => "Diamonds",
            Self::Chevrons => "Chevrons",
            Self::Bars => "Bars",
            Self::Badges => "Badges",
            Self::Vanilla => "Vanilla",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub const fn is_custom(self) -> bool {
        !matches!(self, Self::Vanilla)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MinimapFrameStyle {
    #[default]
    None,
    Clean,
    Brackets,
    DoubleBevel,
    NeonGlow,
    VignetteMask,
}

impl MinimapFrameStyle {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Clean,
        Self::Brackets,
        Self::DoubleBevel,
        Self::NeonGlow,
        Self::VignetteMask,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Clean => "Clean",
            Self::Brackets => "Brackets",
            Self::DoubleBevel => "Double Bevel",
            Self::NeonGlow => "Neon Glow",
            Self::VignetteMask => "Vignette Mask",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Clean => "clean",
            Self::Brackets => "brackets",
            Self::DoubleBevel => "double_bevel",
            Self::NeonGlow => "neon_glow",
            Self::VignetteMask => "vignette_mask",
        }
    }

    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }

    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MinimapFrameConfig {
    #[serde(default)]
    pub style: MinimapFrameStyle,
    #[serde(default = "default_frame_thickness")]
    pub thickness: f32,
    #[serde(default = "default_frame_radius")]
    pub corner_radius: f32,
    #[serde(default = "default_frame_padding")]
    pub padding: f32,
    #[serde(default = "default_frame_length")]
    pub corner_length: f32,
    #[serde(default = "default_frame_glow")]
    pub glow_strength: f32,
    #[serde(default = "default_frame_vignette")]
    pub inner_vignette: f32,
    #[serde(default = "default_true")]
    pub accent_ticks: bool,
    #[serde(default)]
    pub border_color: Option<String>,
    #[serde(default)]
    pub accent_color: Option<String>,
}

fn default_frame_thickness() -> f32 {
    2.0
}
fn default_frame_radius() -> f32 {
    4.0
}
fn default_frame_padding() -> f32 {
    2.0
}
fn default_frame_length() -> f32 {
    16.0
}
fn default_frame_glow() -> f32 {
    0.45
}
fn default_frame_vignette() -> f32 {
    0.35
}

impl Default for MinimapFrameConfig {
    fn default() -> Self {
        Self {
            style: MinimapFrameStyle::None,
            thickness: default_frame_thickness(),
            corner_radius: default_frame_radius(),
            padding: default_frame_padding(),
            corner_length: default_frame_length(),
            glow_strength: default_frame_glow(),
            inner_vignette: default_frame_vignette(),
            accent_ticks: true,
            border_color: None,
            accent_color: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ResolvedMinimapFrame {
    pub style: MinimapFrameStyle,
    pub thickness: f32,
    pub corner_radius: f32,
    pub padding: f32,
    pub corner_length: f32,
    pub glow_strength: f32,
    pub inner_vignette: f32,
    pub accent_ticks: bool,
    pub border_color: ColorRgba,
    pub accent_color: ColorRgba,
}

impl MinimapFrameConfig {
    fn resolve(&self, border: ColorRgba, accent: ColorRgba) -> ResolvedMinimapFrame {
        // TOML permits NaN, which would otherwise pass through f32::clamp.
        let bounded = |v: f32, min, max, default| {
            if v.is_nan() {
                default
            } else {
                v.clamp(min, max)
            }
        };
        ResolvedMinimapFrame {
            style: self.style,
            thickness: bounded(self.thickness, 1.0, 8.0, default_frame_thickness()),
            corner_radius: bounded(self.corner_radius, 0.0, 18.0, default_frame_radius()),
            padding: bounded(self.padding, -6.0, 12.0, default_frame_padding()),
            corner_length: bounded(self.corner_length, 6.0, 40.0, default_frame_length()),
            glow_strength: bounded(self.glow_strength, 0.0, 1.0, default_frame_glow()),
            inner_vignette: bounded(self.inner_vignette, 0.0, 0.85, default_frame_vignette()),
            accent_ticks: self.accent_ticks,
            border_color: self
                .border_color
                .as_deref()
                .and_then(ColorRgba::from_hex)
                .unwrap_or(border),
            accent_color: self
                .accent_color
                .as_deref()
                .and_then(ColorRgba::from_hex)
                .unwrap_or(accent),
        }
    }
}

/// Color tokens and typography stored in `packs/<id>/theme.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemePack {
    #[serde(default = "default_true")]
    pub fwui_tint_enabled: bool,
    #[serde(default = "default_tint_strength")]
    pub fwui_tint_strength: f32,
    #[serde(default = "default_fwui_bg")]
    pub fwui_bg_tint: String,
    #[serde(default = "default_fwui_accent")]
    pub fwui_accent: String,
    #[serde(default)]
    pub hud_widget_backgrounds: bool,
    #[serde(default)]
    pub wanted_style: WantedIconStyle,
    #[serde(default)]
    pub minimap_frame: MinimapFrameConfig,
    #[serde(default = "default_wanted_active")]
    pub wanted_active_color: String,
    #[serde(default = "default_wanted_flash")]
    pub wanted_flash_color: String,
    #[serde(default)]
    pub wanted_icon_file: Option<String>,
    #[serde(default = "default_surface_bg")]
    pub surface_bg: String,
    #[serde(default = "default_surface_alt")]
    pub surface_alt: String,
    #[serde(default = "default_surface_border")]
    pub surface_border: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    #[serde(default = "default_accent_soft")]
    pub accent_soft: String,
    #[serde(default = "default_text_primary")]
    pub text_primary: String,
    #[serde(default = "default_text_muted")]
    pub text_muted: String,
    #[serde(default = "default_danger")]
    pub danger: String,
    #[serde(default = "default_success")]
    pub success: String,
    #[serde(default = "default_radius")]
    pub corner_radius: f32,
    #[serde(default)]
    pub font_file: Option<String>,
    #[serde(default)]
    pub icon_atlas_file: Option<String>,
    #[serde(default)]
    pub radio_logo_atlas: Option<String>,
}

fn default_true() -> bool {
    true
}
fn default_tint_strength() -> f32 {
    0.75
}
fn default_fwui_bg() -> String {
    "#203A5CFF".into()
}
fn default_fwui_accent() -> String {
    "#00D8FFFF".into()
}
fn default_wanted_active() -> String {
    "#FF3D5AFF".into()
}
fn default_wanted_flash() -> String {
    "#2B8CFFFF".into()
}
fn default_surface_bg() -> String {
    "#0D1320E6".into()
}
fn default_surface_alt() -> String {
    "#172136EB".into()
}
fn default_surface_border() -> String {
    "#2B3E60FF".into()
}
fn default_accent() -> String {
    "#00D8FFFF".into()
}
fn default_accent_soft() -> String {
    "#00D8FF33".into()
}
fn default_text_primary() -> String {
    "#F3F7FFFF".into()
}
fn default_text_muted() -> String {
    "#96A6C4FF".into()
}
fn default_danger() -> String {
    "#FF4D6DFF".into()
}
fn default_success() -> String {
    "#2CE69BFF".into()
}
fn default_radius() -> f32 {
    10.0
}

impl Default for ThemePack {
    fn default() -> Self {
        Self::vice_midnight()
    }
}

impl ThemePack {
    pub fn editorial() -> Self {
        Self {
            minimap_frame: MinimapFrameConfig {
                style: MinimapFrameStyle::Clean,
                thickness: 1.0,
                padding: 0.0,
                corner_radius: 1.0,
                corner_length: 12.0,
                glow_strength: 0.0,
                inner_vignette: 0.0,
                accent_ticks: false,
                border_color: Some("#F2EFE878".into()),
                ..Default::default()
            },
            fwui_tint_enabled: false,
            fwui_tint_strength: 0.0,
            fwui_bg_tint: "#111110FF".into(),
            fwui_accent: "#D6B77DFF".into(),
            hud_widget_backgrounds: false,
            wanted_style: WantedIconStyle::Stars,
            wanted_active_color: "#F2EFE8FF".into(),
            wanted_flash_color: "#D6B77DFF".into(),
            surface_bg: "#111110F0".into(),
            surface_alt: "#1C1C1BF2".into(),
            surface_border: "#F2EFE82E".into(),
            accent: "#D6B77DFF".into(),
            accent_soft: "#D6B77D1F".into(),
            text_primary: "#F2EFE8FF".into(),
            text_muted: "#C2C0B9FF".into(),
            danger: "#FF9484FF".into(),
            success: "#A5B6A1FF".into(),
            corner_radius: 1.0,
            ..Self::stock()
        }
    }

    #[cfg(test)]
    pub fn survival_cross() -> Self {
        Self {
            minimap_frame: MinimapFrameConfig {
                style: MinimapFrameStyle::Brackets,
                thickness: 3.0,
                padding: 3.0,
                corner_radius: 0.0,
                corner_length: 22.0,
                accent_ticks: true,
                accent_color: Some("#E9E9E9FF".into()),
                ..Default::default()
            },
            fwui_tint_enabled: true,
            fwui_tint_strength: 0.78,
            fwui_bg_tint: "#0E1113FF".into(),
            fwui_accent: "#C8D4CEFF".into(),
            hud_widget_backgrounds: false,
            wanted_style: WantedIconStyle::Stars,
            wanted_active_color: "#F0F2F2FF".into(),
            wanted_flash_color: "#C8D4CEFF".into(),
            wanted_icon_file: None,
            surface_bg: "#0E1113E8".into(),
            surface_alt: "#202629EB".into(),
            surface_border: "#FFFFFF28".into(),
            accent: "#C8D4CEFF".into(),
            accent_soft: "#C8D4CE33".into(),
            text_primary: "#F0F2F2FF".into(),
            text_muted: "#A3AEACFF".into(),
            danger: "#CC9489FF".into(),
            success: "#ACC2B2FF".into(),
            corner_radius: 2.0,
            font_file: None,
            icon_atlas_file: None,
            radio_logo_atlas: None,
        }
    }

    #[cfg(test)]
    pub fn ink_blade() -> Self {
        Self {
            fwui_tint_enabled: false,
            fwui_tint_strength: 0.0,
            fwui_bg_tint: "#0B0C0FFF".into(),
            fwui_accent: "#DCD9D0FF".into(),
            hud_widget_backgrounds: false,
            wanted_style: WantedIconStyle::Stars,
            minimap_frame: MinimapFrameConfig {
                style: MinimapFrameStyle::VignetteMask,
                thickness: 2.0,
                padding: 2.0,
                corner_radius: 3.0,
                inner_vignette: 0.30,
                border_color: Some("#DCD9D099".into()),
                ..Default::default()
            },
            wanted_active_color: "#C43836FF".into(),
            wanted_flash_color: "#DCD9D0FF".into(),
            wanted_icon_file: None,
            surface_bg: "#0B0C0FE8".into(),
            surface_alt: "#1A1B1FF0".into(),
            surface_border: "#DCD9D030".into(),
            accent: "#DCD9D0FF".into(),
            accent_soft: "#DCD9D024".into(),
            text_primary: "#E0DCD2FF".into(),
            text_muted: "#8E9096FF".into(),
            danger: "#C43836FF".into(),
            success: "#47DB8FFF".into(),
            corner_radius: 4.0,
            font_file: None,
            icon_atlas_file: None,
            radio_logo_atlas: None,
        }
    }

    pub fn stock() -> Self {
        Self {
            fwui_tint_enabled: false,
            fwui_tint_strength: 0.0,
            fwui_bg_tint: "#FFFFFFFF".into(),
            fwui_accent: "#FF5CB8FF".into(),
            hud_widget_backgrounds: false,
            wanted_style: WantedIconStyle::Stars,
            minimap_frame: MinimapFrameConfig::default(),
            wanted_active_color: "#FF5CB8FF".into(),
            wanted_flash_color: "#2B8CFFFF".into(),
            wanted_icon_file: None,
            surface_bg: "#101218E0".into(),
            surface_alt: "#1A1E29E8".into(),
            surface_border: "#384152FF".into(),
            accent: "#FF5CB8FF".into(),
            accent_soft: "#FF5CB833".into(),
            text_primary: "#F5F7FAFF".into(),
            text_muted: "#A0AAB8FF".into(),
            danger: "#FF4D6DFF".into(),
            success: "#32E396FF".into(),
            corner_radius: 8.0,
            font_file: None,
            icon_atlas_file: None,
            radio_logo_atlas: None,
        }
    }

    pub fn vice_midnight() -> Self {
        Self {
            fwui_tint_enabled: true,
            fwui_tint_strength: 0.78,
            fwui_bg_tint: "#1F4B7AFF".into(),
            fwui_accent: "#00D8FFFF".into(),
            hud_widget_backgrounds: false,
            wanted_style: WantedIconStyle::Stars,
            minimap_frame: MinimapFrameConfig::default(),
            wanted_active_color: "#FF3D5AFF".into(),
            wanted_flash_color: "#2B8CFFFF".into(),
            wanted_icon_file: None,
            surface_bg: "#0C121FE8".into(),
            surface_alt: "#152036EB".into(),
            surface_border: "#274168FF".into(),
            accent: "#00D8FFFF".into(),
            accent_soft: "#00D8FF33".into(),
            text_primary: "#F2F7FFFF".into(),
            text_muted: "#91A6C7FF".into(),
            danger: "#FF4D6DFF".into(),
            success: "#2CE69BFF".into(),
            corner_radius: 10.0,
            font_file: None,
            icon_atlas_file: None,
            radio_logo_atlas: None,
        }
    }

    pub fn vice_crimson() -> Self {
        Self {
            fwui_tint_enabled: true,
            fwui_tint_strength: 0.82,
            fwui_bg_tint: "#7C1F2CFF".into(),
            fwui_accent: "#FF3D5AFF".into(),
            hud_widget_backgrounds: false,
            wanted_style: WantedIconStyle::Stars,
            minimap_frame: MinimapFrameConfig::default(),
            wanted_active_color: "#FF3D5AFF".into(),
            wanted_flash_color: "#FF9F43FF".into(),
            wanted_icon_file: None,
            surface_bg: "#160D12E8".into(),
            surface_alt: "#24141CEB".into(),
            surface_border: "#592534FF".into(),
            accent: "#FF3D5AFF".into(),
            accent_soft: "#FF3D5A38".into(),
            text_primary: "#FFF3F5FF".into(),
            text_muted: "#C49BA5FF".into(),
            danger: "#FF5252FF".into(),
            success: "#3AE699FF".into(),
            corner_radius: 10.0,
            font_file: None,
            icon_atlas_file: None,
            radio_logo_atlas: None,
        }
    }

    pub fn vice_amber() -> Self {
        Self {
            fwui_tint_enabled: true,
            fwui_tint_strength: 0.76,
            fwui_bg_tint: "#7A4C1EFF".into(),
            fwui_accent: "#FFB638FF".into(),
            hud_widget_backgrounds: false,
            wanted_style: WantedIconStyle::Stars,
            minimap_frame: MinimapFrameConfig::default(),
            wanted_active_color: "#FFB638FF".into(),
            wanted_flash_color: "#FF4D6DFF".into(),
            wanted_icon_file: None,
            surface_bg: "#15120CE8".into(),
            surface_alt: "#221C12EB".into(),
            surface_border: "#594524FF".into(),
            accent: "#FFB638FF".into(),
            accent_soft: "#FFB63838".into(),
            text_primary: "#FFF8EBFF".into(),
            text_muted: "#C7B494FF".into(),
            danger: "#FF5757FF".into(),
            success: "#47E58FFF".into(),
            corner_radius: 10.0,
            font_file: None,
            icon_atlas_file: None,
            radio_logo_atlas: None,
        }
    }

    pub fn resolve(&self) -> ResolvedTheme {
        let parse = |raw: &str, fallback: ColorRgba| ColorRgba::from_hex(raw).unwrap_or(fallback);
        let surface_border = parse(&self.surface_border, ColorRgba::new(0.16, 0.25, 0.41, 1.0));
        let accent = parse(&self.accent, ColorRgba::new(0.0, 0.85, 1.0, 1.0));
        ResolvedTheme {
            minimap_frame: self.minimap_frame.resolve(surface_border, accent),
            fwui_tint_enabled: self.fwui_tint_enabled,
            fwui_tint_strength: self.fwui_tint_strength.clamp(0.0, 1.0),
            fwui_bg_tint: parse(&self.fwui_bg_tint, ColorRgba::new(0.12, 0.29, 0.48, 1.0)),
            fwui_accent: parse(&self.fwui_accent, ColorRgba::new(0.0, 0.85, 1.0, 1.0)),
            hud_widget_backgrounds: self.hud_widget_backgrounds,
            wanted_style: self.wanted_style,
            wanted_active_color: parse(
                &self.wanted_active_color,
                ColorRgba::new(1.0, 0.24, 0.35, 1.0),
            ),
            wanted_flash_color: parse(
                &self.wanted_flash_color,
                ColorRgba::new(0.17, 0.55, 1.0, 1.0),
            ),
            surface_bg: parse(&self.surface_bg, ColorRgba::new(0.05, 0.07, 0.12, 0.91)),
            surface_alt: parse(&self.surface_alt, ColorRgba::new(0.08, 0.13, 0.21, 0.92)),
            surface_border,
            accent,
            accent_soft: parse(&self.accent_soft, ColorRgba::new(0.0, 0.85, 1.0, 0.20)),
            text_primary: parse(&self.text_primary, ColorRgba::new(0.95, 0.97, 1.0, 1.0)),
            text_muted: parse(&self.text_muted, ColorRgba::new(0.57, 0.65, 0.78, 1.0)),
            danger: parse(&self.danger, ColorRgba::new(1.0, 0.30, 0.43, 1.0)),
            success: parse(&self.success, ColorRgba::new(0.17, 0.90, 0.61, 1.0)),
            corner_radius: self.corner_radius.clamp(0.0, 24.0),
        }
    }
}

/// Pre-parsed numeric theme values used on hot render/hook paths.
#[derive(Clone, Copy, Debug)]
pub struct ResolvedTheme {
    pub fwui_tint_enabled: bool,
    pub fwui_tint_strength: f32,
    pub fwui_bg_tint: ColorRgba,
    pub fwui_accent: ColorRgba,
    pub hud_widget_backgrounds: bool,
    pub wanted_style: WantedIconStyle,
    pub minimap_frame: ResolvedMinimapFrame,
    pub wanted_active_color: ColorRgba,
    pub wanted_flash_color: ColorRgba,
    pub surface_bg: ColorRgba,
    pub surface_alt: ColorRgba,
    pub surface_border: ColorRgba,
    pub accent: ColorRgba,
    pub accent_soft: ColorRgba,
    pub text_primary: ColorRgba,
    pub text_muted: ColorRgba,
    pub danger: ColorRgba,
    pub success: ColorRgba,
    pub corner_radius: f32,
}

#[derive(Clone, Debug)]
pub struct LoadedPack {
    pub manifest: PackManifest,
    pub dir: PathBuf,
    pub theme: ThemePack,
    pub layout: HudLayout,
    pub font_bytes: Option<Vec<u8>>,
    pub wanted_icon_path: Option<String>,
    pub script_path: Option<PathBuf>,
    pub script_source: Option<String>,
    pub dirty: bool,
}

impl LoadedPack {
    pub fn snapshot(&self) -> ThemeSnapshot {
        ThemeSnapshot {
            pack_id: self.manifest.id.clone(),
            pack_name: self.manifest.name.clone(),
            accent_hex: self.theme.accent.clone(),
            bg_hex: self.theme.surface_bg.clone(),
            text_hex: self.theme.text_primary.clone(),
            corner_radius: self.theme.corner_radius,
        }
    }
}

/// Persisted selection file (`<data_dir>/active_pack.toml`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ActivePackFile {
    active_pack: String,
}

pub(crate) const CROSS_FILES: &[(&str, &[u8])] = &[
    ("pistol.png", include_bytes!("../assets/pistol.png")),
    ("revolver.png", include_bytes!("../assets/revolver.png")),
    ("shotgun.png", include_bytes!("../assets/shotgun.png")),
    ("rifle.png", include_bytes!("../assets/rifle.png")),
    ("smg.png", include_bytes!("../assets/smg.png")),
    ("sniper.png", include_bytes!("../assets/sniper.png")),
    ("explosive.png", include_bytes!("../assets/explosive.png")),
    ("melee.png", include_bytes!("../assets/melee.png")),
    ("unarmed.png", include_bytes!("../assets/unarmed.png")),
    ("equipment.png", include_bytes!("../assets/equipment.png")),
    ("medkit.png", include_bytes!("../assets/medkit.png")),
    ("boost.png", include_bytes!("../assets/boost.png")),
    ("mask.png", include_bytes!("../assets/mask.png")),
    ("hat.png", include_bytes!("../assets/hat.png")),
    ("glasses.png", include_bytes!("../assets/glasses.png")),
    ("outfit.png", include_bytes!("../assets/outfit.png")),
    ("armor.png", include_bytes!("../assets/armor.png")),
    ("smokes.png", include_bytes!("../assets/smokes.png")),
    ("gear.png", include_bytes!("../assets/gear.png")),
    ("accessory.png", include_bytes!("../assets/accessory.png")),
];

/// Event roots take priority over portable drop-ins and the seeded data directory.
pub struct PackManager {
    data_dir: PathBuf,
    extra_dirs: Vec<PathBuf>,
    drop_in: PathBuf,
    members: Vec<PathBuf>,
    // Retry an incomplete drop-in only when its files change.
    rejected: HashMap<PathBuf, [Option<SystemTime>; 4]>,
    packs: Vec<LoadedPack>,
    active_index: usize,
    desired_pack_id: Option<String>,
    mtimes: HashMap<PathBuf, HashMap<PathBuf, SystemTime>>,
    last_reload_error: Option<String>,
    last_watch_poll: Instant,
    generation: u64,
}

impl PackManager {
    #[cfg(test)]
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_drop_in(data_dir.clone(), data_dir.join("packs"))
    }

    pub fn with_drop_in(data_dir: PathBuf, drop_in: PathBuf) -> Self {
        let mut mgr = Self {
            data_dir,
            extra_dirs: Vec::new(),
            drop_in,
            members: Vec::new(),
            rejected: HashMap::new(),
            packs: Vec::new(),
            active_index: 0,
            desired_pack_id: None,
            mtimes: HashMap::new(),
            last_reload_error: None,
            last_watch_poll: Instant::now(),
            generation: 1,
        };
        // Seeding creates directories even for legacy installs. Inspect the original tree once
        // and persist the first-run selection so the second launch cannot look like an upgrade.
        let fresh = matches!(mgr.data_dir.join("active_pack.toml").try_exists(), Ok(false))
            && !mgr.data_dir.join("theme.toml").exists()
            && match fs::read_dir(mgr.packs_root()) {
                Ok(mut entries) => entries.next().is_none(),
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            };
        let explicit = mgr.read_active_pack_id();
        mgr.desired_pack_id = explicit.clone();
        mgr.ensure_builtin_packs();
        let fallback = if fresh { "editorial" } else { "vice-midnight" };
        mgr.scan_all(Some(explicit.as_deref().unwrap_or(fallback)));
        if fresh && mgr.active_pack().manifest.id == "editorial" {
            mgr.desired_pack_id = Some("editorial".into());
            mgr.write_active_pack_id("editorial");
        }
        mgr
    }

    /// Resource/structure generation. In-memory edits only set the pack's dirty bit.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn packs_root(&self) -> PathBuf {
        self.data_dir.join("packs")
    }

    pub fn add_search_dir(&mut self, dir: PathBuf) -> bool {
        let Ok(dir) = dir.canonicalize() else { return false };
        if !dir.is_dir() || self.extra_dirs.contains(&dir) {
            return false;
        }
        self.extra_dirs.push(dir);
        self.rescan_preserving_edits();
        true
    }

    fn rescan_preserving_edits(&mut self) {
        let active_id = self.active_pack().manifest.id.clone();
        let preferred = self.desired_pack_id.clone().unwrap_or(active_id);
        // Preserve only editor-owned state. Rescanned resources and scripts stay current.
        let edited: Vec<_> = self.packs.iter().filter(|p| p.dirty)
            .map(|p| (p.dir.clone(), p.manifest.id.clone(), p.theme.clone(), p.layout.clone()))
            .collect();
        self.scan_all(Some(&preferred));
        for (dir, id, theme, layout) in edited {
            if let Some(pack) = self.packs.iter_mut()
                .find(|p| p.dir == dir && p.manifest.id == id)
            {
                pack.theme = theme;
                pack.layout = layout;
                pack.dirty = true;
            }
        }
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn packs(&self) -> &[LoadedPack] {
        &self.packs
    }

    pub fn active_index(&self) -> usize {
        self.active_index
    }

    pub fn active_pack(&self) -> &LoadedPack {
        &self.packs[self.active_index]
    }

    pub fn active_pack_mut(&mut self) -> &mut LoadedPack {
        let p = &mut self.packs[self.active_index];
        p.dirty = true;
        p
    }

    pub fn select_pack(&mut self, index: usize) -> bool {
        let Some(pack) = self.packs.get(index) else { return false };
        let id = pack.manifest.id.clone();
        self.desired_pack_id = Some(id.clone());
        self.write_active_pack_id(&id);
        if index == self.active_index {
            return false;
        }
        self.active_index = index;
        self.generation = self.generation.wrapping_add(1);
        true
    }

    pub fn select_next_pack(&mut self) -> bool {
        if self.packs.len() <= 1 {
            return false;
        }
        let next = (self.active_index + 1) % self.packs.len();
        self.select_pack(next)
    }

    /// Saves the currently active pack back to its folder atomically (`pack.toml`, `theme.toml`,
    /// `layout.toml`).
    pub fn save_active_pack(&mut self) -> Result<PathBuf, String> {
        let pack = self.packs[self.active_index].clone();
        write_pack_dir(&pack.dir, &pack.manifest, &pack.theme, &pack.layout)?;
        self.packs[self.active_index].dirty = false;
        self.record_pack_mtimes(&pack);
        Ok(pack.dir)
    }

    /// Exports a copy of the active pack to a new shareable folder under `<data_dir>/packs/<new_id>`.
    pub fn export_active_as(&mut self, new_id: &str, new_name: &str) -> Result<PathBuf, String> {
        let sanitized = sanitize_id(new_id);
        if sanitized.is_empty() {
            return Err("pack id cannot be empty".into());
        }
        let dir = self.packs_root().join(&sanitized);
        let active = self.active_pack().clone();
        if dir.is_symlink() || dir.join("assets").is_symlink() {
            return Err("cannot export through a symlink".into());
        }
        let manifest = PackManifest {
            id: sanitized.clone(),
            name: new_name.to_owned(),
            author: active.manifest.author,
            version: "0.1.0".into(),
            description: format!("Exported from VIUI ({})", active.manifest.name),
        };
        write_pack_dir(&dir, &manifest, &active.theme, &active.layout)?;
        if let Some(ref src_script) = active.script_path
            && src_script.is_file()
            && !dir.join("ui.luau").is_symlink()
            && active.dir != dir
        {
            let _ = fs::copy(src_script, dir.join("ui.luau"));
        }
        let src_assets = active.dir.join("assets");
        if active.dir != dir && src_assets.is_dir() && !src_assets.is_symlink() {
            copy_assets(&src_assets, &dir.join("assets"))
                .map_err(|e| format!("copy assets to {}: {e}", dir.display()))?;
        }
        self.scan_all(Some(&sanitized));
        self.generation = self.generation.wrapping_add(1);
        self.desired_pack_id = Some(sanitized.clone());
        self.write_active_pack_id(&sanitized);
        Ok(dir)
    }

    /// Polls the active pack's configuration, script and atlas files for external edits.
    /// Returns `true` if a hot-reload occurred.
    pub fn poll_hot_reload(&mut self) -> bool {
        if self.last_watch_poll.elapsed() < HOT_RELOAD_INTERVAL {
            return false;
        }
        self.last_watch_poll = Instant::now();

        if self.discover() != self.members
            || self.rejected.iter().any(|(dir, old)| &config_times(dir) != old)
            || self.members.iter().any(|dir| {
                self.mtimes.get(dir).is_some_and(|old| {
                    let manifest = dir.join("pack.toml");
                    let cur = fs::metadata(&manifest).ok().and_then(|m| m.modified().ok());
                    old.get(&manifest) != cur.as_ref()
                })
            })
        {
            self.rescan_preserving_edits();
            return true;
        }

        let active = self.active_pack();
        if self.mtimes.get(&active.dir) == Some(&pack_mtimes(active)) {
            return false;
        }
        let dir = active.dir.clone();
        let mut reloaded = match load_pack_dir(&dir) {
            Ok(pack) => pack,
            Err(err) => {
                // Retry against the last successful snapshot without logging every poll.
                if self.last_reload_error.as_ref() != Some(&err) {
                    eprintln!("viui: keeping last valid pack: {err}");
                    self.last_reload_error = Some(err);
                }
                return false;
            }
        };
        if reloaded.manifest.id != active.manifest.id {
            self.rescan_preserving_edits();
            return true;
        }
        if active.dirty {
            reloaded.theme = active.theme.clone();
            reloaded.layout = active.layout.clone();
            reloaded.dirty = true;
        }
        // A TOML-only palette/layout reload also keeps uploaded textures alive. Changes to
        // asset paths, atlas files (including deletion), the manifest or script invalidate them.
        let current = pack_mtimes(&reloaded);
        let resources_changed = active.script_source != reloaded.script_source
            || active.theme.font_file != reloaded.theme.font_file
            || active.theme.icon_atlas_file != reloaded.theme.icon_atlas_file
            || active.theme.radio_logo_atlas != reloaded.theme.radio_logo_atlas
            || self.mtimes.get(&dir).is_none_or(|old| {
                let theme = dir.join("theme.toml");
                let layout = dir.join("layout.toml");
                old.keys().chain(current.keys()).any(|path| {
                    path != &theme && path != &layout && old.get(path) != current.get(path)
                })
            });
        self.last_reload_error = None;
        self.mtimes.insert(dir, current);
        self.packs[self.active_index] = reloaded;
        if resources_changed {
            self.generation = self.generation.wrapping_add(1);
        }
        true
    }

    pub fn reload_all(&mut self) {
        let active_id = self.active_pack().manifest.id.clone();
        self.scan_all(Some(&active_id));
        self.generation = self.generation.wrapping_add(1);
    }

    fn ensure_builtin_packs(&self) {
        let root = self.packs_root();
        if let Err(err) = fs::create_dir_all(&root) {
            eprintln!("viui: create {}: {err}", root.display());
            return;
        }
        let builtins: [(&str, &str, &str, ThemePack); 5] = [
            (
                "editorial",
                "Editorial — Coastal Wayfinding",
                "Asphalt, bone and sand with angled wayfinding marks.",
                ThemePack::editorial(),
            ),
            (
                "vice-midnight",
                "Vice Midnight",
                "Deep slate glass with electric cyan highlights.",
                ThemePack::vice_midnight(),
            ),
            (
                "vice-crimson",
                "Vice Crimson",
                "Dark obsidian surfaces with vibrant crimson accents.",
                ThemePack::vice_crimson(),
            ),
            (
                "vice-amber",
                "Vice Amber",
                "Warm carbon panels with sunset amber highlights.",
                ThemePack::vice_amber(),
            ),
            (
                "stock",
                "Stock (Untinted)",
                "Leaves native fwui colors untouched while keeping VIUI panels clean.",
                ThemePack::stock(),
            ),
        ];

        for (id, name, desc, theme) in builtins {
            let dir = root.join(id);
            if dir.join("pack.toml").exists() {
                continue;
            }
            let manifest = PackManifest {
                id: id.into(),
                name: name.into(),
                author: "mraerozz".into(),
                version: "0.1.0".into(),
                description: desc.into(),
            };
            let _ = write_pack_dir(&dir, &manifest, &theme, &HudLayout::default());
        }
    }

    // Compare the ordered children, not just root timestamps. A pack copied in
    // stages becomes eligible when its manifest arrives.
    fn discover(&self) -> Vec<PathBuf> {
        let mut seen = std::collections::HashSet::new();
        let mut members = Vec::new();
        let legacy = self.packs_root();
        for root in self.extra_dirs.iter().chain([&self.drop_in, &legacy]) {
            let Ok(root) = root.canonicalize() else { continue };
            if !seen.insert(root.clone()) {
                continue;
            }
            let Ok(entries) = fs::read_dir(&root) else { continue };
            let mut children: Vec<_> = entries.filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|dir| {
                    // Reject directory symlinks or entries that escape their canonical root.
                    if dir.is_symlink() {
                        return false;
                    }
                    let Ok(canon) = dir.canonicalize() else { return false };
                    if canon.parent() != Some(root.as_path()) {
                        return false;
                    }
                    let manifest = dir.join("pack.toml");
                    (!manifest.is_symlink() && manifest.is_file())
                        || (dir.is_dir() && self.members.contains(dir))
                })
                .collect();
            children.sort();
            members.extend(children);
        }
        members
    }

    fn scan_all(&mut self, preferred_id: Option<&str>) {
        self.last_reload_error = None;
        let mut loaded = Vec::new();
        let members = self.discover();
        self.rejected.clear();
        for dir in &members {
            let pack = match load_pack_dir(dir) {
                Ok(pack) => {
                    self.record_pack_mtimes(&pack);
                    Some(pack)
                }
                Err(err) => {
                    eprintln!("viui: cannot reload pack: {err}");
                    self.rejected.insert(dir.clone(), config_times(dir));
                    self.packs.iter().find(|p| &p.dir == dir).cloned()
                }
            };
            if let Some(pack) = pack
                && !loaded
                    .iter()
                    .any(|p: &LoadedPack| p.manifest.id == pack.manifest.id)
            {
                loaded.push(pack);
            }
        }

        self.members = members;
        self.mtimes.retain(|dir, _| self.members.contains(dir));

        if loaded.is_empty() {
            loaded.push(LoadedPack {
                manifest: PackManifest {
                    id: "vice-midnight".into(),
                    name: "Vice Midnight".into(),
                    author: "mraerozz".into(),
                    version: "0.1.0".into(),
                    description: "Built-in fallback pack.".into(),
                },
                dir: self.packs_root().join("vice-midnight"),
                theme: ThemePack::vice_midnight(),
                layout: HudLayout::default(),
                font_bytes: None,
                wanted_icon_path: None,
                script_path: None,
                script_source: None,
                dirty: false,
            });
        }

        let idx = preferred_id
            .and_then(|want| loaded.iter().position(|p| p.manifest.id == want))
            .or_else(|| loaded.iter().position(|p| p.manifest.id == "vice-midnight"))
            .unwrap_or(0);
        self.packs = loaded;
        self.active_index = idx;
    }

    fn record_pack_mtimes(&mut self, pack: &LoadedPack) {
        self.mtimes.insert(pack.dir.clone(), pack_mtimes(pack));
    }

    fn read_active_pack_id(&self) -> Option<String> {
        let raw = fs::read_to_string(self.data_dir.join("active_pack.toml")).ok()?;
        let parsed: ActivePackFile = toml::from_str(&raw).ok()?;
        (!parsed.active_pack.trim().is_empty()).then_some(parsed.active_pack)
    }

    fn write_active_pack_id(&self, id: &str) {
        if let Err(err) = self.persist_active_pack_id(id) {
            eprintln!("viui: cannot persist active pack {id}: {err}");
        }
    }

    fn persist_active_pack_id(&self, id: &str) -> Result<(), String> {
        fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        let payload = ActivePackFile {
            active_pack: id.to_owned(),
        };
        let text = toml::to_string_pretty(&payload).map_err(|e| e.to_string())?;
        write_atomic(&self.data_dir.join("active_pack.toml"), text.as_bytes())
    }
}

const PACK_FILES: [&str; 4] = ["pack.toml", "theme.toml", "layout.toml", "ui.luau"];

fn config_times(dir: &Path) -> [Option<SystemTime>; 4] {
    PACK_FILES.map(|name| fs::metadata(dir.join(name)).ok()?.modified().ok())
}

/// Compare complete per-pack snapshots so creation and deletion both trigger reloads.
fn pack_mtimes(pack: &LoadedPack) -> HashMap<PathBuf, SystemTime> {
    let assets = [
        Some("assets/icons.svg"),
        Some("assets/radio/logos.svg"),
        Some("assets/radio/logos.toml"),
        pack.theme.icon_atlas_file.as_deref(),
        pack.theme.radio_logo_atlas.as_deref(),
    ];
    let paths = assets
        .into_iter()
        .flatten()
        .filter_map(|rel| crate::svg_atlas::pack_file(&pack.dir, rel));
    let font = pack.theme.font_file.as_deref()
        .and_then(|rel| resolve_pack_asset_file(&pack.dir, rel));
    PACK_FILES
        .into_iter()
        .map(|rel| pack.dir.join(rel))
        .chain(paths)
        .chain(font)
        .filter_map(|path| {
            let modified = fs::metadata(&path).ok()?.modified().ok()?;
            Some((path, modified))
        })
        .collect()
}

fn copy_assets(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if target.is_symlink() {
            return Err(std::io::Error::other("cannot overwrite an asset symlink"));
        }
        if kind.is_dir() {
            copy_assets(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

// Exact bundled releases only. Even a comment is a local edit.
#[cfg(test)]
fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325_u64, |sum, &byte| {
        (sum ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}

#[cfg(test)]
fn previous_ink_script(fingerprint: (usize, u64)) -> bool {
    matches!(
        fingerprint,
        (26348, 0xd36522417b875090)
            | (27296, 0x322417eb25041a27)
            | (38420, 0x7c13e38025f778c5)
            | (38779, 0x67e9d6a78e31492c)
            | (41237, 0xf7a31219128a942b)
            | (43159, 0x7b6a600a231af874)
            | (44026, 0xc041ee9960dbe1b3)
            | (44148, 0xc97a2bea5f9dd9a8)
            | (86749, 0x971c88b8113ab8f6)
            | (91372, 0xcf00e8ddf8d88821)
            | (91442, 0x39883c30fd403862)
            | (95876, 0x78afc49bc3b6c95)
            | (95876, 0x8068a51e2fc96ea2)
    )
}

#[cfg(test)]
fn previous_survival_script(fingerprint: (usize, u64)) -> bool {
    matches!(
        fingerprint,
        (8707, 0xeb32f52d783e06a9)
            | (13588, 0xbf1613682829cb37)
            | (13610, 0x813fde1a93e75da5)
            | (14761, 0x17ec48b429d62a75)
            | (15073, 0x98eaaf123086bf55)
            | (14646, 0x6bd5f183876a7b07)
            | (14646, 0x845a1991067d2747)
            | (15549, 0xd899877868e24fff)
            | (17121, 0xd65aa45dfacc4fb2)
            | (17363, 0x592a4d90a946f572)
            | (18164, 0x1236092191091f62)
            | (18065, 0x7f0bbfdeb735de21)
            | (25411, 0xbc73e2c7dccceddc)
    )
}

#[cfg(test)]
const OLD_INK_ASSETS: &[(&str, (usize, u64))] = &[
    ("brush_row.png", (76572, 0xa49faa9b724b2c66)),
    ("brush_tab.png", (24112, 0x4d1e7b761b1c382c)),
    ("icon_tab_frame.png", (12320, 0x52fb55583410859d)),
    ("ink_emblem.png", (251225, 0xb392869caa0e0bcf)),
    ("ink_mist.png", (131282, 0x0943dab9016da910)),
    ("icon_tab_frame.png", (5957, 0x9fb0edfcd160d348)),
    ("ink_emblem.png", (110451, 0xf4b183c14ab18b8d)),
    ("ink_seal.png", (1569, 0x0e4844d3bc768f1a)),
];

#[cfg(test)]
const OLD_CROSS_ASSETS: &[(&str, (usize, u64))] = &[
    ("accessory.png", (15468, 0x698cb46cf64dd8d1)),
    ("armor.png", (8328, 0x6006711c09a638f6)),
    ("boost.png", (6046, 0x4d9031c94c0d7280)),
    ("equipment.png", (5407, 0xf014277fef08a27e)),
    ("explosive.png", (10088, 0x37b6a0446664ea72)),
    ("gear.png", (7599, 0x2d3f33255c748e1e)),
    ("glasses.png", (10684, 0x99b5652528b82081)),
    ("hat.png", (5019, 0x93cec8aa47e97a67)),
    ("mask.png", (9205, 0xff06934b44d81796)),
    ("medkit.png", (6542, 0x813b534c2deb6b44)),
    ("melee.png", (7938, 0xb7007c9f2ad45b43)),
    ("outfit.png", (5174, 0xe0a7c221bda6a152)),
    ("pistol.png", (4575, 0x28d11c0a3449fe35)),
    ("revolver.png", (5435, 0xbb27189627c63788)),
    ("rifle.png", (6345, 0x3b1c91d28ef0f4f6)),
    ("shotgun.png", (4459, 0xc2c44729833b4b80)),
    ("smg.png", (4638, 0x600ee95a499ac00f)),
    ("smokes.png", (5547, 0x82818ea86a728c41)),
    ("sniper.png", (5501, 0x8600c9a663d7a09f)),
    ("unarmed.png", (6535, 0x77074387c10acbd4)),
    ("accessory.png", (5718, 0xea4ad0cd9775b835)),
    ("armor.png", (6440, 0x7f4478f7165f8864)),
    ("boost.png", (8553, 0x949a7c5e38488a3b)),
    ("equipment.png", (5556, 0x35e14d5b2b05b95a)),
    ("explosive.png", (10302, 0x5551aefb505b7395)),
    ("gear.png", (5874, 0xc11d1e9b4b6fa2dc)),
    ("glasses.png", (7116, 0x4ca3b05c23ec3039)),
    ("hat.png", (7169, 0xa9c631e7f49657ac)),
    ("mask.png", (6621, 0x14ab93174c1eb8d4)),
    ("medkit.png", (3606, 0xe403e5667bff6471)),
    ("melee.png", (9918, 0x34b3abb45de5a4c0)),
    ("outfit.png", (9991, 0xfdc6b1d3a4e8a96e)),
    ("pistol.png", (6969, 0xc3d7d6e416f7a72d)),
    ("revolver.png", (7944, 0xe944d93cda7fb05c)),
    ("rifle.png", (6323, 0x019286f91224d062)),
    ("shotgun.png", (4143, 0x88feb9eebb21a7e3)),
    ("smg.png", (5233, 0x0fffd2cee275fdfc)),
    ("smokes.png", (4751, 0xacb18a740744753c)),
    ("sniper.png", (4344, 0x5dcb70eb547e267b)),
    ("unarmed.png", (6786, 0xbc1c7fd32be95eab)),
];

#[cfg(test)]
fn seed_asset(
    path: &Path,
    bytes: &[u8],
    prior: impl Iterator<Item = (usize, u64)>,
) -> Result<(), String> {
    if path.is_symlink() {
        return Ok(());
    }
    if path.try_exists().map_err(|e| e.to_string())? {
        // A given name may have shipped with multiple earlier textures.
        let mut prior = prior.peekable();
        if prior.peek().is_none() {
            return Ok(());
        }
        let raw = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let installed = (raw.len(), fnv1a64(&raw));
        if !prior.any(|expected| expected == installed) {
            return Ok(());
        }
    }
    write_atomic(path, bytes)
}

/// Backfill installed packs without overwriting edited sheets or reseeding PNGs.
#[cfg(test)]
fn seed_svg_sheets(dir: &Path, id: &str) -> Result<(), String> {
    let (icons, logos): (&[u8], &[u8]) = match id {
        "ink-blade" => (
            include_bytes!("../../../addons/viui-pack-ink-blade/packs/ink-blade/assets/icons.svg"),
            include_bytes!("../../../addons/viui-pack-ink-blade/packs/ink-blade/assets/radio/logos.svg"),
        ),
        "survival-cross" => (
            include_bytes!("../../../addons/viui-pack-survival-cross/packs/survival-cross/assets/icons.svg"),
            include_bytes!("../../../addons/viui-pack-survival-cross/packs/survival-cross/assets/radio/logos.svg"),
        ),
        _ => return Ok(()),
    };
    let assets = dir.join("assets");
    if assets.is_symlink() {
        return Ok(());
    }
    for (folder, file, bytes) in [
        (assets.clone(), "icons.svg", icons),
        (assets.join("radio"), "logos.svg", logos),
    ] {
        let path = folder.join(file);
        if !folder.is_symlink() && !path.is_symlink()
            && !path.try_exists().map_err(|e| format!("inspect {}: {e}", path.display()))?
        {
            fs::create_dir_all(&folder).map_err(|e| format!("create {}: {e}", folder.display()))?;
            write_atomic(&path, bytes)?;
        }
    }
    Ok(())
}

fn read_optional_file(path: &Path) -> Result<Option<String>, String> {
    if path.is_symlink() {
        return Err(format!("refusing symlinked pack file {}", path.display()));
    }
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("read {}: {err}", path.display())),
    }
}

fn read_config<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    read_optional_file(path)?.map(|text| {
        toml::from_str(&text).map_err(|err| format!("parse {}: {err}", path.display()))
    }).transpose()
}

fn resolve_pack_asset_file(pack_dir: &Path, rel: &str) -> Option<PathBuf> {
    use std::path::Component;
    let path = Path::new(rel);
    if rel.is_empty() || rel.contains('\0') || rel.contains("..") || path.is_absolute()
        || path.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return None;
    }
    let assets_canon = pack_dir.join("assets").canonicalize().ok()?;
    // The assets directory itself must not redirect lookups outside the pack.
    if assets_canon != pack_dir.canonicalize().ok()?.join("assets") {
        return None;
    }
    let candidate = assets_canon.join(path).canonicalize().ok()?;
    (candidate.starts_with(&assets_canon) && candidate.is_file()).then_some(candidate)
}

fn load_pack_dir(dir: &Path) -> Result<LoadedPack, String> {
    let manifest = read_config(&dir.join("pack.toml"))?
        .ok_or_else(|| format!("missing manifest in {}", dir.display()))?;
    let theme: ThemePack = read_config(&dir.join("theme.toml"))?.unwrap_or_default();
    let mut layout: HudLayout = read_config(&dir.join("layout.toml"))?.unwrap_or_default();
    layout.merge_defaults();
    let font_bytes = theme
        .font_file
        .as_deref()
        .and_then(|rel| resolve_pack_asset_file(dir, rel))
        .and_then(|path| fs::read(path).ok());
    let wanted_icon_path = theme
        .wanted_icon_file
        .as_deref()
        .and_then(|rel| resolve_pack_asset_file(dir, rel))
        .map(|p| p.to_string_lossy().into_owned());
    let script_path = dir.join("ui.luau");
    let script_source = read_optional_file(&script_path)?;
    let script_path = script_source.as_ref().map(|_| script_path);
    Ok(LoadedPack {
        manifest,
        dir: dir.to_path_buf(),
        theme,
        layout,
        font_bytes,
        wanted_icon_path,
        script_path,
        script_source,
        dirty: false,
    })
}

fn write_pack_dir(
    dir: &Path,
    manifest: &PackManifest,
    theme: &ThemePack,
    layout: &HudLayout,
) -> Result<(), String> {
    fs::create_dir_all(dir.join("assets")).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let m = toml::to_string_pretty(manifest).map_err(|e| e.to_string())?;
    let t = toml::to_string_pretty(theme).map_err(|e| e.to_string())?;
    let l = toml::to_string_pretty(layout).map_err(|e| e.to_string())?;
    write_atomic(&dir.join("pack.toml"), m.as_bytes())?;
    write_atomic(&dir.join("theme.toml"), t.as_bytes())?;
    write_atomic(&dir.join("layout.toml"), l.as_bytes())?;
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_added_extension("tmp");
    if tmp.is_symlink() {
        return Err(format!("cannot write through symlink {}", tmp.display()));
    }
    fs::write(&tmp, bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))
}

fn sanitize_id(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_assets_must_resolve_to_files_inside_assets() {
        let root = std::env::temp_dir().join(format!("viui_paths_{}", std::process::id()));
        let manager = PackManager::new(root.clone());
        let dir = manager.packs_root().join("editorial");
        let assets = dir.join("assets");
        let outside = dir.join("outside");
        fs::write(&outside, b"outside").unwrap();
        fs::create_dir_all(assets.join("nested")).unwrap();
        let file = assets.join("nested/icon");
        fs::write(&file, b"inside").unwrap();
        assert_eq!(resolve_pack_asset_file(&dir, "nested/icon"), Some(file.canonicalize().unwrap()));
        let check_rejected = |rel: &str| {
            assert_eq!(resolve_pack_asset_file(&dir, rel), None);
            let pack = ThemePack {
                font_file: Some(rel.into()),
                wanted_icon_file: Some(rel.into()),
                ..Default::default()
            };
            fs::write(dir.join("theme.toml"), toml::to_string(&pack).unwrap()).unwrap();
            let loaded = load_pack_dir(&dir).unwrap();
            assert!(loaded.font_bytes.is_none() && loaded.wanted_icon_path.is_none());
        };
        for rel in ["", "nested", "../outside", outside.to_str().unwrap(), file.to_str().unwrap()] {
            check_rejected(rel);
        }
        assert_eq!(resolve_pack_asset_file(&dir, "bad\0name"), None);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, assets.join("link")).unwrap();
            check_rejected("link");
            let redirected = root.join("redirected");
            fs::create_dir(&redirected).unwrap();
            std::os::unix::fs::symlink(&dir, redirected.join("assets")).unwrap();
            assert_eq!(resolve_pack_asset_file(&redirected, "outside"), None);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_medium_font_is_installed_and_licensed() {
        let addons = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons");
        let font = include_bytes!("../assets/NotoSans-CondensedMedium.ttf");
        for (addon, pack) in [
            ("viui-pack-ink-blade", "ink-blade"),
            ("viui-pack-survival-cross", "survival-cross"),
        ] {
            let path = addons.join(addon).join("packs").join(pack).join("assets/NotoSans-CondensedMedium.ttf");
            assert_eq!(fs::read(path).unwrap().as_slice(), font);
            let addon_notices = fs::read_to_string(addons.join(addon).join("THIRD-PARTY-NOTICES.md")).unwrap();
            assert!(addon_notices.contains("SIL OPEN FONT LICENSE"));
        }
        let notices = include_str!("../../../THIRD-PARTY-NOTICES.md");
        for name in ["NotoSans-Condensed.ttf", "NotoSans-CondensedMedium.ttf", "NotoSerif-Regular.ttf"] {
            assert!(notices.contains(name));
        }
        assert!(notices.contains("SIL OPEN FONT LICENSE") && notices.contains("Version 1.1"));
    }

    const BARS: [&str; 4] = ["hud_health", "hud_armor", "hud_focus", "hud_stamina"];

    fn assert_stacked(layout: &HudLayout, sw: f32, sh: f32) -> f32 {
        assert!(layout.find("hud_vitals").is_none());
        let mut bottom = 0.0;
        for id in BARS {
            assert_eq!(layout.elements.iter().filter(|e| e.id == id).count(), 1);
            let elem = layout.find(id).unwrap();
            let [x, y, w, h] = elem.screen_rect_px(sw, sh);
            assert!(elem.is_hud_widget() && w > 0.0 && h > 0.0);
            assert!(x >= 0.0 && y > bottom && x + w <= sw);
            bottom = y + h;
        }
        assert!(bottom <= sh);
        bottom
    }

    #[test]
    fn default_bars_sit_right_of_minimap_without_overlap() {
        let layout = HudLayout::default();
        for (sw, sh) in [(640., 360.), (1280., 720.), (1920., 1080.), (3440., 1440.)] {
            let bottom = assert_stacked(&layout, sw, sh);
            let [mx, my, mw, mh] = layout.find("minimap").unwrap().screen_rect_px(sw, sh);
            let [hx, hy, _, _] = layout.find("hud_health").unwrap().screen_rect_px(sw, sh);
            assert!(hx > mx + mw, "bars must clear minimap right edge at {sw}x{sh}");
            assert!(hy >= my, "bars must sit beside minimap, not above vehicle banner at {sw}x{sh}");
            assert!(bottom <= my + mh + 2.0, "bars must stay bottom-aligned with minimap at {sw}x{sh}");
        }
    }

    #[test]
    fn load_legacy_layout_splits_scaled_card_and_preserves_partial_edits() {
        let dir = std::env::temp_dir().join(format!("viui_bar_layout_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("pack.toml"), r#"id="test"
name="Test"
author=""
version="1""#).unwrap();
        let mut layout = HudLayout::default();
        let mut old = layout.find("hud_health").unwrap().clone();
        old.id = "hud_vitals".into();
        old.editor_box = [0.1, 0.5, 0.2, 0.1];
        old.offset_x = 0.2;
        old.offset_y = 0.1;
        old.scale = 1.5;
        old.visible = false;
        old.show_background = Some(true);
        layout.elements = vec![old.clone()];
        let load = |layout: &HudLayout| {
            fs::write(dir.join("layout.toml"), toml::to_string(layout).unwrap()).unwrap();
            load_pack_dir(&dir).unwrap().layout
        };
        let migrated = load(&layout);
        let bottom = assert_stacked(&migrated, 1280., 720.);
        assert!((bottom / 720.0 - 0.725).abs() < 0.003);
        for id in BARS {
            let elem = migrated.find(id).unwrap();
            assert!(!elem.visible && elem.effective_background(false));
            assert_eq!(elem.show_background, Some(true));
            assert_eq!(elem.scale, old.scale);
            assert_eq!(elem.offset_x, old.offset_x);
        }
        assert_eq!(load(&migrated), migrated);
        let mut custom = migrated.find("hud_focus").unwrap().clone();
        custom.offset_x = -0.1;
        custom.visible = true;
        custom.show_background = Some(false);
        layout.elements.push(custom.clone());
        let partial = load(&layout);
        assert_stacked(&partial, 1280., 720.);
        assert_eq!(partial.find("hud_focus"), Some(&custom));
        let mut complete = partial.clone();
        complete.elements.push(old);
        assert_eq!(load(&complete), partial);
        layout.elements.remove(0);
        let missing = load(&layout);
        assert_eq!(missing.find("hud_focus"), Some(&custom));
        assert_eq!(missing.find("hud_health"), HudLayout::default().find("hud_health"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn editor_and_console_bar_transforms_are_independent() {
        let defaults = HudLayout::default();
        for id in BARS {
            let mut layout = defaults.clone();
            let elem = layout.elements.iter_mut().find(|e| e.id == id).unwrap();
            let before = elem.screen_rect_px(1280., 720.);
            elem.apply_drag_px(32., -40., 1280., 720., None);
            elem.apply_resize_px(80., 15., 1280., 720.);
            let after = elem.screen_rect_px(1280., 720.);
            for (i, delta) in [32., -40., 80., 15.].into_iter().enumerate() {
                assert!((after[i] - before[i] - delta).abs() < 0.001);
            }
            assert_eq!(elem.scale, 1.0);
            crate::update_layout_element(elem, &["rect", "0.2", "0.4", "0.3", "0.1", "1.5", "off", "on"]).unwrap();
            assert_eq!(elem.editor_box, [0.2, 0.4, 0.3, 0.1]);
            assert!(!elem.visible && elem.effective_background(false));
            assert_eq!(elem.scale, 1.5);
            crate::update_layout_element(elem, &["0.1", "0.2", "1", "on", "off"]).unwrap();
            assert!(elem.visible && !elem.effective_background(true));
            assert_eq!((elem.offset_x, elem.offset_y), (0.1, 0.2));
            let saved = elem.clone();
            assert!(crate::update_layout_element(elem, &["0", "0", "NaN"]).is_err());
            assert_eq!(*elem, saved);
            for other in BARS.into_iter().filter(|&other| other != id) {
                assert_eq!(layout.find(other), defaults.find(other));
            }
            layout.reset_all();
            assert_eq!(layout, defaults);
        }
    }

    #[test]
    fn showcase_minimap_presets_round_trip_independently() {
        let ink = ThemePack::ink_blade();
        let cross = ThemePack::survival_cross();
        let midnight = ThemePack::vice_midnight();
        let stock = ThemePack::stock();
        assert_eq!(
            ink.minimap_frame,
            MinimapFrameConfig {
                style: MinimapFrameStyle::VignetteMask,
                thickness: 2.0,
                padding: 2.0,
                corner_radius: 3.0,
                inner_vignette: 0.30,
                border_color: Some("#DCD9D099".into()),
                ..Default::default()
            }
        );
        assert_eq!(
            cross.minimap_frame,
            MinimapFrameConfig {
                style: MinimapFrameStyle::Brackets,
                thickness: 3.0,
                padding: 3.0,
                corner_radius: 0.0,
                corner_length: 22.0,
                accent_ticks: true,
                accent_color: Some("#E9E9E9FF".into()),
                ..Default::default()
            }
        );
        assert_eq!(stock.minimap_frame.style, MinimapFrameStyle::None);
        assert_eq!(midnight.minimap_frame.style, MinimapFrameStyle::None);
        assert_eq!(cross.surface_bg, "#0E1113E8");
        assert_eq!(cross.surface_border, "#FFFFFF28");
        assert_eq!(cross.text_primary, "#F0F2F2FF");
        assert_eq!(cross.accent, "#C8D4CEFF");
        assert_eq!(cross.fwui_accent, cross.accent);
        assert_ne!(cross.accent, midnight.accent);
        for pack in [ink, cross, stock, midnight] {
            let raw = toml::to_string_pretty(&pack).unwrap();
            assert!(raw.contains("[minimap_frame]"));
            assert_eq!(toml::from_str::<ThemePack>(&raw).unwrap(), pack);
        }
    }

    #[test]
    fn showcase_asset_refresh_requires_exact_bytes_and_keeps_edits() {
        let root = std::env::temp_dir().join(format!("viui_assets_{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let old = include_bytes!("../../../addons/viui-pack-ink-blade/packs/ink-blade/assets/brush_tab.png");
        let checksum = (old.len(), fnv1a64(old));
        let replacement = include_bytes!("../../../addons/viui-pack-ink-blade/packs/ink-blade/assets/icon_tab_frame.png");
        let path = root.join("icon_tab_frame.png");
        seed_asset(&path, old, std::iter::empty()).unwrap();
        seed_asset(&path, replacement, std::iter::once(checksum)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), replacement);
        let mut edited = old.to_vec();
        edited[42] ^= 1;
        fs::write(&path, &edited).unwrap();
        seed_asset(&path, replacement, std::iter::once(checksum)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), edited);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn addon_release_fingerprints_are_pack_specific() {
        let ink = (91442, 0x39883c30fd403862);
        let cross = (14646, 0x6bd5f183876a7b07);
        assert!(previous_ink_script(ink));
        assert!(previous_survival_script(cross));
        assert!(previous_survival_script((17363, 0x592a4d90a946f572)));
        assert!(previous_survival_script((18164, 0x1236092191091f62)));
        assert!(previous_survival_script((18065, 0x7f0bbfdeb735de21)));
        assert!(previous_survival_script((25411, 0xbc73e2c7dccceddc)));
        assert!(!previous_ink_script(cross));
        assert!(!previous_survival_script(ink));
        assert!(!previous_ink_script((ink.0, ink.1 ^ 1)));
        assert!(!previous_survival_script((cross.0, cross.1 ^ 1)));
        assert!(OLD_INK_ASSETS.contains(&("brush_row.png", (76572, 0xa49faa9b724b2c66))));
        assert_eq!(OLD_CROSS_ASSETS.len(), 40);
        assert!(OLD_CROSS_ASSETS.contains(&("pistol.png", (4575, 0x28d11c0a3449fe35))));
        assert!(OLD_CROSS_ASSETS.contains(&("pistol.png", (6969, 0xc3d7d6e416f7a72d))));
    }

    #[test]
    fn minimap_styles_cycle_and_match_pack_keys() {
        let mut style = MinimapFrameStyle::None;
        for expected in MinimapFrameStyle::ALL {
            assert_eq!(style, expected);
            assert_eq!(serde_json::to_value(style).unwrap(), style.key());
            style = style.next();
        }
        assert_eq!(style, MinimapFrameStyle::None);
    }

    #[test]
    fn legacy_theme_and_partial_minimap_sections_keep_defaults() {
        let legacy: ThemePack = toml::from_str("corner_radius = 10.0").unwrap();
        assert_eq!(legacy.icon_atlas_file, None);
        assert_eq!(legacy.radio_logo_atlas, None);
        assert_eq!(legacy.minimap_frame, MinimapFrameConfig::default());
        assert_eq!(
            legacy.resolve().minimap_frame.style,
            MinimapFrameStyle::None
        );
        let pack: ThemePack = toml::from_str("[minimap_frame]\nstyle = 'neon_glow'").unwrap();
        assert_eq!(
            pack.minimap_frame,
            MinimapFrameConfig {
                style: MinimapFrameStyle::NeonGlow,
                ..Default::default()
            }
        );
        let resolved = pack.resolve();
        assert_eq!(resolved.minimap_frame.border_color, resolved.surface_border);
        assert_eq!(resolved.minimap_frame.accent_color, resolved.accent);
    }

    #[test]
    fn minimap_theme_bounds_and_color_overrides() {
        let pack: ThemePack = toml::from_str(
            r#"
            [minimap_frame]
            thickness = 10.0
            corner_radius = -2.0
            padding = -10.0
            corner_length = 60.0
            glow_strength = nan
            inner_vignette = 1.0
            border_color = '12345678'
            accent_color = '1é345'
        "#,
        )
        .unwrap();
        let theme = pack.resolve();
        let frame = theme.minimap_frame;
        assert_eq!(
            (frame.thickness, frame.corner_radius, frame.padding),
            (8.0, 0.0, -6.0)
        );
        assert_eq!(
            (
                frame.corner_length,
                frame.glow_strength,
                frame.inner_vignette
            ),
            (40.0, 0.45, 0.85)
        );
        assert_eq!(frame.border_color.to_hex_rgba(), "#12345678");
        assert_eq!(frame.accent_color, theme.accent);
    }

    #[test]
    fn hex_color_round_trips_and_encodes_abgr() {
        let c = ColorRgba::from_hex("#12345680").expect("hex");
        assert_eq!(c.to_hex_rgba(), "#12345680");
        assert_eq!(c.to_abgr_u32(), 0x80_56_34_12);
    }

    #[test]
    fn cxform_at_zero_strength_is_identity_white() {
        let c = ColorRgba::from_hex("#102030FF").expect("hex");
        assert_eq!(c.to_cxform_abgr(0.0), 0xFFFF_FFFF);
        assert_ne!(c.to_cxform_abgr(0.8), 0xFFFF_FFFF);
    }

    #[test]
    fn editorial_contrast_and_resolved_tokens() {
        let t = ThemePack::editorial().resolve();
        let luminance = |c: ColorRgba| {
            let linear = |v: f32| ((v + 0.055) / 1.055).powf(2.4);
            linear(c.r) * 0.2126 + linear(c.g) * 0.7152 + linear(c.b) * 0.0722
        };
        for (c, hex, minimum) in [
            (t.text_primary, "#F2EFE8FF", 16.4), (t.text_muted, "#C2C0B9FF", 10.3),
            (t.success, "#A5B6A1FF", 8.8), (t.danger, "#FF9484FF", 8.8),
        ] {
            assert_eq!(c.to_hex_rgba(), hex);
            assert!((luminance(c) + 0.05) / (luminance(t.surface_bg) + 0.05) >= minimum);
        }
        assert_eq!(t.surface_bg.to_hex_rgba(), "#111110F0");
        assert_eq!(t.accent.to_hex_rgba(), "#D6B77DFF");
        assert_eq!(t.surface_alt.to_hex_rgba(), "#1C1C1BF2");
        assert_eq!(t.surface_border.to_hex_rgba(), "#F2EFE82E");
        assert_eq!(t.accent_soft.to_hex_rgba(), "#D6B77D1F");
        assert_eq!(t.corner_radius, 1.);
        assert_eq!(t.fwui_tint_strength, 0.);
        assert_eq!(t.wanted_style, WantedIconStyle::Stars);
        assert_eq!(t.wanted_flash_color, t.accent);
        assert_eq!(t.wanted_active_color, t.text_primary);
        assert!(!t.fwui_tint_enabled && !t.hud_widget_backgrounds);
        assert_eq!(t.minimap_frame.style, MinimapFrameStyle::Clean);
        assert!(!t.minimap_frame.accent_ticks && t.minimap_frame.glow_strength == 0.0);
    }

    #[test]
    fn editorial_first_run_persists_and_all_seeded_packs_are_selectable() {
        let root = std::env::temp_dir().join(format!("viui_first_run_{}", std::process::id()));
        let mut mgr = PackManager::new(root.clone());
        assert_eq!(mgr.active_pack().manifest.id, "editorial");
        assert_eq!(PackManager::new(root.clone()).active_pack().manifest.id, "editorial");
        for id in ["vice-midnight", "vice-amber", "vice-crimson", "stock", "editorial", "stock"] {
            let index = mgr.packs().iter().position(|p| p.manifest.id == id).unwrap();
            assert!(mgr.select_pack(index));
            assert_eq!(mgr.active_pack().manifest.id, id);
        }
        assert_eq!(PackManager::new(root).active_pack().manifest.id, "stock");
    }

    #[test]
    fn explicit_selection_before_seeding_and_palette_hot_reload_keep_resources() {
        let root = std::env::temp_dir().join(format!("viui_explicit_{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("active_pack.toml"), r#"active_pack = "vice-amber""#).unwrap();
        let mut mgr = PackManager::new(root);
        assert_eq!(mgr.active_pack().manifest.id, "vice-amber");
        let generation = mgr.generation();
        let dir = mgr.active_pack().dir.clone();
        let edit = |theme: &ThemePack, mgr: &mut PackManager| {
            let path = dir.join("theme.toml");
            fs::write(&path, toml::to_string(theme).unwrap()).unwrap();
            // Make the change observable even on filesystems with coarse timestamps.
            mgr.mtimes.get_mut(&dir).unwrap().remove(&path);
            mgr.last_watch_poll = Instant::now() - HOT_RELOAD_INTERVAL;
            assert!(mgr.poll_hot_reload());
        };
        let mut theme = mgr.active_pack().theme.clone();
        theme.accent = "#112233FF".into();
        edit(&theme, &mut mgr);
        assert_eq!(mgr.active_pack().theme.accent, theme.accent);
        assert_eq!(mgr.generation(), generation);
        theme.icon_atlas_file = Some("assets/override.svg".into());
        edit(&theme, &mut mgr);
        assert_ne!(mgr.generation(), generation);
    }

    #[test]
    fn legacy_install_without_selection_keeps_default_and_partial_tokens() {
        let root = std::env::temp_dir().join(format!("viui_upgrade_{}", std::process::id()));
        let dir = root.join("packs/vice-midnight");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("theme.toml"), "corner_radius = 7.0").unwrap();
        fs::write(dir.join("pack.toml"), r#"id = "vice-midnight"
name = "Legacy"
author = ""
description = ""
version = "1""#).unwrap();
        let mgr = PackManager::new(root);
        assert_eq!(mgr.active_pack().manifest.id, "vice-midnight");
        let theme = &mgr.active_pack().theme;
        assert_eq!(theme.corner_radius, 7.0);
        // Partial files use the original per-field serde defaults, independently of new packs.
        assert_eq!(theme.surface_bg, "#0D1320E6");
        assert_eq!(ThemePack::default(), ThemePack::vice_midnight());
        assert_eq!(theme.success, ThemePack::default().success);
        assert!(mgr.packs().iter().any(|p| p.manifest.id == "editorial"));
    }

    #[test]
    fn pack_manager_seeds_saves_and_reloads_packs() {
        let root = std::env::temp_dir().join(format!("viui_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut mgr = PackManager::new(root.clone());
        assert!(mgr.packs().len() >= 4);

        mgr.active_pack_mut().theme.corner_radius = 14.0;
        mgr.save_active_pack().expect("save");
        let exported = mgr.export_active_as("My Custom Pack!", "My Custom Pack").expect("export");
        assert!(exported.join("theme.toml").exists());
        assert_eq!(mgr.active_pack().manifest.id, "my-custom-pack");
        assert!((mgr.active_pack().theme.corner_radius - 14.0).abs() < 0.01);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn malformed_pack_keeps_last_good_snapshot_until_repaired() {
        let root = std::env::temp_dir().join(format!("viui_bad_pack_{}", std::process::id()));
        let mut mgr = PackManager::new(root.clone());
        let dir = mgr.export_active_as("retry", "Retry").unwrap();
        let current = mgr.active_pack().manifest.clone();
        for file in ["pack.toml", "theme.toml", "layout.toml"] {
            let path = dir.join(file);
            let valid = fs::read(&path).unwrap();
            fs::write(&path, "broken = [").unwrap();
            mgr.mtimes.clear();
            mgr.last_watch_poll = Instant::now() - HOT_RELOAD_INTERVAL;
            let generation = mgr.generation();
            assert!(!mgr.poll_hot_reload());
            assert_eq!(mgr.generation(), generation);
            mgr.reload_all();
            assert_eq!(mgr.active_pack().manifest, current);
            fs::write(&path, valid).unwrap();
            mgr.mtimes.clear();
            mgr.last_watch_poll = Instant::now() - HOT_RELOAD_INTERVAL;
            assert!(mgr.poll_hot_reload());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repairing_theme_reloads_script_edited_during_failure() {
        let root = std::env::temp_dir().join(format!("viui_retry_script_{}", std::process::id()));
        let mut mgr = PackManager::new(root);
        let dir = mgr.active_pack().dir.clone();
        let script = dir.join("ui.luau");
        let theme = dir.join("theme.toml");
        let valid = fs::read(&theme).unwrap();
        fs::write(&script, "return 1").unwrap();
        mgr.reload_all();
        let generation = mgr.generation();

        fs::write(&theme, "broken = [").unwrap();
        fs::write(&script, "return 2").unwrap();
        advance_mtime(&script);
        mgr.last_watch_poll = Instant::now() - HOT_RELOAD_INTERVAL;
        assert!(!mgr.poll_hot_reload());
        assert_eq!(mgr.generation(), generation);
        assert_eq!(mgr.active_pack().script_source.as_deref(), Some("return 1"));

        fs::write(&theme, valid).unwrap();
        advance_mtime(&theme);
        mgr.last_watch_poll = Instant::now() - HOT_RELOAD_INTERVAL;
        assert!(mgr.poll_hot_reload());
        assert_eq!(mgr.generation(), generation + 1);
        assert_eq!(mgr.active_pack().script_source.as_deref(), Some("return 2"));
    }

    // Avoid sleeps and same-tick writes on filesystems with coarse timestamps.
    fn advance_mtime(path: &Path) {
        let file = fs::File::open(path).unwrap();
        let modified = file.metadata().unwrap().modified().unwrap();
        file.set_modified(modified + std::time::Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn replacing_font_under_assets_invalidates_resources() {
        let root = std::env::temp_dir().join(format!("viui_watch_font_{}", std::process::id()));
        let mut mgr = PackManager::new(root);
        mgr.active_pack_mut().theme.font_file = Some("face.ttf".into());
        let dir = mgr.save_active_pack().unwrap();
        let font = dir.join("assets/face.ttf");
        fs::create_dir_all(font.parent().unwrap()).unwrap();
        fs::write(&font, b"before").unwrap();
        mgr.reload_all();
        assert_eq!(mgr.active_pack().font_bytes.as_deref(), Some(b"before".as_slice()));
        let generation = mgr.generation();

        fs::write(&font, b"after").unwrap();
        advance_mtime(&font);
        mgr.last_watch_poll = Instant::now() - HOT_RELOAD_INTERVAL;
        assert!(mgr.poll_hot_reload());
        assert_eq!(mgr.generation(), generation + 1);
        assert_eq!(mgr.active_pack().font_bytes.as_deref(), Some(b"after".as_slice()));
    }

    #[test]
    fn svg_assets_seed_export_and_hot_reload() {
        let root = std::env::temp_dir().join(format!("viui_svg_theme_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut mgr = PackManager::new(root.clone());
        let src_ink = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../addons/viui-pack-ink-blade/packs/ink-blade");
        let dst_ink = mgr.packs_root().join("ink-blade");
        fs::create_dir_all(dst_ink.join("assets/radio")).unwrap();
        for f in ["pack.toml", "theme.toml", "ui.luau"] {
            fs::copy(src_ink.join(f), dst_ink.join(f)).unwrap();
        }
        for f in ["icons.svg", "ink_seal.png", "radio/logos.svg"] {
            fs::copy(src_ink.join("assets").join(f), dst_ink.join("assets").join(f)).unwrap();
        }
        mgr.reload_all();
        let ink = mgr
            .packs()
            .iter()
            .position(|p| p.manifest.id == "ink-blade")
            .unwrap();
        assert!(mgr.select_pack(ink));
        let assets = mgr.active_pack().dir.join("assets");
        fs::write(assets.join("icons.svg"), "<svg/>").unwrap();
        fs::remove_file(assets.join("radio/logos.svg")).unwrap();
        seed_svg_sheets(&dst_ink, "ink-blade").unwrap();
        assert_eq!(fs::read_to_string(assets.join("icons.svg")).unwrap(), "<svg/>");
        assert!(assets.join("radio/logos.svg").is_file());
        let copy = mgr.export_active_as("copy", "Copy").unwrap();
        for rel in ["icons.svg", "radio/logos.svg", "ink_seal.png"] {
            assert_eq!(
                fs::read(assets.join(rel)).unwrap(),
                fs::read(copy.join("assets").join(rel)).unwrap()
            );
        }

        let theme = &mut mgr.active_pack_mut().theme;
        theme.icon_atlas_file = Some("assets/custom.svg".into());
        theme.radio_logo_atlas = Some("assets/radio/custom.svg".into());
        mgr.save_active_pack().unwrap();
        let poll = |mgr: &mut PackManager| {
            mgr.last_watch_poll = Instant::now() - HOT_RELOAD_INTERVAL;
            mgr.poll_hot_reload()
        };
        assert!(!poll(&mut mgr));
        for rel in ["assets/icons.svg", "assets/radio/logos.svg"] {
            fs::remove_file(copy.join(rel)).unwrap();
            assert!(poll(&mut mgr));
            assert!(!poll(&mut mgr));
        }
        for rel in ["assets/radio/logos.toml", "assets/custom.svg", "assets/radio/custom.svg"] {
            fs::write(copy.join(rel), "").unwrap();
            let generation = mgr.generation();
            assert!(poll(&mut mgr));
            assert_ne!(mgr.generation(), generation);
            assert!(!poll(&mut mgr));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn wanted_style_cycles_and_defaults_frameless_hud_bg() {
        let def = ThemePack::default();
        assert!(!def.hud_widget_backgrounds);
        assert_eq!(def.wanted_style, WantedIconStyle::Stars);
        assert!(WantedIconStyle::Stars.is_custom());
        assert!(!WantedIconStyle::Vanilla.is_custom());

        let mut s = WantedIconStyle::Stars;
        for _ in 0..WantedIconStyle::ALL.len() {
            s = s.next();
        }
        assert_eq!(s, WantedIconStyle::Stars);
    }

    #[test]
    fn addon_rescan_preserves_unsaved_editor_changes() {
        let root = std::env::temp_dir().join(format!("viui_dirty_{}", std::process::id()));
        let mut mgr = PackManager::new(root.join("data"));
        let addon = root.join("addon");
        fs::create_dir_all(&addon).unwrap();
        mgr.active_pack_mut().theme.accent = "#123456FF".into();
        mgr.active_pack_mut().layout.elements[0].scale = 1.75;
        assert!(mgr.add_search_dir(addon));
        assert!(mgr.active_pack().dirty);
        assert_eq!(mgr.active_pack().theme.accent, "#123456FF");
        assert_eq!(mgr.active_pack().layout.elements[0].scale, 1.75);
    }

    #[test]
    fn reselecting_fallback_supersedes_missing_addon() {
        let root = std::env::temp_dir().join(format!("viui_reselect_{}", std::process::id()));
        let data = root.join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("active_pack.toml"), r#"active_pack = "late""#).unwrap();
        let mut mgr = PackManager::new(data);
        let mut manifest = mgr.active_pack().manifest.clone();
        let fallback = manifest.id.clone();
        mgr.select_pack(mgr.active_index());
        assert_eq!(mgr.read_active_pack_id(), Some(fallback.clone()));
        manifest.id = "late".into();
        let addon = root.join("addon");
        write_pack_dir(&addon.join("late"), &manifest, &ThemePack::stock(), &HudLayout::default()).unwrap();
        assert!(mgr.add_search_dir(addon));
        assert_eq!(mgr.active_pack().manifest.id, fallback);
    }

    #[test]
    fn active_pack_write_reports_failed_rename() {
        let root = std::env::temp_dir().join(format!("viui_write_error_{}", std::process::id()));
        fs::create_dir_all(root.join("active_pack.toml")).unwrap();
        let mgr = PackManager::new(root);
        let error = mgr.persist_active_pack_id("editorial").unwrap_err();
        assert!(error.contains("rename") && error.contains("active_pack.toml"));
    }

    #[test]
    fn late_addon_registration_activates_saved_pack_and_overrides_stale_copy() {
        let root = std::env::temp_dir().join(format!("viui_addon_override_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let data_dir = root.join("data");
        let stale_dir = data_dir.join("packs/my-addon");
        let addon_root = root.join("addon_packs");
        let addon_dir = addon_root.join("my-addon");
        fs::create_dir_all(&stale_dir).unwrap();
        fs::create_dir_all(&addon_dir).unwrap();
        fs::write(data_dir.join("active_pack.toml"), "active_pack = \"my-addon\"\n").unwrap();
        write_pack_dir(
            &stale_dir,
            &PackManifest {
                id: "my-addon".into(),
                name: "Stale Copy".into(),
                author: "old".into(),
                version: "0.1.0".into(),
                description: "stale".into(),
            },
            &ThemePack::stock(),
            &HudLayout::default(),
        )
        .unwrap();
        write_pack_dir(
            &addon_dir,
            &PackManifest {
                id: "my-addon".into(),
                name: "Fresh Addon".into(),
                author: "new".into(),
                version: "0.3.0".into(),
                description: "addon".into(),
            },
            &ThemePack::editorial(),
            &HudLayout::default(),
        )
        .unwrap();

        let mut mgr = PackManager::new(data_dir);
        assert_eq!(mgr.active_pack().manifest.version, "0.1.0");
        mgr.active_pack_mut().layout.elements[0].scale = 1.75;
        assert!(mgr.add_search_dir(addon_root));
        assert!(!mgr.active_pack().dirty);
        assert_eq!(mgr.active_pack().layout.elements[0].scale, 1.0);
        assert_eq!(mgr.active_pack().manifest.id, "my-addon");
        assert_eq!(mgr.active_pack().manifest.name, "Fresh Addon");
        assert_eq!(mgr.active_pack().manifest.version, "0.3.0");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn all_addon_packs_load_with_theme_and_script() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons");
        for (addon, id, accent, frame) in [
            ("viui-pack-ink-blade", "ink-blade", "#DCD9D0FF", MinimapFrameStyle::VignetteMask),
            ("viui-pack-survival-cross", "survival-cross", "#C8D4CEFF", MinimapFrameStyle::Brackets),
            ("viui-pack-template", "my-pack", "#4BC4D5", MinimapFrameStyle::None),
        ] {
            let dir = base.join(addon).join("packs").join(id);
            let loaded = load_pack_dir(&dir).unwrap_or_else(|e| panic!("load {addon}: {e}"));
            assert_eq!(loaded.manifest.id, id);
            assert_eq!(loaded.theme.accent, accent, "{addon} accent mismatch");
            assert_eq!(loaded.theme.minimap_frame.style, frame, "{addon} minimap frame mismatch");
            assert!(loaded.script_source.as_deref().is_some_and(|s| !s.is_empty()), "{addon} missing ui.luau");
        }
    }

    #[test]
    fn unmodified_drop_in_addons_load_their_scripts_and_assets() {
        let root = std::env::temp_dir().join(format!("viui_drop_in_{}", std::process::id()));
        let packs = root.join("packs");
        let addons = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons");
        let cases = [
            ("ink-blade", "ink-blade"),
            ("survival-cross", "survival-cross"),
            ("template", "my-pack"),
        ];
        for (addon, id) in cases {
            let source = addons.join(format!("viui-pack-{addon}/packs/{id}"));
            copy_assets(&source, &packs.join(id)).unwrap();
        }
        let manager = PackManager::with_drop_in(root.join("data"), packs.clone());
        assert_eq!(manager.active_pack().manifest.id, "editorial");
        for (addon, id) in cases {
            let loaded = manager
                .packs()
                .iter()
                .find(|p| p.manifest.id == id)
                .unwrap();
            let source = addons.join(format!("viui-pack-{addon}/packs/{id}"));
            assert_eq!(loaded.dir, packs.join(id).canonicalize().unwrap());
            assert_eq!(
                loaded.script_path.as_ref().unwrap(),
                &loaded.dir.join("ui.luau")
            );
            let script = fs::read_to_string(source.join("ui.luau")).unwrap();
            assert_eq!(loaded.script_source.as_deref(), Some(script.as_str()));
            let original = load_pack_dir(&source).unwrap();
            assert_eq!(loaded.font_bytes, original.font_bytes);
            for relative in [
                &loaded.theme.icon_atlas_file,
                &loaded.theme.radio_logo_atlas,
            ]
            .into_iter()
            .flatten()
            {
                assert_eq!(
                    fs::read(loaded.dir.join(relative)).unwrap(),
                    fs::read(source.join(relative)).unwrap()
                );
            }
            let mut runtime = crate::luau_runtime::LuauRuntime::default();
            runtime.load_pack(
                id,
                &loaded.dir,
                manager.generation(),
                loaded.script_source.as_deref(),
            );
            assert_eq!(runtime.take_new_error(), None);
            assert!(runtime.has_pause_hook() || runtime.has_hud_hook());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn drop_in_membership_poll_preserves_edits_and_restores_desired_pack() {
        let root = std::env::temp_dir().join(format!("viui_members_{}", std::process::id()));
        let data = root.join("data");
        let packs = root.join("packs");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("active_pack.toml"), r#"active_pack = "late""#).unwrap();
        let mut manager = PackManager::with_drop_in(data, packs.clone());
        manager.active_pack_mut().theme.accent = "#123456FF".into();
        let mut manifest = manager.active_pack().manifest.clone();
        manifest.id = "late".into();
        let poll = |mgr: &mut PackManager| {
            mgr.last_watch_poll = Instant::now() - HOT_RELOAD_INTERVAL;
            mgr.poll_hot_reload()
        };
        let before = manager.generation();
        write_pack_dir(
            &packs.join("folder"),
            &manifest,
            &ThemePack::stock(),
            &HudLayout::default(),
        )
        .unwrap();
        assert!(poll(&mut manager));
        assert_eq!(manager.active_pack().manifest.id, "late");
        assert_ne!(manager.generation(), before);
        assert!(!poll(&mut manager));
        fs::rename(&packs, root.join("removed")).unwrap();
        assert!(poll(&mut manager));
        assert!(manager.active_pack().dirty);
        assert_eq!(manager.active_pack().theme.accent, "#123456FF");
        fs::rename(root.join("removed"), packs).unwrap();
        assert!(poll(&mut manager));
        assert_eq!(manager.active_pack().manifest.id, "late");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn event_roots_override_sorted_drop_ins_then_legacy_without_duplicates() {
        let root = std::env::temp_dir().join(format!("viui_priority_{}", std::process::id()));
        let packs = root.join("packs");
        let event = root.join("registered");
        let data = root.join("data");
        let mut manifest = PackManager::new(data.clone())
            .active_pack()
            .manifest
            .clone();
        for (dir, name) in [
            (packs.join("z"), "last"),
            (packs.join("b"), "first"),
            (event.join("x"), "event"),
        ] {
            manifest.name = name.into();
            write_pack_dir(&dir, &manifest, &ThemePack::stock(), &HudLayout::default()).unwrap();
        }
        fs::create_dir_all(packs.join("a")).unwrap();
        fs::write(packs.join("a/pack.toml"), "invalid = [").unwrap();
        let mut manager = PackManager::with_drop_in(data, packs);
        assert_eq!(manager.active_pack().manifest.name, "first");
        let repaired = root.join("packs/a");
        manifest.name = "repaired".into();
        write_pack_dir(
            &repaired,
            &manifest,
            &ThemePack::stock(),
            &HudLayout::default(),
        )
        .unwrap();
        manager.last_watch_poll = Instant::now() - HOT_RELOAD_INTERVAL;
        assert!(manager.poll_hot_reload());
        assert_eq!(manager.active_pack().manifest.name, "repaired");
        assert!(manager.add_search_dir(event.clone()));
        assert_eq!(manager.active_pack().manifest.name, "event");
        let generation = manager.generation();
        assert!(!manager.add_search_dir(event.join("..").join("registered")));
        assert_eq!(manager.generation(), generation);
        assert_eq!(
            manager
                .packs()
                .iter()
                .filter(|p| p.manifest.id == manifest.id)
                .count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }
}

//! Shared Help runs and tintable glyphs. The host wires these into its render loop separately.
#![allow(dead_code)]
use crate::{svg_atlas::rasterize_svg_rgba, theme::ColorRgba};
use pengvin_mod::overlay::{MeshVertex, Overlay};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelpRun {
    Text(String),
    Keycap(String),
    Icon {
        raw_tag: String,
        icon_id: &'static str,
        label: String,
    },
}

// Keep IDs, aliases and vector artwork together. Specific destinations precede generic vehicles.
macro_rules! sheet {
 ($($id:literal,$label:literal,$aliases:literal,$path:literal;)+) => {
 pub const BUILTIN_HELP_ICON_IDS:&[&str]=&[$($id),+];
 const SYMBOLS:&[(&str,&str,&str)]=&[$(($id,$label,$aliases)),+];
 pub fn builtin_icon_svg(icon_id:&str)->Option<&'static str>{
 match icon_id {$($id=>Some(concat!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path stroke="#FFFFFF" fill="none" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""##,$path,r#""/></svg>"#)),)+ _=>None}
 }
 }
}
sheet! {
"bath","Bath","BATH","M2 12H22M3 12V14Q3 19 8 19H16Q21 19 21 14V12M6 19L5 21M18 19L19 21M5 12V6A3 3 0 0 1 11 6M9 7H13";
"bed","Bed","BED","M2 5V20M2 16H22V20M2 13H10V8H18Q22 8 22 13V16M6 8A2 2 0 1 0 6 12A2 2 0 1 0 6 8";
"bag","Bag","BAG","M3 10Q3 7 6 7H18Q21 7 21 10V19H3ZM8 7V4H16V7M3 12H21M8 10V16M16 10V16";
"taxi","Taxi","TAXI","M3 18V12L6 7H18L21 12V18ZM9 7V3H15V7M3 12H21M6 15H8M16 15H18M5 18V20M19 18V20";
"heart_up","Relationship Up","RELATIONSHIP_INC_POSITIVE","M9 19L3 12C-1 6 6 2 9 7C12 2 19 6 15 12ZM19 19V9M16 12L19 9L22 12";
"heart_down","Relationship Down","RELATIONSHIP_INC_NEGATIVE","M9 19L3 12C-1 6 6 2 9 7C12 2 19 6 15 12ZM19 9V19M16 16L19 19L22 16";
"heart","Relationship","RELATIONSHIP","M12 21L4 13C-2 5 7 0 12 7C17 0 26 5 20 13Z";
"temperament","Temperament","TEMPERAMENT","M12 2A10 10 0 1 0 12.01 2M7 8L10 10M17 8L14 10M8 17Q12 13 16 17";
"gym","Gym","GYM","M2 10V14M5 6V18H8V6ZM8 12H16M16 6V18H19V6ZM22 10V14";
"cctv","CCTV","CCTV","M3 3L21 8L18 15L2 10ZM19 12L22 13L21 16L18 15M10 13L8 18H3M3 15V21";
"partner","Partner","PARTNER","M9 4A4 4 0 1 0 9.01 4M2 20Q2 14 9 14T16 20M16 5A3 3 0 0 1 16 11M17 14Q22 15 22 20";
"locker","Locker","LOCKER","M5 2H19V22H5ZM9 6H15M9 9H15M9 18H15M8 12V14";
"spray","Paint Spray","PAYNSPRAY","M5 10H15V22H5ZM6 10L8 7H12L14 10M9 7V4H12V7M16 5H17M20 3H21M20 7H21";
"battery","Battery","BAT BATTERY","M3 7H21V20H3ZM6 7V4H9V7M15 7V4H18V7M6 13H10M14 13H18M16 11V15";
"tracker","Tracker","TRK TRACKER","M12 5A7 7 0 1 0 12.01 5M12 2V7M12 17V22M2 12H7M17 12H22M12 10A2 2 0 1 0 12.01 10";
"keyfob","Key Fob","KEYLESS","M4 10Q4 7 7 7H11Q14 7 14 10V20H4ZM8 11H10M8 15H10M16 6Q19 8 18 11M17 2Q23 5 22 12";
"eye_off","Lost Visual","LOST_VISUAL","M3 3L21 21M9 5Q17 3 22 12L19 16M5 8L2 12Q8 21 16 18M9 10A3 3 0 0 0 14 15";
"unknown","Unknown","UNKNOWN","M12 2A10 10 0 1 0 12.01 2M9 9A3 3 0 1 1 14 11L12 13V14M12 17V17.5";
"bike","Bike","MOD_BIKE BIKE","M5 12A4 4 0 1 0 5.01 12M19 12A4 4 0 1 0 19.01 12M5 16L9 9H16L11 16H5M11 16L8 6H6M19 16L15 5H18";
"fuel","Fuel","FUEL","M2 21H15M4 21V3H13V21M4 10H13M13 13H16V17A2 2 0 0 0 20 17V8L17 5M20 11H18V8";
"speed","Speed","SPEED VELOCITY","M3 18A10 10 0 1 1 21 18ZM12 15L17 9M6 11L7 12M12 6V8";
"engine","Engine","ENGINE MOTOR ENG","M5 9H8L10 6H15L17 10H19V18H10L7 15H5ZM2 9V16M2 12H5M10 3H15M12 3V6M22 9V18";
"damage","Damage","DAMAGE WRECK REPAIR","M21 7A6 6 0 0 1 13 13L6 21L3 18L11 10A6 6 0 0 1 17 2L13 6L17 10Z";
"nitro","Boost","NITRO BOOST NOS","M5 12L12 4L19 12M5 20L12 12L19 20";
"health","Health","HEALTH MEDKIT FIRST_AID","M9 3H15V9H21V15H15V21H9V15H3V9H9Z";
"armor","Armor","ARMOR ARMOUR SHIELD","M12 2L21 6Q21 17 12 22Q3 17 3 6ZM12 6V17";
"stamina","Stamina","STAMINA ENERGY","M14 2L4 14H11L10 22L20 9H13Z";
"special","Special","SPECIAL FOCUS","M2 10V4H8M16 4H22V10M2 14V20H8M16 20H22V14M8 12H16M12 8V16";
"gunshop","Gun Shop","GUNSHOP AMMU GUN_SHOP STORE_GUN","M3 9V21H21V9M2 9L5 3H19L22 9ZM7 13H17L16 15H11L10 18H8L9 13";
"ammo","Ammo","AMMO BULLET MAG","M4 20V9Q4 6 7 3Q10 6 10 9V20ZM14 20V9Q14 6 17 3Q20 6 20 9V20ZM4 11H10M14 11H20";
"weapon","Weapon","WEAPON GUN PISTOL RIFLE","M3 6H22V11H14V14H9L7 19H3L6 11H3ZM9 14L10 11H14";
"wanted","Wanted","WANTED POLICE COP STAR_HEAT","M3 20H21V17H3ZM5 17L7 9Q12 5 17 9L19 17M12 2V4M3 5L5 7M21 5L19 7";
"skull","Danger","SKULL DEATH KILL","M8 21V17Q3 16 3 10A9 8 0 0 1 21 10Q21 16 16 17V21ZM8 10V12M16 10V12M12 18V21";
"safehouse","Safehouse","SAFEHOUSE HOUSE HOME","M2 11L12 3L22 11M5 9V21H19V9M10 21V14H14V21";
"mission","Mission","MISSION OBJECTIVE","M12 3A9 9 0 1 0 12.01 3M12 8A4 4 0 1 0 12.01 8M12 12L21 3";
"race","Race","RACE FLAG CHECKER CHECKERED","M4 22V3H20V15H4M4 9H20M9 3V15M15 3V15";
"garage","Garage","GARAGE MODSHOP CUSTOM MOD_CAR","M3 21V7L12 3L21 7V21M7 21V10H17V21M7 14H17M7 18H17";
"clothing","Clothing","CLOTH CLOTHING CLOTHES WARDROBE OUTFIT HEAT_APPEARANCE","M8 3Q12 9 16 3L22 7L19 12L17 11V21H7V11L5 12L2 7Z";
"shop","Shop","SHOP STORE MART","M4 8H20L21 21H3ZM8 11V6A4 4 0 0 1 16 6V11";
"cash","Cash","CASH MONEY DOLLAR","M17 6Q7 2 7 9Q7 12 12 12Q18 12 17 16Q16 21 6 18M12 2V22";
"phone","Phone","PHONE CALL SMS","M6 2H18V22H6ZM10 18H14M11 5H13";
"radio","Radio","RADIO MUSIC","M3 8L19 2M3 8H21V21H3ZM10 14A2.5 2.5 0 1 1 9.99 14M15 12H18M15 16H18";
"waypoint","Waypoint","WAYPOINT PIN MARKER GPS","M12 22Q4 14 4 10A8 8 0 1 1 20 10Q20 14 12 22ZM12 7A3 3 0 1 0 12.01 7";
"star","Star","STAR","M12 2L15 9L22 10L17 15L18 22L12 18L6 22L7 15L2 10L9 9Z";
"info","Info","INFO HELP","M12 2A10 10 0 1 0 12.01 2M12 11V17M12 7V7.5";
"lock","Locked","LOCK LOCKED","M5 10H19V21H5ZM8 10V6A4 4 0 0 1 16 6V10M12 14V17";
"car","Vehicle","CAR VEH VEHICLE AUTO","M3 18V12L6 5H18L21 12V18ZM3 12H21M6 15H8M16 15H18M5 18V20M19 18V20";
}

fn title_case(name: &str) -> String {
    name.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut word = w.to_lowercase();
            if let Some(first) = word.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            word
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn icon(tag: &str, upper: &str) -> HelpRun {
    let mut name = upper
        .split_once("BLIP_STYLE_")
        .map_or(upper, |(_, tail)| tail);
    while let Some(tail) = ["BLIP_", "VEH_STAT_", "HUD_", "ICON_", "STAT_"]
        .iter()
        .find_map(|p| name.strip_prefix(p))
    {
        name = tail;
    }
    name = ["_HI", "_LO", "_MED"]
        .iter()
        .find_map(|s| name.strip_suffix(s))
        .unwrap_or(name);
    // Match whole token sequences, including multi-word relationship modifiers.
    let (icon_id, label) = SYMBOLS
        .iter()
        .find(|(_, _, aliases)| {
            aliases.split_whitespace().any(|alias| {
                name.match_indices(alias).any(|(start, _)| {
                    let end = start + alias.len();
                    (start == 0 || name[..start].ends_with('_'))
                        && (end == name.len() || name[end..].starts_with('_'))
                })
            })
        })
        .map(|&(id, l, _)| (id, l.to_owned()))
        .unwrap_or_else(|| {
            let words = title_case(name);
            (
                "info",
                if words.is_empty() {
                    "Info".into()
                } else {
                    words
                },
            )
        });
    HelpRun::Icon {
        raw_tag: tag.into(),
        icon_id,
        label,
    }
}
fn append(runs: &mut Vec<HelpRun>, s: &str) {
    if s.is_empty() {
        return;
    }
    if !matches!(runs.last(), Some(HelpRun::Text(_))) {
        runs.push(HelpRun::Text(String::new()));
    }
    if let Some(HelpRun::Text(t)) = runs.last_mut() {
        for c in s.chars() {
            if c.is_whitespace() {
                if !t.ends_with(' ') {
                    t.push(' ')
                }
            } else {
                t.push(c)
            }
        }
    }
}
pub fn parse_help_markup(mut raw: &str) -> Vec<Vec<HelpRun>> {
    let mut paragraphs = Vec::new();
    let mut runs = Vec::new();
    while let Some((before, tail)) = raw.split_once('~') {
        append(&mut runs, before);
        let Some((tag, rest)) = tail.split_once('~') else {
            append(&mut runs, "~");
            raw = tail;
            break;
        };
        raw = rest;
        let tag = tag.trim();
        let upper = tag
            .split_once('|')
            .map_or(tag, |(base, _)| base.trim())
            .to_ascii_uppercase();
        let u = upper.as_str();
        if u == "N" {
            paragraphs.push(std::mem::take(&mut runs));
            continue;
        }
        if matches!(u, "" | "BOLD" | "ITALIC" | "STRIKE" | "WS")
            || (u.len() == 1 && "RGBYPOCMUSWHLTQFDAI".contains(u))
            || ["/", "HC_", "HUD_COLOUR_", "COLOR_", "COLOUR_"]
                .iter()
                .any(|p| u.starts_with(p))
        {
            continue;
        }
        if u.contains("BLIP_STYLE_")
            || ["BLIP_", "HUD_", "ICON_", "STAT_"]
                .iter()
                .any(|p| u.starts_with(p))
        {
            runs.push(icon(tag, u));
            continue;
        }
        let key = ["INPUT_", "PAD_", "BTN_", "BUTTON_", "KEY_"]
            .iter()
            .find_map(|p| u.strip_prefix(p))
            .unwrap_or(u);
        let key = key.strip_prefix("FRONTEND_").unwrap_or(key);
        let label = match key {
            "LS" | "L3" => "L3".into(),
            "RS" | "R3" => "R3".into(),
            "SELECT" => "Select".into(),
            "START" => "Start".into(),
            "OPEN_WHEEL_MENU" => "Wheel".into(),
            "REVEAL_HUD" => "Reveal HUD".into(),
            "SHOW_SWITCH_CHARACTER" => "Switch".into(),
            "SPECIAL_ABILITY" => "Focus".into(),
            _ if u.starts_with("INPUT_") => title_case(key),
            _ => key.replace('_', " "),
        };
        if !label.is_empty() {
            runs.push(HelpRun::Keycap(label))
        }
    }
    append(&mut runs, raw);
    paragraphs.push(runs);
    paragraphs
}
pub fn format_readable_help_text(raw: &str) -> String {
    parse_help_markup(raw)
        .into_iter()
        .map(|runs| {
            runs.into_iter()
                .map(|r| match r {
                    HelpRun::Text(t) | HelpRun::Icon { label: t, .. } => t,
                    HelpRun::Keycap(k) => format!("[{k}]"),
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// Fixed-size shelves with a transparent gutter around each 2x glyph.
pub struct HelpIconAtlas {
    canvas: Option<u32>,
    warned: bool,
    loaded: [bool; BUILTIN_HELP_ICON_IDS.len()],
}
impl Default for HelpIconAtlas {
    fn default() -> Self {
        Self {
            canvas: None,
            warned: false,
            loaded: [false; BUILTIN_HELP_ICON_IDS.len()],
        }
    }
}

impl HelpIconAtlas {
    pub fn release(&mut self, surface: &Overlay) {
        if let Some(id) = self.canvas.take() {
            surface.canvas_destroy(id);
        }
        self.loaded.fill(false);
        self.warned = false;
    }

    fn failed(&mut self, id: &str, reason: &str) -> bool {
        if !self.warned {
            eprintln!("viui: Help glyph {id}: {reason}");
            self.warned = true;
        }
        false
    }
    pub fn draw_icon(
        &mut self,
        surface: &Overlay,
        icon_id: &str,
        x: f32,
        y: f32,
        size: f32,
        tint: ColorRgba,
    ) -> bool {
        const COLS: u32 = 6;
        const CELL: u32 = 52;
        const W: u32 = COLS * CELL;
        const H: u32 = (BUILTIN_HELP_ICON_IDS.len() as u32).div_ceil(COLS) * CELL;
        if size <= 0. || ![size, x, y].into_iter().all(f32::is_finite) {
            return false;
        }
        let Some(i) = BUILTIN_HELP_ICON_IDS.iter().position(|&id| id == icon_id) else {
            return self.failed(icon_id, "missing symbol");
        };
        if self.canvas.is_none() {
            self.canvas = surface.canvas_create(W, H)
        }
        let Some(id) = self.canvas else { return self.failed(icon_id, "atlas creation failed") };
        let sx = i as u32 % COLS * CELL + 2;
        let sy = i as u32 / COLS * CELL + 2;
        if !self.loaded[i] {
            let Some((rgba, w, h)) =
                builtin_icon_svg(icon_id).and_then(|svg| rasterize_svg_rgba(svg, 48))
            else {
                return self.failed(icon_id, "rasterization failed");
            };
            if !surface.canvas_update_rect(id, sx, sy, w, h, &rgba, w * 4) {
                return self.failed(icon_id, "atlas upload failed");
            }
            self.loaded[i] = true;
        }
        let [r, g, b, a] = tint.to_array();
        let point = |dx: f32, dy: f32| MeshVertex {
            x: x + dx * size,
            y: y + dy * size,
            u: (sx as f32 + dx * 48.) / W as f32,
            v: (sy as f32 + dy * 48.) / H as f32,
            r,
            g,
            b,
            a,
        };
        surface.draw_mesh(
            id,
            &[point(0., 0.), point(1., 0.), point(1., 1.), point(0., 1.)],
            &[0, 1, 2, 0, 2, 3],
        );
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_help_blips() {
        let cases: [(&str, &str); 54] = [
            ("~BLIP_AMBIENT_BATH~", "bath"),
            ("~BLIP_AMBIENT_BED~", "bed"),
            ("~BLIP_AMBIENT_WARDROBE~", "clothing"),
            ("~BLIP_AMBIENT_WEAPON|COLOR_COLLECTIBLE_UNIQUE~", "weapon"),
            ("~BLIP_AMBIENT_WEAPON|COLOR_PERSONAL~", "weapon"),
            ("~BLIP_AMBIENT_WEAPON~", "weapon"),
            ("~BLIP_APP_TAXI~", "taxi"),
            ("~BLIP_APP_VEHICLE_MANAGEMENT~", "car"),
            ("~BLIP_EMOJI_RELATIONSHIP_03~", "heart"),
            (
                "~BLIP_EMOJI_RELATIONSHIP_INC_NEGATIVE_STATIC~",
                "heart_down",
            ),
            ("~BLIP_EMOJI_RELATIONSHIP_INC_POSITIVE_STATIC~", "heart_up"),
            ("~BLIP_EMOJI_TEMPERAMENT_01~", "temperament"),
            ("~BLIP_EMOJI_TEMPERAMENT_02~", "temperament"),
            ("~BLIP_EMOJI_TEMPERAMENT_03~", "temperament"),
            ("~BLIP_EMOJI_TEMPERAMENT_04~", "temperament"),
            ("~BLIP_EMOJI_TEMPERAMENT_IRREDEEMABLE~", "temperament"),
            ("~BLIP_STYLE_ACTIVITY_GYM~", "gym"),
            ("~BLIP_STYLE_AMBIENT_BAG~", "bag"),
            ("~BLIP_STYLE_GARAGE~", "garage"),
            ("~BLIP_STYLE_HEAT_APPEARANCE~", "clothing"),
            ("~BLIP_STYLE_HEAT_CCTV_ACTIVE~", "cctv"),
            ("~BLIP_STYLE_HEAT_CCTV_CLOUD~", "cctv"),
            ("~BLIP_STYLE_HEAT_OUTFIT~", "clothing"),
            ("~BLIP_STYLE_HEAT_PARTNER~", "partner"),
            ("~BLIP_STYLE_HEAT_VEHICLE~", "car"),
            ("~BLIP_STYLE_HEAT_WEAPON~", "weapon"),
            ("~BLIP_STYLE_PERSONAL_VEHICLE_BROKEN~", "car"),
            ("~BLIP_STYLE_PERSONAL_VEHICLE_IMPOUNDED~", "car"),
            ("~BLIP_STYLE_PERSONAL_VEHICLE~", "car"),
            ("~BLIP_STYLE_PERSON_WEAPON_LOCKER~", "locker"),
            ("~BLIP_STYLE_PSI_HEALTH_BUFFED~", "health"),
            ("~BLIP_STYLE_PSI_HEALTH~", "health"),
            ("~BLIP_STYLE_PSI_SPECIAL_ABILITY_BUFFED~", "special"),
            ("~BLIP_STYLE_PSI_SPECIAL_ABILITY~", "special"),
            ("~BLIP_STYLE_PSI_STAMINA_BUFFED~", "stamina"),
            ("~BLIP_STYLE_PSI_STAMINA~", "stamina"),
            ("~BLIP_STYLE_STORE_CLOTHES~", "clothing"),
            ("~BLIP_STYLE_STORE_GUN~", "gunshop"),
            ("~BLIP_STYLE_STORE_MOD_BIKE~", "bike"),
            ("~BLIP_STYLE_STORE_MOD_CAR~", "garage"),
            ("~BLIP_STYLE_STORE_PAYNSPRAY~", "spray"),
            ("~BLIP_STYLE_TEMPORARY_VEHICLE~", "car"),
            ("~BLIP_STYLE_VEHICLE_STAT_BAT_HI~", "battery"),
            ("~BLIP_STYLE_VEHICLE_STAT_TRK_ADV~", "tracker"),
            ("~BLIP_STYLE_VEHICLE_STAT_TRK_INT~", "tracker"),
            ("~BLIP_STYLE_VEH_STAT_ENG_HI~", "engine"),
            ("~BLIP_STYLE_VEH_STAT_FUEL_HI~", "fuel"),
            ("~BLIP_STYLE_VEH_STAT_KEYLESS_ON~", "keyfob"),
            ("~BLIP_STYLE_WANTED_HEAT_UNKNOWN~", "unknown"),
            ("~BLIP_STYLE_WANTED_STAR_HEAT~", "wanted"),
            ("~BLIP_STYLE_WANTED_STAR_LOST_VISUAL~", "eye_off"),
            ("~BLIP_STYLE_WANTED_UNKNOWN~", "unknown"),
            ("~BLIP_STYLE_WAYPOINT~", "waypoint"),
            ("~BLIP_WANTED_STAR~", "wanted"),
        ];
        for (tag, expected) in cases {
            let parsed = parse_help_markup(tag);
            let [HelpRun::Icon { icon_id, label, .. }] = parsed[0].as_slice() else {
                panic!("expected one icon for {tag}");
            };
            assert_eq!(*icon_id, expected, "{tag}");
            assert_ne!(*icon_id, "info");
            assert!(BUILTIN_HELP_ICON_IDS.contains(icon_id));
            let (rgba, _, _) = rasterize_svg_rgba(builtin_icon_svg(icon_id).unwrap(), 24).unwrap();
            assert!(rgba.chunks_exact(4).any(|p| p[3] != 0), "{tag}");
            let text = format_readable_help_text(tag);
            assert_eq!(&text, label);
            for token in ["blip", "style", "color", "veh stat", "|"] {
                assert!(!text.to_lowercase().contains(token), "{tag}: {text}");
            }
        }
        assert_eq!(
            format_readable_help_text("~BLIP_RIVER|COLOR_WEAPON~"),
            "River"
        );
    }

    #[test]
    fn live_help_keycaps() {
        for (tag, label) in [
            ("~INPUT_MAP~", "Map"),
            ("~INPUT_OPEN_WHEEL_MENU~", "Wheel"),
            ("~INPUT_REVEAL_HUD~", "Reveal HUD"),
            ("~INPUT_SHOW_SWITCH_CHARACTER~", "Switch"),
            ("~INPUT_SPECIAL_ABILITY~", "Focus"),
            ("~INPUT_OTHER_ACTION~", "Other Action"),
        ] {
            assert_eq!(
                parse_help_markup(tag),
                vec![vec![HelpRun::Keycap(label.into())]]
            );
            assert_eq!(format_readable_help_text(tag), format!("[{label}]"));
        }
        assert_eq!(format_readable_help_text("~b~Tip~b~~n~Next"), "Tip\nNext");
    }

    #[test]
    fn fuel_is_semantic() {
        let raw = "~BLIP_STYLE_VEH_STAT_FUEL_HI~";
        assert!(
            matches!(&parse_help_markup(raw)[0][0],HelpRun::Icon{icon_id:"fuel",label,..} if label=="Fuel")
        );
        assert_eq!(format_readable_help_text(raw), "Fuel");
    }
    #[test]
    fn mixed_paragraphs() {
        let s =
            "~r~Press  ~s~~INPUT_FRONTEND_ACCEPT~ for ~HC_WHITE~~ICON_HEALTH~~n~~N~~BOLD~Go~/BOLD~";
        assert_eq!(
            format_readable_help_text(s),
            "Press [Accept] for Health\n\nGo"
        );
        assert!(parse_help_markup(s)[1].is_empty());
    }
    #[test]
    fn unknown_label() {
        assert_eq!(
            format_readable_help_text("~BLIP_STYLE_VEH_STAT_RIVER_BANK_LO~"),
            "River Bank"
        );
    }
    #[test]
    fn sheet_rasterizes() {
        for id in BUILTIN_HELP_ICON_IDS {
            let (rgba, w, h) = rasterize_svg_rgba(builtin_icon_svg(id).unwrap(), 24).unwrap();
            assert_eq!((w, h), (24, 24));
            assert!(rgba.chunks_exact(4).any(|p| p[3] > 0), "{id}");
        }
    }
}

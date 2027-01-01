//! Host-owned actions on the same SettingsVM renderer, rail and edit session.
use crate::custom_settings::{SettingItemInfo, SettingValueKind, SettingsMutation, SettingsSnapshot};

pub(crate) type CustomPengvinMenu = crate::custom_settings::CustomSettingsMenu;

// ABI verified 0x14230bb90: pengvin_menu/page/mods.rs binds this action in detail and conflict views.
pub(crate) const MODS_BACK: u32 = 0x505F_0001;
// ABI verified pengvin_menu/page/item.rs:606: graphics_item uses the first graphics title for the preset.
pub(crate) const GRAPHICS_PRESET: u32 = 0x5059_0000;

pub(crate) fn mods_back(snap: &SettingsSnapshot) -> Option<SettingsMutation> {
    if !snap.is_pengvin {
        return None;
    }
    snap.sections
        .iter()
        .flat_map(|sec| &sec.items)
        .find(|row| row.action_hash == MODS_BACK)
        .and_then(action_mutation_for_item)
}

pub(crate) fn action_mutation_for_item(item: &SettingItemInfo) -> Option<SettingsMutation> {
    if item.disabled || item.state != 0 || !matches!(item.kind, SettingValueKind::Action) {
        return None;
    }
    Some(if item.action_hash != 0 {
        SettingsMutation::TriggerPengvinAction { action_hash: item.action_hash }
    } else {
        SettingsMutation::TriggerAction { ptr: item.ptr }
    })
}
pub(crate) fn value_label(item: &SettingItemInfo) -> &str {
    if !item.live_value.trim().is_empty() {
        return &item.live_value;
    }
    item.options.get(item.selected_option).filter(|s| !s.trim().is_empty()).map(String::as_str).unwrap_or_else(|| {
        match &item.kind {
            SettingValueKind::HashEnum { label, .. } if item.display_value.trim().is_empty() => label,
            _ => &item.display_value,
        }
    })
}

/// Action verb for clickable rows so PengVIn commands never advertise "Edit".
pub(crate) fn action_verb(item: &SettingItemInfo, is_pengvin: bool) -> &'static str {
    if is_pengvin && item.action_hash == MODS_BACK {
        return "Back";
    }
    let lower = item.title.trim().to_ascii_lowercase();
    if is_pengvin {
        if lower.starts_with("mark") {
            "Mark"
        } else if lower.starts_with("record") {
            "Record"
        } else if lower.starts_with("run") {
            "Run"
        } else if lower.contains("open") || lower.contains("browse") || lower.contains("show") {
            "Open"
        } else {
            "Run"
        }
    } else if lower.starts_with("reset") || lower.starts_with("restore") {
        "Reset"
    } else {
        "Open"
    }
}

/// Verified fallback labels for common host settings whose native converter omits strings.
pub(crate) fn pengvin_value_fallback(item: &SettingItemInfo) -> Option<&'static str> {
    let idx = match item.kind {
        SettingValueKind::Int { val, .. } => usize::try_from(val).ok()?,
        SettingValueKind::Bool(on) => usize::from(on),
        _ => return None,
    };
    let lower = item.title.trim().to_ascii_lowercase();
    match lower.as_str() {
        "mute" | "all add-ons" | "skip press play" | "dualsense speaker" | "splash screen" => {
            ["Off", "On"].get(idx).copied()
        }
        "speakers" => ["Auto", "Stereo", "5.1", "7.1"].get(idx).copied(),
        "skip videos" => ["Off", "Intro", "Not Looping", "All"].get(idx).copied(),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn test_action(action_hash: u32) -> SettingItemInfo {
    SettingItemInfo {
        native: Default::default(),
        ptr: 0x12345678,
        action_hash,
        template_hash: crate::custom_settings::TPL_ACTION,
        format_hash: 0,
        alt_format_hash: 0,
        converter_vt_rva: 0,
        state: 0,
        disabled: false,
        disabled_reason: String::new(),
        is_64bit: false,
        is_u8: false,
        raw_fields: [0; 5],
        title: "Action".into(),
        desc: String::new(),
        display_value: "Run".into(),
        live_value: String::new(),
        options: vec![],
        option_count: 0,
        selected_option: 0,
        kind: SettingValueKind::Action,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stepper_and_detail_share_live_selected_and_display_fallbacks() {
        let mut item = test_action(0);
        item.kind = SettingValueKind::Int { val: 1, min: 0, max: 1, step: 1 };
        item.options = vec!["Zero".into(), "One".into()];
        item.selected_option = 1;
        item.display_value = "1".into();
        item.live_value = "Live".into();
        assert_eq!(value_label(&item), "Live");
        item.live_value = "  ".into();
        assert_eq!(value_label(&item), "One");
        item.disabled = true;
        item.options[1] = "0".into();
        assert_eq!(value_label(&item), "0");
        item.options[1].clear();
        assert_eq!(value_label(&item), "1");
        item.selected_option = 2;
        assert_eq!(value_label(&item), "1");
    }

    #[test]
    fn panels_and_pill_fit() {
        let layout = super::super::custom_settings::SettingsLayout::new(1280., 720.);
        let (top, left, center, right) = (layout.stock, layout.rail.bounds, layout.list, layout.inspector);
        for (w, h) in [(1280., 720.), (1920., 1080.), (3440., 1440.)] {
            let rail = crate::custom_settings::settings_test_rail(w, h);
            assert_eq!(rail, crate::ui_kit::LeftRail::new(crate::ui_kit::EditorialGrid::new(w, h), h));
        }
        assert!(top.y + top.h <= left.y && left.x + left.w <= center.x && center.x + center.w <= right.x);
        for r in [top, left, center, right, CustomPengvinMenu::stock_pill_rect(1280.)] {
            assert!(r.x >= 0. && r.y >= 0. && r.x + r.w <= 1280. && r.y + r.h <= 720.);
        }
    }
    #[test]
    fn action_verbs_and_host_value_fallbacks_are_semantic() {
        let mut mark = test_action(0x1001);
        mark.title = "Mark This Moment".into();
        assert_eq!(action_verb(&mark, true), "Mark");
        mark.title = "Record Controls".into();
        assert_eq!(action_verb(&mark, true), "Record");
        mark.title = "Run benchmark".into();
        assert_eq!(action_verb(&mark, true), "Run");
        mark.title = "Calibration".into();
        assert_eq!(action_verb(&mark, false), "Open");

        let mut sp = test_action(0);
        sp.kind = SettingValueKind::Int { val: 0, min: 0, max: 3, step: 1 };
        sp.title = "Speakers".into();
        assert_eq!(pengvin_value_fallback(&sp), Some("Auto"));
        sp.kind = SettingValueKind::Int { val: 2, min: 0, max: 3, step: 1 };
        assert_eq!(pengvin_value_fallback(&sp), Some("5.1"));
        sp.title = "Skip videos".into();
        sp.kind = SettingValueKind::Int { val: 1, min: 0, max: 3, step: 1 };
        assert_eq!(pengvin_value_fallback(&sp), Some("Intro"));
        sp.title = "Mute".into();
        sp.kind = SettingValueKind::Int { val: 1, min: 0, max: 1, step: 1 };
        assert_eq!(pengvin_value_fallback(&sp), Some("On"));
    }

    #[test]
    fn mods_back_requires_a_live_enabled_action_and_released_enter() {
        use crate::custom_settings::{MutationQueue, SettingsSectionInfo};
        let mut snap = SettingsSnapshot {
            is_pengvin: true,
            sections: vec![SettingsSectionInfo { title: "Mods".into(), items: vec![test_action(0x505F_0001)] }],
            ..Default::default()
        };
        let expected = SettingsMutation::TriggerPengvinAction { action_hash: 0x505F_0001 };
        assert_eq!(mods_back(&snap), Some(expected));
        let mut queue = MutationQueue::default();
        queue.push(&snap, expected);
        assert!(queue.pop(true).is_none());
        assert_eq!(queue.pop(false).unwrap().mutation, expected);
        assert!(queue.empty());
        snap.is_pengvin = false;
        assert_eq!(mods_back(&snap), None);
        snap.is_pengvin = true;
        snap.sections[0].items[0].disabled = true;
        assert_eq!(mods_back(&snap), None);
        snap.sections[0].items.clear();
        assert_eq!(mods_back(&snap), None);
    }

    #[test]
    fn shared_footer_only_dispatches_the_mods_subpage_back_action() {
        use crate::custom_settings::SettingsSectionInfo;
        let mut menu = CustomPengvinMenu::default();
        menu.snapshot.is_pengvin = true;
        menu.snapshot.sections.push(SettingsSectionInfo { title: "Mods".into(), items: vec![test_action(MODS_BACK)] });
        let temp = crate::test_support::TempDir::uncreated("viui_mods_footer");
        let mut packs = crate::theme::PackManager::new(temp.path().to_path_buf());
        let theme = packs.active_pack().theme.resolve();
        let ov = crate::svg_atlas::tests::test_overlay();
        let grid = crate::ui_kit::EditorialGrid::new(ov.width, ov.height);
        let hint = grid.dismissal(ov.height);
        let pointer =
            crate::input::PointerFrame { x: hint.x + 5., y: hint.y + 5., left_pressed: true, ..Default::default() };
        let mut draw = |menu: &mut CustomPengvinMenu| {
            menu.render_and_interact(
                Default::default(),
                &ov,
                &mut Default::default(),
                pointer,
                &mut packs,
                &theme,
                true,
            )
            .mutation
        };
        assert_eq!(draw(&mut menu), Some(SettingsMutation::TriggerPengvinAction { action_hash: MODS_BACK }));
        menu.snapshot.sections[0].items[0].action_hash = 42;
        assert!(draw(&mut menu).is_none());
    }

    #[test]
    fn actions_route_by_hash() {
        let mut item = test_action(77);
        assert_eq!(action_mutation_for_item(&item), Some(SettingsMutation::TriggerPengvinAction { action_hash: 77 }));
        item.action_hash = 0;
        assert_eq!(action_mutation_for_item(&item), Some(SettingsMutation::TriggerAction { ptr: item.ptr }));
        item.disabled = true;
        assert_eq!(action_mutation_for_item(&item), None);
    }
}

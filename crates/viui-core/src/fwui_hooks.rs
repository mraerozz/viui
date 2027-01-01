//! ABI v1.6 detour chains on:
//! - `Scaleform::MovieImpl::SetViewport` (live HUD/Minimap move, resize, hide)
//! - `fwuiObjectBase::UpdateColor` (global native menu & HUD color theming + stock Pause hiding)
//! - `fwuiPage::OnAttachToTree` / `OnDetachFromTree` (tracks Pause/Subpages & hides stock Pause UI)
//! - Localized text lookup observer (`0x4FFE10`, read-only label cache for real Radio/Weapon names)

#![allow(unsafe_code)]

#[path = "fwui_transitions.rs"]
pub(crate) mod transitions;
#[path = "fwui_trace.rs"]
pub(crate) mod trace;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::host::title::{HOOK_OK, Memory, NativeBackend, Regs};
use crate::host::{Host, LogLevel};

use crate::layout::{HudElementLayout, HudLayout, SfViewport, transform_sf_viewport};
use crate::theme::ResolvedTheme;
use crate::render::Rect;
use crate::vehicle_menu::{self, QuickSelectOwner, VehicleMenuSnapshot};

pub(crate) const SUPPORTED_TITLE_TIMESTAMP: u32 = 1_794_606_036;
static WARNED_UNSUPPORTED_BUILD: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_supported_title_timestamp(ts: u32) -> bool {
    ts == SUPPORTED_TITLE_TIMESTAMP
}

pub(crate) fn is_supported_title_build(host: &Host) -> bool {
    is_supported_title_timestamp(host.title_timestamp())
}

fn check_title_build(host: &Host) -> bool {
    if is_supported_title_build(host) {
        return true;
    }
    if !WARNED_UNSUPPORTED_BUILD.swap(true, Ordering::Relaxed) {
        host.log(LogLevel::Warn, &format!(
            "viui: unsupported title build (timestamp {}). Hooks disabled. Expected 1.0.2.1 ({SUPPORTED_TITLE_TIMESTAMP}).",
            host.title_timestamp(),
        ));
    }
    false
}

// Only scalar, pointer and unit returns cross this boundary. Their defaults
// are zero, null and () respectively.
fn guard_detour<T: Default>(callback: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback)) {
        Ok(value) => value,
        Err(payload) => {
            // A custom panic payload can itself panic on drop.
            std::mem::forget(payload);
            T::default()
        }
    }
}

// ABI verified 0x1413cbca0: push rsi; push rdi; sub rsp, 0x68; vmovaps [rsp+0x50], xmm9
const SET_VIEWPORT_PROLOGUE: &[u8] = &[
    0x56, 0x57, 0x48, 0x83, 0xec, 0x68, 0xc5, 0x78, 0x29, 0x4c, 0x24, 0x50,
];
// ABI verified 0x140593c00: push r15..rbx; sub rsp, 0xd8
const SYNC_TRANSFORM_PROLOGUE: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0xd8, 0x00, 0x00, 0x00,
];
// ABI verified 0x14530d5e0: push rsi; push rdi; push rbx; sub rsp, 0x20; mov eax, [rcx+0x12e4]
const SCENE_TREE_UPDATE_PROLOGUE: &[u8] = &[
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x8b, 0x81, 0xe4, 0x12, 0x00, 0x00,
];
// ABI verified 0x141833c20: push r14..rbx; sub rsp, 0x58; mov rsi, rcx
const MINIMAP_UPDATE_VP_PROLOGUE: &[u8] = &[
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x58, 0x48, 0x89, 0xce,
];
// ABI verified 0x140591a10: push rsi; push rdi; sub rsp, 0x28; lea rdi, [rsp+0x24]; mov rsi, rdx
const UPDATE_COLOR_PROLOGUE: &[u8] = &[
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8d, 0x7c, 0x24, 0x24, 0x48, 0x89, 0xd6,
];
// ABI verified 0x145949b30: push rsi; push rdi; sub rsp, 0x28; mov rsi, rcx
const PAGE_ON_ATTACH_PROLOGUE: &[u8] = &[
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xce,
];
// ABI verified 0x1422bc450: push rsi; push rdi; sub rsp, 0x28; mov rsi, rcx
const PAGE_ON_DETACH_PROLOGUE: &[u8] = &[
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xce,
];
// ABI verified 0x1404ffe10: push rsi; sub rsp, 0x20; mov eax, ecx; not eax; test eax, 0x3fffff
const TEXT_LOOKUP_PROLOGUE: &[u8] = &[
    0x56, 0x48, 0x83, 0xec, 0x20, 0x89, 0xc8, 0xf7, 0xd0, 0xa9, 0xff, 0xff, 0x3f, 0x00,
];
// ABI verified 0x14239d1b0: push r15..rbx; sub rsp, 0x108
const SELECT_TAB_PROLOGUE: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec,
    0x08, 0x01, 0x00, 0x00,
];
// ABI verified 0x142434720: push r15..rbx; sub rsp, 0x440
const SPECIAL_FX_ACTIVATE_PROLOGUE: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x40, 0x04,
    0x00, 0x00,
];
// ABI verified 0x140b2cb00: push r15..rbx; sub rsp, 0x78
const ANIMPOSTFX_PLAY_PROLOGUE: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec,
    0x78,
];

// Verified build 1.0.2.1 RVAs.
const FN_SET_VIEWPORT_RVA: usize = 0x13C_BCA0;
const FN_SYNC_TRANSFORM_RVA: usize = 0x059_3C00;
const FN_SYNC_VT_MINIMAP_RVA: usize = 0x59_1980;
const FN_SYNC_VT_QUAD_RVA: usize = 0x59_1B60;
const FN_SCENE_TREE_UPDATE_RVA: usize = 0x530_D5E0; // UI-thread fwuiScene tree update loop
const VT_FWUI_MINIMAP_RVA: usize = 0x619_EBA0; // live in-game fwuiMinimap (calls MinimapZoom 0x8b7e10; [+0x368] = 0x1833c20)
const FN_MINIMAP_UPDATE_VP_RVA: usize = 0x183_3C20; // fwuiMinimap::UpdateViewport -> CMapWindow::SetNormalizedViewport
const HUD_VITALS_NODE_ID: u64 = 0x1EDE_6271_99DE_B9C4; // top-left vitals quadrant
const HUD_VITALS_BARS_ID: u64 = 0xAA5E_D0F8_99DE_B9C4; // top-left vitals bars grid only (preserves Help Tips)
const HUD_TOP_RIGHT_NODE_ID: u64 = 0x9FB0_A383_99DE_B9C4; // top-right money/weapon quadrant
const HUD_WEAPON_AMMO_ID: u64 = 0xB18F_E0B8_99DE_B9C4; // top-right weapon & ammo readout only (preserves Wanted Stars)
const HUD_MONEY_GRID_ID: u64 = 0x4AF2_0EAA_99DE_B9C4; // top-right money grid only (preserves Wanted Info)
const HUD_WANTED_STARS_ID: u64 = 0x8F64_B156_99DE_B9C4; // top-right Police Wanted Stars strip
const HUD_WANTED_INFO_ID: u64 = 0x1A27_3D49_99DE_B9C4; // top-right Wanted Info container
const HUD_BOTTOM_RIGHT_QUAD_ID: u64 = 0x3E2D_9D4B_99DE_B9C4; // bottom-right calls/prompts quadrant
const HUD_MINIMAP_QUAD_ID: u64 = 0xA08A_1439_99DE_B9C4; // bottom-left minimap/SMS quadrant

// Verified build 1.0.2.1 inside-channel radio level setter (car seat & headphones).
const RADIO_LEVEL_SETTER_RVA: usize = 0x4E6_3040;
const RADIO_LEVEL_SETTER_HEAD: [u8; 9] = [0xC5, 0xF9, 0x7E, 0xC8, 0x25, 0xFF, 0xFF, 0xFF, 0x7F];
const RADIO_INSIDE_CALL_RVA: usize = 0x42_B9A1;
const RADIO_INSIDE_CALL_CODE: [u8; 16] = [
    0x48, 0x8B, 0x07, 0x48, 0x89, 0xF9, 0xC5, 0xF8, 0x28, 0xCE, 0xFF, 0x90, 0xB0, 0x00, 0x00, 0x00,
];
const RADIO_INSIDE_RETURN_RVA: usize = RADIO_INSIDE_CALL_RVA + RADIO_INSIDE_CALL_CODE.len();
const MOVIE_TABLE_RVA: usize = 0x74E_4070;
const MOVIE_REC: usize = 0x1350;
const MOVIE_SLOTS: usize = 14;
const WRAPPER_VT_RVA: usize = 0x656_8900;

// Verified 1.0.2.1 fwuiManager & scene node arrays (`0x22B2B80`, `0x526AD70`, `0x530D5E0`).
const FWUI_MANAGER_RVA: usize = 0x999_ABA0;
const FWUI_MGR_SCENE_COUNT_OFF: usize = 0x1C;
const FWUI_MGR_SCENES_ARR_OFF: usize = 0x20;
const FWUI_MGR_LOCK_OFF: usize = 0x1420;
const FWUI_SCENE_NODE_COUNT_OFF: usize = 0x12E4;
const FWUI_SCENE_NODES_ARR_OFF: usize = 0x12E8;
// ABI verified 0x1418748b0: global pointer to fwuiConverterDictionary (atBinaryMap<u32, fwuiValueConverter*>): +0x08 entries (stride 0x10: +0x00 u32 hash, +0x08 ptr), +0x10 u16 count.
const RVA_FWUI_CONVERTER_DICT_PTR: usize = 0x074F_A5C0;
// ABI verified 0x14100bab0: fwuiValueConverter::vtable[2] 4-arg Convert wrapper (this, src_acc, dst_acc, dst_ptr) -> u32 (0=fail, 1=unchanged, 2=changed); shared by all single-value converters.
const RVA_FWUI_CONVERTER_CONVERT_WRAPPER: usize = 0x0100_BAB0;
// ABI verified 0x1422e6120 / 0x1422e62d0: float range/percentage converter vtable (+0x28 f32 min_in, +0x2C f32 max_in, +0x30 u32 scale_100, +0x34 u32 precision, +0x38 u8 clamp_0_100).
const RVA_FWUI_FLOAT_PCT_CONVERTER_VT: usize = 0x061B_1BB0;
// ABI verified 0x14012ac20 & villain-wear anim_wheel.rs: UI_HUD_MGR singleton + HUD_QUICK_SELECT (0x2c790e9c).
const RVA_UI_HUD_MGR: usize = 0x0999_ABD8;
// ABI verified spotify-radio wheel.rs & metadata.rs: fwuiText / fwuiImage / fwuiList vtables in HUD_QUICK_SELECT.
const RVA_FWUI_TEXT_VT: usize = 0x061A_2C90;
const RVA_FWUI_IMAGE_VT: usize = 0x0619_DBA0;
const RVA_FWUI_LIST_VT: usize = 0x0631_B060;
// ABI verified 0x1422cb600: prompt icon widget in scene 0xE8EA_183F carries C-string key token at +0x160.
const RVA_FWUI_PROMPT_ICON_VT: usize = 0x0619_D8F0;
// ABI verified 0x142434720: (entry: usize) -> (); 17B clean prologue; *(u8*)(entry + 0x08) is channel priority (0x0A/0x0B = HUD_QUICK_SELECT slow-mo & blur).
const FN_SPECIAL_FX_ACTIVATE_RVA: usize = 0x0243_4720;
// ABI verified 0x140b2cb00: (stack_hash: u32, p2: u32, p3: u32, strength: f32, flag: u8) -> (); 16B clean prologue; plays HUD_QUICK_SELECT blur/chromatic-aberration postfx.
const FN_ANIMPOSTFX_PLAY_RVA: usize = 0x00B2_CB00;
// ABI verified 0x1422592ad / 0x1422591d3: exclusive secondary wheel radial blur + CA AnimPostFX stack hash.
const WHEEL_BLUR_POSTFX_HASH: u32 = 0xE10C_9173;
// ABI verified 0x140b2cb00 & live DP-2 telemetry: HUD_QUICK_SELECT script radial blur + CA AnimPostFX stack hash (p2=0x14).
const WHEEL_SCRIPT_POSTFX_HASH: u32 = 0x9BE6_63D3;
// ABI verified 0x143c23692: i32 active script timecycle modifier index (-1 = none).
const RVA_TIMECYCLE_SCRIPT_IDX: usize = 0x0AB4_BB04;
// ABI verified 0x1443452bc: i32 active transition timecycle modifier index (-1 = none).
const RVA_TIMECYCLE_TRANS_IDX: usize = 0x0AB4_BB0C;
// ABI verified 0x1443446b4: u64 active stack timecycle modifier slot bitmask.
const RVA_TIMECYCLE_STACK_MASK: usize = 0x0AB4_BB58;
// ABI verified 0x1422592d5 / 0x143e957c2: 7 f32 time-scale slots at 0x146dd88f0..0x146dd8908.
const RVA_TIMESCALE_SLOTS: usize = 0x06DD_88F0;
// ABI verified 0x143e957c2: Slot 1 f32 script time-scale written by MISC::SET_TIME_SCALE (0.10f during HUD_QUICK_SELECT).
const RVA_TIMESCALE_SCRIPT_SLOT: usize = 0x06DD_88F4;
// ABI verified 0x143e957b9 / 0x142226622: u8 script time-scale lock; when 1, MISC::SET_TIME_SCALE is ignored and Slot 1 resets to 1.0f.
const RVA_TIMESCALE_SCRIPT_LOCK: usize = 0x098F_8278;
// ABI verified 0x1422592d5: Slot 2 f32 UI wheel slow-mo slot.
const RVA_TIMESCALE_WHEEL_SLOT: usize = 0x06DD_88F8;
// ABI verified 0x1422593e4 / 0x1422594a4: effective f32 time-scale = min/max(slots[0..7]) depending on [0x14ab778b0].
const RVA_TIMESCALE_EFFECTIVE: usize = 0x06DF_5B80;
const RVA_TIMESCALE_MAX_MODE: usize = 0x0AB7_78B0;
const HUD_QUICK_SELECT_HASH: u32 = 0x2C79_0E9C;
// ABI verified spotify-radio/src/wheel.rs:119,158: fwuiList radio station carousel inside shared HUD_QUICK_SELECT (0x2c790e9c) scene.
const RADIO_CAROUSEL_LIST_NAME: u32 = 0x01D5_B133;
// ABI verified 0x1453d54b0 & pengvin_menu/menu.rs:62: CAlertScreenManager* singleton.
const GLOBAL_ALERT_MGR_RVA: usize = 0x09E2_4DF8;
// ABI verified 0x1458a6500 & 0x142329470: UIEventBus* singleton.
const GLOBAL_UI_EVENT_BUS_RVA: usize = 0x07F0_0518;
// ABI verified 0x1458061a0 & 0x1423573c0: AlertActionEvent vtable (size 0x18; +0x08 handle, +0x10 action_hash; slot +0x28 Clone).
const VT_ALERT_ACTION_EVENT_RVA: usize = 0x061B_24B0;
// ABI verified 0x1423c1ae0: (wrapper: *mut [u8; 0x30], channel: u32, flags: u32, opt_sender: usize, payload: *const AlertActionEvent) -> wrapper.
const FN_UI_EVENT_WRAPPER_CTOR_RVA: usize = 0x023C_1AE0;
// ABI verified 0x1423c1be0: (wrapper: *mut [u8; 0x30]) -> void; frees cloned payload unless moved out by EventBus::Publish.
const FN_UI_EVENT_WRAPPER_DTOR_RVA: usize = 0x023C_1BE0;
// ABI verified 0x14224cd60: (bus: usize, wrapper: *mut [u8; 0x30]) -> void; dispatches synchronously on UI thread or enqueues thread-safely off-thread.
const FN_UI_EVENT_BUS_PUBLISH_RVA: usize = 0x0224_CD60;
// ABI verified 0x14584297f & 0x1427d1b70: AlertActionEvent subscriber channel ID on UIEventBus.
const ALERT_EVENT_BUS_CHANNEL: u64 = 9;
// ABI verified 0x142357f37 & 0x1459f5d94: stock alert fwui application ID.
const ALERT_APP_HASH: u32 = 0xFC1F_DFB2;
// ABI verified 0x145841ca9, 0x140cab32d, 0x1423bfc5f: notification manager,
// controller at +0x2c8, pushed application entry at controller+4 (-1 after pop).
const NOTIFICATION_MANAGER_RVA: usize = 0x078A_EF28;
const PHOTO_EXIT_APP_HASH: u32 = 0xDE80_E4DA;
// ABI verified 0x1423bfce5 / 0x1423bf7f5 and the dirty-scene capture (node +0x80).
const PHOTO_EXIT_PAGE: u64 = 0x1EED_7E1C_DE80_E4DA;
const PHOTO_EXIT_TITLE: u64 = 0xE3DA_1144_DE80_E4DA;
const PHOTO_EXIT_BODY: u64 = 0x6191_A3F9_DE80_E4DA;
const PHOTO_EXIT_YES: u64 = 0xDC99_EADA_E8EA_183F;
const PHOTO_EXIT_NO: u64 = 0x2D37_6DE9_E8EA_183F;

fn notification_id(first: u32, shown: u32, entry: u32) -> Option<u32> {
    (entry != u32::MAX && shown != 0 && shown >= first).then_some(shown)
}

fn photo_exit_handle(base: usize) -> Option<u32> {
    if base == 0 {
        return None;
    }
    let mgr = read_usize(base + NOTIFICATION_MANAGER_RVA).filter(|&p| p >= 0x10000)?;
    // ABI verified 0x1444f2520 / 0x141ca1d19: kind 7, unique sequence at notification+30.
    // 0x141390620: +250/+288 indexed by kind. Removal advances the lower bound (0x14225c273).
    notification_id(
        read_u32(mgr + 0x250 + 7 * 4)?,
        read_u32(mgr + 0x288 + 7 * 4)?,
        read_u32(mgr + 0x2cc)?,
    )
}

fn prompt_token_action(token: &str) -> Option<u32> {
    let hex = token.strip_prefix("INPUTHC_0x").or_else(|| token.strip_prefix("INPUTHC_0X"))?;
    let hex = hex.trim();
    if hex.len() > 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().filter(|&h| h != 0)
}

#[derive(Default)]
struct PhotoExitDialog {
    snapshot: AlertModalSnapshot,
    parents: [usize; 2],
    icons: Vec<(usize, u32)>,
}

impl PhotoExitDialog {
    fn text(&mut self, id: u64, parent: usize, text: String) {
        match id {
            PHOTO_EXIT_TITLE => self.snapshot.title = text,
            PHOTO_EXIT_BODY => self.snapshot.body = text,
            PHOTO_EXIT_YES => {
                self.snapshot.confirm_label = text;
                self.parents[0] = parent;
            }
            PHOTO_EXIT_NO => {
                self.snapshot.cancel_label = text;
                self.parents[1] = parent;
            }
            _ => {}
        }
    }

    fn into_snapshot(mut self, id: u32) -> AlertModalSnapshot {
        self.snapshot.active = true;
        // Keep the existing script handle for all confirmations using this kind-7 page.
        self.snapshot.handle = AlertHandle::PhotoExit(id);
        self.snapshot.has_cancel = true;
        self.snapshot.prompt_actions = self.actions();
        self.snapshot
    }

    fn actions(&self) -> Option<[u32; 2]> {
        let [yes, no] = self.parents;
        if yes < 0x10000 || no < 0x10000 || yes == no {
            return None;
        }
        let unique = |parent| {
            let mut matches = self.icons.iter().filter(|(p, _)| *p == parent);
            let (_, hash) = *matches.next()?;
            matches.all(|&(_, h)| h == hash).then_some(hash)
        };
        let (yes, no) = (unique(yes)?, unique(no)?);
        (yes != no).then_some([yes, no])
    }
}

// Read the two scenes in a single critical section. Neither scene index nor prompt order
// is stable. The prompt bar reuses the same label nodes for Save/Back outside the dialog.
fn photo_exit_dialog(mem: Memory, base: usize) -> Option<AlertModalSnapshot> {
    let id = photo_exit_handle(base)?;
    let mut dialog = PhotoExitDialog::default();
    with_fwui_manager(mem, base, |mgr| {
        // ABI verified 0x14526ad70 / 0x14530d5e0: scene and node pointer arrays.
        let scenes = read_usize(mgr + FWUI_MGR_SCENES_ARR_OFF).filter(|&p| p >= 0x10000)?;
        let mut found_page = false;
        for i in 0..read_u32(mgr + FWUI_MGR_SCENE_COUNT_OFF)?.min(64) as usize {
            let Some(scene) = read_usize(scenes + i * 8).filter(|&p| p >= 0x10000) else {
                continue;
            };
            let Some(nodes) = read_usize(scene + FWUI_SCENE_NODES_ARR_OFF).filter(|&p| p >= 0x10000) else {
                continue;
            };
            let count = read_u32(scene + FWUI_SCENE_NODE_COUNT_OFF)?.min(4096);
            if count == 0 {
                continue;
            }
            let Some(root) = read_usize(nodes).filter(|&p| p >= 0x10000) else {
                continue;
            };
            let app = read_u32(root + 0x80);
            if !matches!(app, Some(PHOTO_EXIT_APP_HASH | PROMPTS_BAR_APP_HASH)) {
                continue;
            }
            for j in 0..count as usize {
                let Some(node) = read_usize(nodes + j * 8).filter(|&p| p >= 0x10000) else {
                    continue;
                };
                let Some(node_id) = read_u64(node + 0x80) else { continue };
                if node_id == PHOTO_EXIT_PAGE {
                    found_page = true;
                }
                let vt = read_usize(node).and_then(rva_if_image);
                let label = vt == Some(VT_FWUI_TEXT_RVA)
                    && matches!(node_id, PHOTO_EXIT_TITLE | PHOTO_EXIT_BODY | PHOTO_EXIT_YES | PHOTO_EXIT_NO);
                let icon = app == Some(PROMPTS_BAR_APP_HASH) && vt == Some(RVA_FWUI_PROMPT_ICON_VT);
                if !(label || icon) || !visible_in_scene(mem, node, scene, root) {
                    continue;
                }
                let parent = read_usize(node + 0x70).unwrap_or(0);
                if label {
                    dialog.text(node_id, parent, read_photo_node_text(mem, node));
                } else if let Some(token) = read_usize(node + 0x160).filter(|&p| p >= 0x10000)
                    && let Some(action) = read_alert_string(mem, token, 96)
                        .and_then(|s| prompt_token_action(s.trim()))
                {
                    dialog.icons.push((parent, action));
                }
            }
        }
        found_page.then_some(())
    })?;
    if photo_exit_handle(base) != Some(id) {
        return None;
    }
    Some(dialog.into_snapshot(id))
}

fn visible_in_scene(mem: Memory, mut w: usize, scene: usize, root: usize) -> bool {
    for _ in 0..64 {
        if unsafe { mem.read_val::<u8>(w + 0x155) } != Some(1) {
            return false;
        }
        if w == scene + 0x18 || w == root {
            return true;
        }
        let Some(parent) = (unsafe { mem.read_val::<usize>(w + 0x70) })
            .filter(|&p| p >= 0x10000)
        else {
            return false;
        };
        w = parent;
    }
    false
}

const ALERT_ACT_PRIMARY: u32 = 0xBECD_815A;
const ALERT_ACT_SECONDARY: u32 = 0x946F_81F8;
const ALERT_ENTRY_SIZE: usize = 0x58;
const ALERT_ENTRY_CAP: usize = 16;

// Both managers own their entire numeric handle space. Keep the tag through dispatch
// and timeout handling while preserving the numeric handle in diagnostic JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "source", content = "handle", rename_all = "snake_case")]
pub enum AlertHandle {
    Manager(u64),
    PhotoExit(u32),
}

impl Default for AlertHandle {
    fn default() -> Self {
        Self::Manager(0)
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct AlertModalSnapshot {
    pub active: bool,
    #[serde(flatten)]
    pub handle: AlertHandle,
    pub title: String,
    pub body: String,
    pub confirm_label: String,
    pub cancel_label: String,
    pub has_cancel: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_actions: Option<[u32; 2]>,
    pub button_hashes: [u32; 5],
    pub hold_mask: u8,
    pub auto_dismiss: bool,
}

impl AlertModalSnapshot {
    pub fn is_photo_exit(&self) -> bool {
        matches!(self.handle, AlertHandle::PhotoExit(_))
    }

    pub fn can_render(&self) -> bool {
        // Kind 7 has its own physical Yes/No consumer. Manager bus events bypass hold timing.
        self.active && !self.is_photo_exit() && self.hold_mask == 0
            && self.button_hashes[0] != 0 && self.button_hashes[2..] == [0; 3]
    }

    pub fn can_respond(&self, confirm: bool) -> bool {
        self.can_render() && (confirm || (self.has_cancel && self.button_hashes[1] != 0))
    }

    pub fn same_buttons(&self, other: &Self) -> bool {
        self.handle == other.handle && self.button_hashes == other.button_hashes
            && self.hold_mask == other.hold_mask && self.prompt_actions == other.prompt_actions
    }

    fn matches_entry(&self, bytes: &[u8; ALERT_ENTRY_SIZE]) -> bool {
        self.handle == AlertHandle::Manager(u64::from_le_bytes(bytes[..8].try_into().unwrap()))
            && self.button_hashes == alert_button_hashes(bytes) && self.hold_mask == alert_hold_mask(bytes)
    }
}

// ABI verified 0x14235909a / 0x142357a50: +0x34 five u32 labels, +0x48 hold bits 0..4.
fn alert_hold_mask(bytes: &[u8; ALERT_ENTRY_SIZE]) -> u8 {
    bytes[0x48] & 0x1f
}

fn alert_button_hashes(bytes: &[u8; ALERT_ENTRY_SIZE]) -> [u32; 5] {
    std::array::from_fn(|i| {
        let start = 0x34 + 4 * i;
        u32::from_le_bytes(bytes[start..start + 4].try_into().unwrap())
    })
}

#[repr(C)]
struct AlertActionEvent {
    vtable: usize,
    handle: u64,
    action_hash: u32,
    _pad1: u32,
}

fn parse_alert_entry(
    bytes: &[u8],
    resolve_cstr: impl Fn(usize, usize) -> String,
    resolve_hash: impl Fn(u32) -> Option<String>,
) -> Option<AlertModalSnapshot> {
    let bytes: &[u8; ALERT_ENTRY_SIZE] = bytes.try_into().ok()?;
    let word = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    let wide = |offset| u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap());
    let lookup = |hash| {
        (hash != 0)
            .then(|| resolve_hash(hash))
            .flatten()
            .filter(|s| !s.is_empty())
    };
    let text = |ptr, limit, hash| {
        let address = wide(ptr) as usize;
        let direct = if address >= 0x10000 {
            resolve_cstr(address, limit)
        } else {
            String::new()
        };
        if direct.is_empty() {
            lookup(word(hash)).unwrap_or_default()
        } else {
            direct
        }
    };
    let button_hashes = alert_button_hashes(bytes);
    let [primary, secondary, ..] = button_hashes;
    Some(AlertModalSnapshot {
        active: true,
        handle: AlertHandle::Manager(wide(0)),
        title: text(0x08, 256, 0x2C),
        body: text(0x10, 1024, 0x30),
        confirm_label: lookup(primary).unwrap_or_else(|| "Confirm".into()),
        cancel_label: lookup(secondary).unwrap_or_else(|| "Cancel".into()),
        has_cancel: secondary != 0 || primary == 0,
        prompt_actions: None,
        button_hashes,
        hold_mask: alert_hold_mask(bytes),
        auto_dismiss: bytes[0x54] != 0,
    })
}

fn read_alert_string(mem: Memory, address: usize, limit: usize) -> Option<String> {
    let mut buffer = [0; 1024];
    let mut pos = 0;
    while pos < limit {
        let start = address.checked_add(pos)?;
        let end = limit.min(pos + 4096 - start % 4096);
        if !mem.read(start, &mut buffer[pos..end]) {
            return None;
        }
        if let Some(len) = buffer[pos..end].iter().position(|&b| b == 0) {
            return Some(decode_markup(&String::from_utf8_lossy(&buffer[..pos + len]), false));
        }
        pos = end;
    }
    None
}

fn alert_entries(mem: Memory, base: usize) -> Option<(usize, usize, usize)> {
    if base == 0 {
        return None;
    }
    // ABI verified 0x142358645: manager +0x14 count, +0x18 array pointer.
    let mgr = unsafe { mem.read_val::<usize>(base.checked_add(GLOBAL_ALERT_MGR_RVA)?) }?;
    if mgr < 0x10000 {
        return None;
    }
    let count = unsafe { mem.read_val::<u32>(mgr.checked_add(0x14)?) }? as usize;
    if count == 0 {
        return Some((mgr, 0, 0));
    }
    if count > ALERT_ENTRY_CAP {
        return None;
    }
    let entries = unsafe { mem.read_val::<usize>(mgr.checked_add(0x18)?) }?;
    if entries < 0x10000 {
        return None;
    }
    entries.checked_add(count * ALERT_ENTRY_SIZE)?;
    Some((mgr, entries, count))
}

// ABI verified 0x1459f5e84 & live DP-2 scene_2: bottom-right instructional prompts scene.
const PROMPTS_BAR_APP_HASH: u32 = 0xE8EA_183F;
const FWUI_SCENE_FLAGS_ARR_OFF: usize = 0x12F8;

// Verified 1.0.2.1 active control action table for native wheel & activity detection.
const ACTION_COUNT_RVA: usize = 0xAB7_7BD4;
const ACTION_ARRAY_RVA: usize = 0xAB7_7BD8;
const ACTION_STRIDE: usize = 0x160;
const ACTION_MAX: usize = 0x4000;
// ABI verified 0x146191e70 (ActionTable entry 0x30c) & live prompts_dump: wheel E Use/PutOn/Swap action.
const ACTION_WHEEL_USE: u32 = 0xCA85_6CEC;
const WHEEL_ACTIONS: [u32; 4] = [0xE71F_89B8, 0x93D6_723F, 0x77E5_6FB3, 0x7BF4_4E8B];
// ABI verified rico/keyboard_events.rs:1516: hotwire/minigame action hash.
const HOTWIRE_ACTION: u32 = 0xF742_C141;

// One wakeup for the UI thread. Scene acknowledgement drives completion.
const PROMPTS_RESTORE_DEFAULT_TICKS: u32 = 1;

// ABI verified 0x14233a74a: queue pointer loaded into rbx, passed in rcx at 0x14233a7bf.
const RVA_UI_EVENT_QUEUE: usize = 0x078a_ef38;
// ABI verified 0x141b96760: (queue, channel: u32, event: *const ScriptUiEvent).
const RVA_ENQUEUE_UI_EVENT: usize = 0x01b9_6760;
const QUICK_SELECT_CHANNEL: u32 = 0x2c79_0e9c;

// ABI verified 0x14233a7a2, 0x141b96e4c: copy 16 + 8 bytes by value.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
struct ScriptUiEvent {
    kind: u32,
    index: u32,
    message_id: u32,
    pad0: u32,
    extra: u32,
    pad1: u32,
}

impl ScriptUiEvent {
    const fn new(kind: u32, index: u32, message_id: u32) -> Self {
        Self { kind, index, message_id, pad0: 0, extra: 0, pad1: 0 }
    }

    const TOGGLE: Self = Self::new(0xb841_988c, 0, 0xb2af_b678);
    const HEALTH: Self = Self::new(0xb841_988c, 0, 0x1a7f_217d);
    // ABI verified 0x141b96760 live trace on 1.0.2.1 (channel=0x2c790e9c, action=0xca856cec 'E'):
    // kind=0xb841988c, index=0, message_id=0x6281a577, extra=0.
    const USE_ITEM: Self = Self::new(0xb841_988c, 0, 0x6281_a577);
    const PRIMARY: Self = Self::new(0xb841_988c, 2, 0x2732_313e);

    fn tab(index: u32) -> Self { Self::new(0x9847_50e7, index, 0x77d5_b725) }
    fn carousel(index: u32) -> Self { Self::new(0x9847_50e7, index, 0x25f3_c684) }
}

fn enqueue_ui_event(mem: Memory, channel: u32, event: ScriptUiEvent) -> bool {
    let base = GAME_BASE.load(Ordering::Acquire);
    if base == 0 { return false; }
    let Some(queue) = diagnostic_ptr(mem, base + RVA_UI_EVENT_QUEUE) else { return false };
    // ABI verified 0x141b96760: rcx queue, edx channel, r8 points to a copied 24-byte event.
    unsafe { mem.call_win64(base + RVA_ENQUEUE_UI_EVENT, &[queue as u64, channel.into(), &event as *const _ as u64]) }.is_ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeArtwork {
    WheelIcon,
    CarouselIcon,
    StationLogo,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeArtworkAnchor {
    pub kind: NativeArtwork,
    pub generation: u64,
    pub node_ptr: usize,
    pub expected_texture: Option<u64>,
    pub keep_native_transform: bool,
    /// Normalized screen coordinates. Carousel destinations record the native layout only.
    pub dest: Rect,
    pub alpha: f32,
}

#[derive(Default, PartialEq)]
struct ArtworkFrame {
    generation: u64,
    owner: QuickSelectOwner,
    anchors: Vec<NativeArtworkAnchor>,
    ancestors: HashSet<usize>,
}

fn artwork_frame() -> std::sync::MutexGuard<'static, ArtworkFrame> {
    ARTWORK.lock().unwrap_or_else(|e| e.into_inner())
}

impl ArtworkFrame {
    fn replace(&mut self, next: Self) {
        if *self != next {
            *self = next;
            PENDING_QUICK_SELECT_DIRTY.store(true, Ordering::Release);
        }
    }

    fn color_override(&mut self, node: usize) -> Option<(Option<NativeArtworkAnchor>, bool)> {
        if self.owner == QuickSelectOwner::Native {
            return None;
        }
        let anchor = self.anchor(node);
        // Drop only the mismatched anchor so a single recycled texture never leaks the vanilla wheel.
        if anchor.and_then(|a| a.expected_texture).is_some_and(|key| read_u64(node + 0x178) != Some(key)) {
            return Some((None, false));
        }
        Some((anchor, self.ancestors.contains(&node)))
    }

    fn anchor(&self, node: usize) -> Option<NativeArtworkAnchor> {
        self.anchors.iter().find(|a| a.node_ptr == node).copied()
    }
}

const fn joaat_lower(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut hash: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let mut b = bytes[i];
        if b >= b'A' && b <= b'Z' {
            b += 32;
        }
        hash = hash.wrapping_add(b as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash
}

const FN_UPDATE_COLOR_RVA: usize = 0x59_1A10;
const FN_APPLY_COLOR_DISP_RVA: usize = 0x59_1A40;
const FN_COMPUTE_COLOR_RVA: usize = 0x59_1A70;
const FN_GET_LAYOUT_SIZE_RVA: usize = 0x59_3E30;

const FN_PAGE_ON_ATTACH_RVA: usize = 0x594_9B30;
const FN_PAGE_ON_DETACH_RVA: usize = 0x22B_C450;
const FN_TEXT_LOOKUP_RVA: usize = 0x4F_FE10;
const FN_CTEXT_GET_RVA: usize = 0x375_D280;
const CTEXT_LOCK_RVA: usize = 0xAB4_44B8;
const FN_LOCK_ACQUIRE_RVA: usize = 0x0000_4B40;
const FN_LOCK_RELEASE_RVA: usize = 0x4D9_DAB0;

const FN_SELECT_TAB_RVA: usize = 0x239_D1B0;
const FN_SET_OBSERVABLE_INT_RVA: usize = 0x22C_D730;
const FN_REFRESH_SETTINGS_INFO_RVA: usize = 0x239_B480;
const SETTINGS_VM_TABS_OFF: usize = 0xED8;
const SETTINGS_VM_TAB_IDX_OFF: usize = 0x1B6C;

// Direct TriggerFlowAction & Pause row accept behavior RVAs (verified 1.0.2.1).
const FN_TRIGGER_FLOW_ACTION_RVA: usize = 0x230_BB90;
const VT_COMP_BEHAVIOR_RVA: usize = 0x61B_ED90;
const ACCEPT_COMP_HASH: u32 = 0xC427_433C;
const PAUSE_CLOSE_EVENT: u32 = 0xDE14_2807;
const TRIGGER_FLOW_FLAGS: u32 = 0x40;

// FocusController & Pause grid RVAs (verified in PengVIn menu.rs & menu-mouse).
const VT_FWUI_GRID_RVA: usize = 0x631_AD00;
const VT_FWUI_LIST_ITEM_RVA: usize = 0x631_0470;
// ABI verified 0x142a43c50: derived list container shares +16c count and +170 children.
const VT_FWUI_CONTAINER_RVA: usize = 0x631_00a0;
// ABI verified 0x142a2d520: Pause grid node +80 under the mission header.
const MISSION_GRID_ID: u64 = 0x53c5_e3fc_770f_1a11;
// ABI verified 0x142a2d520: grid parent +70, container ID +80.
const MISSION_HEADER_PARENT_ID: u64 = 0x518e_a935_770f_1a11;
// ABI verified 0x140b853c0: chapter text node ID +80, localized key +198.
const MISSION_CHAPTER_TEXT_ID: u64 = 0x9ecb_c1d1_770f_1a11;
// ABI verified 0x140b853c0: title text node ID +80, localized key +198.
const MISSION_TITLE_TEXT_ID: u64 = 0xa76e_4d3b_770f_1a11;
// ABI verified 0x142a2d520: mission grid child ID +80.
const MISSION_QUIT_ITEM_ID: u64 = 0x2ca4_6cc2_770f_1a11;
// ABI verified 0x14232cc00, 0x14232c791, 0x1458ca660: (comp: *fwuiBehaviorAccept, flags: u32=0x08) -> u32.
const RVA_ACCEPT_TRY_INVOKE: usize = 0x232_cc00;
const PRIMARY_FC_TYPE_RVA: usize = 0x686_89B8;
const SECONDARY_FC_TYPE_RVA: usize = 0x697_5EB8;
const FN_FIND_COMPONENT_RVA: usize = 0xC8_0C30;
// ABI verified 0x14232ffc0: FocusController::Navigate(RCX=fc*, EDX=i32 dx, R8D=i32 dy) -> EAX=u32 (0=unhandled, 1=same target, 2=handled); includes child-controller delegation and [fc+0x1a8] dispatch.
const FN_NAVIGATE_FOCUS_PRIMARY_RVA: usize = 0x0232_FFC0;
// ABI verified 0x142a29b60: Secondary FocusController::Navigate(RCX=fc*, EDX=i32 dx, R8D=i32 dy) -> EAX=u32; includes child-controller delegation and [fc+0x198] dispatch.
const FN_NAVIGATE_FOCUS_SECONDARY_RVA: usize = 0x02A2_9B60;
// ABI verified 0x142a801e0: (RCX=owner widget*) -> EAX=i32 logical publication index via 0x142a33830/0x142a3c540 (remaps wrapped carousel children through viewport +0x4d0).
const FN_PUBLICATION_INDEX_RVA: usize = 0x02A8_01E0;
const FN_BAG_TO_OWNER_RVA: usize = 0x160_1B90;
const FN_GET_FOCUSED_NODE_RVA: usize = 0x1A3_F1E0;
const FN_RESOLVE_NODE_INDICES_RVA: usize = 0x2A2_94D0;
const FN_SET_FOCUS_PRIMARY_RVA: usize = 0x232_F300;
const FN_SET_FOCUS_SECONDARY_RVA: usize = 0x2A2_8820;

const VT_BG_RECT_RVA: usize = 0x61A_0F90;
const VT_FWUI_IMAGE_RVA: usize = 0x619_DBA0;
const VT_FWUI_TEXT_RVA: usize = 0x61A_2C90;

const PAUSE_PAGE_ID: u64 = 0xF513_BA6D_770F_1A11;
// ABI verified 0x142351a70: saveload_scene hash.
const SAVELOAD_APP_HASH: u32 = 0xEE12_B335;
// ABI verified 0x142351d43: uiSaveGameController primary vtable, size 0x328.
const VT_SAVELOAD_CTRL_RVA: usize = 0x61B_C9D0;
// ABI verified 0x142397e86: save-slot row primary vtable, size 0x70.
const VT_SAVELOAD_ROW_RVA: usize = 0x61C_3AE0;
// ABI verified 0x145b67770: (ctrl) -> u8 in al, registers ctrl+0x80.
const FN_SAVELOAD_REGISTER_RVA: usize = 0x5B6_7770;
// ABI verified 0x142351940: vtable+0x00 (ctrl, delete_flags: u32) -> ctrl.
const FN_SAVELOAD_DTOR_RVA: usize = 0x235_1940;
// ABI verified 0x142397c20: (vm: usize, display_index: u32) -> void.
const FN_SAVELOAD_SELECT_RVA: usize = 0x239_7C20;
// ABI verified 0x142397840: (vm: usize, mode: u32) -> void, writes vm+0x208 and notifies bindings.
const FN_SAVELOAD_SET_MODE_RVA: usize = 0x239_7840;
// ABI verified 0x1428bc170: (is_load: u32) -> bool in al, advances parked runner.
const FN_SAVELOAD_ADVANCE_AFTER_OP_RVA: usize = 0x28B_C170;
// ABI verified 0x1428bc1f0: (is_load: u32) -> bool in al, tests states 0x0d / 0x03.
const FN_SAVELOAD_IS_ENUM_PREP_READY_RVA: usize = 0x28B_C1F0;
// ABI verified 0x1428bc250: (is_load: u32) -> bool in al, resets buffer and starts enumeration.
const FN_SAVELOAD_START_ENUM_RVA: usize = 0x28B_C250;
// ABI verified 0x1428bc3d0: (is_load: u32) -> u32 slot count.
const FN_SAVELOAD_GET_ENUM_COUNT_RVA: usize = 0x28B_C3D0;
// ABI verified 0x1428bc3f0: (is_load: u32, idx: u32, out_slot: *mut i32) -> bool in al.
const FN_SAVELOAD_GET_ENUM_SLOT_RVA: usize = 0x28B_C3F0;
// ABI verified 0x1423c2310: (ev: *mut [u8; 0x20]) -> ev, ClearAllSlots.
const FN_SAVELOAD_EV_CLEAR_CTOR_RVA: usize = 0x23C_2310;
// ABI verified 0x1423c24b0: (ev: *mut [u8; 0x20], mode: u32) -> ev, SetMode.
const FN_SAVELOAD_EV_SET_MODE_CTOR_RVA: usize = 0x23C_24B0;
// ABI verified 0x1423c2390: (ev: *mut [u8; 0x20], physical_slot: u32) -> ev, UpdateSlot.
const FN_SAVELOAD_EV_UPDATE_SLOT_CTOR_RVA: usize = 0x23C_2390;
// ABI verified 0x1423c2540: (ev: *mut [u8; 0x20]) -> ev, AddEmptySlots.
const FN_SAVELOAD_EV_ADD_EMPTY_CTOR_RVA: usize = 0x23C_2540;
// ABI verified 0x1428bc2f0: (is_load: u32) -> bool in al (save: [0x1478cb770]==1 && [0x1478cb7f4]==0xf; load: [0x1478cb6e0]==1 && [0x1478cb764]==5).
const FN_SAVELOAD_IS_READY_RVA: usize = 0x28B_C2F0;
// ABI verified 0x1428bc000: (physical_slot: u32) -> void (sets SaveRunner 0x1478cb768 state 0x10 and calls 0x1428b82d0).
const FN_SAVELOAD_EXEC_SAVE_RVA: usize = 0x28B_C000;
// ABI verified 0x1428bbef0: (is_load_runner: u32, physical_slot: u32) -> bool in al (SaveRunner state 0x11 / LoadRunner state 7).
const FN_SAVELOAD_EXEC_DELETE_RVA: usize = 0x28B_BEF0;
// ABI verified 0x1428bbf90: (physical_slot: u32) -> void (LoadRunner 0x1478cb6d8 state 6).
const FN_SAVELOAD_EXEC_LOAD_RVA: usize = 0x28B_BF90;
// ABI verified 0x144ec8b50: () -> uiAppManager* (reads 0x14999abd8).
const FN_UIAPP_GET_MGR_RVA: usize = 0x4EC_8B50;
// ABI verified 0x142308a30: (mgr: usize, app_hash: u32, arg2: u32, arg3: u8) -> void (called at 0x1427de3a9).
const FN_UIAPP_CLOSE_APP_RVA: usize = 0x230_8A30;
// ABI verified 0x1414406b0: (flag: u8) -> void (writes 0x14712b61c, called with 0 at 0x1427de3b0).
const FN_SAVELOAD_PRE_LOAD_RVA: usize = 0x144_06B0;
// ABI verified 0x1427de39e: close app hash passed before direct load.
const PAUSE_UIAPP_CLOSE_HASH: u32 = 0xB166_58E1;
// ABI verified via live scene root IDs. The low word identifies the owning app.
const HELP_PAGE_ID: u64 = 0x5b0f_413e_ba9b_b6f6;
// ABI verified 0x142353ef3: writes the Help app hash (immediate at 0x142353ef5).
const HELP_APP_HASH: u32 = 0xba9b_b6f6;
// ABI verified 0x145bc94b9: complete Help VM primary vtable, size 0x690.
const VT_HELP_VM_RVA: usize = 0x61C_5130;
// ABI verified 0x1423b1010: rcx=HelpVM, edx=category, r8d=article_ordinal, r9b=propagate.
const FN_HELP_SELECT_RVA: usize = 0x23B_1010;
// ABI verified 0x142383270: rcx=node unlock provider (nullable), edx=UnlockId, al=unlocked.
const FN_HELP_UNLOCKED_RVA: usize = 0x238_3270;
// ABI verified 0x1423afd90: (vm, u8 propagate) -> void; reads current detail selection.
const FN_HELP_VM_SELECT_RVA: usize = 0x23A_FD90;
// ABI verified 0x1423afbd0: (vm) -> void; clears cached Help VM pointer before teardown.
const FN_HELP_VM_DTOR_RVA: usize = 0x23A_FBD0;
const PHOTO_PAGE_ID: u64 = 0x7f59_30b6_4400_59d3;
// ABI verified 0x1422c0650 & 0x1422c0880: fwuiMeter widget (size 0x220); f32 fields
// +0x1e0 minimum, +0x1e4 maximum, +0x1e8 startingValue, +0x1ec value, +0x1fc targetValue.
const VT_FWUI_METER_RVA: usize = 0x619_F340;
const PHOTO_GRID_OVERLAY_ID: u64 = 0x81FC_B328_4400_59D3;
const PHOTO_PANEL_ID: u64 = 0x4027_BEAA_4400_59D3;
const PHOTO_TAB_GRID_ID: u64 = 0x8AD2_36FD_4400_59D3;
const PHOTO_HEADING_ID: u64 = 0xC37B_4B66_4400_59D3;
const PHOTO_ROW_GRID_ID: u64 = 0x0936_5A9D_4400_59D3;
const PHOTO_DESC_ID: u64 = 0x2F90_DCBA_4400_59D3;
const PHOTO_TOAST_ID: u64 = 0x258F_BFB7_4400_59D3;
const PHOTO_APP_HASH: u32 = 0x4400_59d3;
const _: () = assert!(HELP_PAGE_ID as u32 == HELP_APP_HASH);
const _: () = assert!(PHOTO_PAGE_ID as u32 == PHOTO_APP_HASH);

// ABI verified 0x1428c0430: u32 engine clock source.
const RVA_ENGINE_CLOCK: usize = 0x0ABB_EF40;
// ABI verified 0x1428c0436: u32 last photo activity stamp (not a bool).
const RVA_PHOTO_MODE_ACTIVE_FRAME: usize = 0x0692_CF48;
// ABI verified 0x1428c041e: i32 HQ status fallback.
const RVA_PHOTO_TAKE_STATUS_FALLBACK: usize = 0x0692_CF40;
// ABI verified 0x144e6be00: nullable global pointer to filter state object.
const RVA_PHOTO_FILTER_OBJECT: usize = 0x098C_14C8;

// ABI verified via live Pause grid dumps: match both item ID and accept event.
const GAME_SPACER_ID: u64 = 0x1b31_c0ae_770f_1a11;
const GAME_SAVE_ID: u64 = 0xeb64_30a1_770f_1a11;
const GAME_SAVE_EVENT: u32 = 0xeabf_d0d7;
const GAME_LOAD_ID: u64 = 0x42cb_bd79_770f_1a11;
const GAME_LOAD_EVENT: u32 = 0xa26a_5341;
const GAME_NEW_ID: u64 = 0x2293_59cc_770f_1a11;
const GAME_NEW_EVENT: u32 = 0x3aa7_d7dc;

const SETTINGS_PAGE_ID: u64 = 0xEA87_6174_2E95_BA1E;
const LANDING_PAGE_ID: u64 = 0x44B1_9B07_9837_FB2E;
const PAUSE_GRID_ID: u64 = 0x10E9_604E_770F_1A11;
// Same secondary grid as the verified Pause row fixtures below.
const GAME_GRID_ID: u64 = 0xe665_ba5f_770f_1a11;
const SETTINGS_ITEM_ID: u64 = 0xB662_FC4E_770F_1A11;
const STORE_ITEM_ID: u64 = 0x5575_29EE_770F_1A11;
const PENGVIN_ITEM_ID: u64 = SETTINGS_ITEM_ID ^ (0x5045_4E47_u64 << 32);
const EXIT_ITEM_ID: u64 = SETTINGS_ITEM_ID ^ (0x4558_4954_u64 << 32);

const PAUSE_APP_HASH: u32 = 0x770F_1A11;
const SETTINGS_APP_HASH: u32 = 0x2E95_BA1E;
const SETTINGS_BG_GRADIENT_ID: u64 = 0x914C_47BC_2E95_BA1E;
const SETTINGS_BG_PALMS_ID: u64 = 0xD816_38A1_2E95_BA1E;

// Verified 1.0.2.1 active world/trunk UI prompt table & manager.
const PROMPT_TABLE_RVA: usize = 0x7BC_5DD8;
const PROMPT_TABLE_ENTRY_SIZE: usize = 0x58;
const TAB_KEY_CAP: u32 = 104;
const PROMPT_MANAGER_RVA: usize = 0x9E2_5800;
const PROMPT_ACTIVE_ARRAY_OFF: usize = 0x118;
const PROMPT_ACTIVE_COUNT_OFF: usize = 0x120;
const CPROMPT_ACTIONS_OFF: usize = 0x30;
const CPROMPT_ACTION_COUNT_OFF: usize = 0x40;
const CPROMPT_ATTRS_OFF: usize = 0xC0;
const CPROMPT_VISIBLE_OFF: usize = 0x124;
const CPROMPT_LABEL_HASH_OFF: usize = 0xB60;
const CPROMPT_STATE_FLAGS_OFF: usize = 0xC7C;

const FN_ACTION_LOOKUP_RVA: usize = 0xB1_B050;
const ACTION_LOOKUP_MGR_RVA: usize = 0xAB7_7B90;
const OPEN_WHEEL_ACTION: u32 = 0xAC4B_D4F1;
const SELECT_ITEM_WHEEL: u32 = 0x1F6D_95E5;

/// Snapshot of active prompt state for Tab/trunk passthrough & console diagnostics.
#[derive(Clone, Debug, Default)]
pub struct PromptDiagnostics {
    pub tab_prompt_active: bool,
    pub trunk_prompt_active: bool,
    pub wheel_prompt_active: bool,
    pub drawn_count: usize,
    pub drawn_entries: Vec<(u32, u32, bool)>,
    pub active_cprompt_count: usize,
    pub active_cprompt_labels: Vec<String>,
}

/// Native Pause sidebar items that our Full Custom ESC Menu can launch directly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuickSelectTab {
    #[default]
    Weapons,
    Items,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuickSelectSlot {
    pub node_ptr: usize,
    pub icon_node_ptr: usize,
    pub occupied: bool,
    pub has_badge: bool,
    pub equipped: bool,
    pub icon_texture: u64,
    pub can_accept: bool,
    pub subtitle: String,
    pub sublabel: String,
    pub count_text: String,
    pub cycle_index: u32,
    pub cycle_total: u32,
    pub item_name: String,
    pub icon_kind: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuickSelectMedicine {
    pub present: bool,
    pub qty_text: String,
    pub icon_node_ptr: usize,
}

/// Live 1:1 snapshot read directly from the engine's `HUD_QUICK_SELECT` (`0x2c790e9c`) widget tree.
#[derive(Clone, Debug, Default)]
pub struct QuickSelectSnapshot {
    pub open: bool,
    pub tab: QuickSelectTab,
    pub selected_slot: Option<usize>,
    pub scene: usize,
    pub slots: [QuickSelectSlot; 8],
    /// Current carried weapon, independent of the focus-bound center caption.
    pub in_hand: String,
    pub medicine: [QuickSelectMedicine; 2],
    pub center_title: String,
    pub center_subtitle: String,
    pub stats_lines: Vec<String>,
    pub prompts: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelActivateResult {
    Dispatched,
    FocusPending,
    Rejected,
}

// A slot number alone does not identify a cycled item or a recycled card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickSelectTarget {
    pub index: usize,
    scene: usize,
    tab: QuickSelectTab,
    node: usize,
    image: usize,
    texture: u64,
    cycle: (u32, u32),
}

impl QuickSelectSnapshot {
    pub fn target(&self, index: usize) -> Option<QuickSelectTarget> {
        let slot = self.slots.get(index)?;
        (self.open && slot.occupied && is_canonical_ptr(slot.node_ptr)).then_some(QuickSelectTarget {
            index,
            scene: self.scene,
            tab: self.tab,
            node: slot.node_ptr,
            image: slot.icon_node_ptr,
            texture: slot.icon_texture,
            cycle: (slot.cycle_index, slot.cycle_total),
        })
    }

    pub fn selection(&self) -> Option<QuickSelectTarget> {
        self.target(self.selected_slot?)
    }

    fn bind_selection(&mut self, evidence: u8) {
        // A shared ancestor or two competing highlights during a page switch
        // cannot own the center. Only a single occupied live card can bind the caption.
        let single = (evidence.count_ones() == 1).then(|| evidence.trailing_zeros() as usize);
        self.selected_slot = single.filter(|&i| {
            self.open && self.slots.get(i).is_some_and(|s| is_canonical_ptr(s.node_ptr))
        });
        if let Some(index) = self.selected_slot
            && self.target(index).is_some()
        {
            let slot = &mut self.slots[index];
            slot.item_name.clone_from(&self.center_title);
            if !slot.item_name.is_empty() {
                slot.subtitle.clone_from(&self.center_subtitle);
            }
        } else {
            self.center_title.clear();
            self.center_subtitle.clear();
        }
    }
}

/// One entry displayed in the bottom-right instructional prompts bar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptBarEntry {
    pub node_id: Option<u64>,
    pub action_hashes: Vec<u32>,
    pub label: String,
    pub keys: Vec<String>,
}

/// Live 1:1 snapshot read directly from the engine's bottom-right prompts scene (`0xE8EA_183F`)
/// and `PROMPT_TABLE` (`0x7BC_5DD8`).
#[derive(Clone, Debug, Default)]
pub struct PromptsBarSnapshot {
    pub entries: Vec<PromptBarEntry>,
}

#[derive(Default)]
struct PromptCaps {
    by_action: HashMap<u32, Vec<String>>,
    pictures: Vec<(u32, u32)>,
}

impl PromptCaps {
    fn insert(&mut self, action: u32, picture: u32) {
        if action != 0
            && let Some(cap) = decode_key_cap(picture)
        {
            let keys = self.by_action.entry(action).or_default();
            if !cap.is_empty() && !keys.iter().any(|key| key == cap) {
                keys.push(cap.to_owned());
                self.pictures.push((action, picture));
            }
        }
    }

    fn matching(&self, action: Option<u32>) -> &[String] {
        action
            .and_then(|a| self.by_action.get(&a))
            .map_or(&[], Vec::as_slice)
    }
}

struct PromptIcon {
    token: String,
    action: Option<u32>,
    wrapped: bool,
}

impl PromptIcon {
    fn parse(raw: &str) -> Self {
        // A whole tilde tag would disappear in strip_markup. Only accept that fallback
        // for an exact action token, never for arbitrary markup or an unbound icon.
        let wrapped = raw
            .trim()
            .strip_prefix('~')
            .and_then(|s| s.strip_suffix('~'))
            .filter(|s| prompt_token_action(s).is_some());
        let token = wrapped.map(str::to_owned).unwrap_or_else(|| strip_markup(raw));
        Self {
            action: prompt_token_action(&token),
            token,
            wrapped: wrapped.is_some(),
        }
    }

    fn diagnostic(&self, raw: &str, caps: &PromptCaps) -> serde_json::Value {
        serde_json::json!({
            "raw_token": raw,
            "normalized_token": self.token,
            "action_hash": self.action.map(|a| format!("{a:#010x}")),
            "pictures": caps.pictures.iter().filter_map(|&(a, pic)|
                (Some(a) == self.action).then_some(pic)).collect::<Vec<_>>(),
            "caps": caps.matching(self.action),
        })
    }
}

#[derive(Default)]
struct PromptRow {
    node_id: Option<u64>,
    x: f32,
    labels: Vec<String>,
    icons: Vec<PromptIcon>,
}

fn assemble_prompt_rows(mut rows: Vec<PromptRow>, caps: &PromptCaps) -> PromptsBarSnapshot {
    rows.retain(|row| row.labels.iter().any(|s| !s.trim().is_empty()));
    rows.sort_by(|a, b| a.x.total_cmp(&b.x));
    let single = rows.len() == 1;
    let mut snap = PromptsBarSnapshot::default();
    for row in rows {
        let label = row.labels.join(" ").trim().to_owned();
        let mut keys = Vec::new();
        let mut action_hashes = Vec::new();
        for icon in &row.icons {
            if let Some(action) = icon.action && !action_hashes.contains(&action) {
                action_hashes.push(action);
            }
            let matched = caps.matching(icon.action);
            if icon.wrapped && !(single && row.icons.len() == 1 && matched.len() == 1) {
                continue;
            }
            if icon.action.is_some() {
                for key in matched {
                    if !keys.contains(key) {
                        keys.push(key.clone());
                    }
                }
            } else if !icon.token.is_empty()
                && !icon.token.starts_with("INPUTHC_")
                && icon.token.len() <= 24
                && !keys.contains(&icon.token)
            {
                keys.push(icon.token.clone());
            }
        }
        if !snap
            .entries
            .last()
            .is_some_and(|e| e.label.eq_ignore_ascii_case(&label) && e.keys == keys
                && e.action_hashes == action_hashes && e.node_id == row.node_id)
        {
            snap.entries.push(PromptBarEntry { label, keys, node_id: row.node_id, action_hashes });
        }
    }
    snap
}

#[derive(Default)]
struct PromptsDiagnostics {
    table: Vec<serde_json::Value>,
    nodes: Vec<serde_json::Value>,
}

/// Verified key-cap picture IDs (`100..`) matching `pengvin-local/crates/rico/src/prompts.rs`.
pub fn decode_key_cap(picture: u32) -> Option<&'static str> {
    const CAPS: &[&str] = &[
        "SPACE", "ENTER", "BKSP", "ESC", "TAB", "SHIFT", "CTRL", "ALT", "CAPS", "LMB", "RMB",
        "MMB", "M4", "M5", "MOUSE", "WASD", "UP", "DOWN", "LEFT", "RIGHT", "WHL+", "WHL-", "A",
        "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S",
        "T", "U", "V", "W", "X", "Y", "Z", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "F1",
        "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "HOME", "END", "INS",
        "DEL", "PGUP", "PGDN", "[", "]", ",", ".", "-", "=", ";", "'", "/", "\\", "`", "NUM0",
        "NUM1", "NUM2", "NUM3", "NUM4", "NUM5", "NUM6", "NUM7", "NUM8", "NUM9", "NUM*",
        "NUM+", "NUM-", "NUM.", "NUM/", "?", "WHEEL", "SHIFT/CTRL", "LIFT",
    ];
    picture.checked_sub(100).and_then(|idx| CAPS.get(idx as usize).copied())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseNavTarget {
    Map,
    Game,
    Help,
    PhotoStudio,
    Settings,
    Pengvin,
    ExitGame,
    SaveGame,
    LoadGame,
    NewGame,
}

fn direct_game_nav_event(target: PauseNavTarget) -> Option<(u64, u32)> {
    match target {
        PauseNavTarget::SaveGame => Some((GAME_SAVE_ID, GAME_SAVE_EVENT)),
        PauseNavTarget::LoadGame => Some((GAME_LOAD_ID, GAME_LOAD_EVENT)),
        PauseNavTarget::NewGame => Some((GAME_NEW_ID, GAME_NEW_EVENT)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum PauseRowKind {
    Core,
    GameSubdrawer,
    Mission,
    Spacer,
    Unknown,
}

impl PauseRowKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::GameSubdrawer => "game",
            Self::Mission => "mission",
            Self::Spacer => "spacer",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct SaveLoadSlotSnapshot {
    pub index: u32,
    pub physical_slot: u32,
    pub title: String,
    pub date: String,
    pub time: String,
    pub mission_title: String,
    pub description: String,
    pub action: &'static str,
    pub is_autosave: bool,
    pub is_damaged: bool,
    pub can_delete: bool,
    pub can_action: bool,
    #[serde(skip)]
    pub(crate) mission_key: u32,
    #[serde(skip)]
    pub(crate) description_key: u32,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct SaveLoadSnapshot {
    pub active: bool,
    pub vm_attached: bool,
    pub ready: bool,
    pub mode: &'static str,
    /// One-based display index, or zero when no row matches the selected detail.
    pub selected_index: u32,
    pub slot_count: u32,
    pub slots: Vec<SaveLoadSlotSnapshot>,
    #[serde(skip)]
    pub(crate) generation: u64,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct HelpCategorySnapshot {
    pub source_index: u32,
    pub id: u32,
    pub label_hash: u32,
    pub label: String,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct HelpArticleSnapshot {
    pub id: u32,
    pub ordinal: u32,
    pub label_hash: u32,
    pub label: String,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct HelpSectionSnapshot {
    pub id: u32,
    pub label_hash: u32,
    pub label: String,
    pub articles: Vec<HelpArticleSnapshot>,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct HelpSnapshot {
    pub active: bool,
    pub app_hash: u32,
    pub page_id: u64,
    pub vm_attached: bool,
    pub source_count: u32,
    pub primary_count: u32,
    pub detail_count: u32,
    pub effective_detail_count: u32,
    pub entry_count: u32,
    pub primary_index: i32,
    pub secondary_index: i32,
    pub derived_index: i32,
    pub title_hash: u32,
    pub title: String,
    pub description_hash: u32,
    pub description: String,
    pub raw_description: String,
    pub raw_resolved: bool,
    pub categories: Vec<HelpCategorySnapshot>,
    pub sections: Vec<HelpSectionSnapshot>,
}

impl HelpSnapshot {
    fn resolve_description(&mut self, raw: impl FnOnce() -> Option<String>, plain: impl FnOnce() -> String) {
        if self.raw_resolved || self.description_hash == 0 {
            return;
        }
        if let Some(raw) = raw().filter(|s| !s.is_empty()) {
            self.description = crate::help_markup::format_readable_help_text(&raw);
            self.raw_description = raw;
            self.raw_resolved = true;
        } else if self.description.is_empty() {
            self.description = plain();
        }
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct PhotoFilterSnapshot {
    pub transitioning: bool,
    pub progress: f32,
    pub duration_ms: Option<u32>,
    pub f00: f32,
    pub f04: f32,
    pub f08: f32,
    pub f0c: f32,
    pub f10: f32,
    pub f14: f32,
    pub f18: Option<f32>,
    pub f1c: f32,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PhotoTelemetrySnapshot {
    pub active: bool,
    pub clock: u32,
    pub last_active_stamp: u32,
    pub activity_delta: u32,
    pub take_status_fallback: i32,
    pub ui_hidden: bool,
    pub active_tab: u32,
    pub tab_count: u32,
    pub tab_title: String,
    pub description: String,
    pub toast_visible: bool,
    pub toast_text: String,
    pub selected_row: i32,
    pub rows: Vec<PhotoRowSnapshot>,
    pub prompts: Vec<PhotoPromptSnapshot>,
    pub filter: Option<PhotoFilterSnapshot>,
}

impl Default for PhotoTelemetrySnapshot {
    fn default() -> Self {
        Self {
            active: false,
            clock: 0,
            last_active_stamp: 0,
            activity_delta: u32::MAX,
            take_status_fallback: 0,
            filter: None,
            ui_hidden: false,
            active_tab: 0,
            tab_count: 0,
            tab_title: String::new(),
            description: String::new(),
            toast_visible: false,
            toast_text: String::new(),
            selected_row: -1,
            rows: Vec::new(),
            prompts: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct PhotoRowSnapshot {
    pub index: u32,
    pub label: String,
    pub value: String,
    pub kind: &'static str,
    pub selected: bool,
    pub disabled: bool,
    pub toggle_on: bool,
    pub enum_index: u32,
    pub enum_count: u32,
    pub has_meter: bool,
    pub meter_min: f32,
    pub meter_max: f32,
    pub meter_start: f32,
    pub meter_value: f32,
    pub meter_target: f32,
    pub meter_frac: f32,
    pub meter_start_frac: f32,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct PhotoPromptSnapshot {
    pub node_id: Option<u64>,
    pub action_hashes: Vec<u32>,
    pub label: String,
    pub key: String,
}

fn set_photo_meter(row: &mut PhotoRowSnapshot, fields: [f32; 5]) {
    let [min, max, start, value, target] = fields;
    if !fields.iter().all(|v| v.is_finite()) || max <= min {
        return;
    }
    let fraction = |v: f32| {
        let span = f64::from(max) - f64::from(min);
        ((f64::from(v) - f64::from(min)) / span).clamp(0.0, 1.0) as f32
    };
    row.has_meter = true;
    row.meter_min = min;
    row.meter_max = max;
    row.meter_start = start;
    row.meter_value = value;
    row.meter_target = target;
    row.meter_frac = fraction(value);
    row.meter_start_frac = fraction(start);
}

fn classify_photo_row(row: &mut PhotoRowSnapshot, texts: &[String]) {
    let label = texts.first().map_or("", String::as_str);
    let second = texts.get(1).map_or("", String::as_str);
    row.label = label.to_owned();
    row.value = second.to_owned();
    if row.has_meter {
        row.kind = "slider";
    } else if let Some((i, current, total)) = texts.windows(3).enumerate().find_map(|(i, t)| {
        if t[1] != "/" {
            return None;
        }
        Some((i, t[0].parse::<u32>().ok()?, t[2].parse::<u32>().ok()?))
    }) {
        row.kind = "enum";
        row.enum_index = current;
        row.enum_count = total;
        row.value = i.checked_sub(1)
            .map(|prev| &texts[prev])
            .filter(|value| value.as_str() != label)
            .cloned()
            .unwrap_or_default();
    } else if second.eq_ignore_ascii_case("on") || second.eq_ignore_ascii_case("off") {
        row.kind = "toggle";
        row.toggle_on = second.eq_ignore_ascii_case("on");
        row.value = if row.toggle_on { "On" } else { "Off" }.to_owned();
    } else {
        row.kind = "slot";
    }
}

pub(crate) fn build_photo_filter_snapshot(
    base: [f32; 8],
    target: [f32; 8],
    progress: f32,
    start_ms: u32,
    duration_ms: u32,
    flags: u8,
) -> Option<PhotoFilterSnapshot> {
    if flags & 0x08 == 0 || !progress.is_finite() {
        return None;
    }
    let transitioning = start_ms != 0;
    let progress = progress.clamp(0.0, 1.0);
    let mut values = base;
    for (i, value) in values.iter_mut().enumerate() {
        if transitioning {
            // The engine getter leaves +0x18 unwritten during interpolation.
            if i == 6 {
                continue;
            }
            *value = (target[i] - *value) * progress + *value;
        }
        if !value.is_finite() {
            return None;
        }
    }
    let [f00, f04, f08, f0c, f10, f14, f18, f1c] = values;
    Some(PhotoFilterSnapshot {
        transitioning,
        progress,
        duration_ms: transitioning.then_some(duration_ms),
        f00,
        f04,
        f08,
        f0c,
        f10,
        f14,
        f18: (!transitioning).then_some(f18),
        f1c,
    })
}

fn read_photo_filter(
    base: usize,
    read: impl Fn(usize, &mut [u8]) -> bool,
) -> Option<PhotoFilterSnapshot> {
    let mut slot = [0; 8];
    if base == 0 || !read(base.checked_add(RVA_PHOTO_FILTER_OBJECT)?, &mut slot) {
        return None;
    }
    let obj = usize::from_le_bytes(slot);
    // Sample both vectors and transition state in a single guarded read.
    let mut bytes = [0; 0x436 - 0x390];
    if obj < 0x10000 || !read(obj.checked_add(0x390)?, &mut bytes) {
        return None;
    }
    let word = |offset: usize| {
        let i = offset - 0x390;
        u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap())
    };
    build_photo_filter_snapshot(
        std::array::from_fn(|i| f32::from_bits(word(0x390 + 4 * i))),
        std::array::from_fn(|i| f32::from_bits(word(0x3B0 + 4 * i))),
        f32::from_bits(word(0x414)),
        word(0x424),
        word(0x428),
        bytes[0x435 - 0x390],
    )
}

// ABI verified 0x1428c0440: unsigned subtraction, returning all ones on borrow.
fn photo_activity_delta(clock: u32, last_active_stamp: u32) -> u32 {
    clock.checked_sub(last_active_stamp).unwrap_or(u32::MAX)
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct PauseProviderSnapshot {
    pub app_ptr: usize,
    pub app_vt_rva: usize,
    pub controller_ptr: usize,
    pub controller_vt_rva: usize,
    pub bytes: [u8; 14],
}

impl PauseProviderSnapshot {
    pub fn map_available(&self) -> bool {
        self.bytes[0] != 0
    }
    pub fn help_available(&self) -> bool {
        self.bytes[1] != 0
    }
    pub fn saving_available(&self) -> bool {
        self.bytes[6] != 0
    }
    pub fn loading_available(&self) -> bool {
        self.bytes[7] != 0
    }
    pub fn new_game_available(&self) -> bool {
        self.bytes[8] != 0
    }
    pub fn photo_mode_available(&self) -> bool {
        self.bytes[9] != 0
    }
    pub fn photo_mode_hint_visible(&self) -> bool {
        self.bytes[10] != 0
    }
    pub fn pause_menu_visible(&self) -> bool {
        self.bytes[11] != 0
    }
    pub fn exit_game_visible(&self) -> bool {
        self.bytes[12] != 0
    }

    pub fn available(&self, target: PauseNavTarget) -> Option<bool> {
        use PauseNavTarget::*;
        Some(match target {
            Map => self.map_available(),
            Help => self.help_available(),
            PhotoStudio => self.photo_mode_available(),
            SaveGame => self.saving_available(),
            LoadGame => self.loading_available(),
            NewGame => self.new_game_available(),
            // Live Story Mode freeroam verified byte +12 (`ExitGameVisible`) is 0
            // (`!is_story_mode`), while the native `Exit` row remains enabled/actionable.
            // Keep `exit_game_visible()` as diagnostic telemetry only.
            ExitGame | Game | Settings | Pengvin => return None,
        })
    }

    fn row_available(&self, id: u64) -> Option<bool> {
        self.available(match id {
            GAME_SAVE_ID => PauseNavTarget::SaveGame,
            GAME_LOAD_ID => PauseNavTarget::LoadGame,
            GAME_NEW_ID => PauseNavTarget::NewGame,
            _ => core_pause_target(id)?,
        })
    }

    fn diagnostic(self) -> serde_json::Value {
        let mut value = serde_json::json!(self);
        value["map_available"] = self.map_available().into();
        value["help_available"] = self.help_available().into();
        value["saving_available"] = self.saving_available().into();
        value["loading_available"] = self.loading_available().into();
        value["new_game_available"] = self.new_game_available().into();
        value["photo_mode_available"] = self.photo_mode_available().into();
        value["photo_mode_hint_visible"] = self.photo_mode_hint_visible().into();
        value["pause_menu_visible"] = self.pause_menu_visible().into();
        value["exit_game_visible"] = self.exit_game_visible().into();
        value
    }
}

fn pause_ptr(mem: Memory, addr: usize) -> Option<usize> {
    unsafe { mem.read_val::<usize>(addr) }.filter(|p| (0x10000..=isize::MAX as usize).contains(p))
}

// ABI verified 0x144ec8b50, 0x14073d340, 0x14006e5d0: sorted uiAppManager table, stride 16.
pub fn read_pause_provider(mem: Memory, base: usize) -> Option<PauseProviderSnapshot> {
    if base == 0 {
        return None;
    }
    let global = base.checked_add(0x999_abd8)?;
    let mgr = pause_ptr(mem, global)?;
    let table = pause_ptr(mem, mgr + 0x20)?;
    let count = unsafe { mem.read_val::<u16>(mgr + 0x28) }?;
    if !(1..=1024).contains(&count) {
        return None;
    }
    let (mut lo, mut hi) = (0, usize::from(count));
    while lo < hi {
        let mid = (lo + hi) / 2;
        let entry = table + mid * 16;
        match unsafe { mem.read_val::<u32>(entry) }?.cmp(&0x01c4_6ad2) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                // ABI verified 0x145b6ead0, 0x142356861, 0x146879460: embedded controller and provider.
                let app_ptr = pause_ptr(mem, entry + 8)?;
                let controller_ptr = app_ptr + 0x18;
                let app_vt_rva = pause_ptr(mem, app_ptr)?.checked_sub(base)?;
                let controller_vt_rva = pause_ptr(mem, controller_ptr)?.checked_sub(base)?;
                if app_vt_rva != 0x61b_c450 || controller_vt_rva != 0x61b_2670 {
                    return None;
                }
                let bytes = unsafe { mem.read_val::<[u8; 14]>(controller_ptr + 0x80) }?;
                if pause_ptr(mem, global)? != mgr
                    || pause_ptr(mem, mgr + 0x20)? != table
                    || unsafe { mem.read_val::<u16>(mgr + 0x28) }? != count
                    || pause_ptr(mem, entry + 8)? != app_ptr
                {
                    return None;
                }
                return Some(PauseProviderSnapshot {
                    app_ptr,
                    app_vt_rva,
                    controller_ptr,
                    controller_vt_rva,
                    bytes,
                });
            }
        }
    }
    None
}

// ABI verified 0x14232cc00, 0x142329df0, 0x14530dc70: component gates and bag owner.
#[derive(serde::Serialize)]
struct AcceptGate {
    owner_ptr: Option<usize>,
    enabled_3c: u8,
    flags_50: u8,
    flags_58: u8,
    computed_stock_gate: bool,
}

fn accept_gate(mem: Memory, comp: usize) -> AcceptGate {
    let owner_ptr = pause_ptr(mem, comp + 0x30).and_then(|bag| pause_ptr(mem, bag + 0x10));
    let enabled_3c = unsafe { mem.read_val::<u8>(comp + 0x3c) }.unwrap_or_default();
    let flags_50 = unsafe { mem.read_val::<u8>(comp + 0x50) }.unwrap_or_default();
    let flags_58 = unsafe { mem.read_val::<u8>(comp + 0x58) }.unwrap_or_default();
    let owner_enabled = owner_ptr.and_then(|owner| unsafe { mem.read_val::<u8>(owner + 0x153) });
    let computed_stock_gate = flags_58 & 2 != 0
        && enabled_3c & 1 != 0
        && (flags_50 & 2 != 0 || owner_enabled.is_some_and(|v| v & 1 != 0));
    AcceptGate {
        owner_ptr,
        enabled_3c,
        flags_50,
        flags_58,
        computed_stock_gate,
    }
}

// ABI verified 0x141998570: u32 ancestor type ID 0xac17cd4d for Accept +0xa0 dispatch.
const RVA_ACCEPT_ANCESTOR_TYPE_ID: usize = 0x697_4b38;
// ABI verified 0x142a26980: (node*, &type_id:u32) -> ancestor* walking +0x70 parent chain.
const RVA_FIND_ANCESTOR_OF_TYPE: usize = 0x2a2_6980;
// ABI verified 0x140591110: (node*, event*) -> void, calls vt[+0x80] then 0x14530e210(node+0x78, event).
const RVA_SEND_NODE_EVENT: usize = 0x59_1110;
// ABI verified 0x14232c772: 16-byte Accept +0xa0 event vtable with u32 key at +0x8.
const RVA_ACCEPT_NAV_EVENT_VT: usize = 0x631_6ec0;
// ABI verified 0x14232c738: 16-byte Accept +0xa0 special event vtable for key 0x62996ffd with u8=1 at +0x8.
const RVA_ACCEPT_BACK_EVENT_VT: usize = 0x631_6f10;
const ACCEPT_BACK_KEY: u32 = 0x6299_6ffd;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AcceptNavEvent {
    vtbl: u64,
    payload: u32,
    _pad: u32,
}

const _: () = assert!(std::mem::size_of::<AcceptNavEvent>() == 16);

impl AcceptNavEvent {
    fn new(base: usize, key: u32) -> Self {
        if key == ACCEPT_BACK_KEY {
            Self {
                vtbl: (base + RVA_ACCEPT_BACK_EVENT_VT) as u64,
                payload: 1,
                _pad: 0,
            }
        } else {
            Self {
                vtbl: (base + RVA_ACCEPT_NAV_EVENT_VT) as u64,
                payload: key,
                _pad: 0,
            }
        }
    }
}

// ABI verified 0x142a31d70: (item*) -> i32, +f8 type check at 0x142a2bcb0, +18 index or -1.
const RVA_PAUSE_ITEM_DATA_INDEX: usize = 0x2a3_1d70;

mod pause_tree {
    use super::*;
    use serde::Serialize;
    use std::collections::BTreeMap;

    #[derive(Default, Serialize)]
    pub(super) struct Capture {
        pub scenes: Vec<Scene>,
        pub failures: usize,
        pub truncated: usize,
    }

    #[derive(Default, Serialize)]
    pub(super) struct Scene {
        ptr: usize,
        node_count: usize,
        root_id: Option<u64>,
        active: bool,
        pause: bool,
        nodes: Vec<Node>,
        pub texts: Vec<Text>,
        recyclers: Vec<Recycler>,
        accepts: Vec<Accept>,
        focus_controllers: Vec<Focus>,
    }

    #[derive(Default, Serialize)]
    struct Node {
        ptr: usize,
        id: u64,
        vtable_rva: usize,
        parent_ptr: usize,
        parent_id: Option<u64>,
        flags_148: u32,
        enabled_153: u8,
        vis_154: u8,
        vis_155: u8,
        raw_child_count: Option<u32>,
        child_vtable_histogram: BTreeMap<usize, usize>,
        component_count: u16,
        component_vtable_rvas: Vec<usize>,
    }

    #[derive(Serialize)]
    pub(super) struct Text {
        node_ptr: usize,
        parent_ptr: usize,
        vtable_rva: usize,
        text_190: usize,
        pub key_198: u32,
        pub label: String,
    }

    #[derive(Serialize)]
    struct Recycler {
        ptr: usize,
        vtable_rva: usize,
        logical_count_1e0: Option<u32>,
        physical_count_16c: Option<u32>,
        window_start_1e8: Option<i32>,
        children: Vec<Child>,
    }

    #[derive(Serialize)]
    struct Child {
        child_ptr: usize,
        validated_data_index: Option<i32>,
    }

    #[derive(Serialize)]
    struct Accept {
        node_ptr: usize,
        component_ptr: usize,
        #[serde(flatten)]
        gate: AcceptGate,
        name_38: Option<u32>,
        context_40: Option<usize>,
        event_78: Option<u32>,
        input_98: Option<u32>,
        message_a0: Option<u32>,
        leg_60_ptr: Option<usize>,
        leg_60_vt: Option<usize>,
        leg_68_ptr: Option<usize>,
        leg_68_vt: Option<usize>,
        leg_70_ptr: Option<usize>,
        leg_70_vt: Option<usize>,
        channel_08: Option<u32>,
        message_10: Option<u32>,
    }

    #[derive(Serialize)]
    struct Focus {
        ptr: usize,
        vtable_rva: usize,
        is_primary: bool,
        flags_3c: Option<u8>,
        leaf_count: Option<u32>,
        focused_ptr: Option<usize>,
        focused_id: Option<u64>,
        ancestors: Vec<Ancestor>,
    }

    #[derive(Serialize)]
    struct Ancestor {
        ptr: usize,
        id: u64,
    }

    #[derive(Clone, Copy)]
    struct Identity {
        id: u64,
        parent: usize,
        vt: usize,
    }

    type Inventory = HashMap<usize, Identity>;

    // ABI verified 0x142329e60, 0x14232c680: dispatch legs, input and message hashes.
    fn accept(mem: Memory, node_ptr: usize, comp: usize) -> Accept {
        let leg = |offset: usize| {
            let ptr = pause_ptr(mem, comp + offset);
            (ptr, ptr.and_then(|p| pause_ptr(mem, p)).and_then(rva_if_image))
        };
        let (leg_60_ptr, leg_60_vt) = leg(0x60);
        let (leg_68_ptr, leg_68_vt) = leg(0x68);
        let (leg_70_ptr, leg_70_vt) = leg(0x70);
        // ABI verified 0x1422f8f3a, 0x1422f8f5b: only the script callback has these u32 fields.
        let script = leg_70_ptr.filter(|_| leg_70_vt == Some(0x61b_0af0));
        Accept {
            node_ptr,
            component_ptr: comp,
            gate: accept_gate(mem, comp),
            name_38: unsafe { mem.read_val(comp + 0x38) },
            context_40: unsafe { mem.read_val(comp + 0x40) },
            event_78: unsafe { mem.read_val(comp + 0x78) },
            input_98: unsafe { mem.read_val(comp + 0x98) },
            message_a0: unsafe { mem.read_val(comp + 0xa0) },
            leg_60_ptr,
            leg_60_vt,
            leg_68_ptr,
            leg_68_vt,
            leg_70_ptr,
            leg_70_vt,
            channel_08: script.and_then(|p| unsafe { mem.read_val(p + 8) }),
            message_10: script.and_then(|p| unsafe { mem.read_val(p + 0x10) }),
        }
    }

    fn data_index(mem: Memory, base: usize, child: usize) -> Option<i32> {
        if base == 0 {
            return None;
        }
        let data = pause_ptr(mem, child + 0xf8)?;
        let vt = pause_ptr(mem, data)?;
        rva_if_image(vt)?;
        rva_if_image(pause_ptr(mem, vt + 0x18)?)?;
        let raw = unsafe { mem.read_val::<i32>(data + 0x18) }?;
        // ABI verified 0x142a31d70: RCX=item, EAX=typed index or -1.
        let index =
            unsafe { mem.call_win64(base + RVA_PAUSE_ITEM_DATA_INDEX, &[child as u64]) }.ok()? as i32;
        (index >= 0 && index == raw).then_some(index)
    }

    impl Capture {
        fn limit(&mut self, count: usize, max: usize) -> usize {
            self.truncated += count.saturating_sub(max);
            count.min(max)
        }

        fn ancestry(&mut self, inventory: &Inventory, mut ptr: usize) -> Vec<Ancestor> {
            let mut chain = Vec::new();
            while ptr != 0 {
                let Some(node) = inventory.get(&ptr) else {
                    self.failures += 1;
                    break;
                };
                if chain.iter().any(|a: &Ancestor| a.ptr == ptr) {
                    self.failures += 1;
                    break;
                }
                if chain.len() == 64 {
                    self.truncated += 1;
                    break;
                }
                chain.push(Ancestor { ptr, id: node.id });
                ptr = node.parent;
            }
            chain
        }

        // ABI verified 0x14232f34c, 0x142a2886a, 0x141a3f210: focus path is a u32 array and length.
        fn focus(
            &mut self,
            mem: Memory,
            base: usize,
            inventory: &Inventory,
            ptr: usize,
            vt: usize,
        ) -> Focus {
            let is_primary = vt == 0x61b_9f10;
            let (path, leaves) = if is_primary { (0x78, 0x1a8) } else { (0x70, 0x198) };
            let count = unsafe { mem.read_val::<usize>(ptr + path + 8) }.unwrap_or_default();
            let owner = pause_ptr(mem, ptr + 0x30).and_then(|bag| pause_ptr(mem, bag + 0x10));
            let mut buffer = [0; 1024];
            let focused_ptr = if count == 0 {
                None
            } else if count > buffer.len() / 4 {
                self.truncated += 1;
                None
            } else if owner.is_some_and(|p| inventory.contains_key(&p))
                && pause_ptr(mem, ptr + path).is_some_and(|p| mem.read(p, &mut buffer[..count * 4]))
            {
                get_focused_node_for_fc(mem, base, ptr, is_primary)
            } else {
                self.failures += 1;
                None
            };
            let focused = focused_ptr.and_then(|p| inventory.get(&p));
            if focused_ptr.is_some() && focused.is_none() {
                self.failures += 1;
            }
            Focus {
                ptr,
                vtable_rva: vt,
                is_primary,
                flags_3c: unsafe { mem.read_val(ptr + 0x3c) },
                leaf_count: unsafe { mem.read_val(ptr + leaves) },
                focused_ptr,
                focused_id: focused.map(|n| n.id),
                ancestors: self.ancestry(inventory, focused.map_or(0, |n| n.parent)),
            }
        }

        fn components(
            &mut self,
            mem: Memory,
            base: usize,
            inventory: &Inventory,
            scene: &mut Scene,
            node: &mut Node,
        ) {
            let Some(bag) = pause_ptr(mem, node.ptr + 0x78) else {
                return;
            };
            let Some(count) = (unsafe { mem.read_val::<u16>(bag + 8) }) else {
                self.failures += 1;
                return;
            };
            node.component_count = count;
            if count == 0 {
                return;
            }
            let Some(array) = pause_ptr(mem, bag) else {
                self.failures += 1;
                return;
            };
            for i in 0..self.limit(count as usize, 128) {
                let Some(comp) = pause_ptr(mem, array + i * 8) else {
                    self.failures += 1;
                    continue;
                };
                let Some(vt) = pause_ptr(mem, comp).and_then(rva_if_image) else {
                    self.failures += 1;
                    continue;
                };
                node.component_vtable_rvas.push(vt);
                match vt {
                    VT_COMP_BEHAVIOR_RVA => scene.accepts.push(accept(mem, node.ptr, comp)),
                    0x61b_9f10 | 0x631_4eb0 => scene
                        .focus_controllers
                        .push(self.focus(mem, base, inventory, comp, vt)),
                    _ => {}
                }
            }
        }

        fn children(
            &mut self,
            mem: Memory,
            base: usize,
            inventory: &Inventory,
            scene: &mut Scene,
            node: &mut Node,
        ) {
            let ptr = node.ptr;
            let vtable_rva = node.vtable_rva;
            let recycler = matches!(
                vtable_rva,
                0x631_7ad0 | 0x631_b060 | 0x631_b420 | 0x631_b7f0 | 0x61a_3160
            );
            if !recycler && !pause_container(vtable_rva) && vtable_rva != VT_FWUI_GRID_RVA {
                return;
            }
            // ABI verified 0x142a2d520, 0x1422e45a9: physical children and applied recycler window.
            node.raw_child_count = unsafe { mem.read_val(ptr + 0x16c) };
            let mut children = Vec::new();
            let count = self.limit(node.raw_child_count.unwrap_or_default() as usize, 512);
            if node.raw_child_count.is_none() {
                self.failures += 1;
            }
            if count > 0 {
                if let Some(array) = pause_ptr(mem, ptr + 0x170) {
                    for i in 0..count {
                        let Some(child_ptr) = pause_ptr(mem, array + i * 8) else {
                            self.failures += 1;
                            continue;
                        };
                        let Some(child) = inventory.get(&child_ptr).filter(|child| child.parent == ptr)
                        else {
                            self.failures += 1;
                            continue;
                        };
                        *node.child_vtable_histogram.entry(child.vt).or_default() += 1;
                        if recycler {
                            children.push(Child {
                                child_ptr,
                                validated_data_index: data_index(mem, base, child_ptr),
                            });
                        }
                    }
                } else {
                    self.failures += 1;
                }
            }
            if recycler {
                scene.recyclers.push(Recycler {
                    ptr,
                    vtable_rva,
                    children,
                    physical_count_16c: node.raw_child_count,
                    logical_count_1e0: unsafe { mem.read_val(ptr + 0x1e0) },
                    window_start_1e8: unsafe { mem.read_val(ptr + 0x1e8) },
                });
            }
        }

        fn scene(&mut self, mem: Memory, base: usize, ptr: usize, budget: &mut usize) -> Option<Scene> {
            let node_count = unsafe { mem.read_val::<u32>(ptr + FWUI_SCENE_NODE_COUNT_OFF) }? as usize;
            let mut scene = Scene {
                ptr,
                node_count,
                ..Scene::default()
            };
            if node_count == 0 {
                return Some(scene);
            }
            let array = pause_ptr(mem, ptr + FWUI_SCENE_NODES_ARR_OFF)?;
            let mut inventory = Inventory::new();
            let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
            for i in 0..self.limit(node_count, 4096) {
                let Some(ptr) = pause_ptr(mem, array + i * 8) else {
                    self.failures += 1;
                    continue;
                };
                let Some(vtable_rva) = pause_ptr(mem, ptr).and_then(rva_if_image) else {
                    self.failures += 1;
                    continue;
                };
                // ABI verified 0x140669d48, 0x142a2b090, 0x140669ec0: parent and native nav fields.
                let (Some(id), Some(parent_ptr), Some(flags_148), Some([enabled_153, vis_154, vis_155])) = (
                    unsafe { mem.read_val::<u64>(ptr + 0x80) },
                    unsafe { mem.read_val::<usize>(ptr + 0x70) },
                    unsafe { mem.read_val::<u32>(ptr + 0x148) },
                    unsafe { mem.read_val::<[u8; 3]>(ptr + 0x153) },
                ) else {
                    self.failures += 1;
                    continue;
                };
                if i == 0 {
                    scene.root_id = Some(id);
                }
                scene.pause |= ptr == page || id as u32 == PAUSE_APP_HASH;
                scene.active |= vis_155 == 1;
                inventory.insert(
                    ptr,
                    Identity {
                        id,
                        parent: parent_ptr,
                        vt: vtable_rva,
                    },
                );
                scene.nodes.push(Node {
                    ptr,
                    id,
                    parent_ptr,
                    vtable_rva,
                    flags_148,
                    enabled_153,
                    vis_154,
                    vis_155,
                    ..Node::default()
                });
            }
            if !scene.pause && !scene.active {
                scene.nodes.clear();
                return Some(scene);
            }
            // Reserve room for Pause even if many other scenes are visible.
            if !scene.pause {
                scene.nodes.truncate(self.limit(scene.nodes.len(), *budget));
                *budget -= scene.nodes.len();
            }
            let mut nodes = std::mem::take(&mut scene.nodes);
            for node in &mut nodes {
                node.parent_id = inventory.get(&node.parent_ptr).map(|p| p.id);
                if node.parent_ptr != 0 && node.parent_id.is_none() {
                    self.failures += 1;
                }
                self.children(mem, base, &inventory, &mut scene, node);
                self.components(mem, base, &inventory, &mut scene, node);
                if matches!(node.vtable_rva, VT_FWUI_TEXT_RVA | 0x61a_38e0) {
                    let text_190 = pause_ptr(mem, node.ptr + 0x190).unwrap_or_default();
                    let key_198 = unsafe { mem.read_val(node.ptr + 0x198) }.unwrap_or_default();
                    let label = if text_190 == 0 {
                        String::new()
                    } else {
                        read_alert_string(mem, text_190, 1024).unwrap_or_default()
                    };
                    scene.texts.push(Text {
                        node_ptr: node.ptr,
                        parent_ptr: node.parent_ptr,
                        vtable_rva: node.vtable_rva,
                        text_190,
                        key_198,
                        label,
                    });
                }
            }
            scene.nodes = nodes;
            Some(scene)
        }
    }

    pub(super) fn capture(mem: Memory, base: usize, mgr: usize) -> Option<Capture> {
        let mut result = Capture::default();
        let count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }?;
        if count == 0 {
            return Some(result);
        }
        let array = pause_ptr(mem, mgr + FWUI_MGR_SCENES_ARR_OFF)?;
        let mut budget = 8192;
        for i in 0..result.limit(count as usize, 64) {
            if let Some(scene) =
                pause_ptr(mem, array + i * 8).and_then(|p| result.scene(mem, base, p, &mut budget))
            {
                result.scenes.push(scene);
            } else {
                result.failures += 1;
            }
        }
        Some(result)
    }
    #[test]
    fn pause_ancestry_stops_on_cycles_and_missing_parents() {
        let mut capture = Capture::default();
        let inventory = Inventory::from([
            (
                1,
                Identity {
                    id: 11,
                    parent: 2,
                    vt: 0,
                },
            ),
            (
                2,
                Identity {
                    id: 22,
                    parent: 1,
                    vt: 0,
                },
            ),
        ]);
        let chain = capture.ancestry(&inventory, 1);
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[1].id, 22);
        assert!(capture.ancestry(&inventory, 3).is_empty());
        assert_eq!(capture.failures, 2);
    }
}

/// Live Pause menu row extracted from `fwuiGrid` / `fwuiListItem` nodes under `PAUSE_PAGE_PTR`.
/// Captures both core Pause items and dynamic contextual rows (such as mission controls:
/// `Retry Checkpoint`, `Restart Mission`, `Quit Mission`, etc.).
#[derive(Clone, Debug, serde::Serialize)]
pub struct PauseRowInfo {
    pub kind: PauseRowKind,
    pub grid_id: u64,
    pub game_action: Option<&'static str>,
    pub grid_ptr: usize,
    pub item_ptr: usize,
    pub id: u64,
    pub label: String,
    pub event_hash: u32,
    pub flow_ctx: usize,
    pub flags_148: u32,
    pub enabled_153: bool,
    pub vis_155: bool,
    pub provider_available: Option<bool>,
    pub accept_override_50: bool,
    pub accept_stock_gate: Option<bool>,
    pub accept_script_channel: Option<u32>,
    pub accept_script_msg: Option<u32>,
    pub has_accept_behavior: bool,
    pub is_mission: bool,
    pub is_danger: bool,
}

#[cfg(test)]
pub(crate) fn test_pause_core(id: u64) -> PauseRowInfo {
    PauseRowInfo {
        kind: PauseRowKind::Core,
        grid_id: PAUSE_GRID_ID,
        game_action: None,
        grid_ptr: 0,
        item_ptr: 0,
        id,
        label: known_core_pause_label(id).unwrap_or_default().into(),
        event_hash: 0,
        flow_ctx: 0,
        flags_148: 0,
        enabled_153: true,
        vis_155: true,
        provider_available: None,
        accept_override_50: false,
        accept_stock_gate: None,
        accept_script_channel: None,
        accept_script_msg: None,
        has_accept_behavior: false,
        is_mission: false,
        is_danger: false,
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct PauseActivitySnapshot {
    pub chapter: String,
    pub title: String,
    pub actions: Vec<PauseRowInfo>,
}

impl PauseActivitySnapshot {
    pub fn is_active(&self) -> bool {
        !self.actions.is_empty()
    }
}

impl PauseRowInfo {
    pub fn game_accept(&self) -> bool {
        self.kind == PauseRowKind::Core && self.grid_id == PAUSE_GRID_ID
            && core_pause_target(self.id) == Some(PauseNavTarget::Game)
            && self.event_hash == 0 && self.actionable()
    }

    pub fn actionable(&self) -> bool {
        let flow = self.event_hash != 0 && self.flow_ctx >= 0x10000;
        match self.kind {
            PauseRowKind::Core => {
                self.provider_available != Some(false)
                    && self.vis_155
                    && self.flags_148 & 0x400 == 0
                    && (self.enabled_153 || self.accept_override_50)
                    && self.accept_stock_gate != Some(false)
            }
            PauseRowKind::GameSubdrawer => flow
                && self.provider_available != Some(false)
                && (self.enabled_153 || self.accept_override_50)
                && self.accept_stock_gate != Some(false),
            PauseRowKind::Mission => !self.label.trim().is_empty() && (flow || self.has_accept_behavior),
            PauseRowKind::Spacer | PauseRowKind::Unknown => false,
        }
    }
}

#[repr(C)]
struct FocusResult {
    node: usize,
    child_idx: i32,
    data_idx: i32,
    col: i32,
    row: i32,
}

pub(crate) static GAME_BASE: AtomicUsize = AtomicUsize::new(0);
static IMAGE_SIZE: AtomicUsize = AtomicUsize::new(0x1000_0000);
type Reader = Box<dyn Fn(usize, &mut [u8]) -> bool + Send + Sync>;
static READER: std::sync::RwLock<Option<Reader>> = std::sync::RwLock::new(None);

fn bind_reader(host: &Host) {
    // A failed entry can drop its owner before shutdown. Never extend the host
    // table's lifetime through a global callback.
    let owner = std::sync::Arc::downgrade(&host.0);
    *READER.write().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(move |addr, out| {
        owner.upgrade().is_some_and(|host| host.memory().read(addr, out))
    }));
}

static ORIG_SET_VIEWPORT: AtomicUsize = AtomicUsize::new(0);
static ORIG_SYNC_TRANSFORM: AtomicUsize = AtomicUsize::new(0);
static ORIG_SCENE_TREE: AtomicUsize = AtomicUsize::new(0);
static ORIG_MINIMAP_UPDATE_VP: AtomicUsize = AtomicUsize::new(0);
static ORIG_UPDATE_COLOR: AtomicUsize = AtomicUsize::new(0);
static ORIG_PAGE_ATTACH: AtomicUsize = AtomicUsize::new(0);
static ORIG_PAGE_DETACH: AtomicUsize = AtomicUsize::new(0);
static ORIG_SAVELOAD_SET_MODE: AtomicUsize = AtomicUsize::new(0);
static HANDLE_SAVELOAD_SET_MODE: AtomicU64 = AtomicU64::new(0);
static ORIG_SAVELOAD_REGISTER: AtomicUsize = AtomicUsize::new(0);
static ORIG_SAVELOAD_SELECT: AtomicUsize = AtomicUsize::new(0);
static ORIG_SAVELOAD_DTOR: AtomicUsize = AtomicUsize::new(0);
static HANDLE_SAVELOAD_REGISTER: AtomicU64 = AtomicU64::new(0);
static HANDLE_SAVELOAD_SELECT: AtomicU64 = AtomicU64::new(0);
static HANDLE_SAVELOAD_DTOR: AtomicU64 = AtomicU64::new(0);
static ORIG_HELP_VM_SELECT: AtomicUsize = AtomicUsize::new(0);
static ORIG_HELP_VM_DTOR: AtomicUsize = AtomicUsize::new(0);
static ORIG_TEXT_LOOKUP: AtomicUsize = AtomicUsize::new(0);
static ORIG_SELECT_TAB: AtomicUsize = AtomicUsize::new(0);
static ORIG_TIMECYCLE_CHANNEL: AtomicUsize = AtomicUsize::new(0);
static ORIG_ANIMPOSTFX_PLAY: AtomicUsize = AtomicUsize::new(0);
static TEXT_BANK_READY: AtomicBool = AtomicBool::new(false);
static TEXT_BANK_ARG: AtomicUsize = AtomicUsize::new(0);

static HANDLE_SET_VIEWPORT: AtomicU64 = AtomicU64::new(0);
static HANDLE_SYNC_TRANSFORM: AtomicU64 = AtomicU64::new(0);
static HANDLE_SCENE_TREE: AtomicU64 = AtomicU64::new(0);
static HANDLE_MINIMAP_UPDATE_VP: AtomicU64 = AtomicU64::new(0);
static HANDLE_UPDATE_COLOR: AtomicU64 = AtomicU64::new(0);
static HANDLE_PAGE_ATTACH: AtomicU64 = AtomicU64::new(0);
static HANDLE_PAGE_DETACH: AtomicU64 = AtomicU64::new(0);
static HANDLE_HELP_VM_SELECT: AtomicU64 = AtomicU64::new(0);
static HANDLE_HELP_VM_DTOR: AtomicU64 = AtomicU64::new(0);
static HANDLE_TEXT_LOOKUP: AtomicU64 = AtomicU64::new(0);
static HANDLE_SELECT_TAB: AtomicU64 = AtomicU64::new(0);
static HANDLE_TIMECYCLE_CHANNEL: AtomicU64 = AtomicU64::new(0);
static HANDLE_ANIMPOSTFX_PLAY: AtomicU64 = AtomicU64::new(0);
static WHEEL_SUPPRESS_NATIVE_FX: AtomicBool = AtomicBool::new(false);
static WHEEL_SUPPRESS_BLUR: AtomicBool = AtomicBool::new(false);
static WHEEL_SCRIPT_TIMESCALE_LOCKED: AtomicBool = AtomicBool::new(false);
static TIMECYCLE_BLOCKED: AtomicU64 = AtomicU64::new(0);
static POSTFX_BLOCKED: AtomicU64 = AtomicU64::new(0);
static LAST_POSTFX_HASH: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Debug)]
pub struct PostFxCallRecord {
    pub hash: u32,
    pub p2: u32,
    pub strength: f32,
    pub blocked: bool,
}

static RECENT_POSTFX: Mutex<Vec<PostFxCallRecord>> = Mutex::new(Vec::new());

static SETTINGS_VM_PTR: AtomicUsize = AtomicUsize::new(0);
// A category rebuild changes the list but keeps the same editing session.
static SETTINGS_PAGE_GENERATION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn settings_page_generation() -> u64 {
    SETTINGS_PAGE_GENERATION.load(Ordering::Acquire)
}

// A repopulated tab can reuse every item address, even on the same VM.
static SETTINGS_LIST_GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn settings_list_generation() -> u64 {
    SETTINGS_LIST_GENERATION.load(Ordering::Acquire)
}

static SETTINGS_TAB_IDX: AtomicU32 = AtomicU32::new(0);
static LAST_SETTINGS_VP: Mutex<Option<[i32; 7]>> = Mutex::new(None);
static MINIMAP_NODE_PTR: AtomicUsize = AtomicUsize::new(0);
static MINIMAP_TARGET_PTR: AtomicUsize = AtomicUsize::new(0);
static MINIMAP_SCENE_PTR: AtomicUsize = AtomicUsize::new(0);
static MINIMAP_SCENE_IDX: AtomicU32 = AtomicU32::new(u32::MAX);
static MINIMAP_NODE_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
static MINIMAP_TARGET_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
static HUD_VITALS_PTR: AtomicUsize = AtomicUsize::new(0);
static HUD_VITALS_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
static HUD_VITALS_BARS_PTR: AtomicUsize = AtomicUsize::new(0);
static HUD_TOP_RIGHT_PTR: AtomicUsize = AtomicUsize::new(0);
static HUD_TOP_RIGHT_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
static HUD_WEAPON_AMMO_PTR: AtomicUsize = AtomicUsize::new(0);
static HUD_MONEY_GRID_PTR: AtomicUsize = AtomicUsize::new(0);
static HUD_WANTED_STARS_PTR: AtomicUsize = AtomicUsize::new(0);
static HUD_WANTED_INFO_PTR: AtomicUsize = AtomicUsize::new(0);
static CUSTOM_WANTED_STARS_ACTIVE: AtomicBool = AtomicBool::new(true);
static HUD_HELP_TIPS_HIDE_BG: AtomicBool = AtomicBool::new(false);
static HUD_BOTTOM_RIGHT_PTR: AtomicUsize = AtomicUsize::new(0);
static HUD_BOTTOM_RIGHT_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
static HUD_CALLS_TARGET_PTR: AtomicUsize = AtomicUsize::new(0);
static HUD_CALLS_TARGET_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
static HUD_MINIMAP_QUAD_PTR: AtomicUsize = AtomicUsize::new(0);
static HUD_MINIMAP_QUAD_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
static MINIMAP_WRAPPER_PTR: AtomicUsize = AtomicUsize::new(0);
static MINIMAP_WRAPPER_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);
static HUD_SMS_NODES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
static HUD_SMS_MODIFIED: AtomicBool = AtomicBool::new(false);
static HUD_NODES_MODIFIED: AtomicU64 = AtomicU64::new(0);

// Pre-boot inside-channel radio volume override (`u32::MAX` = leave stock loudness untouched).
static RADIO_LEVEL_HOOKED: AtomicBool = AtomicBool::new(false);
static RADIO_LEVEL_CALLS: AtomicU64 = AtomicU64::new(0);
static RADIO_LEVEL_LAST_DB_BITS: AtomicU32 = AtomicU32::new(0);
static RADIO_VOL_OVERRIDE_BITS: AtomicU32 = AtomicU32::new(u32::MAX);

// UI-thread pending sync flags (NEVER call SetVisible or mutate fwui node trees from `tick()`).
static PENDING_PAUSE_VIS_SYNC: AtomicBool = AtomicBool::new(false);
static PENDING_SETTINGS_DIRTY: AtomicBool = AtomicBool::new(false);
static HUD_RESTORE: transitions::Restore = transitions::Restore::new();
static PENDING_MINIMAP_DIRTY: AtomicBool = AtomicBool::new(false);
static LAST_PAUSE_HIDDEN_STATE: AtomicU32 = AtomicU32::new(u32::MAX);
static LAST_SETTINGS_HIDDEN_STATE: AtomicU32 = AtomicU32::new(u32::MAX);
static LAST_HUD_HIDDEN_STATE: AtomicU32 = AtomicU32::new(u32::MAX);

// Monotonic timestamps (ms) recording when the engine itself visibly drew native HUD elements.
static MONOTONIC_EPOCH: OnceLock<Instant> = OnceLock::new();
static LAST_NATIVE_VITALS_SEEN_MS: AtomicU64 = AtomicU64::new(0);
static LAST_NATIVE_TOP_RIGHT_SEEN_MS: AtomicU64 = AtomicU64::new(0);
static LAST_MINIMAP_STAGE_RECT: Mutex<Option<[f32; 4]>> = Mutex::new(None);
// SyncTransform restores the original position and scale before returning. Keep both
// unclipped wrapper boxes so a later target sample can use the same transform.
static MINIMAP_LAYOUT: Mutex<Option<([f32; 4], [f32; 4])>> = Mutex::new(None);
static LAST_NATIVE_VIEWPORT: Mutex<Option<([f32; 4], u64)>> = Mutex::new(None);
static LAST_MINIMAP_LIVE_RECT: Mutex<Option<(MinimapLiveRect, u64, &'static str)>> = Mutex::new(None);
static MINIMAP_ALPHA_DIRTY: AtomicBool = AtomicBool::new(true);
static MINIMAP_VISIBLE_ALPHA: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static LAST_OPEN_QUICK_SELECT: Mutex<Option<serde_json::Value>> = Mutex::new(None);
static PENDING_QUICK_SELECT_DIRTY: AtomicBool = AtomicBool::new(false);
static HIDE_STOCK_PROMPTS_BAR: AtomicBool = AtomicBool::new(false);
static ALERT_ACTIVE: AtomicBool = AtomicBool::new(false);
static ALERT_CUSTOM_MODE: AtomicBool = AtomicBool::new(false);
static PENDING_ALERT_DIRTY: AtomicBool = AtomicBool::new(false);
static PENDING_PHOTO_EXIT_DIRTY: AtomicBool = AtomicBool::new(false);
static PROMPTS_RESTORE_TICKS: AtomicU32 = AtomicU32::new(0);
static PROMPTS_RESTORE: transitions::Restore = transitions::Restore::new();
static ARTWORK: std::sync::LazyLock<Mutex<ArtworkFrame>> =
    std::sync::LazyLock::new(|| Mutex::new(ArtworkFrame::default()));
static WHEEL_INPUT_IDS: Mutex<Option<Vec<(u16, u8)>>> = Mutex::new(None);
static SETTINGS_SIDEBAR_ON: AtomicBool = AtomicBool::new(false);
static SETTINGS_CUSTOM_MODE: AtomicBool = AtomicBool::new(true);
static PENGVIN_CUSTOM_MODE: AtomicBool = AtomicBool::new(true);
static SETTINGS_IS_PENGVIN: AtomicBool = AtomicBool::new(false);

static SET_VIEWPORT_CALLS: AtomicU64 = AtomicU64::new(0);
static SET_VIEWPORT_MODIFIED: AtomicU64 = AtomicU64::new(0);
static MAP_VP_CALLS: AtomicU64 = AtomicU64::new(0);
static MAP_VP_MODIFIED: AtomicU64 = AtomicU64::new(0);
static SCENE_TREE_CALLS: AtomicU64 = AtomicU64::new(0);
static MINIMAP_VP_UPDATE_CALLS: AtomicU64 = AtomicU64::new(0);
static MINIMAP_VP_UPDATE_MODIFIED: AtomicU64 = AtomicU64::new(0);
static UPDATE_COLOR_CALLS: AtomicU64 = AtomicU64::new(0);
static UPDATE_COLOR_TINTED: AtomicU64 = AtomicU64::new(0);

static PAUSE_PAGE_PTR: AtomicUsize = AtomicUsize::new(0);
static QS_CHILDREN_VISIBLE_MS: AtomicU64 = AtomicU64::new(0);
// A pending transition must not implicitly give the hub ownership.
static PAUSE_YIELDING: AtomicBool = AtomicBool::new(false);
static PAUSE_SUBDRAWER_ACTIVE: AtomicBool = AtomicBool::new(false);
static GAME_CUSTOM_MODE: AtomicBool = AtomicBool::new(false);
static PACK_HAS_GAME_HOOK: AtomicBool = AtomicBool::new(false);
static PACK_HAS_HELP_HOOK: AtomicBool = AtomicBool::new(false);
static PACK_HAS_SAVELOAD_HOOK: AtomicBool = AtomicBool::new(false);
static SAVELOAD_PAGE_PTR: AtomicUsize = AtomicUsize::new(0);
static SAVELOAD_PAGE_ACTIVE: AtomicBool = AtomicBool::new(false);
static SAVELOAD_COVERED: AtomicBool = AtomicBool::new(false);
static SAVELOAD_VM_PTR: AtomicUsize = AtomicUsize::new(0);
static SAVELOAD_CUSTOM_MODE: AtomicBool = AtomicBool::new(false);
static LAST_SAVELOAD_HIDDEN_STATE: AtomicU32 = AtomicU32::new(u32::MAX);
static PENDING_SAVELOAD_DIRTY: AtomicBool = AtomicBool::new(false);
static SAVELOAD_GENERATION: AtomicU64 = AtomicU64::new(0);
static SAVELOAD_MODE_KNOWN: AtomicBool = AtomicBool::new(false);
static SAVELOAD_REFRESH: Mutex<SaveLoadRefreshStage> = Mutex::new(SaveLoadRefreshStage::Idle);
static SAVELOAD_VISIBLE_FLASH_FRAMES: AtomicU32 = AtomicU32::new(0);
static SAVELOAD_T_CLICK_MS: AtomicU64 = AtomicU64::new(0);
static SAVELOAD_T_ATTACH_MS: AtomicU64 = AtomicU64::new(0);
static SAVELOAD_T_VM_REG_MS: AtomicU64 = AtomicU64::new(0);
static SAVELOAD_T_SET_MODE_MS: AtomicU64 = AtomicU64::new(0);
static SAVELOAD_T_READY_MS: AtomicU64 = AtomicU64::new(0);
static SAVELOAD_LIFETIME: Mutex<()> = Mutex::new(());
static HELP_CUSTOM_MODE: AtomicBool = AtomicBool::new(false);
static LAST_HELP_HIDDEN_STATE: AtomicU32 = AtomicU32::new(u32::MAX);
static PENDING_HELP_DIRTY: AtomicBool = AtomicBool::new(false);
static HELP_PAGE_PTR: AtomicUsize = AtomicUsize::new(0);
static HELP_PAGE_ACTIVE: AtomicBool = AtomicBool::new(false);
static HELP_VM_PTR: AtomicUsize = AtomicUsize::new(0);
static HELP_VM_SNAPSHOT: Mutex<Option<HelpSnapshot>> = Mutex::new(None);
static PACK_HAS_PHOTO_HOOK: AtomicBool = AtomicBool::new(false);
static PHOTO_CUSTOM_MODE: AtomicBool = AtomicBool::new(false);
static LAST_PHOTO_HIDDEN_STATE: AtomicU32 = AtomicU32::new(u32::MAX);
static PENDING_PHOTO_DIRTY: AtomicBool = AtomicBool::new(false);
static PHOTO_PAGE_PTR: AtomicUsize = AtomicUsize::new(0);
static PHOTO_PAGE_ACTIVE: AtomicBool = AtomicBool::new(false);
static SETTINGS_PAGE_PTR: AtomicUsize = AtomicUsize::new(0);
static SUBPAGE_COUNT: AtomicU32 = AtomicU32::new(0);

static MOD_ENABLED: AtomicBool = AtomicBool::new(true);
static REPLACE_ESC_MENU: AtomicBool = AtomicBool::new(true);
static MODULAR_HUD_HIDE_VANILLA: AtomicBool = AtomicBool::new(true);
static TINT_ENABLED: AtomicBool = AtomicBool::new(false);
static BG_CXFORM_ABGR: AtomicU32 = AtomicU32::new(0xFFFF_FFFF);
static ACCENT_CXFORM_ABGR: AtomicU32 = AtomicU32::new(0xFFFF_FFFF);
static DIRECT_ACCENT_ABGR: AtomicU32 = AtomicU32::new(0xFFFF_FFFF);

static ACTIVE_LAYOUT: Mutex<Vec<HudElementLayout>> = Mutex::new(Vec::new());
static DISCOVERED_MOVIES: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static TRACKED_NODES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
static ATTACHED_PAGES: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
static TEXT_CACHE: Mutex<Option<HashMap<u32, String>>> = Mutex::new(None);
static CONVERTER_CACHE: Mutex<Option<HashMap<(u32, u8, u32), Option<String>>>> = Mutex::new(None);

pub(crate) fn safe_read_bytes(addr: usize, out: &mut [u8]) -> bool {
    addr >= 0x10000 && READER.read().unwrap_or_else(|e| e.into_inner())
        .as_ref().is_some_and(|read| read(addr, out))
}

fn read_u32(addr: usize) -> Option<u32> {
    let mut buf = [0u8; 4];
    safe_read_bytes(addr, &mut buf).then(|| u32::from_le_bytes(buf))
}

fn read_u64(addr: usize) -> Option<u64> {
    let mut buf = [0u8; 8];
    safe_read_bytes(addr, &mut buf).then(|| u64::from_le_bytes(buf))
}

fn read_usize(addr: usize) -> Option<usize> {
    read_u64(addr).map(|v| v as usize)
}

fn rva_if_image(ptr: usize) -> Option<usize> {
    let base = GAME_BASE.load(Ordering::Relaxed);
    let size = IMAGE_SIZE.load(Ordering::Relaxed);
    if base != 0 && ptr >= base && ptr < base.saturating_add(size) {
        Some(ptr - base)
    } else {
        None
    }
}

pub(crate) fn monotonic_ms() -> u64 {
    let epoch = MONOTONIC_EPOCH.get_or_init(Instant::now);
    epoch.elapsed().as_millis() as u64
}

fn match_ancestor(node: usize, target_a: usize, target_b: usize) -> Option<usize> {
    if target_a < 0x10000 && target_b < 0x10000 {
        return None;
    }
    let mut cur = node;
    for _ in 0..8 {
        if cur < 0x10000 {
            return None;
        }
        if target_a >= 0x10000 && cur == target_a {
            return Some(target_a);
        }
        if target_b >= 0x10000 && cur == target_b {
            return Some(target_b);
        }
        let Some(parent) = read_usize(cur + 0x70) else {
            return None;
        };
        if parent == cur {
            return None;
        }
        cur = parent;
    }
    None
}

fn match_ancestor_3(
    node: usize,
    target_a: usize,
    target_b: usize,
    target_c: usize,
) -> Option<usize> {
    if target_a < 0x10000 && target_b < 0x10000 && target_c < 0x10000 {
        return None;
    }
    let mut cur = node;
    for _ in 0..8 {
        if cur < 0x10000 {
            return None;
        }
        if target_a >= 0x10000 && cur == target_a {
            return Some(target_a);
        }
        if target_b >= 0x10000 && cur == target_b {
            return Some(target_b);
        }
        if target_c >= 0x10000 && cur == target_c {
            return Some(target_c);
        }
        let Some(parent) = read_usize(cur + 0x70) else {
            return None;
        };
        if parent == cur {
            return None;
        }
        cur = parent;
    }
    None
}

/// Sets the desired normalized radio volume (`0.0..=1.0`), or `None` to leave stock loudness.
pub fn set_radio_volume_override(vol: Option<f32>) {
    let bits = vol.map_or(u32::MAX, |v| v.clamp(0.0, 1.0).to_bits());
    RADIO_VOL_OVERRIDE_BITS.store(bits, Ordering::Release);
}

/// Converts normalized radio volume (`0.0..=1.0`) to dB attenuation relative to stock car
/// MEDIUM (`0.75 -> 0.0 dB`).
pub fn radio_volume_gain_db(vol: f32) -> f32 {
    let v = vol.clamp(0.0, 1.0);
    if v <= 0.005 {
        -100.0
    } else {
        (20.0 * (v / 0.75).log10()).clamp(-48.0, 6.0)
    }
}

/// Pre-boot entry callback on `LEVEL_SETTER` (`0x4E6_3040`): adjusts the inside channel level
/// (`xmm1` in dB) for car seat & headphones radio playback when called from `0x42_B9A1`.
fn hk_radio_level_before(regs: &mut Regs) {
    guard_detour(|| hk_radio_level_before_inner(regs))
}

fn hk_radio_level_before_inner(regs: &mut Regs) {
    if !MOD_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let base = GAME_BASE.load(Ordering::Relaxed);
    if base == 0 || regs.ret as usize != base.wrapping_add(RADIO_INSIDE_RETURN_RVA) {
        return;
    }
    RADIO_LEVEL_CALLS.fetch_add(1, Ordering::Relaxed);
    let cur_db = regs.xmm_f32(1);
    let override_bits = RADIO_VOL_OVERRIDE_BITS.load(Ordering::Acquire);
    if override_bits != u32::MAX && cur_db.is_finite() {
        let gain = radio_volume_gain_db(f32::from_bits(override_bits));
        let new_db = (cur_db + gain).clamp(-120.0, 12.0);
        regs.set_xmm_f32(1, new_db);
        RADIO_LEVEL_LAST_DB_BITS.store(new_db.to_bits(), Ordering::Relaxed);
    } else {
        RADIO_LEVEL_LAST_DB_BITS.store(cur_db.to_bits(), Ordering::Relaxed);
    }
}

fn minimap_move_target() -> usize {
    let wrapper = MINIMAP_WRAPPER_PTR.load(Ordering::Acquire);
    if wrapper >= 0x10000 {
        wrapper
    } else {
        HUD_MINIMAP_QUAD_PTR.load(Ordering::Acquire)
    }
}

fn node_supports_sync_transform(mem: Memory, node: usize) -> bool {
    if node < 0x10000 {
        return false;
    }
    let disp_d0 = unsafe { mem.read_val::<usize>(node + 0xD0) }.unwrap_or(0);
    if disp_d0 < 0x10000 {
        return false;
    }
    let f148 = unsafe { mem.read_val::<u32>(node + 0x148) }.unwrap_or(0);
    // `0x14530e200` is `bt ecx, 0xa; setae al` (returns true when bit 10 `0x400` is CLEAR).
    if (f148 & 0x400) != 0 {
        return false;
    }
    let Some([w, h]) = read_f32_pair(node + 0x118) else {
        return false;
    };
    if !(w > 40.0 && h > 40.0 && w < 1800.0 && h < 1400.0) {
        return false;
    }
    let Some(vt) = (unsafe { mem.read_val::<usize>(node) }).filter(|&p| p >= 0x10000) else {
        return false;
    };
    let vt_f8 = unsafe { mem.read_val::<usize>(vt + 0xF8) }.and_then(rva_if_image);
    matches!(vt_f8, Some(FN_SYNC_VT_MINIMAP_RVA) | Some(FN_SYNC_VT_QUAD_RVA))
}

fn mark_scene_slot_dirty(scene: usize, hint_slot: usize, node: usize, node_bits: u32) {
    let count = read_u32(scene + FWUI_SCENE_NODE_COUNT_OFF).unwrap_or(0) as usize;
    let nodes_arr = read_usize(scene + FWUI_SCENE_NODES_ARR_OFF).unwrap_or(0);
    let flags_arr = read_usize(scene + FWUI_SCENE_FLAGS_ARR_OFF).unwrap_or(0);
    if count == 0 || nodes_arr < 0x10000 || flags_arr < 0x10000 {
        return;
    }
    let slot = if hint_slot < count && read_usize(nodes_arr + hint_slot * 8) == Some(node) {
        hint_slot
    } else {
        let mut found = None;
        for i in 0..count.min(4096) {
            if read_usize(nodes_arr + i * 8) == Some(node) {
                found = Some(i);
                break;
            }
        }
        let Some(s) = found else {
            return;
        };
        s
    };
    unsafe {
        let dirty_ptr = (node + 0x14C) as *mut u32;
        let cur = std::ptr::read_volatile(dirty_ptr);
        std::ptr::write_volatile(dirty_ptr, cur | node_bits);
        let flag_ptr = (flags_arr + slot) as *mut u8;
        let f = std::ptr::read_volatile(flag_ptr);
        std::ptr::write_volatile(flag_ptr, (f & !0x04) | 0x02);
    }
}

fn active_custom_menu_flags() -> (bool, bool, bool, bool, bool) {
    let custom_pause = REPLACE_ESC_MENU.load(Ordering::Acquire) && is_pause_root_active_fast();
    let custom_game = GAME_CUSTOM_MODE.load(Ordering::Acquire)
        && REPLACE_ESC_MENU.load(Ordering::Acquire)
        && game_interactive();
    let custom_settings = (if SETTINGS_IS_PENGVIN.load(Ordering::Acquire) {
        PENGVIN_CUSTOM_MODE.load(Ordering::Acquire)
    } else {
        SETTINGS_CUSTOM_MODE.load(Ordering::Acquire)
    }) && SETTINGS_PAGE_PTR.load(Ordering::Acquire) != 0
        && SUBPAGE_COUNT.load(Ordering::Acquire) <= 1;
    let custom_help = HELP_CUSTOM_MODE.load(Ordering::Acquire)
        && HELP_PAGE_ACTIVE.load(Ordering::Acquire)
        && HELP_PAGE_PTR.load(Ordering::Acquire) != 0;
    let custom_saveload = SAVELOAD_CUSTOM_MODE.load(Ordering::Acquire)
        && SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire)
        && SAVELOAD_PAGE_PTR.load(Ordering::Acquire) != 0;
    (custom_pause, custom_game, custom_settings, custom_help, custom_saveload)
}

fn pause_hidden_under_custom_alert(
    alert_custom: bool,
    replace_esc: bool,
    pause_page: usize,
    settings_page: usize,
    help_active: bool,
    saveload_active: bool,
    photo_active: bool,
) -> bool {
    alert_custom
        && replace_esc
        && pause_page != 0
        && settings_page == 0
        && !help_active
        && !saveload_active
        && !photo_active
}

fn should_hide_pause_app(
    mod_enabled: bool,
    replace_esc: bool,
    pause_page: usize,
    map_open: bool,
    custom_pause_active: bool,
    custom_game_active: bool,
    custom_submenu_covering: bool,
    curtain_active: bool,
    hidden_under_custom_alert: bool,
) -> bool {
    if !mod_enabled || !replace_esc || pause_page == 0 || map_open {
        return false;
    }
    // Do NOT hide on bare PAUSE_YIELDING: DrawerState::Unknown/Covered also sets yielding,
    // so stock Pause must remain visible if no custom screen or transition curtain owns the view.
    custom_pause_active
        || custom_game_active
        || custom_submenu_covering
        || curtain_active
        || hidden_under_custom_alert
}

fn pause_app_hidden_now() -> bool {
    let (custom_pause, custom_game, custom_settings, custom_help, custom_saveload) =
        active_custom_menu_flags();
    let alert_custom = alert_custom_active();
    should_hide_pause_app(
        MOD_ENABLED.load(Ordering::Relaxed),
        REPLACE_ESC_MENU.load(Ordering::Acquire),
        PAUSE_PAGE_PTR.load(Ordering::Acquire),
        transitions::map_open(),
        custom_pause,
        custom_game,
        custom_settings || custom_help || custom_saveload || photo_custom_active(),
        transitions::curtain_active(),
        pause_hidden_under_custom_alert(
            alert_custom,
            REPLACE_ESC_MENU.load(Ordering::Acquire),
            PAUSE_PAGE_PTR.load(Ordering::Acquire),
            SETTINGS_PAGE_PTR.load(Ordering::Acquire),
            HELP_PAGE_ACTIVE.load(Ordering::Acquire),
            SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire),
            PHOTO_PAGE_ACTIVE.load(Ordering::Acquire),
        ),
    ) || transitions::closing_active()
}

fn alert_custom_active() -> bool {
    ALERT_CUSTOM_MODE.load(Ordering::Acquire) && ALERT_ACTIVE.load(Ordering::Acquire)
}

fn photo_custom_active() -> bool {
    PHOTO_CUSTOM_MODE.load(Ordering::Acquire)
        && PHOTO_PAGE_ACTIVE.load(Ordering::Acquire)
        && PHOTO_PAGE_PTR.load(Ordering::Acquire) != 0
}

fn update_photo_visibility(hidden: bool) {
    PHOTO_CUSTOM_MODE.store(hidden, Ordering::Release);
    if LAST_PHOTO_HIDDEN_STATE.swap(u32::from(hidden), Ordering::AcqRel) != u32::from(hidden) {
        PENDING_PHOTO_DIRTY.store(true, Ordering::Release);
        PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
    }
}

fn node_has_ancestor_id_with(
    mut node: usize,
    target_id: u64,
    mut read: impl FnMut(usize) -> Option<(u64, usize)>,
) -> bool {
    let mut visited = [0; 11];
    for hop in 0..visited.len() {
        if node < 0x10000 || visited[..hop].contains(&node) {
            break;
        }
        visited[hop] = node;
        let Some((id, parent)) = read(node) else {
            break;
        };
        if id == target_id {
            return true;
        }
        node = parent;
    }
    false
}

fn node_has_ancestor_id(node: usize, target_id: u64) -> bool {
    node_has_ancestor_id_with(node, target_id, |cur| {
        Some((read_u64(cur + 0x80)?, read_usize(cur + 0x70).unwrap_or(0)))
    })
}

fn prompts_hidden_now() -> bool {
    if ALERT_ACTIVE.load(Ordering::Acquire) {
        return ALERT_CUSTOM_MODE.load(Ordering::Acquire);
    }
    let (custom_pause, custom_game, custom_settings, custom_help, custom_saveload) =
        active_custom_menu_flags();
    HIDE_STOCK_PROMPTS_BAR.load(Ordering::Acquire)
        || custom_pause
        || custom_game
        || custom_settings
        || custom_saveload
        || custom_help
        || photo_custom_active()
}

fn mark_app_nodes_dirty(
    scene: usize,
    nodes_arr: usize,
    node_count: usize,
    app_hash: u32,
    flags: u32,
) -> bool {
    if nodes_arr < 0x10000 {
        return false;
    }
    let root_id = read_usize(nodes_arr)
        .filter(|&p| p >= 0x10000)
        .and_then(|r| read_u64(r + 0x80))
        .unwrap_or(0);
    if root_id as u32 != app_hash {
        return false;
    }
    for i in 0..node_count {
        let Some(node) = read_usize(nodes_arr + i * 8).filter(|&p| p >= 0x10000) else {
            continue;
        };
        if read_u64(node + 0x80).unwrap_or(0) as u32 == app_hash {
            mark_scene_slot_dirty(scene, i, node, flags);
        }
    }
    true
}

/// UI-thread chained detour on `fwuiScene` tree update (`0x530_D5E0`).
/// Executes ALL `SetVisible` and node-dirty mutations strictly on the UI thread to prevent
/// cross-thread corruption/crashes when toggling `Top-Bar ESC`, `Custom Settings`, or `HUD`.
unsafe extern "win64" fn hk_scene_tree_update(scene: usize) {
    guard_detour(|| unsafe { hk_scene_tree_update_inner(scene) })
}

unsafe fn hk_scene_tree_update_inner(scene: usize) {
    SCENE_TREE_CALLS.fetch_add(1, Ordering::Relaxed);
    let orig_addr = ORIG_SCENE_TREE.load(Ordering::Acquire);
    let mut restore = None;
    if scene > 0x10000 {
        let node_count = read_u32(scene + FWUI_SCENE_NODE_COUNT_OFF)
            .unwrap_or(0)
            .min(4096) as usize;
        let nodes_arr = read_usize(scene + FWUI_SCENE_NODES_ARR_OFF).unwrap_or(0);

        // A cached manager scene can coexist with the notification scene. Each
        // needs its own dirty pass on both hide and restore.
        if (PENDING_ALERT_DIRTY.load(Ordering::Acquire)
            || PENDING_PHOTO_EXIT_DIRTY.load(Ordering::Acquire))
            && node_count != 0 && nodes_arr >= 0x10000
            && let Some(root) = read_usize(nodes_arr).filter(|&p| p >= 0x10000)
            && let Some(app) = read_u32(root + 0x80)
        {
            let pending = match app {
                ALERT_APP_HASH => Some(&PENDING_ALERT_DIRTY),
                PHOTO_EXIT_APP_HASH => Some(&PENDING_PHOTO_EXIT_DIRTY),
                _ => None,
            };
            if let Some(flag) = pending
                && flag.swap(false, Ordering::AcqRel)
                && !mark_app_nodes_dirty(scene, nodes_arr, node_count, app, 0x1E)
            {
                flag.store(true, Ordering::Release);
            }
        }

        // Claim before marking so a concurrent transition can request another pass.
        if nodes_arr >= 0x10000 && PENDING_PAUSE_VIS_SYNC.swap(false, Ordering::AcqRel) {
            let pause_page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
            if pause_page >= 0x10000 {
                // Alpha-hide/unhide via `hk_update_color` (never call `SetVisible(0)`, which
                // disables `FocusController` and breaks re-showing the stock Pause sidebar).
                let mut has_pause_nodes = false;
                for i in 0..node_count {
                    let Some(node) = read_usize(nodes_arr + i * 8).filter(|&p| p >= 0x10000) else {
                        continue;
                    };
                    if read_u64(node + 0x80).unwrap_or(0) as u32 == PAUSE_APP_HASH {
                        has_pause_nodes = true;
                        mark_scene_slot_dirty(scene, i, node, 0x1E);
                    }
                }
                if !has_pause_nodes {
                    PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
                }
            }
        }

        for (pending, page_ptr, app_hash, flags) in [
            (&PENDING_HELP_DIRTY, &HELP_PAGE_PTR, HELP_APP_HASH, 0x1E),
            (
                &PENDING_SAVELOAD_DIRTY,
                &SAVELOAD_PAGE_PTR,
                SAVELOAD_APP_HASH,
                0x1E,
            ),
            (&PENDING_PHOTO_DIRTY, &PHOTO_PAGE_PTR, PHOTO_APP_HASH, 0x1E),
        ] {
            if pending.load(Ordering::Acquire) && nodes_arr >= 0x10000 {
                let page = page_ptr.load(Ordering::Acquire);
                if page == 0 {
                    pending.store(false, Ordering::Release);
                } else if page >= 0x10000
                    && (0..node_count).any(|i| read_usize(nodes_arr + i * 8) == Some(page))
                    && pending.swap(false, Ordering::AcqRel)
                {
                    for i in 0..node_count {
                        if let Some(node) = read_usize(nodes_arr + i * 8).filter(|&p| p >= 0x10000)
                            && read_u64(node + 0x80).map(|id| id as u32) == Some(app_hash)
                        {
                            mark_scene_slot_dirty(scene, i, node, flags);
                        }
                    }
                }
            }
        }

        if PENDING_SETTINGS_DIRTY.load(Ordering::Acquire) && nodes_arr >= 0x10000 {
            let settings_page = SETTINGS_PAGE_PTR.load(Ordering::Acquire);
            if settings_page >= 0x10000 {
                let mut owns_settings = false;
                for i in 0..node_count {
                    if read_usize(nodes_arr + i * 8) == Some(settings_page) {
                        owns_settings = true;
                        break;
                    }
                }
                if owns_settings {
                    PENDING_SETTINGS_DIRTY.store(false, Ordering::Release);
                    for i in 0..node_count {
                        let Some(node) = read_usize(nodes_arr + i * 8).filter(|&p| p >= 0x10000)
                        else {
                            continue;
                        };
                        if read_u64(node + 0x80).unwrap_or(0) as u32 == SETTINGS_APP_HASH {
                            mark_scene_slot_dirty(scene, i, node, 0x1E);
                        }
                    }
                }
            } else {
                PENDING_SETTINGS_DIRTY.store(false, Ordering::Release);
            }
        }

        if nodes_arr >= 0x10000 {
            let root_id = read_usize(nodes_arr)
                .filter(|&p| p >= 0x10000)
                .and_then(|r| read_u64(r + 0x80))
                .unwrap_or(0);
            if root_id as u32 == HUD_QUICK_SELECT_HASH {
                let frame = artwork_frame();
                let owned = frame.owner != QuickSelectOwner::Native;
                if owned {
                    let mut any_visible = false;
                    let limit = node_count.min(2048);
                    for i in 1..limit {
                        let Some(node) = read_usize(nodes_arr + i * 8).filter(|&p| p >= 0x10000) else {
                            continue;
                        };
                        let Some(vt_rva) = read_usize(node).and_then(rva_if_image) else {
                            continue;
                        };
                        let is_qs_child = match vt_rva {
                            RVA_FWUI_IMAGE_VT => matches!(read_u32(node + 0x134), Some(0xBC32_6DFD | 0xFDFA_48E7)),
                            RVA_FWUI_LIST_VT => read_u32(node + 0x134) == Some(RADIO_CAROUSEL_LIST_NAME),
                            _ => false,
                        };
                        if !is_qs_child {
                            continue;
                        }
                        let mut vis = [0u8; 1];
                        if !safe_read_bytes(node + 0x155, &mut vis) || vis[0] != 1 {
                            continue;
                        }
                        if let Some(parent) = read_usize(node + 0x70).filter(|&p| p >= 0x10000) {
                            let mut pvis = [0u8; 1];
                            if !safe_read_bytes(parent + 0x155, &mut pvis) || pvis[0] != 1 {
                                continue;
                            }
                        }
                        any_visible = true;
                        break;
                    }
                    if any_visible {
                        QS_CHILDREN_VISIBLE_MS.store(monotonic_ms(), Ordering::Release);
                    }
                }
                if PENDING_QUICK_SELECT_DIRTY.swap(false, Ordering::AcqRel) || owned {
                    mark_app_nodes_dirty(scene, nodes_arr, node_count, HUD_QUICK_SELECT_HASH, 0x5E);
                }
            }
        }

        let gameplay_unblocked = PAUSE_PAGE_PTR.load(Ordering::Acquire) == 0
            && SETTINGS_PAGE_PTR.load(Ordering::Acquire) == 0
            && SUBPAGE_COUNT.load(Ordering::Acquire) == 0;

        let prompts_hidden = prompts_hidden_now();
        if !prompts_hidden && PROMPTS_RESTORE_TICKS.load(Ordering::Acquire) != 0
            && PROMPTS_RESTORE_TICKS.swap(0, Ordering::AcqRel) != 0
        {
            PROMPTS_RESTORE.request();
        }
        if !prompts_hidden
            && let Some(token) = PROMPTS_RESTORE.pending()
            && nodes_arr >= 0x10000
        {
            let root_id = read_usize(nodes_arr)
                .filter(|&p| p >= 0x10000)
                .and_then(|r| read_u64(r + 0x80))
                .unwrap_or(0);
            if root_id as u32 == PROMPTS_BAR_APP_HASH {
                for i in 0..node_count {
                    let Some(node) = read_usize(nodes_arr + i * 8).filter(|&p| p >= 0x10000)
                    else {
                        continue;
                    };
                    if read_u64(node + 0x80).unwrap_or(0) as u32 == PROMPTS_BAR_APP_HASH {
                        mark_scene_slot_dirty(scene, i, node, 0x1E);
                        if read_u32(node + 0x148).unwrap_or(1) & 1 == 0 {
                            restore = Some((&PROMPTS_RESTORE, token, node));
                        }
                    }
                }
            }
        } else if prompts_hidden && nodes_arr >= 0x10000 {
            // Keep transform + color dirty on hidden prompts so black text drop-shadows stay off-screen.
            mark_app_nodes_dirty(scene, nodes_arr, node_count, PROMPTS_BAR_APP_HASH, 0x1E);
        }

        if scene == MINIMAP_SCENE_PTR.load(Ordering::Acquire) && nodes_arr >= 0x10000 {
            if gameplay_unblocked && let Some(token) = HUD_RESTORE.pending() {
                let vitals_bars = HUD_VITALS_BARS_PTR.load(Ordering::Acquire);
                let weapon_ammo = HUD_WEAPON_AMMO_PTR.load(Ordering::Acquire);
                let money_grid = HUD_MONEY_GRID_PTR.load(Ordering::Acquire);
                let wanted_stars = HUD_WANTED_STARS_PTR.load(Ordering::Acquire);
                let vitals_quad = HUD_VITALS_PTR.load(Ordering::Acquire);
                for i in 0..node_count {
                    let Some(node) = read_usize(nodes_arr + i * 8).filter(|&p| p >= 0x10000) else {
                        continue;
                    };
                    if match_ancestor_3(node, vitals_bars, weapon_ammo, money_grid).is_some()
                        || match_ancestor(node, wanted_stars, vitals_quad).is_some()
                    {
                        mark_scene_slot_dirty(scene, i, node, 0x10);
                        // SceneTreeUpdate_Node @ 0x14530d66a skips inactive nodes.
                        if read_u32(node + 0x148).unwrap_or(1) & 1 == 0 {
                            restore = Some((&HUD_RESTORE, token, node));
                        }
                    }
                }
            }
            if PENDING_MINIMAP_DIRTY.swap(false, Ordering::AcqRel) {
                let target = minimap_move_target();
                let slot = if MINIMAP_WRAPPER_PTR.load(Ordering::Acquire) >= 0x10000 {
                    MINIMAP_WRAPPER_SLOT.load(Ordering::Acquire) as usize
                } else {
                    HUD_MINIMAP_QUAD_SLOT.load(Ordering::Acquire) as usize
                };
                if target >= 0x10000 {
                    mark_scene_slot_dirty(scene, slot, target, 0x4E);
                }
                let tl_ptr = HUD_VITALS_PTR.load(Ordering::Acquire);
                let tl_slot = HUD_VITALS_SLOT.load(Ordering::Acquire) as usize;
                if tl_ptr >= 0x10000 {
                    mark_scene_slot_dirty(scene, tl_slot, tl_ptr, 0x4E);
                }
                let tr_ptr = HUD_TOP_RIGHT_PTR.load(Ordering::Acquire);
                let tr_slot = HUD_TOP_RIGHT_SLOT.load(Ordering::Acquire) as usize;
                if tr_ptr >= 0x10000 {
                    mark_scene_slot_dirty(scene, tr_slot, tr_ptr, 0x4E);
                }
                let calls_ptr = HUD_CALLS_TARGET_PTR.load(Ordering::Acquire);
                let calls_slot = HUD_CALLS_TARGET_SLOT.load(Ordering::Acquire) as usize;
                if calls_ptr >= 0x10000 {
                    mark_scene_slot_dirty(scene, calls_slot, calls_ptr, 0x4E);
                }
                if let Ok(sms_list) = HUD_SMS_NODES.try_lock() {
                    for &(ptr, s) in sms_list.iter() {
                        if ptr >= 0x10000 {
                            mark_scene_slot_dirty(scene, s, ptr, 0x4E);
                        }
                    }
                }
            }
        }
    }

    if orig_addr != 0 {
        let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(orig_addr) };
        orig(scene);
        if let Some((request, token, node)) = restore {
            // ABI verified 0x14530d832: consumed color dirtiness clears +0x14c bit 0x10.
            if read_u32(node + 0x14c).is_some_and(|bits| bits & 0x10 == 0) {
                request.acknowledge(token);
            }
        }
    }
}

fn pause_uncovered() -> bool {
    transitions::uncovered_pause()
        && !ALERT_ACTIVE.load(Ordering::Acquire)
        && SETTINGS_PAGE_PTR.load(Ordering::Acquire) == 0
        && !SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire)
        && !HELP_PAGE_ACTIVE.load(Ordering::Acquire)
        && !PHOTO_PAGE_ACTIVE.load(Ordering::Acquire)
}

fn is_pause_root_active_fast() -> bool {
    pause_uncovered()
        && !PAUSE_YIELDING.load(Ordering::Acquire)
        && !PAUSE_SUBDRAWER_ACTIVE.load(Ordering::Acquire)
}

fn game_interactive() -> bool {
    pause_uncovered()
        && !PAUSE_YIELDING.load(Ordering::Acquire)
        && PAUSE_SUBDRAWER_ACTIVE.load(Ordering::Acquire)
}

fn record_movie_hash(hash: u32) {
    if hash == 0 {
        return;
    }
    if let Ok(mut list) = DISCOVERED_MOVIES.try_lock()
        && !list.contains(&hash)
        && list.len() < 32
    {
        list.push(hash);
    }
}

fn track_node(node: usize, vt_rva: usize) {
    if let Ok(mut list) = TRACKED_NODES.try_lock()
        && !list.iter().any(|e| e.0 == node)
    {
        if list.len() >= 96 {
            list.remove(0);
        }
        list.push((node, vt_rva));
    }
}

fn movie_hash_for(movie: usize) -> Option<u32> {
    let base = GAME_BASE.load(Ordering::Relaxed);
    if base == 0 || movie < 0x10000 {
        return None;
    }
    for i in 0..MOVIE_SLOTS {
        let Some(wrapper) = read_usize(base + MOVIE_TABLE_RVA + i * MOVIE_REC) else {
            continue;
        };
        if wrapper < 0x10000 || read_usize(wrapper) != Some(base + WRAPPER_VT_RVA) {
            continue;
        }
        if read_usize(wrapper + 0xC0) == Some(movie) {
            let fe = read_usize(wrapper + 0xB0).unwrap_or(0);
            if fe > 0x10000 {
                let hash = read_u32(fe).unwrap_or(0);
                record_movie_hash(hash);
                return Some(hash);
            }
        }
    }
    None
}

unsafe extern "win64" fn hk_set_viewport(movie: usize, vp_ptr: *const SfViewport) {
    guard_detour(|| unsafe { hk_set_viewport_inner(movie, vp_ptr) })
}

unsafe fn hk_set_viewport_inner(movie: usize, vp_ptr: *const SfViewport) {
    SET_VIEWPORT_CALLS.fetch_add(1, Ordering::Relaxed);
    let orig_addr = ORIG_SET_VIEWPORT.load(Ordering::Acquire);
    if orig_addr == 0 {
        return;
    }
    let orig: extern "win64" fn(usize, *const SfViewport) = unsafe { std::mem::transmute(orig_addr) };

    if MOD_ENABLED.load(Ordering::Relaxed) && !vp_ptr.is_null() {
        let hash = movie_hash_for(movie);
        if let Some(hash) = hash
            && let Ok(layout) = ACTIVE_LAYOUT.try_lock()
            && let Some(elem) = layout.iter().find(|e| {
                matches!(e.target, crate::layout::ElementTarget::ScaleformMovie { hash: h } if h == hash)
            })
            && elem.is_modified()
        {
            let pivot_norm = if hash == crate::layout::HASH_MINIMAP {
                if minimap_move_target() >= 0x10000 {
                    // Handled directly via `MINIMAP_WRAPPER_PTR` (or quad fallback) in
                    // `SyncTransform`; skip Scaleform shift so the minimap isn't double-offset.
                    drop(layout);
                    orig(movie, vp_ptr);
                    return;
                }
                LAST_MINIMAP_STAGE_RECT.try_lock().ok().and_then(|g| {
                    g.map(|r| [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5])
                })
            } else {
                None
            };
            SET_VIEWPORT_MODIFIED.fetch_add(1, Ordering::Relaxed);
            let vp = transform_sf_viewport(unsafe { *vp_ptr }, elem, pivot_norm);
            drop(layout);
            orig(movie, &vp);
            return;
        }
    }

    orig(movie, vp_ptr);
}

fn read_f32_pair(addr: usize) -> Option<[f32; 2]> {
    let mut buf = [0u8; 8];
    if !safe_read_bytes(addr, &mut buf) {
        return None;
    }
    let a = f32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let b = f32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    (a.is_finite() && b.is_finite()).then_some([a, b])
}

unsafe extern "win64" fn hk_sync_transform(node: usize, disp: usize, flag: u8) {
    guard_detour(|| unsafe { hk_sync_transform_inner(node, disp, flag) })
}

unsafe fn hk_sync_transform_inner(node: usize, disp: usize, flag: u8) {
    let orig_addr = ORIG_SYNC_TRANSFORM.load(Ordering::Acquire);
    if orig_addr == 0 {
        return;
    }
    let orig: extern "win64" fn(usize, usize, u8) = unsafe { std::mem::transmute(orig_addr) };

    if node > 0x10000 {
        let node_app = read_u64(node + 0x80).unwrap_or(0) as u32;
        // Never hold the publication lock across an engine callback.
        let anchor = (node_app == HUD_QUICK_SELECT_HASH && MOD_ENABLED.load(Ordering::Relaxed))
            .then(|| artwork_frame().anchor(node)).flatten();
        if let Some(anchor) = anchor.filter(|a| !a.keep_native_transform) {
            if let (Some([orig_x, orig_y]), Some([orig_w, orig_h]), Some([orig_sx, orig_sy])) = (
                read_f32_pair(node + 0x120),
                read_f32_pair(node + 0x118),
                read_f32_pair(node + 0x110),
            ) {
                let (mut stage_w, mut stage_h) = (3840.0_f32, 2160.0_f32);
                let mut cur = node;
                for _ in 0..16 {
                    let Some(parent) = read_usize(cur + 0x70) else {
                        break;
                    };
                    if parent <= 0x10000 || parent == cur {
                        break;
                    }
                    if let Some([rw, rh]) = read_f32_pair(parent + 0x118)
                        && rw >= 640.0
                        && rh >= 360.0
                    {
                        stage_w = rw;
                        stage_h = rh;
                    }
                    cur = parent;
                }
                let dst_x = anchor.dest.x * stage_w;
                let dst_y = anchor.dest.y * stage_h;
                let dst_w = (anchor.dest.w * stage_w).max(8.0);
                let dst_h = (anchor.dest.h * stage_h).max(8.0);
                let fit = (dst_w / orig_w.max(1.0))
                    .min(dst_h / orig_h.max(1.0))
                    .clamp(0.15, 2.5);
                let new_w = orig_w * fit;
                let new_h = orig_h * fit;
                let new_x = dst_x + (dst_w - new_w) * 0.5;
                let new_y = dst_y + (dst_h - new_h) * 0.5;
                let new_sx = orig_sx * fit;
                let new_sy = orig_sy * fit;

                let pos_ptr = (node + 0x120) as *mut f32;
                let scale_ptr = (node + 0x110) as *mut f32;
                let dirty_ptr = (node + 0x14C) as *mut u32;
                unsafe {
                    std::ptr::write_volatile(pos_ptr, new_x);
                    std::ptr::write_volatile(pos_ptr.add(1), new_y);
                    std::ptr::write_volatile(scale_ptr, new_sx);
                    std::ptr::write_volatile(scale_ptr.add(1), new_sy);
                    let d = std::ptr::read_volatile(dirty_ptr);
                    std::ptr::write_volatile(dirty_ptr, d | 0x0E);
                }
                orig(node, disp, flag);
                unsafe {
                    std::ptr::write_volatile(pos_ptr, orig_x);
                    std::ptr::write_volatile(pos_ptr.add(1), orig_y);
                    std::ptr::write_volatile(scale_ptr, orig_sx);
                    std::ptr::write_volatile(scale_ptr.add(1), orig_sy);
                }
                return;
            }
        }

        // Move suppressed fwuiText nodes off-screen so
        // dark outline/drop-shadow strokes cannot bleed through zero-alpha color overrides.
        let menu_flags = active_custom_menu_flags();
        let hide_text_offscreen = MOD_ENABLED.load(Ordering::Relaxed)
            && read_usize(node).and_then(rva_if_image) == Some(VT_FWUI_TEXT_RVA)
            && ((node_app == HUD_QUICK_SELECT_HASH
                && artwork_frame().owner != QuickSelectOwner::Native)
                || (prompts_hidden_now() && node_app == PROMPTS_BAR_APP_HASH)
                || (node_app == PAUSE_APP_HASH && pause_app_hidden_now())
                || (node_app == SETTINGS_APP_HASH && menu_flags.2)
                || (node_app == HELP_APP_HASH && menu_flags.3)
                || (node_app == SAVELOAD_APP_HASH && menu_flags.4)
                || (alert_custom_active() && matches!(node_app, ALERT_APP_HASH | PHOTO_EXIT_APP_HASH))
                || (photo_custom_active() && node_app == PHOTO_APP_HASH
                    && !node_has_ancestor_id(node, PHOTO_GRID_OVERLAY_ID)));
        if hide_text_offscreen && let Some([orig_x, orig_y]) = read_f32_pair(node + 0x120) {
            let pos_ptr = (node + 0x120) as *mut f32;
            let dirty_ptr = (node + 0x14C) as *mut u32;
            unsafe {
                std::ptr::write_volatile(pos_ptr, orig_x + 8000.0);
                std::ptr::write_volatile(pos_ptr.add(1), orig_y + 8000.0);
                let d = std::ptr::read_volatile(dirty_ptr);
                std::ptr::write_volatile(dirty_ptr, d | 0x0E);
            }
            orig(node, disp, flag);
            unsafe {
                std::ptr::write_volatile(pos_ptr, orig_x);
                std::ptr::write_volatile(pos_ptr.add(1), orig_y);
            }
            return;
        }

        if read_usize(node).and_then(rva_if_image) == Some(VT_FWUI_MINIMAP_RVA) {
            MINIMAP_NODE_PTR.store(node, Ordering::Release);
            let target = minimap_target(node);
            MINIMAP_TARGET_PTR.store(target, Ordering::Release);
        }

        let mm_target = minimap_move_target();
        let tl_quad = HUD_VITALS_PTR.load(Ordering::Acquire);
        let tr_quad = HUD_TOP_RIGHT_PTR.load(Ordering::Acquire);
        let calls_target = HUD_CALLS_TARGET_PTR.load(Ordering::Acquire);
        let bl_quad = HUD_MINIMAP_QUAD_PTR.load(Ordering::Acquire);
        let match_id: Option<&'static str> = if mm_target >= 0x10000 && node == mm_target {
            Some("minimap")
        } else if tl_quad >= 0x10000 && node == tl_quad {
            Some("hud_help_tips")
        } else if tr_quad >= 0x10000 && node == tr_quad {
            Some("hud_wanted")
        } else if calls_target >= 0x10000 && node == calls_target {
            Some("hud_calls")
        } else if HUD_SMS_NODES
            .try_lock()
            .ok()
            .is_some_and(|list| list.iter().any(|&(p, _)| p == node))
            || (HUD_SMS_MODIFIED.load(Ordering::Relaxed)
                && mm_target >= 0x10000
                && bl_quad >= 0x10000
                && node != bl_quad
                && node != mm_target
                && match_ancestor(node, mm_target, 0).is_none()
                && match_ancestor(node, bl_quad, 0).is_some())
        {
            Some("hud_sms")
        } else {
            None
        };
        if let Some(layout_id) = match_id
            && PAUSE_PAGE_PTR.load(Ordering::Acquire) == 0
        {
            let is_minimap = layout_id == "minimap";
            if is_minimap {
                MAP_VP_CALLS.fetch_add(1, Ordering::Relaxed);
            }
            if let (Some([orig_x, orig_y]), Some([orig_w, orig_h]), Some([orig_sx, orig_sy])) = (
                read_f32_pair(node + 0x120),
                read_f32_pair(node + 0x118),
                read_f32_pair(node + 0x110),
            ) {
                // Walk ancestors to resolve the stage dimensions for normalized offsets.
                let (mut stage_w, mut stage_h) = (3840.0_f32, 2160.0_f32);
                let mut cur = node;
                for _ in 0..16 {
                    let Some(parent) = read_usize(cur + 0x70) else {
                        break;
                    };
                    if parent <= 0x10000 || parent == cur {
                        break;
                    }
                    if let Some([rw, rh]) = read_f32_pair(parent + 0x118)
                        && rw >= 640.0
                        && rh >= 360.0
                    {
                        stage_w = rw;
                        stage_h = rh;
                    }
                    cur = parent;
                }

                if is_minimap
                    && let Ok(mut g) = LAST_MINIMAP_STAGE_RECT.try_lock()
                {
                    *g = Some([
                        orig_x / stage_w,
                        orig_y / stage_h,
                        orig_w / stage_w,
                        orig_h / stage_h,
                    ]);
                }

                if MOD_ENABLED.load(Ordering::Relaxed)
                    && let Ok(layout) = ACTIVE_LAYOUT.try_lock()
                    && let Some(elem) = layout.iter().find(|e| e.id == layout_id)
                    && elem.is_modified()
                {
                    let (new_x, new_y, new_sx, new_sy, live_dims) = if !elem.visible {
                        (orig_x + 8000.0, orig_y + 8000.0, orig_sx, orig_sy, None)
                    } else {
                        let s = elem.scale.clamp(0.45, 2.0);
                        let nw = (orig_w * s).clamp(32.0, stage_w);
                        let nh = (orig_h * s).clamp(32.0, stage_h);
                        let (nx, ny) = match layout_id {
                            "hud_help_tips" => (
                                (orig_x + elem.offset_x * stage_w)
                                    .clamp(-stage_w * 0.85, stage_w * 0.90),
                                (orig_y + elem.offset_y * stage_h)
                                    .clamp(-stage_h * 0.85, stage_h * 0.90),
                            ),
                            "hud_wanted" => (
                                (orig_x + elem.offset_x * stage_w - (nw - orig_w))
                                    .clamp(-stage_w * 0.85, stage_w * 0.90),
                                (orig_y + elem.offset_y * stage_h)
                                    .clamp(-stage_h * 0.85, stage_h * 0.90),
                            ),
                            _ => (
                                (orig_x + elem.offset_x * stage_w - (nw - orig_w) * 0.5)
                                    .clamp((-64.0_f32).min(orig_x), (stage_w - nw).max(0.0)),
                                (orig_y + elem.offset_y * stage_h - (nh - orig_h) * 0.5)
                                    .clamp((-64.0_f32).min(orig_y), (stage_h - nh).max(0.0)),
                            ),
                        };
                        (nx, ny, orig_sx * s, orig_sy * s, Some((nx, ny, nw, nh)))
                    };
                    drop(layout);

                    if is_minimap && let Ok(mut slot) = MINIMAP_LAYOUT.try_lock() {
                        *slot = live_dims.map(|(nx, ny, nw, nh)| (
                            [orig_x / stage_w, orig_y / stage_h, orig_w / stage_w, orig_h / stage_h],
                            [nx / stage_w, ny / stage_h, nw / stage_w, nh / stage_h],
                        ));
                    }

                    let pos_ptr = (node + 0x120) as *mut f32;
                    let scale_ptr = (node + 0x110) as *mut f32;
                    let dirty_ptr = (node + 0x14C) as *mut u32;
                    unsafe {
                        std::ptr::write_volatile(pos_ptr, new_x);
                        std::ptr::write_volatile(pos_ptr.add(1), new_y);
                        std::ptr::write_volatile(scale_ptr, new_sx);
                        std::ptr::write_volatile(scale_ptr.add(1), new_sy);
                        let d = std::ptr::read_volatile(dirty_ptr);
                        std::ptr::write_volatile(dirty_ptr, d | 0x0E);
                    }
                    if is_minimap {
                        MAP_VP_MODIFIED.fetch_add(1, Ordering::Relaxed);
                    } else {
                        HUD_NODES_MODIFIED.fetch_add(1, Ordering::Relaxed);
                    }
                    orig(node, disp, flag);
                    // Restore original layout values immediately so the engine never drifts.
                    unsafe {
                        std::ptr::write_volatile(pos_ptr, orig_x);
                        std::ptr::write_volatile(pos_ptr.add(1), orig_y);
                        std::ptr::write_volatile(scale_ptr, orig_sx);
                        std::ptr::write_volatile(scale_ptr.add(1), orig_sy);
                    }
                    return;
                }
            }
        }
    }

    orig(node, disp, flag);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinimapLiveRect {
    pub norm: [f32; 4],
    pub expanded: bool,
}

pub fn normalize_stage_minimap_rect(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    stage_w: f32,
    stage_h: f32,
) -> Option<MinimapLiveRect> {
    if !stage_w.is_finite()
        || !stage_h.is_finite()
        || stage_w < 64.0
        || stage_h < 64.0
        || ![x, y, w, h].into_iter().all(f32::is_finite)
        || w <= 0.0
        || h <= 0.0
    {
        return None;
    }
    normalized_minimap_rect([x / stage_w, y / stage_h, w / stage_w, h / stage_h])
}

fn normalized_minimap_rect(native: [f32; 4]) -> Option<MinimapLiveRect> {
    if !(0.03..=0.75).contains(&native[2]) || !(0.03..=0.75).contains(&native[3]) {
        return None;
    }
    visible_minimap_rect(native, native[2] > 0.32)
}

fn visible_minimap_rect([x, y, w, h]: [f32; 4], expanded: bool) -> Option<MinimapLiveRect> {
    if ![x, y, w, h].into_iter().all(f32::is_finite) {
        return None;
    }
    let nx = x.clamp(0.0, 1.0);
    let ny = y.clamp(0.0, 1.0);
    let clip_x = (-x).max(0.0);
    let clip_y = (-y).max(0.0);
    let nw = (w - clip_x).clamp(0.0, 1.0 - nx);
    let nh = (h - clip_y).clamp(0.0, 1.0 - ny);
    if nw < 0.03 || nh < 0.03 {
        return None;
    }
    Some(MinimapLiveRect {
        norm: [nx, ny, nw, nh],
        expanded,
    })
}

fn minimap_move_source() -> &'static str {
    if MINIMAP_WRAPPER_PTR.load(Ordering::Acquire) >= 0x10000 { "wrapper" } else { "quad" }
}

fn normalize_native_viewport(
    [x, y]: [f32; 2], [w, h]: [f32; 2], [pw, ph]: [f32; 2],
) -> Option<[f32; 4]> {
    if w <= 0.0 || h <= 0.0 || pw <= 0.0 || ph <= 0.0 || ![x, y, w, h, pw, ph].into_iter().all(f32::is_finite) {
        return None;
    }
    let norm = [x / pw, y / ph, w / pw, h / ph];
    norm.into_iter().all(f32::is_finite).then(|| norm.map(|v| v.clamp(0.0, 1.0)))
}

fn minimap_target(node: usize) -> usize {
    // ABI verified 0x1833c20: RCX fwuiMinimap, +0x2c8 is the viewport target, not its parent.
    node.checked_add(0x2c8).and_then(read_usize).filter(|&p| p >= 0x10000).unwrap_or(0)
}

fn sample_native_viewport(target: usize) -> Option<[f32; 4]> {
    let norm = native_minimap_viewport(target);
    if let Ok(mut slot) = LAST_NATIVE_VIEWPORT.try_lock() {
        *slot = norm.map(|v| (v, monotonic_ms()));
    }
    norm
}

fn native_minimap_viewport(target: usize) -> Option<[f32; 4]> {
    if target < 0x10000 {
        return None;
    }
    // ABI verified 0x1833c20/0x1833dd0/0x102d630/0x1833e30: immediate parent +0x70, xy +0x120, wh +0x118.
    let parent = read_usize(target.checked_add(0x70)?)?;
    if parent < 0x10000 || parent == target {
        return None;
    }
    // ABI verified 0x1833c20/0x1833dd0/0x102d630/0x1833e30: target xy/wh divided by parent wh.
    normalize_native_viewport(
        read_f32_pair(target.checked_add(0x120)?)?,
        read_f32_pair(target.checked_add(0x118)?)?,
        read_f32_pair(parent.checked_add(0x118)?)?,
    )
}

fn sample_minimap_node_rect(node: usize) -> Option<([f32; 4], Option<MinimapLiveRect>)> {
    if node < 0x10000 {
        return None;
    }
    // ABI verified 0x1833c20/0x1833dd0/0x102d630/0x1833e30: node xy +0x120, wh +0x118.
    let ([orig_x, orig_y], [orig_w, orig_h]) = (
        read_f32_pair(node.checked_add(0x120)?)?,
        read_f32_pair(node.checked_add(0x118)?)?,
    );
    let (mut stage_w, mut stage_h) = (3840.0_f32, 2160.0_f32);
    let mut cur = node;
    for _ in 0..16 {
        // ABI verified 0x1833dd0/0x102d630: parent +0x70, parent size +0x118.
        let Some(parent) = read_usize(cur.checked_add(0x70)?) else {
            break;
        };
        if parent <= 0x10000 || parent == cur {
            break;
        }
        if let Some([rw, rh]) = read_f32_pair(parent.checked_add(0x118)?)
            && rw >= 640.0
            && rh >= 360.0
        {
            stage_w = rw;
            stage_h = rh;
        }
        cur = parent;
    }
    let live = normalize_stage_minimap_rect(orig_x, orig_y, orig_w, orig_h, stage_w, stage_h);
    Some((
        [
            orig_x / stage_w,
            orig_y / stage_h,
            orig_w / stage_w,
            orig_h / stage_h,
        ],
        live,
    ))
}

fn minimap_layout_modified() -> bool {
    MOD_ENABLED.load(Ordering::Relaxed)
        && ACTIVE_LAYOUT
            .lock()
            .ok()
            .is_some_and(|l| l.iter().any(|e| e.id == "minimap" && e.is_modified()))
}

fn minimap_visible(node: usize) -> bool {
    let mut flag = [0];
    // ABI verified 0x591980/0x2a2b090: effective visibility byte at node +0x155.
    node >= 0x10000 && node.checked_add(0x155).is_some_and(|addr| safe_read_bytes(addr, &mut flag))
        && flag[0] != 0
}

fn minimap_frame_rect(
    target: Option<[f32; 4]>,
    wrapper: Option<[f32; 4]>,
    node: Option<[f32; 4]>,
    layout: Option<([f32; 4], [f32; 4])>,
) -> Option<(MinimapLiveRect, &'static str)> {
    if let Some((original, moved)) = layout {
        let wrapper = normalized_minimap_rect(original)?;
        if let Some([x, y, w, h]) = target
            && let Some(native) = normalized_minimap_rect([x, y, w, h])
        {
            let sx = moved[2] / original[2];
            let sy = moved[3] / original[3];
            if let Some(live) = visible_minimap_rect([
                moved[0] + (x - original[0]) * sx,
                moved[1] + (y - original[1]) * sy,
                w * sx, h * sy,
            ], native.expanded) {
                return Some((live, "layout_target"));
            }
        }
        return visible_minimap_rect(moved, wrapper.expanded).map(|live| (live, "layout"));
    }
    [(target, "target"), (wrapper, minimap_move_source()), (node, "node")]
        .into_iter()
        .find_map(|(rect, source)| Some((normalized_minimap_rect(rect?)?, source)))
}

fn sample_minimap_frame(target: usize, native_valid: bool) -> Option<MinimapLiveRect> {
    let wrapper = minimap_move_target();
    let node = MINIMAP_NODE_PTR.load(Ordering::Acquire);
    if [node, wrapper, target].into_iter().any(|p| p >= 0x10000 && !minimap_visible(p)) {
        return None;
    }
    let stage = |p| sample_minimap_node_rect(p).map(|r| r.0);
    let layout = if minimap_layout_modified() {
        Some((*MINIMAP_LAYOUT.lock().ok()?)?)
    } else {
        None
    };
    let (live, source) = minimap_frame_rect(
        if native_valid { stage(target) } else { None },
        stage(wrapper), stage(node), layout,
    )?;
    if let Ok(mut slot) = LAST_MINIMAP_LIVE_RECT.try_lock() {
        *slot = Some((live, monotonic_ms(), source));
    }
    Some(live)
}

/// Read-only chained detour on `fwuiMinimap::UpdateViewport` (`0x183_3C20`).
/// Records `MINIMAP_NODE_PTR` / `MINIMAP_TARGET_PTR` and forwards cleanly without mutating
/// internal coordinates (screen position/scale lives on `HUD_MINIMAP_QUAD_PTR`).
unsafe extern "win64" fn hk_minimap_update_vp(minimap: usize) {
    guard_detour(|| {
        MINIMAP_VP_UPDATE_CALLS.fetch_add(1, Ordering::Relaxed);
        let orig_addr = ORIG_MINIMAP_UPDATE_VP.load(Ordering::Acquire);
        if orig_addr == 0 {
            return;
        }
        let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(orig_addr) };

        if minimap > 0x10000 {
            MINIMAP_NODE_PTR.store(minimap, Ordering::Release);
            let target = minimap_target(minimap);
            MINIMAP_TARGET_PTR.store(target, Ordering::Release);
            sample_native_viewport(target);
        }
        orig(minimap);
    })
}

fn node_layout_size(base: usize, node: usize) -> Option<(f32, f32)> {
    if base == 0 || node <= 0x10000 {
        return None;
    }
    let get_sz: extern "win64" fn(usize) -> *const [f32; 2] =
        unsafe { std::mem::transmute(base + FN_GET_LAYOUT_SIZE_RVA) };
    let sz_ptr = get_sz(node);
    if sz_ptr.is_null() {
        return None;
    }
    let sz = unsafe { *sz_ptr };
    if sz[0].is_finite() && sz[1].is_finite() {
        Some((sz[0], sz[1]))
    } else {
        None
    }
}

unsafe extern "win64" fn hk_update_color(node: usize, disp: usize) {
    guard_detour(|| unsafe { hk_update_color_inner(node, disp) })
}

unsafe fn hk_update_color_inner(node: usize, disp: usize) {
    UPDATE_COLOR_CALLS.fetch_add(1, Ordering::Relaxed);
    let orig_addr = ORIG_UPDATE_COLOR.load(Ordering::Acquire);
    if orig_addr == 0 {
        return;
    }
    let orig: extern "win64" fn(usize, usize) = unsafe { std::mem::transmute(orig_addr) };

    if !MOD_ENABLED.load(Ordering::Relaxed) {
        orig(node, disp);
        return;
    }

    let base = GAME_BASE.load(Ordering::Relaxed);
    if base != 0 && node > 0x10000 && disp > 0x10000 {
        let id = read_u64(node + 0x80).unwrap_or(0);
        let app_hash = id as u32;
        let compute: extern "win64" fn(usize, *mut u32) =
            unsafe { std::mem::transmute(base + FN_COMPUTE_COLOR_RVA) };
        let apply_color: extern "win64" fn(usize, u32) =
            unsafe { std::mem::transmute(base + FN_APPLY_COLOR_DISP_RVA) };

        // Preserve the artwork and its entire parent alpha chain in one observation.
        let artwork = if app_hash == HUD_QUICK_SELECT_HASH {
            artwork_frame().color_override(node)
        } else { None };
        if let Some((anchor, ancestor)) = artwork {
            if let Some(anchor) = anchor {
                let mut orig_color: u32 = 0xFFFF_FFFF;
                compute(node, &mut orig_color);
                if (orig_color >> 24) == 0 {
                    apply_color(disp, 0x00FF_FFFF);
                    return;
                }
                // Force full RGB and full anchor alpha so vanilla unselected dimming never washes out icons.
                let scaled_a = (255.0 * anchor.alpha.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u32;
                apply_color(disp, (scaled_a << 24) | 0x00FF_FFFF);
                return;
            }
            if ancestor {
                let is_leaf = matches!(
                    read_usize(node).and_then(rva_if_image),
                    Some(VT_FWUI_IMAGE_RVA | VT_FWUI_TEXT_RVA | VT_BG_RECT_RVA)
                );
                if !is_leaf {
                    orig(node, disp);
                    return;
                }
            }
            apply_color(disp, 0x00FF_FFFF);
            return;
        }

        // Alpha-hide stock bottom-right instructional prompts scene (0xE8EA_183F) on the UI
        // thread while VIUI renders the themed GPU Prompts Bar OR while Custom Pause / Custom
        // Settings is open (prevents faint stock hints ghosting behind translucent backdrops).
        let (_, _, custom_settings_active, custom_help_active, custom_saveload_active) =
            active_custom_menu_flags();
        if photo_custom_active() && app_hash == PHOTO_APP_HASH
            && !node_has_ancestor_id(node, PHOTO_GRID_OVERLAY_ID)
        {
            apply_color(disp, 0x00FF_FFFF);
            return;
        }
        let alert_custom = alert_custom_active();
        if (alert_custom && matches!(app_hash, ALERT_APP_HASH | PHOTO_EXIT_APP_HASH))
            || (custom_help_active && app_hash == HELP_APP_HASH)
            || (custom_saveload_active && app_hash == SAVELOAD_APP_HASH)
        {
            apply_color(disp, 0x00FF_FFFF);
            return;
        }
        if app_hash == SAVELOAD_APP_HASH
            && SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire)
            && MOD_ENABLED.load(Ordering::Relaxed)
            && PACK_HAS_SAVELOAD_HOOK.load(Ordering::Acquire)
            && !ALERT_ACTIVE.load(Ordering::Acquire)
            && !SAVELOAD_COVERED.load(Ordering::Acquire)
        {
            SAVELOAD_VISIBLE_FLASH_FRAMES.fetch_add(1, Ordering::Relaxed);
        }
        if prompts_hidden_now() && app_hash == PROMPTS_BAR_APP_HASH {
            apply_color(disp, 0x00FF_FFFF);
            return;
        }

        // Keep the stock Pause sidebar suppressed across custom-to-custom transitions
        // and covering custom submenus (never Map, Stock mode, unknown drawer, or unhandled alerts).
        if app_hash == PAUSE_APP_HASH && pause_app_hidden_now() {
            apply_color(disp, 0x00FF_FFFF);
            return;
        }

        // Alpha-hide stock Settings nodes on the UI thread (WITHOUT SetVisible(0) so Scaleform
        // continues executing `push_binding` on all rows across tabs!).
        if custom_settings_active && app_hash == SETTINGS_APP_HASH {
            apply_color(disp, 0x00FF_FFFF);
            return;
        }

        // A hidden child wins immediately. A visible wrapper alone cannot prove
        // the radar is visible, so reconcile the whole chain on the script tick.
        if PAUSE_PAGE_PTR.load(Ordering::Acquire) == 0 {
            let mm_move = minimap_move_target();
            let mm_target = MINIMAP_TARGET_PTR.load(Ordering::Acquire);
            let mm_node = MINIMAP_NODE_PTR.load(Ordering::Acquire);
            let is_mm_node = (mm_move >= 0x10000 && node == mm_move)
                || (mm_target >= 0x10000 && node == mm_target)
                || (mm_node >= 0x10000 && node == mm_node);
            if is_mm_node {
                let mut orig_color: u32 = 0xFFFF_FFFF;
                compute(node, &mut orig_color);
                let alpha = (orig_color >> 24) as u8;
                if !minimap_visible(node) || alpha <= 12 {
                    MINIMAP_VISIBLE_ALPHA.store(0, Ordering::Release);
                }
                MINIMAP_ALPHA_DIRTY.store(true, Ordering::Release);
            }
        }

        // Track native HUD Vitals / Weapon+Ammo / Money visibility triggers & alpha-hide only
        // those exact vanilla children (preserving Top-Left Help Tips & Top-Right Wanted Stars/Info).
        let vitals_bars_ptr = HUD_VITALS_BARS_PTR.load(Ordering::Acquire);
        let weapon_ammo_ptr = HUD_WEAPON_AMMO_PTR.load(Ordering::Acquire);
        let money_grid_ptr = HUD_MONEY_GRID_PTR.load(Ordering::Acquire);
        if let Some(matched) =
            match_ancestor_3(node, vitals_bars_ptr, weapon_ammo_ptr, money_grid_ptr)
        {
            let mut orig_color: u32 = 0xFFFF_FFFF;
            compute(node, &mut orig_color);
            if (orig_color >> 24) > 12 {
                let now = monotonic_ms();
                if matched == vitals_bars_ptr {
                    LAST_NATIVE_VITALS_SEEN_MS.store(now, Ordering::Release);
                } else {
                    LAST_NATIVE_TOP_RIGHT_SEEN_MS.store(now, Ordering::Release);
                }
            }
            if MODULAR_HUD_HIDE_VANILLA.load(Ordering::Acquire) {
                apply_color(disp, 0x00FF_FFFF);
                return;
            }
        }

        // Hide ONLY vanilla Police Wanted Stars when a custom GPU Wanted icon style is active
        // (preserves `HUD_WANTED_INFO_PTR` so native wanted/evasion info stays visible & movable).
        let wanted_stars_ptr = HUD_WANTED_STARS_PTR.load(Ordering::Acquire);
        if MODULAR_HUD_HIDE_VANILLA.load(Ordering::Acquire)
            && CUSTOM_WANTED_STARS_ACTIVE.load(Ordering::Acquire)
            && match_ancestor(node, wanted_stars_ptr, 0).is_some()
        {
            apply_color(disp, 0x00FF_FFFF);
            return;
        }

        // Help Tips background hide / theme tinting (already passed vitals bars check above).
        let vitals_quad_ptr = HUD_VITALS_PTR.load(Ordering::Acquire);
        if match_ancestor(node, vitals_quad_ptr, 0).is_some()
            && read_usize(node).and_then(rva_if_image) == Some(VT_BG_RECT_RVA)
        {
            if HUD_HELP_TIPS_HIDE_BG.load(Ordering::Acquire) {
                apply_color(disp, 0x00FF_FFFF);
                return;
            }
            if TINT_ENABLED.load(Ordering::Acquire) {
                let mut orig_color: u32 = 0xFFFF_FFFF;
                compute(node, &mut orig_color);
                if (orig_color & 0x00FF_FFFF) != 0 {
                    let tint = BG_CXFORM_ABGR.load(Ordering::Acquire);
                    let final_color = (orig_color & 0xFF00_0000) | (tint & 0x00FF_FFFF);
                    apply_color(disp, final_color);
                    return;
                }
            }
        }

        if !TINT_ENABLED.load(Ordering::Acquire) {
            orig(node, disp);
            return;
        }

        if let Some(vt_rva) = read_usize(node).and_then(rva_if_image)
            && vt_rva != VT_FWUI_TEXT_RVA
        {
            let is_bg_candidate = if vt_rva == VT_BG_RECT_RVA || vt_rva == VT_FWUI_IMAGE_RVA {
                if id == SETTINGS_BG_GRADIENT_ID || id == SETTINGS_BG_PALMS_ID {
                    true
                } else if let Some((w, h)) = node_layout_size(base, node) {
                    (app_hash == SETTINGS_APP_HASH || app_hash == PAUSE_APP_HASH)
                        && w >= 1200.0
                        && h >= 800.0
                } else {
                    false
                }
            } else {
                false
            };

            if is_bg_candidate {
                let mut orig_color: u32 = 0xFFFF_FFFF;
                compute(node, &mut orig_color);
                if (orig_color & 0x00FF_FFFF) != 0 {
                    track_node(node, vt_rva);
                    UPDATE_COLOR_TINTED.fetch_add(1, Ordering::Relaxed);
                    let tint = BG_CXFORM_ABGR.load(Ordering::Acquire);
                    let final_color = (orig_color & 0xFF00_0000) | (tint & 0x00FF_FFFF);
                    apply_color(disp, final_color);
                    return;
                }
            } else if let Some((w, h)) = node_layout_size(base, node) {
                let mut orig_color: u32 = 0xFFFF_FFFF;
                compute(node, &mut orig_color);

                let is_toggle_pill = vt_rva == VT_BG_RECT_RVA
                    && (110.0..=138.0).contains(&w)
                    && (50.0..=70.0).contains(&h)
                    && orig_color == 0xFFFF_FFFF;
                let is_desc_underline = vt_rva == VT_BG_RECT_RVA
                    && (400.0..=1500.0).contains(&w)
                    && (1.0..=12.0).contains(&h)
                    && (orig_color & 0x00FF_FFFF) != 0;
                let is_pause_logo = app_hash == PAUSE_APP_HASH
                    && vt_rva == VT_FWUI_IMAGE_RVA
                    && (80.0..=420.0).contains(&w)
                    && (80.0..=300.0).contains(&h)
                    && (orig_color & 0x00FF_FFFF) != 0;

                let r = (orig_color & 0xFF) as i32;
                let g = ((orig_color >> 8) & 0xFF) as i32;
                let b = ((orig_color >> 16) & 0xFF) as i32;
                let is_direct_pink = r >= 150 && b >= 70 && r > g + 25 && b > g + 10;

                if is_toggle_pill || is_desc_underline || is_direct_pink || is_pause_logo {
                    track_node(node, vt_rva);
                    UPDATE_COLOR_TINTED.fetch_add(1, Ordering::Relaxed);
                    let tint = if is_direct_pink {
                        DIRECT_ACCENT_ABGR.load(Ordering::Acquire)
                    } else {
                        ACCENT_CXFORM_ABGR.load(Ordering::Acquire)
                    };
                    let final_color = (orig_color & 0xFF00_0000) | (tint & 0x00FF_FFFF);
                    apply_color(disp, final_color);
                    return;
                }
            }
        }
    }

    orig(node, disp);
}

// Save/Load and any confirmation above it can outlive the parent Pause page.
fn reset_pause_pages(pages: &mut Vec<(usize, u64)>) {
    // Keep the entire SaveLoad stack, including pages below the current owner.
    let first = pages
        .iter()
        .position(|&(_, id)| id as u32 == SAVELOAD_APP_HASH)
        .unwrap_or(pages.len());
    pages.drain(..first);
}

fn recompute_subpage_count(pages: &[(usize, u64)]) {
    if let Some(&(sl_page, _)) = pages
        .iter()
        .rev()
        .find(|(_, id)| (*id as u32) == SAVELOAD_APP_HASH)
    {
        if SAVELOAD_PAGE_PTR.load(Ordering::Acquire) != sl_page {
            SAVELOAD_PAGE_PTR.store(sl_page, Ordering::Release);
            SAVELOAD_GENERATION.fetch_add(1, Ordering::AcqRel);
        }
        SAVELOAD_PAGE_ACTIVE.store(true, Ordering::Release);
    }
    let save = SAVELOAD_PAGE_PTR.load(Ordering::Acquire);
    let covered = save != 0
        && pages
            .iter()
            .position(|p| p.0 == save)
            .is_some_and(|i| i + 1 < pages.len());
    SAVELOAD_COVERED.store(covered, Ordering::Release);
    let sub = pages
        .iter()
        .filter(|(_, id)| *id != PAUSE_PAGE_ID && *id != LANDING_PAGE_ID)
        .count() as u32;
    SUBPAGE_COUNT.store(sub, Ordering::Release);
}

fn reset_saveload_timings(click_ms: u64) {
    SAVELOAD_T_CLICK_MS.store(click_ms, Ordering::Release);
    SAVELOAD_T_ATTACH_MS.store(0, Ordering::Release);
    SAVELOAD_T_VM_REG_MS.store(0, Ordering::Release);
    SAVELOAD_T_SET_MODE_MS.store(0, Ordering::Release);
    SAVELOAD_T_READY_MS.store(0, Ordering::Release);
    SAVELOAD_VISIBLE_FLASH_FRAMES.store(0, Ordering::Release);
}

fn record_saveload_time(timestamp: &AtomicU64) {
    if timestamp.load(Ordering::Acquire) == 0 {
        let _ = timestamp.compare_exchange(0, monotonic_ms().max(1), Ordering::AcqRel, Ordering::Acquire);
    }
}

fn saveload_mode_allowed(mode_known: bool, slot_count: u32, set_mode_hooked: bool) -> bool {
    mode_known || slot_count > 0 || !set_mode_hooked
}

fn update_saveload_visibility(hide: bool) {
    SAVELOAD_CUSTOM_MODE.store(hide, Ordering::Release);
    if LAST_SAVELOAD_HIDDEN_STATE.swap(u32::from(hide), Ordering::AcqRel) != u32::from(hide) {
        PENDING_SAVELOAD_DIRTY.store(true, Ordering::Release);
        PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
    }
}

// The embedded VM has no primary vptr. Check its owning controller even when
// the select detour observes it before the page attach has returned.
fn set_saveload_vm(expected: Option<usize>, vm: usize) {
    let Ok(_guard) = SAVELOAD_LIFETIME.lock() else {
        return;
    };
    let base = GAME_BASE.load(Ordering::Acquire);
    if vm != 0
        && (base == 0
            || vm.checked_sub(0x80).and_then(read_usize) != Some(base + VT_SAVELOAD_CTRL_RVA))
    {
        return;
    }
    let old = SAVELOAD_VM_PTR.load(Ordering::Acquire);
    if old != vm && expected.is_none_or(|target| target == old) {
        SAVELOAD_VM_PTR.store(vm, Ordering::Release);
        SAVELOAD_GENERATION.fetch_add(1, Ordering::AcqRel);
        SAVELOAD_MODE_KNOWN.store(false, Ordering::Release);
        if vm == 0 {
            refresh_stage().cancel();
            update_saveload_visibility(false);
        } else {
            record_saveload_time(&SAVELOAD_T_VM_REG_MS);
            if SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire) {
                update_saveload_visibility(
                    MOD_ENABLED.load(Ordering::Relaxed)
                        && PACK_HAS_SAVELOAD_HOOK.load(Ordering::Acquire),
                );
            }
        }
    }
}

unsafe extern "win64" fn hk_saveload_set_mode(vm: usize, mode: u32) {
    guard_detour(|| {
        set_saveload_vm(None, vm);
        let addr = ORIG_SAVELOAD_SET_MODE.load(Ordering::Acquire);
        if addr == 0 {
            return;
        }
        let orig: extern "win64" fn(usize, u32) = unsafe { std::mem::transmute(addr) };
        orig(vm, mode);
        if SAVELOAD_VM_PTR.load(Ordering::Acquire) == vm && mode <= 1 {
            SAVELOAD_MODE_KNOWN.store(true, Ordering::Release);
            SAVELOAD_GENERATION.fetch_add(1, Ordering::AcqRel);
            record_saveload_time(&SAVELOAD_T_SET_MODE_MS);
        }
    })
}

unsafe extern "win64" fn hk_saveload_register(ctrl: usize) -> u8 {
    guard_detour(|| {
        let addr = ORIG_SAVELOAD_REGISTER.load(Ordering::Acquire);
        if addr == 0 {
            return 0;
        }
        let orig: extern "win64" fn(usize) -> u8 = unsafe { std::mem::transmute(addr) };
        let vm = ctrl.wrapping_add(0x80);
        set_saveload_vm(None, vm);
        let ok = orig(ctrl);
        if ok == 0 {
            set_saveload_vm(Some(vm), 0);
        }
        ok
    })
}

unsafe extern "win64" fn hk_saveload_select(vm: usize, display_idx: u32) {
    guard_detour(|| {
        set_saveload_vm(None, vm);
        let addr = ORIG_SAVELOAD_SELECT.load(Ordering::Acquire);
        if addr != 0 {
            let orig: extern "win64" fn(usize, u32) = unsafe { std::mem::transmute(addr) };
            orig(vm, display_idx);
        }
    })
}

unsafe extern "win64" fn hk_saveload_dtor(ctrl: usize, flags: u32) -> usize {
    guard_detour(|| {
        set_saveload_vm(Some(ctrl.wrapping_add(0x80)), 0);
        let addr = ORIG_SAVELOAD_DTOR.load(Ordering::Acquire);
        if addr == 0 {
            return ctrl;
        }
        let orig: extern "win64" fn(usize, u32) -> usize = unsafe { std::mem::transmute(addr) };
        orig(ctrl, flags)
    })
}

fn read_saveload_string(
    address: usize,
    read: &impl Fn(usize, &mut [u8]) -> bool,
) -> Option<String> {
    if address == 0 {
        return Some(String::new());
    }
    if address < 0x10000 {
        return None;
    }
    let mut buf = [0; 256];
    let mut pos = 0;
    while pos < buf.len() {
        let start = address.checked_add(pos)?;
        let end = buf.len().min(pos + 4096 - start % 4096);
        if !read(start, &mut buf[pos..end]) {
            return None;
        }
        if let Some(len) = buf[pos..end].iter().position(|&b| b == 0) {
            return Some(String::from_utf8_lossy(&buf[..pos + len]).into_owned());
        }
        pos = end;
    }
    None
}

fn read_saveload_vm(
    base: usize,
    vm: usize,
    read: impl Fn(usize, &mut [u8]) -> bool,
) -> Option<SaveLoadSnapshot> {
    let ctrl = vm.checked_sub(0x80)?;
    let mut vptr = [0; 8];
    let mut data = [0; 0x280];
    if base == 0
        || ctrl < 0x10000
        || !read(ctrl, &mut vptr)
        || usize::from_le_bytes(vptr) != base.checked_add(VT_SAVELOAD_CTRL_RVA)?
        || !read(vm, &mut data)
    {
        return None;
    }
    let word =
        |bytes: &[u8], off: usize| u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
    let ptr =
        |bytes: &[u8], off: usize| usize::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
    let count = word(&data, 0xf4);
    let array = ptr(&data, 0xf8);
    if count > word(&data, 0xf0) || (count != 0 && array < 0x10000) {
        return None;
    }
    let mode = match word(&data, 0x208) {
        0 => "save",
        1 => "load",
        _ => return None,
    };
    // Select can return early. Use the actual detail copy, never the requested index.
    let selected = word(&data, 0x210 + 0x30);
    let mut snap = SaveLoadSnapshot {
        active: true,
        vm_attached: true,
        slot_count: count,
        mode,
        ..Default::default()
    };
    for i in 0..count {
        let mut entry = [0; 8];
        if !read(array.checked_add(i as usize * 8)?, &mut entry) {
            return None;
        }
        let row = usize::from_le_bytes(entry);
        let mut bytes = [0; 0x70];
        if row < 0x10000
            || !read(row, &mut bytes)
            || ptr(&bytes, 0) != base.checked_add(VT_SAVELOAD_ROW_RVA)?
        {
            // Never compact a partial list and shift the engine display indices.
            return None;
        }
        let physical_slot = word(&bytes, 0x30);
        if physical_slot == selected {
            snap.selected_index = i + 1;
        }
        snap.slots.push(SaveLoadSlotSnapshot {
            index: i + 1,
            physical_slot,
            title: read_saveload_string(ptr(&bytes, 0x38), &read)?,
            date: read_saveload_string(ptr(&bytes, 0x40), &read)?,
            time: read_saveload_string(ptr(&bytes, 0x48), &read)?,
            mission_key: word(&bytes, 0x50),
            description_key: word(&bytes, 0x60),
            action: match word(&bytes, 0x64) {
                0x09C5_D8D5 => "save",
                0xE8D6_88FD => "overwrite",
                0x7C59_01EF => "load",
                _ => "",
            },
            is_autosave: physical_slot == 15,
            is_damaged: bytes[0x6a] != 0,
            can_delete: bytes[0x6b] != 0,
            can_action: bytes[0x6c] != 0,
            ..Default::default()
        });
    }
    Some(snap)
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct SaveLoadDebugInfo {
    pub page_ptr: usize,
    pub vm_ptr: usize,
    pub active: bool,
    pub covered: bool,
    pub custom_mode: bool,
    pub set_mode_hooked: bool,
    pub mode_known: bool,
    pub refresh_stage: &'static str,
    pub visible_flash_frames: u32,
    pub attach_ms: Option<u64>,
    pub vm_reg_ms: Option<u64>,
    pub set_mode_ms: Option<u64>,
    pub ready_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveLoadRefreshStage {
    Idle,
    AwaitPark { is_load: bool, target_slot: u32, started_ms: u64 },
    AwaitEnumPrep { is_load: bool, target_slot: u32, started_ms: u64 },
    AwaitReady { is_load: bool, target_slot: u32, started_ms: u64 },
    AwaitReselect { target_slot: u32, prev_gen: u64, ticks_left: u8 },
}

impl SaveLoadRefreshStage {
    fn stage_name(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::AwaitPark { .. } => "await_park",
            Self::AwaitEnumPrep { .. } => "await_enum_prep",
            Self::AwaitReady { .. } => "await_ready",
            Self::AwaitReselect { .. } => "await_reselect",
        }
    }

    fn is_busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    fn arm(&mut self, is_load: bool, target_slot: u32, now_ms: u64) {
        *self = Self::AwaitPark { is_load, target_slot, started_ms: now_ms };
    }

    fn cancel(&mut self) {
        *self = Self::Idle;
    }

    fn check_cancel(&mut self, page_active: bool, vm_attached: bool, now_ms: u64) -> bool {
        let expired = match *self {
            Self::Idle => return false,
            Self::AwaitPark { started_ms, .. }
            | Self::AwaitEnumPrep { started_ms, .. }
            | Self::AwaitReady { started_ms, .. } => now_ms.saturating_sub(started_ms) > 15_000,
            Self::AwaitReselect { .. } => false, // Bounded separately by the tick budget.
        };
        if !page_active || !vm_attached || expired {
            self.cancel();
            return true;
        }
        false
    }

    // Only advance after the corresponding runner operation succeeds.
    fn advanced(self, prev_gen: u64) -> Self {
        match self {
            Self::AwaitPark { is_load, target_slot, started_ms } =>
                Self::AwaitEnumPrep { is_load, target_slot, started_ms },
            Self::AwaitEnumPrep { is_load, target_slot, started_ms } =>
                Self::AwaitReady { is_load, target_slot, started_ms },
            Self::AwaitReady { target_slot, .. } =>
                Self::AwaitReselect { target_slot, prev_gen, ticks_left: 30 },
            Self::AwaitReselect { .. } | Self::Idle => Self::Idle,
        }
    }
}

fn refresh_stage() -> std::sync::MutexGuard<'static, SaveLoadRefreshStage> {
    SAVELOAD_REFRESH.lock().unwrap_or_else(|err| err.into_inner())
}

fn publish_saveload_event(
    mem: Memory, base: usize, bus: usize, ctor_rva: usize, arg: Option<u32>,
) -> Option<()> {
    if base == 0 {
        return None;
    }
    #[repr(C, align(16))]
    struct EventBuf([u8; 0x20]);
    let mut buf = EventBuf([0; 0x20]);
    let ptr = &raw mut buf as u64;
    let args = [ptr, u64::from(arg.unwrap_or_default())];
    // ABI verified 0x1423c2310/0x1423c24b0/0x1423c2390/0x1423c2540: (event*, optional u32) -> event*.
    unsafe { mem.call_win64(base + ctor_rva, &args[..1 + usize::from(arg.is_some())]) }.ok()?;
    // ABI verified 0x14224cd60: (bus: usize, event: *mut EventBuf).
    unsafe { mem.call_win64(base + FN_UI_EVENT_BUS_PUBLISH_RVA, &[bus as u64, ptr]) }.ok()?;
    Some(())
}

fn publish_saveload_slots(mem: Memory, base: usize, is_load: bool) -> Option<u64> {
    if base == 0 {
        return None;
    }
    let bus = unsafe { mem.read_val::<usize>(base + GLOBAL_UI_EVENT_BUS_RVA) }?;
    if bus < 0x10000 {
        return None;
    }
    let prev_gen = SAVELOAD_GENERATION.load(Ordering::Acquire);
    let publish = |ctor, arg| publish_saveload_event(mem, base, bus, ctor, arg);
    publish(FN_SAVELOAD_EV_CLEAR_CTOR_RVA, None)?;
    publish(FN_SAVELOAD_EV_SET_MODE_CTOR_RVA, Some(u32::from(is_load)))?;
    let runner = u64::from(is_load);
    // ABI verified 0x1428bc3d0: (is_load: u32) -> u32 slot count.
    let count = unsafe { mem.call_win64(base + FN_SAVELOAD_GET_ENUM_COUNT_RVA, &[runner]) }.ok()? as u32;
    for i in 0..count.min(32) {
        let mut slot = -1i32;
        // ABI verified 0x1428bc3f0: (is_load: u32, idx: u32, out_slot: *mut i32) -> bool in al.
        let found = unsafe {
            mem.call_win64(
                base + FN_SAVELOAD_GET_ENUM_SLOT_RVA,
                &[runner, u64::from(i), &raw mut slot as u64],
            )
        }.ok()?;
        if found as u8 != 0 && slot >= 0 {
            publish(FN_SAVELOAD_EV_UPDATE_SLOT_CTOR_RVA, Some(slot as u32))?;
        }
    }
    publish(FN_SAVELOAD_EV_ADD_EMPTY_CTOR_RVA, None)?;
    Some(prev_gen)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveLoadExecOp {
    Save(u32),
    Load(u32),
    Delete {
        is_load_runner: bool,
        physical_slot: u32,
    },
}

fn plan_saveload_exec(
    snap: &SaveLoadSnapshot,
    physical_slot: u32,
    is_delete: bool,
) -> Option<SaveLoadExecOp> {
    let row = snap
        .slots
        .iter()
        .find(|r| r.physical_slot == physical_slot)?;
    let allowed = if is_delete {
        row.can_delete
    } else {
        row.can_action
    };
    if !allowed {
        return None;
    }
    match snap.mode {
        "load" if is_delete => Some(SaveLoadExecOp::Delete {
            is_load_runner: true,
            physical_slot: row.physical_slot,
        }),
        "load" if row.action == "load" => Some(SaveLoadExecOp::Load(row.physical_slot)),
        "save" if is_delete => Some(SaveLoadExecOp::Delete {
            is_load_runner: false,
            physical_slot: row.physical_slot,
        }),
        "save" if matches!(row.action, "save" | "overwrite") => {
            Some(SaveLoadExecOp::Save(row.physical_slot))
        }
        _ => None,
    }
}

fn update_help_visibility(hide: bool) {
    HELP_CUSTOM_MODE.store(hide, Ordering::Release);
    if LAST_HELP_HIDDEN_STATE.swap(u32::from(hide), Ordering::AcqRel) != u32::from(hide) {
        PENDING_HELP_DIRTY.store(true, Ordering::Release);
        PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
    }
}

// Selection can run inside the original page attach, before HELP_PAGE_ACTIVE is set.
// Observe the pointer before forwarding so a nested teardown always wins.
unsafe extern "win64" fn hk_help_vm_select(vm: usize, propagate: u8) {
    guard_detour(|| {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base != 0
            && read_u64(vm) == Some((base + VT_HELP_VM_RVA) as u64)
            && let Ok(mut snapshot) = HELP_VM_SNAPSHOT.lock()
            && HELP_VM_PTR.swap(vm, Ordering::AcqRel) != vm
        {
            *snapshot = None;
            update_help_visibility(false);
        }
        let addr = ORIG_HELP_VM_SELECT.load(Ordering::Acquire);
        if addr != 0 {
            let orig: extern "win64" fn(usize, u8) = unsafe { std::mem::transmute(addr) };
            orig(vm, propagate);
        }
    })
}

fn clear_help_vm(expected: Option<usize>) {
    if let Ok(mut snapshot) = HELP_VM_SNAPSHOT.lock()
        && expected.is_none_or(|vm| HELP_VM_PTR.load(Ordering::Acquire) == vm)
    {
        HELP_VM_PTR.store(0, Ordering::Release);
        update_help_visibility(false);
        *snapshot = None;
    }
}

unsafe extern "win64" fn hk_help_vm_dtor(vm: usize) {
    guard_detour(|| {
        // Only the validated instance can own the cache. Don't inspect a dying object.
        clear_help_vm(Some(vm));
        let addr = ORIG_HELP_VM_DTOR.load(Ordering::Acquire);
        if addr != 0 {
            let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(addr) };
            orig(vm);
        }
    })
}

struct HelpNode {
    address: usize,
    source_index: u32,
    id: u32,
    label_hash: u32,
}

struct HelpReader<R, U> {
    read: R,
    unlocked: U,
}

impl<R, U> HelpReader<R, U>
where
    R: Fn(usize, &mut [u8]) -> bool,
    U: Fn(usize, u32) -> Option<bool>,
{
    // 0x1423b00e0, 0x1423afee0 and 0x1423aff80 skip nulls and locked
    // HideIfLocked nodes. A failed read must never shift later article ordinals.
    fn nodes(&self, count: u32, array: usize) -> Option<Vec<HelpNode>> {
        let mut nodes = Vec::new();
        if count > i32::MAX as u32 || (count != 0 && array < 0x10000) {
            return None;
        }
        for source_index in 0..count {
            let mut slot = [0; 8];
            (self.read)(array.checked_add(source_index as usize * 8)?, &mut slot).then_some(())?;
            let address = usize::from_le_bytes(slot);
            if address == 0 {
                continue;
            }
            // Common prefix only. An article ends at +0x68.
            let mut fields = [0; 0x59];
            if address < 0x10000 || !(self.read)(address, &mut fields) {
                return None;
            }
            let word = |off| u32::from_le_bytes(fields[off..off + 4].try_into().unwrap());
            let unlock = word(0x1c);
            if fields[0x58] == 1 && unlock != 0 {
                let provider = usize::from_le_bytes(fields[0x10..0x18].try_into().ok()?);
                if !(self.unlocked)(provider, unlock)? {
                    continue;
                }
            }
            let label = word(0x20);
            nodes.push(HelpNode {
                address,
                source_index,
                id: word(0x18),
                label_hash: if label == 0 { unlock } else { label },
            });
        }
        Some(nodes)
    }

    fn children(&self, parent: &HelpNode) -> Option<Vec<HelpNode>> {
        let mut fields = [0; 12];
        (self.read)(parent.address.checked_add(0x6c)?, &mut fields).then_some(())?;
        self.nodes(
            u32::from_le_bytes(fields[..4].try_into().ok()?),
            usize::from_le_bytes(fields[4..].try_into().ok()?),
        )
    }

    fn sections(&self, category: &HelpNode) -> Option<Vec<HelpSectionSnapshot>> {
        let mut sections = Vec::new();
        let mut ordinal = 0u32;
        for section in self.children(category)? {
            let mut articles = Vec::new();
            for article in self.children(&section)? {
                articles.push(HelpArticleSnapshot {
                    id: article.id,
                    ordinal,
                    label_hash: article.label_hash,
                    label: String::new(),
                });
                ordinal = ordinal.checked_add(1)?;
            }
            sections.push(HelpSectionSnapshot {
                id: section.id,
                label_hash: section.label_hash,
                label: String::new(),
                articles,
            });
        }
        Some(sections)
    }
}

fn read_help_vm(
    base: usize,
    vm: usize,
    read: impl Fn(usize, &mut [u8]) -> bool,
    unlocked: impl Fn(usize, u32) -> Option<bool>,
    requested_category: Option<u32>,
) -> Option<HelpSnapshot> {
    let mut bytes = [0u8; 0x690];
    if base == 0
        || vm < 0x10000
        || !read(vm, &mut bytes)
        || usize::from_le_bytes(bytes[..8].try_into().ok()?) != base.checked_add(VT_HELP_VM_RVA)?
    {
        return None;
    }
    let word = |offset: usize| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    let source_count = word(0x01c);
    let array = usize::from_le_bytes(bytes[0x020..0x028].try_into().ok()?);
    let reader = HelpReader { read, unlocked };
    let mut categories = Vec::new();
    let mut sections = Vec::new();
    let target = requested_category.unwrap_or(word(0x684));
    for node in reader.nodes(source_count, array)? {
        if node.source_index == target {
            sections = reader.sections(&node)?;
        }
        categories.push(HelpCategorySnapshot {
            source_index: node.source_index,
            id: node.id,
            label_hash: node.label_hash,
            label: String::new(),
        });
    }
    Some(HelpSnapshot {
        active: true,
        app_hash: HELP_APP_HASH,
        page_id: HELP_PAGE_ID,
        vm_attached: true,
        source_count,
        primary_count: word(0x11c),
        derived_index: word(0x354) as i32,
        entry_count: word(0x44c),
        detail_count: word(0x544),
        title_hash: word(0x658),
        description_hash: word(0x65c),
        effective_detail_count: word(0x678),
        primary_index: word(0x684) as i32,
        secondary_index: word(0x688) as i32,
        categories,
        sections,
        ..HelpSnapshot::default()
    })
}

fn live_help_vm(mem: Memory, base: usize, vm: usize, target: Option<u32>) -> Option<HelpSnapshot> {
    // Serialize guarded copies with teardown. Release the lock before entering
    // the engine, which can re-enter the selection and destructor hooks.
    let current =
        || HELP_PAGE_ACTIVE.load(Ordering::Acquire) && HELP_VM_PTR.load(Ordering::Acquire) == vm;
    let read = |addr, out: &mut [u8]| {
        let Ok(_guard) = HELP_VM_SNAPSHOT.lock() else {
            return false;
        };
        current() && safe_read_bytes(addr, out)
    };
    let unlocked = |provider: usize, unlock: u32| {
        if !current() || (provider != 0 && provider < 0x10000) {
            return None;
        }
        // ABI verified 0x142383270: (provider: usize, unlock_id: u32) -> bool in al.
        let result = unsafe {
            mem.call_win64(
                base + FN_HELP_UNLOCKED_RVA,
                &[provider as u64, unlock as u64],
            )
        };
        result.ok().map(|value| value as u8 != 0)
    };
    read_help_vm(base, vm, read, unlocked, target)
}

fn help_tags(texts: impl Iterator<Item = String>) -> Vec<serde_json::Value> {
    let mut tags = std::collections::BTreeMap::new();
    for text in texts {
        let mut rest = text.as_str();
        while let Some(start) = rest.find('~') {
            let Some(end) = rest[start + 1..].find('~') else { break };
            let tag = &rest[start..start + end + 2];
            if end > 0 {
                let offset = text.len() - rest.len() + start;
                let entry = tags.entry(tag.to_owned()).or_insert_with(|| {
                    let begin = text[..offset].char_indices().rev().nth(24).map_or(0, |(i, _)| i);
                    (0usize, text[begin..].chars().take(96).collect::<String>())
                });
                entry.0 += 1;
            }
            rest = &rest[start + end + 2..];
        }
    }
    tags.into_iter().map(|(tag, (count, sample))| {
        serde_json::json!({ "tag": tag, "count": count, "sample": sample })
    }).collect()
}

fn valid_help_selection(snap: &HelpSnapshot, cat: u32, ord: u32) -> bool {
    cat < snap.source_count
        && cat < snap.primary_count
        && ord <= i32::MAX as u32
        && (cat != snap.primary_index as u32 || ord < snap.entry_count)
        && snap.categories.iter().any(|c| c.source_index == cat)
        && snap
            .sections
            .iter()
            .flat_map(|s| &s.articles)
            .any(|a| a.ordinal == ord)
}

// A submenu can outlive its parent Pause page. Only its own detach clears it.
// Match the low 32-bit app hash because page+0x80 and scene root_id can differ in the upper word.
fn track_submenu_attach(page: usize, id: u64) {
    let app = id as u32;
    let mod_on = MOD_ENABLED.load(Ordering::Relaxed);
    if app == SAVELOAD_APP_HASH {
        SAVELOAD_MODE_KNOWN.store(false, Ordering::Release);
        let now = monotonic_ms().max(1);
        let click = SAVELOAD_T_CLICK_MS.load(Ordering::Acquire);
        let pending_click = SAVELOAD_T_ATTACH_MS.load(Ordering::Acquire) == 0
            && now.saturating_sub(click) <= 5000;
        reset_saveload_timings(if pending_click { click } else { 0 });
        SAVELOAD_T_ATTACH_MS.store(now, Ordering::Release);
        let arm = mod_on && PACK_HAS_SAVELOAD_HOOK.load(Ordering::Acquire);
        LAST_SAVELOAD_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
        update_saveload_visibility(arm);
        SAVELOAD_GENERATION.fetch_add(1, Ordering::AcqRel);
        SAVELOAD_COVERED.store(false, Ordering::Release);
        SAVELOAD_PAGE_PTR.store(page, Ordering::Release);
        SAVELOAD_PAGE_ACTIVE.store(true, Ordering::Release);
        return;
    }
    if app == HELP_APP_HASH {
        let arm = mod_on && PACK_HAS_HELP_HOOK.load(Ordering::Acquire);
        LAST_HELP_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
        update_help_visibility(arm);
        HELP_PAGE_PTR.store(page, Ordering::Release);
        HELP_PAGE_ACTIVE.store(true, Ordering::Release);
    } else if app == PHOTO_APP_HASH {
        let arm = mod_on && PACK_HAS_PHOTO_HOOK.load(Ordering::Acquire);
        LAST_PHOTO_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
        update_photo_visibility(arm);
        PHOTO_PAGE_PTR.store(page, Ordering::Release);
        PHOTO_PAGE_ACTIVE.store(true, Ordering::Release);
    }
}

fn track_submenu_detach(page: usize) {
    if SAVELOAD_PAGE_PTR
        .compare_exchange(page, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        SAVELOAD_PAGE_ACTIVE.store(false, Ordering::Release);
        SAVELOAD_MODE_KNOWN.store(false, Ordering::Release);
        refresh_stage().cancel();
        SAVELOAD_COVERED.store(false, Ordering::Release);
        set_saveload_vm(None, 0);
        update_saveload_visibility(false);
    }
    if HELP_PAGE_PTR
        .compare_exchange(page, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        HELP_PAGE_ACTIVE.store(false, Ordering::Release);
        clear_help_vm(None);
    }
    if PHOTO_PAGE_PTR
        .compare_exchange(page, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        PHOTO_PAGE_ACTIVE.store(false, Ordering::Release);
        update_photo_visibility(false);
    }
}

unsafe extern "win64" fn hk_page_attach(page: usize) {
    guard_detour(|| unsafe { hk_page_attach_inner(page) })
}

unsafe fn hk_page_attach_inner(page: usize) {
    let pre_id = if page > 0x10000 {
        read_u64(page + 0x80)
    } else {
        None
    };
    let attach_generation = transitions::attaching(page, pre_id);
    let prearmed = pre_id.filter(|id| {
        matches!(*id as u32, PHOTO_APP_HASH | HELP_APP_HASH | SAVELOAD_APP_HASH)
    });
    if let Some(id) = prearmed {
        track_submenu_attach(page, id);
    }
    if pre_id == Some(PAUSE_PAGE_ID) && MOD_ENABLED.load(Ordering::Relaxed) && REPLACE_ESC_MENU.load(Ordering::Acquire) {
        PAUSE_YIELDING.store(true, Ordering::Release);
        HookBridge::set_pause_subdrawer_active(false);
        PAUSE_PAGE_PTR.store(page, Ordering::Release);
        transitions::arm_curtain_for_pause_open();
        transitions::handoff();
    }
    if pre_id == Some(SETTINGS_PAGE_ID) {
        SETTINGS_PAGE_PTR.store(page, Ordering::Release);
    }
    let orig_addr = ORIG_PAGE_ATTACH.load(Ordering::Acquire);
    if orig_addr != 0 {
        let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(orig_addr) };
        orig(page);
        transitions::attach_exit(attach_generation);
    }
    if page > 0x10000
        && let Some(id) = pre_id.or_else(|| read_u64(page + 0x80))
    {
        if id == PAUSE_PAGE_ID {
            PAUSE_YIELDING.store(true, Ordering::Release);
            HookBridge::set_pause_subdrawer_active(false);
            PAUSE_PAGE_PTR.store(page, Ordering::Release);
            // Reset subpage tracking on fresh Pause attach so any pre-existing gameplay/HUD
            // fwuiPage never falsely suppresses our Full Custom ESC Menu.
            if let Ok(mut pages) = ATTACHED_PAGES.lock() {
                reset_pause_pages(&mut pages);
                recompute_subpage_count(&pages);
            }
            // Queue UI-thread Pause visibility sync.
            if MOD_ENABLED.load(Ordering::Relaxed) && REPLACE_ESC_MENU.load(Ordering::Acquire) {
                PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
                PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
                transitions::arm_curtain_for_pause_open();
                transitions::handoff();
            }
        } else {
            if prearmed.is_none() {
                track_submenu_attach(page, id);
            }
            if (PAUSE_PAGE_PTR.load(Ordering::Acquire) != 0
                || SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire))
                && id != LANDING_PAGE_ID
                && let Ok(mut pages) = ATTACHED_PAGES.lock()
            {
                if !pages.iter().any(|p| p.0 == page) {
                    pages.push((page, id));
                }
                recompute_subpage_count(&pages);
            }
            if id == SETTINGS_PAGE_ID {
                SETTINGS_PAGE_GENERATION.fetch_add(1, Ordering::AcqRel);
                SETTINGS_LIST_GENERATION.fetch_add(1, Ordering::AcqRel);
                SETTINGS_PAGE_PTR.store(page, Ordering::Release);
                PENDING_SETTINGS_DIRTY.store(true, Ordering::Release);
                PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
                dirty_movies_raw();
            }
        }
        // Fresh Pause attaches yield until reconciliation establishes ownership.
        if id != PAUSE_PAGE_ID && transitions::menu_page(id) {
            transitions::handoff();
        }
    }
}

unsafe extern "win64" fn hk_page_detach(page: usize) {
    guard_detour(|| unsafe { hk_page_detach_inner(page) })
}

unsafe fn hk_page_detach_inner(page: usize) {
    if page > 0x10000 {
        let menu = read_u64(page + 0x80).is_some_and(transitions::menu_page);
        let was_custom_pause_open =
            REPLACE_ESC_MENU.load(Ordering::Acquire) && is_pause_root_active_fast();
        transitions::detaching(page);
        let was_pause = PAUSE_PAGE_PTR
            .compare_exchange(page, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        if was_pause {
            HookBridge::set_pause_subdrawer_active(false);
            PAUSE_YIELDING.store(false, Ordering::Release);
            MINIMAP_ALPHA_DIRTY.store(true, Ordering::Release);
            HUD_RESTORE.request();
            PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
        }
        track_submenu_detach(page);
        if SETTINGS_PAGE_PTR
            .compare_exchange(page, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            SETTINGS_VM_PTR.store(0, Ordering::Release);
            SETTINGS_IS_PENGVIN.store(false, Ordering::Release);
            LAST_SETTINGS_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
            HUD_RESTORE.request();
            PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
            dirty_movies_raw();
        }
        if let Ok(mut pages) = ATTACHED_PAGES.lock() {
            if was_pause {
                reset_pause_pages(&mut pages);
            } else {
                pages.retain(|p| p.0 != page);
            }
            recompute_subpage_count(&pages);
        }
        if menu {
            if was_pause {
                if transitions::curtain_active() {
                    transitions::handoff();
                } else if transitions::closing_active()
                    || (was_custom_pause_open
                        && MOD_ENABLED.load(Ordering::Relaxed)
                        && !transitions::map_open()
                        && !ALERT_ACTIVE.load(Ordering::Acquire))
                {
                    transitions::clear_curtain();
                    transitions::cancel();
                    transitions::close_handoff_post_detach();
                } else {
                    transitions::clear_curtain();
                    transitions::cancel();
                    transitions::cancel_close();
                }
            } else if pause_uncovered()
                && MOD_ENABLED.load(Ordering::Relaxed)
                && REPLACE_ESC_MENU.load(Ordering::Acquire)
            {
                PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
                if is_pause_root_active_fast() {
                    transitions::first_root(transitions::generation());
                }
                transitions::arm_curtain_for_pause_open();
                transitions::handoff();
            } else {
                transitions::handoff();
            }
        }
    }
    let orig_addr = ORIG_PAGE_DETACH.load(Ordering::Acquire);
    if orig_addr != 0 {
        let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(orig_addr) };
        orig(page);
    }
}

unsafe extern "win64" fn hk_select_tab(vm: usize) {
    guard_detour(|| unsafe { hk_select_tab_inner(vm) })
}

unsafe fn hk_select_tab_inner(vm: usize) {
    if vm > 0x10000 {
        SETTINGS_VM_PTR.store(vm, Ordering::Release);
        if let Some(idx) = read_u32(vm + SETTINGS_VM_TAB_IDX_OFF)
            && idx < 32
        {
            SETTINGS_TAB_IDX.store(idx, Ordering::Release);
        }
    }
    let orig_addr = ORIG_SELECT_TAB.load(Ordering::Acquire);
    if orig_addr != 0 {
        let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(orig_addr) };
        orig(vm);
    }
    SETTINGS_LIST_GENERATION.fetch_add(1, Ordering::AcqRel);
    if vm > 0x10000
        && let Some(idx) = read_u32(vm + SETTINGS_VM_TAB_IDX_OFF)
        && idx < 32
    {
        SETTINGS_TAB_IDX.store(idx, Ordering::Release);
    }
}

fn dirty_movies_raw() {
    let base = GAME_BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    for i in 0..MOVIE_SLOTS {
        let Some(wrapper) = read_usize(base + MOVIE_TABLE_RVA + i * MOVIE_REC) else {
            continue;
        };
        if wrapper < 0x10000 || read_usize(wrapper) != Some(base + WRAPPER_VT_RVA) {
            continue;
        }
        let flags_ptr = (wrapper + 0xCC) as *mut u8;
        unsafe {
            let cur = std::ptr::read_volatile(flags_ptr);
            std::ptr::write_volatile(flags_ptr, cur | 0x40);
        }
    }
}

unsafe extern "win64" fn hk_special_fx_activate(entry: usize) {
    guard_detour(|| {
        if MOD_ENABLED.load(Ordering::Relaxed)
            && WHEEL_SUPPRESS_NATIVE_FX.load(Ordering::Acquire)
            && entry >= 0x10000
        {
            let ch = read_u32(entry + 0x08).map(|v| (v & 0xFF) as u8).unwrap_or(0);
            if ch == 0x0A || ch == 0x0B {
                TIMECYCLE_BLOCKED.fetch_add(1, Ordering::Relaxed);
                return;
            }
        }
        let orig_addr = ORIG_TIMECYCLE_CHANNEL.load(Ordering::Acquire);
        if orig_addr != 0 {
            let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(orig_addr) };
            orig(entry);
        }
    })
}

unsafe extern "win64" fn hk_animpostfx_play(
    stack_hash: u32,
    p2: u32,
    p3: u32,
    strength: f32,
    flag: u8,
) {
    guard_detour(|| unsafe { hk_animpostfx_play_inner(stack_hash, p2, p3, strength, flag) })
}

unsafe fn hk_animpostfx_play_inner(
    stack_hash: u32,
    p2: u32,
    p3: u32,
    strength: f32,
    flag: u8,
) {
    let pause_open = PAUSE_PAGE_PTR.load(Ordering::Acquire) != 0
        || SUBPAGE_COUNT.load(Ordering::Acquire) > 0
        || SETTINGS_PAGE_PTR.load(Ordering::Acquire) != 0;
    let is_wheel_fx =
        stack_hash == WHEEL_SCRIPT_POSTFX_HASH || stack_hash == WHEEL_BLUR_POSTFX_HASH;
    let should_block = MOD_ENABLED.load(Ordering::Relaxed)
        && WHEEL_SUPPRESS_BLUR.load(Ordering::Acquire)
        && !pause_open
        && is_wheel_fx;

    LAST_POSTFX_HASH.store(stack_hash, Ordering::Relaxed);
    if let Ok(mut list) = RECENT_POSTFX.try_lock() {
        if list.len() >= 16 {
            list.remove(0);
        }
        list.push(PostFxCallRecord {
            hash: stack_hash,
            p2,
            strength,
            blocked: should_block,
        });
    }

    if should_block {
        POSTFX_BLOCKED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let orig_addr = ORIG_ANIMPOSTFX_PLAY.load(Ordering::Acquire);
    if orig_addr != 0 {
        let orig: extern "win64" fn(u32, u32, u32, f32, u8) =
            unsafe { std::mem::transmute(orig_addr) };
        orig(stack_hash, p2, p3, strength, flag);
    }
}

unsafe extern "win64" fn hk_text_lookup(bank: usize, key: u32, p3: usize, p4: usize) -> usize {
    guard_detour(|| unsafe { hk_text_lookup_inner(bank, key, p3, p4) })
}

unsafe fn hk_text_lookup_inner(bank: usize, key: u32, p3: usize, p4: usize) -> usize {
    let orig_addr = ORIG_TEXT_LOOKUP.load(Ordering::Acquire);
    if orig_addr == 0 {
        return 0;
    }
    let orig: extern "win64" fn(usize, u32, usize, usize) -> usize =
        unsafe { std::mem::transmute(orig_addr) };
    let obj = orig(bank, key, p3, p4);

    if obj > 0x10000 && !TEXT_BANK_READY.load(Ordering::Relaxed) {
        TEXT_BANK_ARG.store(bank, Ordering::Release);
        TEXT_BANK_READY.store(true, Ordering::Release);
    }
    if key != 0 && obj > 0x10000 {
        if let Ok(mut guard) = TEXT_CACHE.try_lock() {
            let map = guard.get_or_insert_with(HashMap::new);
            if map.len() < 1024
                && !map.contains_key(&key)
                && let Some(text) = read_localized_text_obj(obj, false)
            {
                map.insert(key, text);
            }
        }
    }
    obj
}

// Read to the terminator before decoding. A paragraph or a multibyte character
// can straddle a read boundary. Reject unterminated data instead of caching a prefix.
fn read_localized_string(
    address: usize,
    detect_wide: bool,
    read: impl Fn(usize, &mut [u8]) -> bool,
) -> Option<String> {
    if address <= 0x10000 {
        return None;
    }
    let mut bytes = Vec::new();
    let mut wide = false;
    let mut chunk = [0; 512];
    while bytes.len() < 1024 * 1024 {
        let start = address.checked_add(bytes.len())?;
        let n = chunk.len().min(4096 - start % 4096);
        if !read(start, &mut chunk[..n]) {
            return None;
        }
        let previous = bytes.len();
        bytes.extend_from_slice(&chunk[..n]);
        if previous < 4 && detect_wide {
            if bytes.len() < 4 {
                continue;
            }
            wide = bytes[0] != 0 && bytes[1] == 0 && bytes[2] != 0 && bytes[3] == 0;
        }
        let from = if previous < 4 { 0 } else { previous };
        let raw = if wide {
            let from = from & !1;
            let Some(end) = bytes[from..].chunks_exact(2).position(|w| w == [0, 0]) else {
                continue;
            };
            let words: Vec<_> = bytes[..from + end * 2]
                .chunks_exact(2)
                .map(|w| u16::from_le_bytes([w[0], w[1]]))
                .collect();
            String::from_utf16(&words).ok()?
        } else {
            let Some(end) = bytes[from..].iter().position(|&b| b == 0) else {
                continue;
            };
            bytes.truncate(from + end);
            String::from_utf8(bytes).ok()?
        };
        return (!raw.is_empty()
            && raw
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r')))
        .then_some(raw);
    }
    None
}

fn read_localized_text_obj(obj: usize, inline_buttons: bool) -> Option<String> {
    let raw = read_localized_string(read_usize(obj.checked_add(8)?)?, true, safe_read_bytes)?;
    let cleaned = decode_markup(&raw, inline_buttons);
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Returns the cached live title image base address.
pub fn title_base_addr() -> usize {
    GAME_BASE.load(Ordering::Acquire)
}

fn release_native_lock(mem: Memory, base: usize, lock: u64) -> bool {
    if base == 0 {
        return false;
    }
    // ABI verified 0x4d9dab0: (recursive_lock*) -> void.
    if let Err(signal) = unsafe { mem.call_win64(base + FN_LOCK_RELEASE_RVA, &[lock]) } {
        eprintln!("viui: native lock {lock:#x} release failed (signal {signal})");
        return false;
    }
    true
}

fn resolve_via_ctext_raw(mem: Memory, base: usize, key: u32) -> Option<String> {
    if base == 0 || key == 0 {
        return None;
    }
    let lock_addr = (base + CTEXT_LOCK_RVA) as u64;
    if unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock_addr]) }.is_err() {
        return None;
    }
    let mut ctx: u64 = 0xFFFF_FFFF_0000_0000;
    let raw_ptr = unsafe {
        mem.call_win64(
            base + FN_CTEXT_GET_RVA,
            &[std::ptr::addr_of_mut!(ctx) as u64, u64::from(key), 1],
        )
    }
    .ok()
    .map(|v| v as usize)
    .unwrap_or(0);

    let result = read_localized_string(raw_ptr, false, |addr, buf| mem.read(addr, buf));

    // Always release the global CText lock before returning.
    release_native_lock(mem, base, lock_addr);
    result
}

fn resolve_via_ctext(mem: Memory, base: usize, key: u32) -> Option<String> {
    resolve_via_ctext_raw(mem, base, key).and_then(|raw| {
        let cleaned = decode_localized_markup(&raw);
        (!cleaned.is_empty()).then_some(cleaned)
    })
}

fn is_formatting_markup_tag(tag: &str) -> bool {
    if tag.is_empty() || tag.starts_with('/') {
        return true;
    }
    if tag.len() == 1 {
        return matches!(
            tag.as_bytes()[0].to_ascii_lowercase(),
            b'r' | b'g'
                | b'b'
                | b'y'
                | b'p'
                | b'o'
                | b'c'
                | b'm'
                | b'u'
                | b's'
                | b'w'
                | b'h'
                | b'l'
                | b't'
                | b'q'
                | b'f'
                | b'd'
                | b'a'
                | b'i'
                | b'n'
        );
    }
    let upper = tag.to_ascii_uppercase();
    matches!(upper.as_str(), "BOLD" | "ITALIC" | "STRIKE" | "WS")
        || upper.starts_with("HC_")
        || upper.starts_with("HUD_COLOUR_")
        || upper.starts_with("COLOR_")
        || upper.starts_with("COLOUR_")
}

fn format_button_markup_tag(tag: &str) -> String {
    let mut s = tag.trim();
    for prefix in ["PAD_", "INPUT_", "BTN_", "BUTTON_", "ICON_", "KEY_"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest;
            break;
        }
    }
    if let Some(rest) = s.strip_prefix("FRONTEND_") {
        s = rest;
    }
    let upper = s.to_ascii_uppercase();
    match upper.as_str() {
        "LS" | "L3" => "L3".to_owned(),
        "RS" | "R3" => "R3".to_owned(),
        "SELECT" => "Select".to_owned(),
        "START" => "Start".to_owned(),
        "LT" | "RT" | "LB" | "RB" | "L1" | "L2" | "R1" | "R2" => upper,
        _ => s.replace('_', " "),
    }
}

fn format_converter_markup(raw: &str) -> Option<String> {
    let stripped = strip_markup(raw);
    if !stripped.is_empty() && stripped.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Some(stripped);
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '~' {
            let mut tag = String::new();
            for t in chars.by_ref() {
                if t == '~' {
                    break;
                }
                tag.push(t);
            }
            if tag.eq_ignore_ascii_case("n") {
                out.push('\n');
            } else if !is_formatting_markup_tag(&tag) {
                let label = format_button_markup_tag(&tag);
                if !label.is_empty() {
                    out.push_str(&label);
                }
            }
        } else if ch == '+' {
            out.push_str(" + ");
        } else {
            out.push(ch);
        }
    }
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn resolve_localized_text_for_converter(mem: Memory, key: u32) -> Option<String> {
    if key == 0 {
        return None;
    }
    let base = GAME_BASE.load(Ordering::Acquire);
    resolve_via_ctext_raw(mem, base, key)
        .and_then(|raw| format_converter_markup(&raw))
        .or_else(|| resolve_localized_text(mem, key))
}

/// Actively resolves any localized game text hash (e.g., radio station hash or weapon UI label
/// hash) across all loaded banks via `CText::Get` (`0x375D280`), with `TextLookup` fallback.
pub fn resolve_localized_text(mem: Memory, key: u32) -> Option<String> {
    if key == 0 {
        return None;
    }
    if let Some(hit) = lookup_cached_label(key) {
        return Some(hit);
    }
    let base = GAME_BASE.load(Ordering::Acquire);
    if let Some(text) = resolve_via_ctext(mem, base, key) {
        if let Ok(mut guard) = TEXT_CACHE.lock() {
            let map = guard.get_or_insert_with(HashMap::new);
            if map.len() < 2048 {
                map.insert(key, text.clone());
            }
        }
        return Some(text);
    }
    resolve_from_text_bank(mem, key, false)
}

fn resolve_help_text(mem: Memory, key: u32) -> String {
    if key == 0 {
        return String::new();
    }
    // TEXT_CACHE holds stripped labels. Always decode the original text first.
    resolve_via_ctext_raw(mem, GAME_BASE.load(Ordering::Acquire), key)
        .map(|raw| decode_markup(&raw, true))
        .filter(|text| !text.is_empty())
        .or_else(|| resolve_from_text_bank(mem, key, true))
        .or_else(|| lookup_cached_label(key))
        .unwrap_or_default()
}

fn resolve_from_text_bank(mem: Memory, key: u32, inline_buttons: bool) -> Option<String> {
    let orig = ORIG_TEXT_LOOKUP.load(Ordering::Acquire);
    if title_base_addr() == 0 || orig == 0 || !TEXT_BANK_READY.load(Ordering::Acquire) {
        return None;
    }
    let seen_bank = TEXT_BANK_ARG.load(Ordering::Acquire);
    let banks = if seen_bank == 0 {
        [0usize, 0xFFFF_FFFF]
    } else {
        [seen_bank, 0usize]
    };
    for bank in banks {
        let Ok(raw_obj) =
            (unsafe { mem.call_win64(orig, &[bank as u64, u64::from(key), 0, 0]) })
        else {
            continue;
        };
        let obj = raw_obj as usize;
        if obj > 0x10000
            && let Some(text) = read_localized_text_obj(obj, inline_buttons)
        {
            if inline_buttons {
                return Some(text);
            }
            if let Ok(mut guard) = TEXT_CACHE.lock() {
                let map = guard.get_or_insert_with(HashMap::new);
                if map.len() < 2048 {
                    map.insert(key, text.clone());
                }
            }
            return Some(text);
        }
    }
    None
}

fn strip_markup(raw: &str) -> String {
    decode_localized_markup(raw).trim().to_owned()
}

// Preserve leading, trailing, and repeated paragraph breaks in cached text.
fn decode_localized_markup(raw: &str) -> String {
    decode_markup(raw, false)
}

// The converter's plain-text fast path and whitespace folding lose mixed
// prose/button runs and paragraph breaks. Share its tag rules only.
pub(crate) fn decode_markup(raw: &str, inline_buttons: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '~' {
            let mut tag = String::new();
            for t in chars.by_ref() {
                if t == '~' {
                    break;
                }
                tag.push(t);
            }
            if tag.eq_ignore_ascii_case("n") {
                out.push('\n');
            } else if inline_buttons && !is_formatting_markup_tag(&tag) {
                let label = format_button_markup_tag(&tag);
                if !label.is_empty() {
                    out.push('[');
                    out.push_str(if label.eq_ignore_ascii_case("alt") {
                        "Alt"
                    } else {
                        &label
                    });
                    out.push(']');
                }
            }
        } else {
            out.push(ch);
        }
    }
    out.trim_matches([' ', '\t']).to_owned()
}

pub fn lookup_cached_label(hash: u32) -> Option<String> {
    TEXT_CACHE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|m| m.get(&hash).cloned()))
}

#[derive(Debug, Clone, Copy)]
pub enum ConverterInput {
    Int(i32),
    Float { val: f32, min: f32, max: f32 },
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct ConverterTypeInfo {
    subtype: u32,
    kind: u8,
    ns: u8,
}

#[repr(C)]
struct ConverterAccessorVtable {
    _pad: [usize; 10],
    get_ptr: unsafe extern "win64" fn(*const ConverterAccessor) -> *const u8,
    get_size: unsafe extern "win64" fn(*const ConverterAccessor) -> usize,
    get_type: unsafe extern "win64" fn(*const ConverterAccessor) -> u8,
    get_info: unsafe extern "win64" fn(*const ConverterAccessor, *mut u8) -> *mut u8,
}

#[repr(C)]
struct ConverterAccessor {
    vtable: &'static ConverterAccessorVtable,
    data_ptr: *const u8,
    data_size: usize,
    par_type: u8,
    info: ConverterTypeInfo,
}

unsafe extern "win64" fn conv_acc_get_ptr(acc: *const ConverterAccessor) -> *const u8 {
    guard_detour(|| unsafe { (*acc).data_ptr })
}

unsafe extern "win64" fn conv_acc_get_size(acc: *const ConverterAccessor) -> usize {
    guard_detour(|| unsafe { (*acc).data_size })
}

unsafe extern "win64" fn conv_acc_get_type(acc: *const ConverterAccessor) -> u8 {
    guard_detour(|| unsafe { (*acc).par_type })
}

unsafe extern "win64" fn conv_acc_get_info(
    acc: *const ConverterAccessor,
    out: *mut u8,
) -> *mut u8 {
    guard_detour(|| {
        // ABI verified 0x14100baec / 0x14100bb20: engine passes tight 8-byte stack slots and writes strictly 6 bytes.
        let info = unsafe { (*acc).info };
        unsafe {
            std::ptr::write_unaligned(out as *mut u32, info.subtype);
            *out.add(4) = info.kind;
            *out.add(5) = info.ns;
        }
        out
    })
}

static CONVERTER_ACCESSOR_VTABLE: ConverterAccessorVtable = ConverterAccessorVtable {
    _pad: [0; 10],
    get_ptr: conv_acc_get_ptr,
    get_size: conv_acc_get_size,
    get_type: conv_acc_get_type,
    get_info: conv_acc_get_info,
};

pub fn clear_ui_converter_cache() {
    if let Ok(mut guard) = CONVERTER_CACHE.lock() {
        *guard = None;
    }
}

/// Looks up a single-value `fwuiValueConverter` by hash in `fwuiConverterDictionary` (`0x1474fa5c0`).
/// Returns `(converter_ptr, vtable_rva)` only when `vtable[2]` matches `base + 0x0100_BAB0`.
pub fn lookup_ui_converter(mem: Memory, format_hash: u32) -> Option<(usize, usize)> {
    if format_hash == 0 {
        return None;
    }
    let base = GAME_BASE.load(Ordering::Acquire);
    if base == 0 {
        return None;
    }
    let dict = unsafe { mem.read_val::<usize>(base + RVA_FWUI_CONVERTER_DICT_PTR) }
        .filter(|&p| p >= 0x10000)?;
    let count = unsafe { mem.read_val::<u16>(dict + 0x10) }? as usize;
    if count == 0 || count > 4096 {
        return None;
    }
    let entries = unsafe { mem.read_val::<usize>(dict + 0x08) }.filter(|&p| p >= 0x10000)?;
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let key = unsafe { mem.read_val::<u32>(entries + mid * 0x10) }?;
        if key < format_hash {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo >= count {
        return None;
    }
    let key = unsafe { mem.read_val::<u32>(entries + lo * 0x10) }?;
    if key != format_hash {
        return None;
    }
    let conv_ptr =
        unsafe { mem.read_val::<usize>(entries + lo * 0x10 + 0x08) }.filter(|&p| p >= 0x10000)?;
    let vtable = unsafe { mem.read_val::<usize>(conv_ptr) }.filter(|&p| p >= 0x10000)?;
    let vt2 = unsafe { mem.read_val::<usize>(vtable + 0x10) }?;
    if vt2 != base + RVA_FWUI_CONVERTER_CONVERT_WRAPPER {
        return None;
    }
    Some((conv_ptr, vtable.saturating_sub(base)))
}

fn invoke_ui_converter(
    mem: Memory,
    conv_ptr: usize,
    wrapper_fn: usize,
    src_ptr: *const u8,
    src_size: usize,
    src_type: u8,
) -> Option<String> {
    if title_base_addr() == 0 {
        return None;
    }
    let src_acc = ConverterAccessor {
        vtable: &CONVERTER_ACCESSOR_VTABLE,
        data_ptr: src_ptr,
        data_size: src_size,
        par_type: src_type,
        info: ConverterTypeInfo {
            subtype: 0,
            kind: 1,
            ns: 0xFF,
        },
    };

    // Probe 1: plain UTF-8 char[128] ({0, 1, 0xFF}). Must run before subtype 9 because 0x1422e27e0
    // JOAAT-hashes plaintext strings when the destination asks for subtype 9.
    let mut dst_buf = [0u8; 128];
    let dst_str_acc = ConverterAccessor {
        vtable: &CONVERTER_ACCESSOR_VTABLE,
        data_ptr: std::ptr::null(),
        data_size: dst_buf.len(),
        par_type: 0x0B,
        info: ConverterTypeInfo {
            subtype: 0,
            kind: 1,
            ns: 0xFF,
        },
    };
    // ABI verified 0x14100bab0: fwuiValueConverter::vtable[2](this, src_acc, dst_acc, dst_ptr) -> u32
    if let Ok(rc) = unsafe {
        mem.call_win64(
            wrapper_fn,
            &[
                conv_ptr as u64,
                &src_acc as *const _ as u64,
                &dst_str_acc as *const _ as u64,
                dst_buf.as_mut_ptr() as u64,
            ],
        )
    } && (rc as u32) != 0
    {
        let end = dst_buf
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(dst_buf.len());
        if end > 0 {
            let raw = String::from_utf8_lossy(&dst_buf[..end]);
            let cleaned = strip_markup(&raw);
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }

    // Probe 2: GXT2 key hash ({9, 1, 0xFF} / atFinalHashString).
    let mut dst_hash: u32 = 0;
    let dst_hash_acc = ConverterAccessor {
        vtable: &CONVERTER_ACCESSOR_VTABLE,
        data_ptr: std::ptr::null(),
        data_size: std::mem::size_of::<u32>(),
        par_type: 0x0B,
        info: ConverterTypeInfo {
            subtype: 9,
            kind: 1,
            ns: 0xFF,
        },
    };
    // ABI verified 0x14100bab0: fwuiValueConverter::vtable[2](this, src_acc, dst_acc, dst_ptr) -> u32
    if let Ok(rc) = unsafe {
        mem.call_win64(
            wrapper_fn,
            &[
                conv_ptr as u64,
                &src_acc as *const _ as u64,
                &dst_hash_acc as *const _ as u64,
                &mut dst_hash as *mut u32 as u64,
            ],
        )
    } && (rc as u32) != 0
        && dst_hash != 0
    {
        return resolve_localized_text_for_converter(mem, dst_hash);
    }

    None
}

/// Formats a setting value through the engine's `fwuiValueConverter` registry with caching.
pub fn format_via_ui_converter(
    mem: Memory,
    format_hash: u32,
    input: ConverterInput,
) -> Option<String> {
    if format_hash == 0 {
        return None;
    }
    let base = GAME_BASE.load(Ordering::Acquire);
    if base == 0 {
        return None;
    }
    let Some((conv_ptr, vt_rva)) = lookup_ui_converter(mem, format_hash) else {
        return None;
    };
    let effective_float = match input {
        ConverterInput::Float { val, min, max } => {
            if vt_rva == RVA_FWUI_FLOAT_PCT_CONVERTER_VT && (max - min) > 1.001 {
                let scale_100 = unsafe { mem.read_val::<u32>(conv_ptr + 0x30) }.unwrap_or(0);
                if scale_100 == 1 {
                    ((val - min) / (max - min)).clamp(0.0, 1.0)
                } else {
                    val
                }
            } else {
                val
            }
        }
        ConverterInput::Int(_) => 0.0,
    };
    let cache_key = match input {
        ConverterInput::Int(v) => (format_hash, 0u8, v as u32),
        ConverterInput::Float { .. } => (format_hash, 2u8, effective_float.to_bits()),
    };
    if let Ok(guard) = CONVERTER_CACHE.lock()
        && let Some(map) = guard.as_ref()
        && let Some(cached) = map.get(&cache_key)
    {
        return cached.clone();
    }

    let wrapper_fn = base + RVA_FWUI_CONVERTER_CONVERT_WRAPPER;
    let result = match input {
        ConverterInput::Int(v) => {
            invoke_ui_converter(mem, conv_ptr, wrapper_fn, (&v as *const i32).cast(), 4, 0x05)
        }
        ConverterInput::Float { .. } => invoke_ui_converter(
            mem,
            conv_ptr,
            wrapper_fn,
            (&effective_float as *const f32).cast(),
            4,
            0x07,
        ),
    };

    if let Ok(mut guard) = CONVERTER_CACHE.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        if map.len() < 2048 {
            map.insert(cache_key, result.clone());
        }
    }
    result
}

fn find_pause_grid_dfs(mem: Memory, base: usize, node: usize, depth: u32, visited: &mut usize) -> Option<usize> {
    if node < 0x10000 || depth > 10 || *visited > 512 {
        return None;
    }
    *visited += 1;
    let vt = unsafe { mem.read_val::<usize>(node) }.and_then(rva_if_image)?;
    let id = unsafe { mem.read_val::<u64>(node + 0x80) }.unwrap_or(0);
    if vt == VT_FWUI_GRID_RVA && id == PAUSE_GRID_ID {
        return Some(node);
    }
    if matches!(vt, VT_BG_RECT_RVA | VT_FWUI_IMAGE_RVA | VT_FWUI_TEXT_RVA) {
        return None;
    }
    let nch = unsafe { mem.read_val::<u32>(node + 0x16C) }.unwrap_or(0).min(32) as usize;
    let arr = unsafe { mem.read_val::<usize>(node + 0x170) }.unwrap_or(0);
    if arr < 0x10000 {
        return None;
    }
    for i in 0..nch {
        if let Some(child) = unsafe { mem.read_val::<usize>(arr + i * 8) }
            && let Some(found) = find_pause_grid_dfs(mem, base, child, depth + 1, visited)
        {
            return Some(found);
        }
    }
    None
}

fn find_fc_on_node(
    mem: Memory,
    base: usize,
    node: usize,
    primary_ty: u32,
    secondary_ty: u32,
) -> Option<(usize, usize, bool)> {
    if base == 0 {
        return None;
    }
    let bag = unsafe { mem.read_val::<usize>(node + 0x78) }.unwrap_or(0);
    if bag < 0x10000 {
        return None;
    }
    if primary_ty != 0
        && let Ok(p) = unsafe {
            mem.call_win64(
                base + FN_FIND_COMPONENT_RVA,
                &[bag as u64, u64::from(primary_ty)],
            )
        }
        && (p as usize) >= 0x10000
    {
        return Some((p as usize, FN_SET_FOCUS_PRIMARY_RVA, true));
    }
    if secondary_ty != 0
        && let Ok(p) = unsafe {
            mem.call_win64(
                base + FN_FIND_COMPONENT_RVA,
                &[bag as u64, u64::from(secondary_ty)],
            )
        }
        && (p as usize) >= 0x10000
    {
        return Some((p as usize, FN_SET_FOCUS_SECONDARY_RVA, false));
    }
    None
}

fn get_focused_node_for_fc(mem: Memory, base: usize, fc: usize, is_primary: bool) -> Option<usize> {
    if base == 0 {
        return None;
    }
    if fc < 0x10000 {
        return None;
    }
    let bag = unsafe { mem.read_val::<usize>(fc + 0x30) }.filter(|&p| p >= 0x10000)?;
    let owner = unsafe { mem.call_win64(base + FN_BAG_TO_OWNER_RVA, &[bag as u64]) }.ok()?;
    let (off0, off1) = if is_primary {
        (0x78, 0x80)
    } else {
        (0x70, 0x78)
    };
    let p0 = unsafe { mem.read_val::<usize>(fc + off0) }.filter(|&p| p >= 0x10000)?;
    let p1 = unsafe { mem.read_val::<usize>(fc + off1) }.unwrap_or(0);
    let node = unsafe {
        mem.call_win64(
            base + FN_GET_FOCUSED_NODE_RVA,
            &[p0 as u64, p1 as u64, owner],
        )
    }
    .ok()? as usize;
    (node >= 0x10000).then_some(node)
}

// ABI verified 0x142329e60: accept behavior component bag, type and dispatch fields.
fn pause_container(vt: usize) -> bool {
    matches!(vt, VT_FWUI_LIST_ITEM_RVA | VT_FWUI_CONTAINER_RVA)
}

// ABI verified 0x142a2d520: +16c count, +170 child array, +70 parent backlink.
fn pause_children(mem: Memory, node: usize) -> impl DoubleEndedIterator<Item = usize> {
    photo_children(mem, node, 512).filter_map(move |(_, child)| {
        (child <= isize::MAX as usize && pause_ptr(mem, child + 0x70) == Some(node)).then_some(child)
    })
}

fn find_row_accept<T>(
    mem: Memory,
    node: usize,
    depth: u32,
    visited: &mut usize,
    inspect: &impl Fn(usize) -> Option<T>,
) -> Option<T> {
    if node < 0x10000 || depth > 3 || *visited >= 32 {
        return None;
    }
    *visited += 1;
    if let Some(hit) = inspect_row_components(mem, node, inspect) {
        return Some(hit);
    }
    if depth < 3 {
        for child in pause_children(mem, node) {
            if let Some(hit) = find_row_accept(mem, child, depth + 1, visited, inspect) {
                return Some(hit);
            }
        }
    }
    None
}

// ABI verified 0x140c80c30: node +0x78 component bag and +8 count.
fn inspect_row_components<T>(
    mem: Memory,
    node: usize,
    inspect: &impl Fn(usize) -> Option<T>,
) -> Option<T> {
    let bag = unsafe { mem.read_val::<usize>(node + 0x78) }.filter(|&p| p >= 0x10000)?;
    let arr = unsafe { mem.read_val::<usize>(bag) }.filter(|&p| p >= 0x10000)?;
    let cnt = (unsafe { mem.read_val::<u16>(bag + 8) }? as usize).min(32);
    for i in 0..cnt {
        let Some(comp) = (unsafe { mem.read_val::<usize>(arr + i * 8) })
            .filter(|&p| p >= 0x10000)
        else {
            continue;
        };
        if unsafe { mem.read_val::<usize>(comp) }.and_then(rva_if_image)
            != Some(VT_COMP_BEHAVIOR_RVA)
        {
            continue;
        }
        // ABI verified 0x142329e60: accept component hash at +0x38.
        if unsafe { mem.read_val::<u32>(comp + 0x38) } != Some(ACCEPT_COMP_HASH) {
            continue;
        }
        if let Some(hit) = inspect(comp) {
            return Some(hit);
        }
    }
    None
}

// ABI verified 0x142329e60: inline event +0x78 and context +0x40.
fn row_component_flow(mem: Memory, comp: usize) -> Option<(u32, usize)> {
    let event = unsafe { mem.read_val::<u32>(comp + 0x78) }?;
    let ctx = unsafe { mem.read_val::<usize>(comp + 0x40) }?;
    (event != 0 && ctx >= 0x10000).then_some((event, ctx))
}

fn extract_row_flow_action(mem: Memory, item: usize) -> Option<(u32, usize)> {
    find_row_accept(mem, item, 0, &mut 0, &|comp| row_component_flow(mem, comp))
}

// ABI verified 0x142329e60: eligible accept dispatch via inline flow or three pointer legs.
fn has_row_accept_dispatch(mem: Memory, item: usize) -> bool {
    find_row_accept(mem, item, 0, &mut 0, &|comp| {
        // ABI verified 0x142329e60: +0x3c bit zero, then flow or +0x68/+0x70/+0x60.
        if unsafe { mem.read_val::<u8>(comp + 0x3c) }? & 1 == 0 {
            return None;
        }
        (row_component_flow(mem, comp).is_some()
            || [0x68, 0x70, 0x60].into_iter().any(|offset| {
                unsafe { mem.read_val::<usize>(comp + offset) }.is_some_and(|p| p >= 0x10000)
            }))
        .then_some(())
    }).is_some()
}

fn collect_pause_grids_dfs(
    mem: Memory,
    base: usize,
    node: usize,
    depth: u32,
    visited: &mut usize,
    out: &mut Vec<(usize, u64)>,
) {
    if node < 0x10000 || depth > 10 || *visited > 512 {
        return;
    }
    *visited += 1;
    let Some(vt) = (unsafe { mem.read_val::<usize>(node) }).and_then(rva_if_image) else {
        return;
    };
    let id = unsafe { mem.read_val::<u64>(node + 0x80) }.unwrap_or(0);
    if vt == VT_FWUI_GRID_RVA {
        if !out.iter().any(|(p, _)| *p == node) {
            out.push((node, id));
        }
        // Keep descending in case nested sub-grids exist inside a Pause container.
    }
    if matches!(vt, VT_BG_RECT_RVA | VT_FWUI_IMAGE_RVA | VT_FWUI_TEXT_RVA) {
        return;
    }
    for child in pause_children(mem, node) {
        collect_pause_grids_dfs(mem, base, child, depth + 1, visited, out);
    }
}

fn find_fwui_text_label_dfs(
    mem: Memory,
    node: usize,
    depth: u32,
    visited: &mut usize,
) -> Option<String> {
    if node < 0x10000 || depth > 8 || *visited > 128 {
        return None;
    }
    *visited += 1;
    let vt = unsafe { mem.read_val::<usize>(node) }.and_then(rva_if_image)?;
    if matches!(vt, VT_FWUI_TEXT_RVA | 0x61a_38e0) {
        let text = read_photo_node_text(mem, node);
        return (!text.trim().is_empty()).then_some(text);
    }
    for child in pause_children(mem, node) {
        if let Some(label) = find_fwui_text_label_dfs(mem, child, depth + 1, visited) {
            return Some(label);
        }
    }
    None
}

const PHOTO_TAB_CTRL_ID: u64 = 0x462D_15F5_4400_59D3;
const VT_FWUI_TAB_CONTROL_RVA: usize = 0x0631_49A0;
// ABI verified 0x142a2eb70: (tab_ctrl: usize, target_index: i32, forward: u8) -> void; invokes 0x142a2e920 (SelectTabByIndex 0x142a2f040 + TabContentSwitcher 0x142a2edd0) and publishes TabChanged event via 0x142a2ee20.
const FN_TAB_CONTROL_SWITCH_TAB_RVA: usize = 0x02A2_EB70;
// ABI verified 0x142a2ea00 & 0x142a261a0: (tab_comp: usize /* tab_ctrl+0x1d8 */, owner_node: usize /* tab_ctrl */, flags: u32 /* 0x10=next, 0x20=prev */) -> u32.
const FN_TAB_CONTROL_DISPATCH_BEHAVIOR_RVA: usize = 0x02A2_61A0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum MutatorKind {
    I32,
    F32,
    F64,
    I64,
    ClampI32,
    ClampF32,
    ClampF64,
    ClampU64,
    Stateless,
}
const VT_MUTATOR_I32_RVA: usize = 0x061B_7360;
const VT_MUTATOR_F32_RVA: usize = 0x061B_74B0;
const VT_MUTATOR_F64_RVA: usize = 0x061B_75B0;
const VT_MUTATOR_I64_RVA: usize = 0x061B_7700;
const VT_MUTATOR_CLAMP_I32_RVA: usize = 0x061B_86F0;
const VT_MUTATOR_CLAMP_F32_RVA: usize = 0x061B_8870;
const VT_MUTATOR_CLAMP_F64_RVA: usize = 0x061B_89A0;
const VT_MUTATOR_CLAMP_U64_RVA: usize = 0x061B_8B20;
const VT_STEPPER_STATELESS_RVA: usize = 0x061B_98B0;

fn classify_mutator_vt(vt: usize) -> Option<MutatorKind> {
    use MutatorKind::*;
    Some(match vt {
        VT_MUTATOR_I32_RVA => I32,
        VT_MUTATOR_F32_RVA => F32,
        VT_MUTATOR_F64_RVA => F64,
        VT_MUTATOR_I64_RVA => I64,
        VT_MUTATOR_CLAMP_I32_RVA => ClampI32,
        VT_MUTATOR_CLAMP_F32_RVA => ClampF32,
        VT_MUTATOR_CLAMP_F64_RVA => ClampF64,
        VT_MUTATOR_CLAMP_U64_RVA => ClampU64,
        VT_STEPPER_STATELESS_RVA => Stateless,
        _ => return None,
    })
}

#[repr(C)]
struct StepEvent {
    vtable_or_pad: u64,
    delta: i8,
    _pad: [u8; 7],
}

#[derive(Default, Debug, Clone, Copy, serde::Serialize)]
struct MutatorFields {
    cur: Option<f64>,
    step: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
    wrap: Option<bool>,
    max_inclusive: Option<bool>,
}

fn compute_mutator_drag_delta(
    fields: MutatorFields,
    meter: Option<[f64; 3]>,
    frac: f32,
) -> Option<i32> {
    let (lo, hi, cur) = match (fields.min, fields.max) {
        (Some(lo), Some(hi)) => (
            lo,
            hi - if fields.max_inclusive? { 0. } else { 1. },
            fields.cur?,
        ),
        (None, None) => {
            let [lo, hi, value] = meter?;
            (lo, hi, fields.cur.unwrap_or(value))
        }
        _ => return None,
    };
    let step = fields.step?;
    if !frac.is_finite()
        || ![lo, hi, cur, step].into_iter().all(f64::is_finite)
        || hi < lo
        || step == 0.
    {
        return None;
    }
    let target = lo + (hi - lo) * f64::from(frac.clamp(0., 1.));
    let mut delta = ((target - cur) / step).round();
    // A non-divisible step must not wrap a drag past the opposite endpoint.
    if fields.wrap == Some(true) && !(lo..=hi).contains(&step.mul_add(delta, cur)) {
        delta = ((target - cur) / step).trunc();
    }
    delta
        .is_finite()
        .then(|| delta.clamp(-10000., 10000.) as i32)
}

fn mutator_fields(mem: Memory, comp: usize, kind: MutatorKind) -> Option<MutatorFields> {
    use MutatorKind::*;
    let wide = matches!(kind, F64 | I64 | ClampF64 | ClampU64);
    let read = |offset: usize| -> Option<f64> {
        // ABI verified 0x142337280: typed value at +a0, bounds at +b0/b4 (wide +b8/c0).
        unsafe {
            Some(match kind {
                I32 | ClampI32 => mem.read_val::<i32>(comp + offset)? as f64,
                F32 | ClampF32 => mem.read_val::<f32>(comp + offset)? as f64,
                F64 | ClampF64 => mem.read_val::<f64>(comp + offset)?,
                I64 => mem.read_val::<i64>(comp + offset)? as f64,
                ClampU64 => mem.read_val::<u64>(comp + offset)? as f64,
                Stateless => return None,
            })
        }
    };
    if kind == Stateless {
        return Some(MutatorFields::default());
    }
    let mut fields = MutatorFields {
        cur: Some(read(0xa0)?),
        step: Some(match kind {
            // ABI verified 0x142335d20: 64-bit integer lanes have signed i32 step at +a8.
            I64 | ClampU64 => unsafe { mem.read_val::<i32>(comp + 0xa8)? as f64 },
            _ => read(if wide { 0xa8 } else { 0xa4 })?,
        }),
        ..Default::default()
    };
    if matches!(kind, ClampI32 | ClampF32 | ClampF64 | ClampU64) {
        fields.min = Some(read(if wide { 0xb8 } else { 0xb0 })?);
        fields.max = Some(read(if wide { 0xc0 } else { 0xb4 })?);
        let flags = comp + if wide { 0xc8 } else { 0xb8 };
        // ABI verified 0x142336470: wrap, inclusive bytes following max.
        fields.wrap = Some(unsafe { mem.read_val::<u8>(flags)? } != 0);
        fields.max_inclusive = Some(unsafe { mem.read_val::<u8>(flags + 1)? } != 0);
    }
    Some(fields)
}

#[derive(Default)]
struct PhotoBindings {
    components: Vec<usize>,
    mutator: Option<(usize, usize, MutatorKind)>,
    meter: Option<[f64; 3]>,
    accept: Option<(u32, usize)>,
}

impl PhotoBindings {
    fn uses_amount_action(&self) -> bool {
        // ABI verified 0x142332b30: only the stateless stepper emits signed delta events.
        // A plain meter supplies display data and proves no amount action.
        self.meter.is_some() && matches!(self.mutator, Some((_, _, MutatorKind::Stateless)))
    }
}

fn photo_bindings(mem: Memory, row: usize) -> PhotoBindings {
    let mut b = PhotoBindings::default();
    let mut accept_count = 0;
    walk_photo_nodes(mem, row, 12, |node, _, vt| {
        if vt == VT_FWUI_METER_RVA && b.meter.is_none() {
            // ABI verified 0x14619f340: meter min, max and live value.
            b.meter =
                Some([0x1e0, 0x1e4, 0x1ec].map(|off| {
                    unsafe { mem.read_val::<f32>(node + off) }.unwrap_or(f32::NAN) as f64
                }));
        }
        // ABI verified 0x140c80c30: node component bag +78, array and u16 length.
        unsafe {
            let Some(bag) = mem.read_val::<usize>(node + 0x78).filter(|p| *p >= 0x10000) else {
                return true;
            };
            let Some(arr) = mem.read_val::<usize>(bag).filter(|p| *p >= 0x10000) else {
                return true;
            };
            for i in 0..mem.read_val::<u16>(bag + 8).unwrap_or(0) as usize {
                let Some(comp) = mem.read_val::<usize>(arr + i * 8).filter(|p| *p >= 0x10000)
                else {
                    continue;
                };
                let Some(rva) = mem.read_val::<usize>(comp).and_then(rva_if_image) else {
                    continue;
                };
                b.components.push(rva);
                // ABI verified 0x14232cc00 -> 0x142329df0: Accept owner, behavior and enable gates.
                if rva == VT_COMP_BEHAVIOR_RVA
                    && mem.read_val::<u32>(comp + 0x38) == Some(ACCEPT_COMP_HASH)
                    && mem.read_val::<usize>(comp + 0x30) == Some(bag)
                    && mem.read_val::<u8>(comp + 0x58).is_some_and(|v| v & 2 != 0)
                    && mem.read_val::<u8>(comp + 0x3c).is_some_and(|v| v & 1 != 0)
                    && (mem.read_val::<u8>(comp + 0x50).is_some_and(|v| v & 2 != 0)
                        || mem.read_val::<u8>(node + 0x153).is_some_and(|v| v & 1 != 0))
                {
                    accept_count += 1;
                    b.accept = row_component_flow(mem, comp);
                }
                if let Some(kind) = classify_mutator_vt(rva)
                    && b.mutator
                        .is_none_or(|(_, _, k)| k == MutatorKind::Stateless)
                {
                    b.mutator = Some((comp, rva, kind));
                }
            }
        }
        true
    });
    if accept_count != 1 {
        b.accept = None;
    }
    b
}

#[derive(Default)]
struct PhotoNodes {
    ctrl: usize,
    grid: usize,
    count: u32,
}

fn with_photo_nodes<T>(
    mem: Memory,
    read: impl FnOnce(usize, PhotoNodes) -> Option<T>,
) -> Option<T> {
    let base = GAME_BASE.load(Ordering::Acquire);
    if base == 0 || !PHOTO_PAGE_ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    with_fwui_manager(mem, base, |_| {
        let page = PHOTO_PAGE_PTR.load(Ordering::Acquire);
        if page < 0x10000 {
            return None;
        }
        let mut nodes = PhotoNodes::default();
        walk_photo_nodes(mem, page, 12, |node, _, vt| {
            // ABI verified 0x142a2f040: tab grid child count +16c, scene id +80.
            let id = unsafe { mem.read_val::<u64>(node + 0x80) };
            if id == Some(PHOTO_TAB_CTRL_ID) || (nodes.ctrl == 0 && vt == VT_FWUI_TAB_CONTROL_RVA) {
                nodes.ctrl = node;
            }
            match id {
                Some(PHOTO_TAB_GRID_ID) => {
                    // ABI verified 0x142a2f040: tab grid child count at +16c.
                    nodes.count = unsafe { mem.read_val::<u32>(node + 0x16c) }.unwrap_or(0);
                    false
                }
                Some(PHOTO_ROW_GRID_ID) => {
                    nodes.grid = node;
                    false
                }
                Some(PHOTO_GRID_OVERLAY_ID) => false,
                _ => true,
            }
        });
        read(base, nodes)
    })
}

fn with_fwui_manager<T>(
    mem: Memory,
    base: usize,
    read: impl FnOnce(usize) -> Option<T>,
) -> Option<T> {
    if base == 0 {
        return None;
    }
    // ABI verified 0x140004b40: manager lock at +1420.
    let mgr = diagnostic_ptr(mem, base + FWUI_MANAGER_RVA)?;
    let lock = (mgr + FWUI_MGR_LOCK_OFF) as u64;
    // ABI verified 0x140004b40: (lock_ptr) -> void.
    unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock]) }.ok()?;
    let result = read(mgr);
    // ABI verified 0x144d9dab0: (lock_ptr) -> void. Never dispatch on release failure.
    release_native_lock(mem, base, lock).then_some(())?;
    result
}

// Called under with_settings_vm for both snapshots and tab selection.
pub(crate) fn settings_tab_count(mem: Memory, vm: usize) -> Option<usize> {
    if title_base_addr() == 0 {
        return None;
    }
    let tabs = vm + SETTINGS_VM_TABS_OFF;
    let vt = diagnostic_ptr(mem, tabs)?;
    let get_count = diagnostic_ptr(mem, vt + 0x78)?;
    // ABI verified 0x14239d1d7: collection virtual +0x78 (vm+0xed8) -> live tab count.
    let count = unsafe { mem.call_win64(get_count, &[tabs as u64]) }.ok()? as u32 as usize;
    (1..=32).contains(&count).then_some(count)
}

pub(crate) fn with_settings_vm<T>(mem: Memory, vm: usize, read: impl FnOnce() -> Option<T>) -> Option<T> {
    let base = GAME_BASE.load(Ordering::Acquire);
    if base == 0 || !is_canonical_ptr(vm) {
        return None;
    }
    with_fwui_manager(mem, base, |_| {
        if SETTINGS_VM_PTR.load(Ordering::Acquire) != vm { return None; }
        let result = read()?;
        (SETTINGS_VM_PTR.load(Ordering::Acquire) == vm).then_some(result)
    })
}

fn photo_row_node(mem: Memory, grid: usize, index: u32) -> Option<usize> {
    if grid == 0 {
        return None;
    }
    photo_children(mem, grid, 32)
        .find(|(i, _)| *i == index)
        .map(|(_, node)| node)
        .filter(|&node| photo_row_eligible(mem, node))
}

fn invoke_photo_mutator(
    mem: Memory,
    (comp, vt, kind): (usize, usize, MutatorKind),
    delta: i32,
) -> bool {
    let base = GAME_BASE.load(Ordering::Acquire);
    if base == 0 {
        return false;
    }
    let stateless = kind == MutatorKind::Stateless;
    // ABI verified 0x1423332d0: concrete component vtables, event +e0 or typed step +e8.
    let Some(func) =
        (unsafe { mem.read_val::<usize>(base + vt + if stateless { 0xe0 } else { 0xe8 }) })
            .filter(|p| rva_if_image(*p).is_some())
    else {
        return false;
    };
    if stateless {
        let event = StepEvent {
            vtable_or_pad: 0,
            delta: delta.clamp(-127, 127) as i8,
            _pad: [0; 7],
        };
        // ABI verified 0x142332b30: (component, StepEvent*), signed byte at +8.
        unsafe { mem.call_win64(func, &[comp as u64, &event as *const _ as u64]) }.is_ok()
    } else {
        // ABI verified 0x142337280: typed +e8 (component, signed i32 delta).
        unsafe { mem.call_win64(func, &[comp as u64, delta.clamp(-10000, 10000) as u64]) }.is_ok()
    }
}

fn invoke_photo_flow(mem: Memory, (ev, ctx): (u32, usize)) -> bool {
    let base = GAME_BASE.load(Ordering::Acquire);
    if base == 0 {
        return false;
    }
    // ABI verified 0x14230bb90: (event pointer, flow context, u8 flags).
    unsafe {
        mem.call_win64(
            base + FN_TRIGGER_FLOW_ACTION_RVA,
            &[
                &ev as *const _ as u64,
                ctx as u64,
                u64::from(TRIGGER_FLOW_FLAGS),
            ],
        )
    }
    .is_ok_and(|v| v as u32 == 1)
}

type FocusChain = Vec<(usize, usize, bool, usize, usize)>;

#[derive(Default)]
struct FocusWalk {
    hops: usize,
    reached_root: bool,
}

// Check each distinct controller against the nearest controller owner below it.
// During focus assignment the visitor records those same targets for later application.
fn pause_focus_chain_valid_with(
    grid: usize,
    node: usize,
    allow_ancestor: bool,
    walk: &mut FocusWalk,
    parent: impl Fn(usize) -> Option<usize>,
    controller: impl Fn(usize) -> Option<(usize, usize, bool)>,
    mut visit: impl FnMut(usize, usize, bool, usize, usize) -> bool,
) -> bool {
    let mut seen = [0; 33]; // grid plus up to 32 parents
    let mut controllers = [0; 33];
    let mut count = 0;
    let mut owner = grid;
    let mut target = node;
    let mut matches = true;
    for depth in 0..seen.len() {
        if owner < 0x10000 || seen[..depth].contains(&owner) {
            return false;
        }
        seen[depth] = owner;
        walk.hops = depth;
        if let Some((fc, set, primary)) = controller(owner)
            && !controllers[..count].contains(&fc)
        {
            controllers[count] = fc;
            count += 1;
            matches &= visit(fc, set, primary, owner, target);
            target = owner;
        }
        if count == 0 && !allow_ancestor {
            return false;
        }
        match parent(owner) {
            Some(0) => {
                walk.reached_root = true;
                return matches && count > 0;
            }
            Some(next) => owner = next,
            None => return false,
        }
    }
    false
}

fn focus_chain(
    mem: Memory,
    base: usize,
    grid: usize,
    node: usize,
    allow_ancestor: bool,
) -> Option<FocusChain> {
    if base == 0 || grid < 0x10000 || node < 0x10000 {
        return None;
    }
    // ABI verified 0x140c80c30: controller lookup by registered u32 component type.
    let primary = unsafe { mem.read_val::<u32>(base + PRIMARY_FC_TYPE_RVA) }.unwrap_or(0);
    let secondary = unsafe { mem.read_val::<u32>(base + SECONDARY_FC_TYPE_RVA) }.unwrap_or(0);
    let mut chain = FocusChain::new();
    pause_focus_chain_valid_with(
        grid, node, allow_ancestor, &mut FocusWalk::default(),
        // ABI verified 0x142a294d0: enclosing scene node at +0x70.
        |owner| unsafe { mem.read_val::<usize>(owner + 0x70) },
        |owner| find_fc_on_node(mem, base, owner, primary, secondary),
        |fc, set, first, owner, target| {
            chain.push((fc, set, first, owner, target));
            true
        },
    ).then_some(chain)
}

fn photo_children(
    mem: Memory,
    node: usize,
    cap: u32,
) -> impl DoubleEndedIterator<Item = (u32, usize)> {
    let count = unsafe { mem.read_val::<u32>(node + 0x16c) }.unwrap_or(0).min(cap);
    let array = unsafe { mem.read_val::<usize>(node + 0x170) }.unwrap_or(0);
    (0..if array >= 0x10000 { count } else { 0 }).filter_map(move |index| {
        let child = unsafe { mem.read_val::<usize>(array + index as usize * 8) }?;
        (child >= 0x10000).then_some((index, child))
    })
}

// Visit in scene order, with a separate budget for each small tab or row subtree.
fn walk_photo_nodes(
    mem: Memory,
    root: usize,
    max_depth: u8,
    mut descend: impl FnMut(usize, u8, usize) -> bool,
) {
    let mut stack = vec![(root, 0)];
    let mut seen = HashSet::new();
    while let Some((node, depth)) = stack.pop() {
        if seen.len() >= 512 {
            break;
        }
        if !seen.insert(node) {
            continue;
        }
        let Some(vt) = (unsafe { mem.read_val::<usize>(node) }).and_then(rva_if_image) else {
            continue;
        };
        if descend(node, depth, vt) && depth < max_depth
            && !matches!(vt, VT_FWUI_IMAGE_RVA | VT_FWUI_TEXT_RVA | VT_FWUI_METER_RVA)
        {
            stack.extend(
                photo_children(mem, node, 64).rev().map(|(_, child)| (child, depth + 1)),
            );
        }
    }
}

fn fwui_node_color(mem: Memory, base: usize, node: usize) -> u32 {
    if base == 0 {
        return 0;
    }
    let mut color = 0u32;
    // ABI verified 0x140591a70: (node: usize, out_color: *mut u32) -> void.
    let _ = unsafe {
        mem.call_win64(base + FN_COMPUTE_COLOR_RVA, &[node as u64, (&raw mut color) as u64])
    };
    color
}

fn read_photo_node_text(mem: Memory, node: usize) -> String {
    let ptr = unsafe { mem.read_val::<usize>(node + 0x190) }.unwrap_or(0);
    if ptr >= 0x10000 {
        let mut buf = [0; 512];
        for size in [512, 96] {
            if mem.read(ptr, &mut buf[..size]) {
                let end = buf[..size].iter().position(|&b| b == 0).unwrap_or(size);
                let text = strip_markup(&String::from_utf8_lossy(&buf[..end]));
                if !text.is_empty() {
                    return text;
                }
                break;
            }
        }
    }
    let hash = unsafe { mem.read_val::<u32>(node + 0x198) }.unwrap_or(0);
    if hash == 0 {
        String::new()
    } else {
        resolve_localized_text(mem, hash).unwrap_or_default()
    }
}

// ABI verified 0x142a2b090: navigation requires both live bytes and excludes flag bit 10.
fn photo_row_eligible(mem: Memory, node: usize) -> bool {
    unsafe {
        mem.read_val::<u8>(node + 0x153) == Some(1)
            && mem.read_val::<u8>(node + 0x155) == Some(1)
            && mem.read_val::<u32>(node + 0x148).is_some_and(|v| v & 0x400 == 0)
    }
}

fn unique_photo_row(
    grid: usize, mut focused: usize, rows: &[(u32, usize)],
    parent: impl Fn(usize) -> Option<usize>,
) -> Option<u32> {
    let mut seen = [0; 33];
    for depth in 0..seen.len() {
        if focused < 0x10000 || seen[..depth].contains(&focused) {
            break;
        }
        seen[depth] = focused;
        let owner = parent(focused)?;
        if owner == grid {
            let mut matching = rows.iter().filter(|(_, row)| *row == focused);
            let index = matching.next()?.0;
            return matching.next().is_none().then_some(index);
        }
        focused = owner;
    }
    None
}

fn focused_photo_row(mem: Memory, base: usize, grid: usize) -> Option<u32> {
    // ABI verified 0x141a3f1e0: resolve controller path to the focused node.
    // Outer controllers must still point at the owner of the inner controller.
    let chain = focus_chain(mem, base, grid, grid, true)?;
    let mut controllers = chain.into_iter();
    let (fc, _, primary, _, _) = controllers.next()?;
    let focused = get_focused_node_for_fc(mem, base, fc, primary)?;
    for (fc, _, primary, _, target) in controllers {
        if get_focused_node_for_fc(mem, base, fc, primary) != Some(target) {
            return None;
        }
    }
    let rows = photo_children(mem, grid, 32).collect::<Vec<_>>();
    // ABI verified 0x142a294d0: parent backlink +0x70.
    unique_photo_row(grid, focused, &rows, |node| unsafe { mem.read_val::<usize>(node + 0x70) })
}

fn read_photo_row(mem: Memory, index: u32, node: usize, focused: Option<u32>) -> PhotoRowSnapshot {
    let disabled = !photo_row_eligible(mem, node);
    let mut row = PhotoRowSnapshot {
        index, disabled, selected: !disabled && focused == Some(index),
        ..PhotoRowSnapshot::default()
    };
    let mut texts = Vec::new();
    let mut meter = None;
    walk_photo_nodes(mem, node, 6, |child, depth, vt| {
        if vt == VT_FWUI_TEXT_RVA && depth <= 5 {
            texts.push(read_photo_node_text(mem, child));
        } else if vt == VT_FWUI_METER_RVA {
            meter.get_or_insert(child);
        }
        true
    });
    if let Some(meter) = meter {
        let values = [0x1e0, 0x1e4, 0x1e8, 0x1ec, 0x1fc].map(|off| {
            unsafe { mem.read_val::<f32>(meter + off) }.unwrap_or(f32::NAN)
        });
        set_photo_meter(&mut row, values);
    }
    classify_photo_row(&mut row, &texts);
    row
}

fn read_photo_scene(mem: Memory, base: usize, page: usize, snap: &mut PhotoTelemetrySnapshot) {
    let mut tab_grid = None;
    let mut tab_ctrl = None;
    let mut row_grid = None;
    walk_photo_nodes(mem, page, 12, |node, _, vt| {
        // ABI verified 0x142a2f040: tab controller scene node, id at +80.
        let id = unsafe { mem.read_val::<u64>(node + 0x80) };
        if id == Some(PHOTO_TAB_CTRL_ID) || (tab_ctrl.is_none() && vt == VT_FWUI_TAB_CONTROL_RVA) {
            tab_ctrl = Some(node);
        }
        match id {
            Some(PHOTO_PANEL_ID) => {
                snap.ui_hidden = unsafe { mem.read_val::<u8>(node + 0x155) } == Some(0);
            }
            Some(PHOTO_TAB_GRID_ID) => {
                tab_grid = Some(node);
                return false;
            }
            Some(PHOTO_ROW_GRID_ID) => {
                row_grid = Some(node);
                return false;
            }
            Some(PHOTO_GRID_OVERLAY_ID) => return false,
            Some(PHOTO_HEADING_ID) if vt == VT_FWUI_TEXT_RVA => {
                snap.tab_title = read_photo_node_text(mem, node);
            }
            Some(PHOTO_DESC_ID) if vt == VT_FWUI_TEXT_RVA => {
                snap.description = read_photo_node_text(mem, node);
            }
            Some(PHOTO_TOAST_ID) if vt == VT_FWUI_TEXT_RVA => {
                snap.toast_visible = unsafe { mem.read_val::<u8>(node + 0x155) }
                    .is_some_and(|vis| vis != 0);
                snap.toast_text = read_photo_node_text(mem, node);
            }
            _ => {}
        }
        true
    });
    if let Some(grid) = tab_grid {
        // ABI verified 0x142a2f040: grid count +16c and selected tab index +33c.
        snap.tab_count = unsafe { mem.read_val::<u32>(grid + 0x16c) }.unwrap_or(0);
        snap.active_tab = tab_ctrl
            .and_then(|ctrl| unsafe { mem.read_val::<u32>(ctrl + 0x33c) })
            .filter(|&idx| idx < snap.tab_count)
            .unwrap_or(0);
    }
    if let Some(grid) = row_grid {
        let focused = focused_photo_row(mem, base, grid);
        snap.rows = photo_children(mem, grid, 32)
            .map(|(index, row)| read_photo_row(mem, index, row, focused))
            .collect();
        snap.selected_row = snap.rows.iter().find(|row| row.selected)
            .map_or(-1, |row| row.index as i32);
    }
}

pub(crate) fn core_pause_target(id: u64) -> Option<PauseNavTarget> {
    match id {
        0x7EA7_5D29_770F_1A11 => Some(PauseNavTarget::Map),
        0x2455_B2A6_770F_1A11 => Some(PauseNavTarget::Game),
        0x8F20_3E8D_770F_1A11 => Some(PauseNavTarget::Help),
        0xD59D_F070_770F_1A11 => Some(PauseNavTarget::PhotoStudio),
        SETTINGS_ITEM_ID => Some(PauseNavTarget::Settings),
        PENGVIN_ITEM_ID | 0x7B7B_872C_770F_1A11 => Some(PauseNavTarget::Pengvin),
        EXIT_ITEM_ID | 0x8065_6909_770F_1A11 => Some(PauseNavTarget::ExitGame),
        _ => None,
    }
}

fn known_core_pause_label(id: u64) -> Option<&'static str> {
    Some(match core_pause_target(id)? {
        PauseNavTarget::Map => "Map",
        PauseNavTarget::Game => "Game",
        PauseNavTarget::Help => "Help",
        PauseNavTarget::PhotoStudio => "Photo",
        PauseNavTarget::Settings => "Settings",
        PauseNavTarget::Pengvin => "PengVIn",
        PauseNavTarget::ExitGame => "Exit",
        target => return known_game_row_label(direct_game_nav_event(target)?.0),
    })
}

fn known_game_row_label(id: u64) -> Option<&'static str> {
    match id {
        GAME_SAVE_ID => Some("Save Game"),
        GAME_LOAD_ID => Some("Load Game"),
        GAME_NEW_ID => Some("New Game"),
        _ => None,
    }
}

fn extract_row_label(mem: Memory, item: usize, id: u64) -> String {
    if let Some(core) = known_core_pause_label(id) {
        return core.to_owned();
    }
    if let Some(game) = known_game_row_label(id) {
        return game.to_owned();
    }
    let mut visited = 0usize;
    find_fwui_text_label_dfs(mem, item, 0, &mut visited).unwrap_or_default()
}

// ABI verified 0x1422f8f3a, 0x1422f8f5b: script leg +70 has channel +8 and message +10.
fn accept_script(mem: Memory, comp: usize) -> (Option<u32>, Option<u32>) {
    let script = pause_ptr(mem, comp + 0x70)
        .filter(|&p| pause_ptr(mem, p).and_then(rva_if_image) == Some(0x61b_0af0));
    (script.and_then(|p| unsafe { mem.read_val(p + 8) }),
     script.and_then(|p| unsafe { mem.read_val(p + 0x10) }))
}

fn pause_row_info(mem: Memory, provider: Option<&PauseProviderSnapshot>, grid: usize, grid_id: u64, item: usize, id: u64) -> PauseRowInfo {
    let (event_hash, flow_ctx) = extract_row_flow_action(mem, item).unwrap_or((0, 0));
    let label = match event_hash {
        0x5045_4E47 => "PengVIn".to_owned(),
        0x4558_4954 => "Exit".to_owned(),
        _ => extract_row_label(mem, item, id),
    };
    let (kind, game_action) = classify_pause_row(grid_id, id, event_hash, &label);
    // Use the same Accept component as the selected inline event, including nested owners.
    let matched = find_row_accept(mem, item, 0, &mut 0, &|comp| {
        (event_hash == 0 || row_component_flow(mem, comp) == Some((event_hash, flow_ctx)))
            .then_some(comp)
    });
    let gate = matched.map(|comp| accept_gate(mem, comp));
    let (accept_script_channel, accept_script_msg) =
        matched.map(|comp| accept_script(mem, comp)).unwrap_or_default();
    PauseRowInfo {
        // ABI verified 0x142a2b090: navigation flags, enabled and effective visibility.
        flags_148: unsafe { mem.read_val::<u32>(item + 0x148) }.unwrap_or(0x400),
        enabled_153: unsafe { mem.read_val::<u8>(item + 0x153) } == Some(1),
        vis_155: unsafe { mem.read_val::<u8>(item + 0x155) } == Some(1),
        provider_available: provider.and_then(|p| p.row_available(id)),
        accept_override_50: gate.as_ref().is_some_and(|g| g.flags_50 & 2 != 0),
        accept_script_channel,
        accept_script_msg,
        accept_stock_gate: gate.map(|g| g.computed_stock_gate),
        kind,
        grid_id,
        game_action,
        is_danger: is_dangerous_pause_row(id),
        has_accept_behavior: has_row_accept_dispatch(mem, item),
        is_mission: kind == PauseRowKind::Mission,
        grid_ptr: grid,
        item_ptr: item,
        id,
        label,
        event_hash,
        flow_ctx,
    }
}

// ABI verified 0x140c80c30: node+0x78 points to a component pointer array and u16 count.
fn pause_component_rvas(mem: Memory, node: usize) -> Vec<String> {
    let pointer = |addr| unsafe { mem.read_val::<usize>(addr) }.filter(|&p| p >= 0x10000);
    let mut result = Vec::new();
    if node >= 0x10000
        && let Some(bag) = node.checked_add(0x78).and_then(pointer)
        && let Some(array) = pointer(bag)
        && let Some(count) = bag.checked_add(8).and_then(|a| unsafe { mem.read_val::<u16>(a) })
    {
        for i in 0..usize::from(count.min(64)) {
            if let Some(rva) = array.checked_add(i * 8).and_then(pointer)
                .and_then(pointer).and_then(rva_if_image)
            {
                result.push(format!("{rva:#x}"));
            }
        }
    }
    result
}

fn game_row_action(id: u64, event_hash: u32) -> Option<&'static str> {
    match (id, event_hash) {
        (GAME_SAVE_ID, GAME_SAVE_EVENT) => Some("save"),
        (GAME_LOAD_ID, GAME_LOAD_EVENT) => Some("load"),
        (GAME_NEW_ID, GAME_NEW_EVENT) => Some("new"),
        _ => None,
    }
}

fn classify_pause_row(
    grid_id: u64,
    id: u64,
    event_hash: u32,
    label: &str,
) -> (PauseRowKind, Option<&'static str>) {
    if label.trim().is_empty() {
        return (PauseRowKind::Spacer, None);
    }
    if core_pause_target(id).is_some() {
        return (PauseRowKind::Core, None);
    }
    if let Some(action) = game_row_action(id, event_hash) {
        return (PauseRowKind::GameSubdrawer, Some(action));
    }
    if matches!(id, GAME_SAVE_ID | GAME_LOAD_ID | GAME_NEW_ID | GAME_SPACER_ID) {
        return (PauseRowKind::Unknown, None);
    }
    if grid_id == MISSION_GRID_ID {
        (PauseRowKind::Mission, None)
    } else {
        (PauseRowKind::Unknown, None)
    }
}

fn is_dangerous_pause_row(id: u64) -> bool {
    matches!(id, MISSION_QUIT_ITEM_ID | EXIT_ITEM_ID | 0x8065_6909_770F_1A11)
}

fn mission_parent(mem: Memory, grid: usize) -> Option<usize> {
    let parent = pause_ptr(mem, grid + 0x70)?;
    (pause_ptr(mem, grid).and_then(rva_if_image) == Some(VT_FWUI_GRID_RVA)
        && unsafe { mem.read_val::<u64>(grid + 0x80) } == Some(MISSION_GRID_ID)
        && unsafe { mem.read_val::<u8>(grid + 0x155) } == Some(1)
        && pause_ptr(mem, parent).and_then(rva_if_image) == Some(VT_FWUI_CONTAINER_RVA)
        && unsafe { mem.read_val::<u64>(parent + 0x80) } == Some(MISSION_HEADER_PARENT_ID))
        .then_some(parent)
}

fn mission_header(mem: Memory, parent: usize) -> (String, String) {
    let mut chapter = None;
    let mut title = None;
    let mut fallback = Vec::new();
    for node in pause_children(mem, parent) {
        if !matches!(pause_ptr(mem, node).and_then(rva_if_image), Some(VT_FWUI_TEXT_RVA | 0x61a_38e0))
            || unsafe { mem.read_val::<u8>(node + 0x155) } != Some(1)
        {
            continue;
        }
        let text = read_photo_node_text(mem, node);
        if text.trim().is_empty() {
            continue;
        }
        match unsafe { mem.read_val::<u64>(node + 0x80) } {
            Some(MISSION_CHAPTER_TEXT_ID) => chapter = Some(text),
            Some(MISSION_TITLE_TEXT_ID) => title = Some(text),
            _ => fallback.push(text),
        }
    }
    let mut fallback = fallback.into_iter();
    (chapter.or_else(|| fallback.next()).unwrap_or_default(),
     title.or_else(|| fallback.next()).unwrap_or_default())
}

fn pause_grid_rows(mem: Memory, grid: usize) -> Option<Vec<(usize, u64)>> {
    let mut rows = Vec::new();
    for item in pause_children(mem, grid) {
        if !pause_ptr(mem, item).and_then(rva_if_image).is_some_and(pause_container) {
            continue;
        }
        let id = unsafe { mem.read_val::<u64>(item + 0x80) }.unwrap_or(0);
        if id == STORE_ITEM_ID {
            continue;
        }
        rows.push((item, id));
    }
    Some(rows)
}

fn cached_wheel_input_ids(mem: Memory, base: usize) -> Vec<(u16, u8)> {
    if base == 0 {
        return Vec::new();
    }
    if let Ok(guard) = WHEEL_INPUT_IDS.lock()
        && let Some(cached) = guard.as_ref()
    {
        return cached.clone();
    }
    let mut ids = Vec::new();
    for action_hash in [OPEN_WHEEL_ACTION, SELECT_ITEM_WHEEL] {
        let mut out_u32: u32 = 0;
        let ok = unsafe {
            mem.call_win64(
                base + FN_ACTION_LOOKUP_RVA,
                &[
                    (base + ACTION_LOOKUP_MGR_RVA) as u64,
                    std::ptr::addr_of_mut!(out_u32) as u64,
                    u64::from(action_hash),
                ],
            )
        }
        .is_ok();
        if ok && out_u32 != 0 {
            let input_id = (out_u32 & 0xFFFF) as u16;
            let group = ((out_u32 >> 16) & 0xFF) as u8;
            if input_id != 0 && !ids.contains(&(input_id, group)) {
                ids.push((input_id, group));
            }
        }
    }
    if let Ok(mut guard) = WHEEL_INPUT_IDS.lock() {
        *guard = Some(ids.clone());
    }
    ids
}

/// Live diagnostic counters for VIUI's ABI v1.6 chained detours.
#[derive(Clone, Debug, Default)]
pub struct HookStats {
    pub set_viewport_hooked: bool,
    pub map_vp_hooked: bool,
    pub scene_tree_hooked: bool,
    pub scene_tree_calls: u64,
    pub update_color_hooked: bool,
    pub page_hooks_installed: bool,
    pub text_cache_size: usize,
    pub pause_open: bool,
    pub pause_root_active: bool,
    pub subpage_count: u32,
    pub settings_open: bool,
    pub replace_esc_menu: bool,
    pub set_viewport_calls: u64,
    pub set_viewport_modified: u64,
    pub map_vp_calls: u64,
    pub map_vp_modified: u64,
    pub minimap_vp_calls: u64,
    pub minimap_vp_modified: u64,
    pub minimap_node: usize,
    pub minimap_target: usize,
    pub minimap_wrapper: usize,
    pub minimap_scene_idx: u32,
    pub hud_vitals_ptr: usize,
    pub hud_vitals_bars_ptr: usize,
    pub hud_top_right_ptr: usize,
    pub hud_weapon_ammo_ptr: usize,
    pub hud_money_grid_ptr: usize,
    pub hud_wanted_stars_ptr: usize,
    pub hud_wanted_info_ptr: usize,
    pub hud_minimap_quad_ptr: usize,
    pub hud_calls_ptr: usize,
    pub hud_sms_count: usize,
    pub hud_nodes_modified: u64,
    pub radio_level_hooked: bool,
    pub radio_level_calls: u64,
    pub radio_level_last_db: f32,
    pub timecycle_hooked: bool,
    pub timecycle_blocked: u64,
    pub postfx_hooked: bool,
    pub postfx_blocked: u64,
    pub last_postfx_hash: u32,
    pub recent_postfx: Vec<PostFxCallRecord>,
    pub last_minimap_rect: Option<[f32; 4]>,
    pub live_minimap_rect: Option<[f32; 4]>,
    pub live_minimap_expanded: bool,
    pub update_color_calls: u64,
    pub update_color_tinted: u64,
    pub tracked_nodes: usize,
    pub last_settings_vp: Option<[i32; 7]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseDrawerObservation {
    Detached,
    Covered,
    Root,
    Game,
    Unknown,
}

#[derive(Clone, Copy, Default, serde::Serialize)]
struct DrawerEvidence {
    root_visible: bool,
    root_focused: bool,
    game_visible: bool,
    game_focused: bool,
}

impl DrawerEvidence {
    fn observe_row(
        &mut self,
        grid: u64,
        id: u64,
        visible: bool,
        event: impl FnOnce() -> Option<u32>,
        focused: impl FnOnce() -> bool,
    ) -> Option<()> {
        // Hidden rows keep their accept events for direct hub actions.
        if !visible {
            return Some(());
        }
        if matches!(id, GAME_SAVE_ID | GAME_LOAD_ID | GAME_NEW_ID) {
            game_row_action(id, event()?)?;
            self.game_visible = true;
            self.game_focused |= focused();
        } else if grid == PAUSE_GRID_ID && core_pause_target(id).is_some() {
            self.root_visible = true;
            self.root_focused |= focused();
        }
        Some(())
    }
}

fn classify_pause_drawer(
    attached: bool,
    current: bool,
    covered: bool,
    evidence: Option<DrawerEvidence>,
) -> PauseDrawerObservation {
    use PauseDrawerObservation::*;
    if !attached {
        return Detached;
    }
    if !current {
        return Unknown;
    }
    if covered {
        return Covered;
    }
    let Some(e) = evidence else { return Unknown };
    match (e.root_focused, e.game_focused || e.game_visible) {
        (true, true) => Unknown,
        (false, true) => Game,
        (_, false) if e.root_visible => Root,
        _ => Unknown,
    }
}

// ABI verified 0x22b2b25/0x1b18435: global pointer to binding object manager.
const RVA_BINDING_MGR: usize = 0x09E2_4DA8;
// ABI verified 0x61a4a80: binding manager vtable, +0x08 acquire, +0x10 release.
const RVA_BINDING_MGR_VT: usize = 0x061A_4A80;
// ABI verified 0x4e734f0: (mgr_ptr) -> void, recursive acquire, owner tid +8, depth +0x10.
const RVA_BINDING_MGR_LOCK: usize = 0x04E7_34F0;
// ABI verified 0x4e71270: (mgr_ptr) -> void, recursive release.
const RVA_BINDING_MGR_UNLOCK: usize = 0x04E7_1270;
// ABI verified 0x1cb7f30/0x1540f00: +0x4a8 source u32, +0x4c0 handle u64, +0x4c8 type u32.
const RVA_SCRIPT_BINDING_OBJ_VT: usize = 0x061A_B800;
// ABI verified 0x133bd60: global pointer to dynamic type/field manager.
const RVA_TYPE_MGR: usize = 0x09E2_4DB0;
// ABI verified 0x61aefd0: dynamic type manager vtable.
const RVA_TYPE_MGR_VT: usize = 0x061A_EFD0;
// ABI verified 0x6311690: radio carousel viewport widget vtable.
const RVA_RADIO_VIEWPORT_VT: usize = 0x0631_1690;

pub(crate) fn is_canonical_ptr(p: usize) -> bool {
    (0x10000..0x0000_8000_0000_0000).contains(&p)
}

/// ABI verified 0x591980/0x2a40520/0x22caa20: visible scene, masked list and image binding.
fn tab_focus(mem: Memory, base: usize, node: usize) -> Option<[u8; 2]> {
    // ABI verified 0x140c80c30: node component bag, array and u16 count.
    let bag = diagnostic_ptr(mem, node + 0x78)?;
    let arr = diagnostic_ptr(mem, bag)?;
    let count = unsafe { mem.read_val::<u16>(bag + 8) }?;
    for i in 0..usize::from(count) {
        let Some(comp) = diagnostic_ptr(mem, arr + i * 8) else { continue };
        // ABI verified 0x14191f22d, 0x14191f2d1: focus behavior vtable and state bytes.
        if diagnostic_ptr(mem, comp) == Some(base + 0x61b9ae0) {
            return unsafe { mem.read_val(comp + 0x40) };
        }
    }
    None
}

fn collect_vehicle_scene(
    mem: Memory,
    base: usize,
    mgr: usize,
) -> Option<(vehicle_menu::Scene, Vec<(usize, u32)>)> {
    let count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }?.min(32) as usize;
    let scenes = diagnostic_ptr(mem, mgr + FWUI_MGR_SCENES_ARR_OFF)?;
    let rect = |node| {
        let [w, h, x, y] = unsafe { mem.read_val::<[f32; 4]>(node + 0x118) }?;
        Some(Rect::new(x, y, w, h))
    };
    let name = |node| unsafe { mem.read_val::<u32>(node + 0x134) };
    let parent = |node| diagnostic_ptr(mem, node + 0x70);
    for i in 0..count {
        let Some(scene) = diagnostic_ptr(mem, scenes + i * 8) else { continue };
        let Some(nodes) = diagnostic_ptr(mem, scene + FWUI_SCENE_NODES_ARR_OFF) else { continue };
        let Some(root) = diagnostic_ptr(mem, nodes) else { continue };
        if unsafe { mem.read_val::<u32>(root + 0x80) } != Some(HUD_QUICK_SELECT_HASH) {
            continue;
        }
        let len = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }? as usize;
        if !(1..=4096).contains(&len) {
            return None;
        }
        let mut out = vehicle_menu::Scene { root: rect(scene + 0x18)?, ..Default::default() };
        let mut localized = Vec::new();
        let mut carousel = None;
        for idx in 0..len {
            let Some(node) = diagnostic_ptr(mem, nodes + idx * 8) else { continue };
            let Some(vt) = diagnostic_ptr(mem, node) else { continue };
            let text = vt == base + RVA_FWUI_TEXT_VT;
            if !text && vt != base + RVA_FWUI_IMAGE_VT {
                continue;
            }
            let Some(hash) = name(node) else { continue };
            if !text && !matches!(hash, vehicle_menu::CAROUSEL_IMAGE | vehicle_menu::EPISODE_MARKER) {
                continue;
            }
            if unsafe { mem.read_val::<u32>(node + 0x80) } != Some(HUD_QUICK_SELECT_HASH)
                || !visible_in_scene(mem, node, scene, root)
            {
                continue;
            }
            let Some(p) = parent(node) else { continue };
            let Some(gp) = parent(p) else { continue };
            if hash == vehicle_menu::CAROUSEL_IMAGE && !text {
                if name(p)? != 0x9b78_84f6 {
                    continue;
                }
                let list = parent(gp)?;
                if name(list)? != 0x01d5_b133 {
                    continue;
                }
                let view = parent(list)?;
                if name(view)? != 0x36f9_5c45
                    || name(parent(view)?)? != 0x9fc0_6d07
                    || diagnostic_ptr(mem, p)? != base + VT_FWUI_LIST_ITEM_RVA
                    || diagnostic_ptr(mem, gp)? != base + VT_FWUI_LIST_ITEM_RVA
                    || diagnostic_ptr(mem, list)? != base + RVA_FWUI_LIST_VT
                    || diagnostic_ptr(mem, view)? != base + RVA_RADIO_VIEWPORT_VT
                    || carousel.is_some_and(|prev| prev != list)
                {
                    return None;
                }
                if carousel.is_none() {
                    carousel = Some(list);
                    out.viewport = rect(view)?;
                    out.list = rect(list)?;
                    if unsafe { mem.read_val::<u32>(list + 0x1c4) }? == 0 {
                        return None;
                    }
                }
                out.images.push(vehicle_menu::Image {
                    node,
                    hash: name(gp)?,
                    rect: rect(node)?,
                    texture: unsafe { mem.read_val::<u64>(node + 0x178) }?,
                });
            } else {
                let mut value = String::new();
                if text {
                    // ABI verified 0x140b853c0: fwuiText string +0x190, localized key +0x198.
                    if let Some(ptr) = diagnostic_ptr(mem, node + 0x190) {
                        value = read_alert_string(mem, ptr, 1024).unwrap_or_default();
                    }
                    if value.is_empty()
                        && let Some(key) = unsafe { mem.read_val::<u32>(node + 0x198) }
                        && key != 0
                    {
                        localized.push((out.widgets.len(), key));
                    }
                }
                if let Some(i) = vehicle_menu::TAB_NODES.iter().position(|&id| Some(id) == name(gp))
                    && hash == 0x37ed_7580 && name(p)? == 0xe109_b708
                {
                    out.tab_focus[i] = tab_focus(mem, base, gp);
                }
                out.widgets.push(vehicle_menu::Widget {
                    path: (hash, name(p)?, name(gp)?),
                    node,
                    parent: p,
                    grandparent: gp,
                    rect: rect(node)?,
                    text: value,
                });
            }
        }
        return Some((out, localized));
    }
    None
}

fn diagnostic_ptr(mem: Memory, addr: usize) -> Option<usize> {
    unsafe { mem.read_val::<usize>(addr) }.filter(|&p| is_canonical_ptr(p))
}

// ABI verified 0x15405d0 / 0x15409e0: B+4a8 source, +4b0 backing, +4b8 reflection type.
const RVA_NATIVE_BINDING_VT: usize = 0x61ab360;

// A diagnostic window limits offsets without claiming a particular native type size.
// Copy first-level values only. Never follow pointers found in backing data.
fn native_binding_fields(
    object: usize,
    row: &mut serde_json::Value,
    remaining: &mut usize,
    read: impl Fn(usize, &mut [u8]) -> bool,
) -> bool {
    use serde_json::json;
    fn bytes<const N: usize>(
        address: usize,
        read: &impl Fn(usize, &mut [u8]) -> bool,
    ) -> Option<[u8; N]> {
        let mut buf = [0; N];
        (is_canonical_ptr(address)
            && is_canonical_ptr(address.checked_add(N - 1)?)
            && read(address, &mut buf))
        .then_some(buf)
    }
    let word = |p| bytes(p, &read).map(u32::from_le_bytes);
    let addr = |p| bytes(p, &read).map(usize::from_le_bytes);
    let ptr = |p| addr(p).filter(|&v| is_canonical_ptr(v));
    let mut fields = Vec::new();
    let mut valid = true;
    let complete = (|| {
        if !is_canonical_ptr(object) {
            return None;
        }
        let source = word(object + 0x4a8)?;
        row["obj_source_key"] = json!(format!("{source:#010x}"));
        let data = ptr(object + 0x4b0)?;
        let mut ty = ptr(object + 0x4b8)?;
        row["backing_data"] = json!(format!("{data:#x}"));
        row["reflection_type"] = json!(format!("{ty:#x}"));
        let mut visited = [0; 8];
        // ABI verified 0x4fcd060: T+20 pointer vector, +28 u16 count, parent at +8.
        for depth in 0..visited.len() {
            if visited[..depth].contains(&ty) {
                return None;
            }
            visited[depth] = ty;
            let count = u16::from_le_bytes(bytes(ty + 0x28, &read)?) as usize;
            if count != 0 {
                let array = ptr(ty + 0x20)?;
                for i in 0..count {
                    if *remaining == 0 || fields.len() == 128 {
                        return None;
                    }
                    *remaining -= 1;
                    let field = (|| {
                        let f = ptr(array + i * 8)?;
                        let meta = ptr(f + 8)?;
                        let key = word(meta + 0x18)?;
                        let offset = addr(meta + 0x10)?;
                        if offset > 0x10000 - 8 {
                            return None;
                        }
                        let at = data.checked_add(offset)?;
                        let lo = word(at)?;
                        let wide = addr(at);
                        valid &= wide.is_some();
                        Some(json!({
                            "field_key": format!("{key:#010x}"), "offset": offset, "depth":depth,
                            "u32":lo, "i32":lo as i32, "f32": f32::from_bits(lo),
                            "u64":wide.map(|v|format!("{v:#018x}")),
                        }))
                    })();
                    if let Some(field) = field {
                        fields.push(field)
                    } else {
                        valid = false
                    }
                }
            }
            ty = addr(ty + 8)?;
            if ty == 0 {
                return Some(());
            }
            if !is_canonical_ptr(ty) {
                return None;
            }
        }
        None
    })()
    .is_some()
        && valid;
    row["fields"] = json!(fields);
    row["truncated"] = json!(!complete);
    complete
}

fn read_typed_data_index(mem: Memory, base: usize, node: usize) -> Option<i32> {
    if base == 0 || !is_canonical_ptr(node) {
        return None;
    }
    // ABI verified 0x2a2bcb0: typed data virtual +18 checks 0x204dc875.
    let data = diagnostic_ptr(mem, node + 0xf8)?;
    let vt = diagnostic_ptr(mem, data)?;
    diagnostic_ptr(mem, vt + 0x18)?;
    // ABI verified 0x2a31d70: (node*) -> signed data index, -1 when absent or wrong type.
    let index = unsafe { mem.call_win64(base + 0x2a31d70, &[node as u64]) }.ok()? as i32;
    (index != -1).then_some(index)
}

fn resolve_quick_select_child(mem: Memory, base: usize, parent: usize, node: usize) -> Option<FocusResult> {
    if base == 0 || !is_canonical_ptr(parent) || !is_canonical_ptr(node) { return None; }
    let mut res = FocusResult { node, child_idx: -1, data_idx: -1, col: -1, row: -1 };
    // ABI verified 0x142a294d0 -> 0x142a2d1a0 / 0x142a3b200: parent, child, four i32 outputs.
    unsafe {
        mem.call_win64(base + FN_RESOLVE_NODE_INDICES_RVA, &[
            parent as u64, node as u64, std::ptr::addr_of_mut!(res.child_idx) as u64,
            std::ptr::addr_of_mut!(res.data_idx) as u64, std::ptr::addr_of_mut!(res.col) as u64,
            std::ptr::addr_of_mut!(res.row) as u64,
        ])
    }.ok()?;
    // Plain containers resolve by child position even without a typed data object.
    (res.child_idx >= 0 && res.data_idx >= 0
        && read_typed_data_index(mem, base, node).is_none_or(|i| i == res.data_idx)).then_some(res)
}

fn quick_select_position(mem: Memory, node: usize) -> Option<usize> {
    // ABI verified 0x2a37ce0: search the parent child array independently of the typed index.
    let parent = diagnostic_ptr(mem, node + 0x70)?;
    let count = unsafe { mem.read_val::<u32>(parent + 0x16c) }?;
    let children = diagnostic_ptr(mem, parent + 0x170)?;
    (0..count.min(4096) as usize).find(|i| diagnostic_ptr(mem, children + i * 8) == Some(node))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VehicleDispatch {
    Busy,
    Stepped {
        target_pub_idx: i32,
        observed_pub_idx: i32,
        list_ptr: usize,
        view_ptr: usize,
        fc_ptr: usize,
        fc_is_primary: bool,
    },
    ReachedTarget,
    Submitted,
    Rejected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabFocusOutcome {
    AlreadyFocused,
    Changed,
    UnavailableBeforeMutation,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
struct CarouselViewport {
    view_latch: Option<u8>,
    view_shift: Option<i32>,
    view_anim_old: Option<i32>,
    view_anim_new: Option<i32>,
}

impl CarouselViewport {
    fn read(mem: Memory, view: usize) -> Self {
        // ABI verified 0x142a3b6bf / 0x142a40a25: latch and pending shift.
        // ABI verified 0x142a3c097 / 0x142a3c0ab: old and new logical indices, read at 0x142a412bf.
        unsafe {
            Self {
                view_latch: mem.read_val(view + 0x4e8),
                view_shift: mem.read_val(view + 0x4e0),
                view_anim_old: mem.read_val(view + 0x4ec),
                view_anim_new: mem.read_val(view + 0x4f0),
            }
        }
    }

    fn idle(self) -> Option<bool> {
        carousel_viewport_idle(self.view_latch, self.view_shift)
    }
}

// ABI verified 0x142a3b6bf -> 0x140005970: bit 0 of viewport +0x4e8; +0x4e0 shift compensation cleared at 0x142a40a25.
fn carousel_viewport_idle(latch: Option<u8>, pending_shift: Option<i32>) -> Option<bool> {
    Some(((latch? & 1) == 0) && pending_shift? == 0)
}

fn carousel_publication_index(mem: Memory, base: usize, item: usize) -> Option<i32> {
    // ABI verified 0x142a801e0: RCX=owner widget*, EAX=i32 logical publication index.
    let idx = unsafe { mem.call_win64(base + FN_PUBLICATION_INDEX_RVA, &[item as u64]) }.ok()? as i32;
    (idx >= 0).then_some(idx)
}

fn carousel_child(mem: Memory, list: usize, item: usize) -> bool {
    diagnostic_ptr(mem, item + 0x70) == Some(list) && quick_select_position(mem, item).is_some()
}

fn carousel_item(mem: Memory, base: usize, cell: &vehicle_menu::CarouselCell) -> Option<(usize, usize)> {
    let parent = diagnostic_ptr(mem, cell.node_ptr + 0x70)?;
    let item = diagnostic_ptr(mem, parent + 0x70)?;
    let list = diagnostic_ptr(mem, item + 0x70)?;
    (diagnostic_ptr(mem, list) == Some(base + RVA_FWUI_LIST_VT)
        && unsafe { mem.read_val::<u32>(list + 0x134) } == Some(0x01d5_b133)
        && unsafe { mem.read_val::<u32>(item + 0x134) } == Some(cell.widget_hash)
        && carousel_child(mem, list, item)).then_some((item, list))
}

fn carousel_view(mem: Memory, base: usize, list: usize) -> Option<usize> {
    let view = diagnostic_ptr(mem, list + 0x70)?;
    // ABI verified 0x142a32210 -> 0x1458c8940: list vtable +0xb8 returns the address of the viewport link.
    let link = unsafe { mem.read_val::<usize>(list + 0x180) }?;
    (diagnostic_ptr(mem, view) == Some(base + RVA_RADIO_VIEWPORT_VT)
        && (link == 0 || link == view)).then_some(view)
}

fn quick_select_ancestors(mem: Memory, start: usize) -> impl Iterator<Item = usize> {
    std::iter::successors(Some(start), move |&node| {
        diagnostic_ptr(mem, node + 0x70).filter(|&p| p != node)
    }).take(8).take_while(move |&node| {
        (unsafe { mem.read_val::<u32>(node + 0x80) }) == Some(HUD_QUICK_SELECT_HASH)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
struct VehicleFocus {
    ancestor: usize,
    fc: usize,
    is_primary: bool,
    bag_owner: Option<usize>,
    focused_node: Option<usize>,
}

fn vehicle_controllers(mem: Memory, base: usize, ancestor: usize) -> impl Iterator<Item = VehicleFocus> {
    let primary = unsafe { mem.read_val::<u32>(base + PRIMARY_FC_TYPE_RVA) }.unwrap_or(0);
    let secondary = unsafe { mem.read_val::<u32>(base + SECONDARY_FC_TYPE_RVA) }.unwrap_or(0);
    // Probe separately so a primary controller cannot mask a second match on the same bag.
    [(primary, 0), (0, secondary)].into_iter().filter_map(move |(p, s)| {
        let (fc, _, is_primary) = find_fc_on_node(mem, base, ancestor, p, s)?;
        let bag = diagnostic_ptr(mem, fc + 0x30)?;
        // ABI verified 0x141a3f080 -> 0x14530dc70: *(bag + 0x10) is immediate owner widget*
        let bag_owner = diagnostic_ptr(mem, bag + 0x10);
        let focused_node = if bag_owner == Some(ancestor) {
            get_focused_node_for_fc(mem, base, fc, is_primary)
        } else {
            None
        };
        Some(VehicleFocus { ancestor, fc, is_primary, bag_owner, focused_node })
    })
}

fn unique_vehicle_focus(
    candidates: impl Iterator<Item = VehicleFocus>,
    accepts: impl Fn(usize, usize) -> bool,
) -> Option<VehicleFocus> {
    let mut matches = candidates.filter(|c| c.bag_owner == Some(c.ancestor)
        && c.focused_node.is_some_and(|node| accepts(c.ancestor, node)));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn vehicle_focus(
    mem: Memory, base: usize, start: usize, accepts: impl Fn(usize, usize) -> bool,
) -> Option<VehicleFocus> {
    unique_vehicle_focus(
        quick_select_ancestors(mem, start).flat_map(|node| vehicle_controllers(mem, base, node)),
        accepts,
    )
}

#[derive(Default, serde::Serialize)]
pub(super) struct VehicleTrace {
    pub(super) reason: &'static str,
    list: Option<usize>,
    view: Option<usize>,
    fc: Option<usize>,
    fc_is_primary: Option<bool>,
    focused_before: Option<usize>,
    focused_after: Option<usize>,
    pub_before: Option<i32>,
    target_pub: Option<i32>,
    pub_after: Option<i32>,
    #[serde(flatten)]
    viewport: CarouselViewport,
    navigate_eax: Option<u32>,
    enqueued_event: Option<ScriptUiEvent>,
}

impl VehicleTrace {
    fn outcome(&mut self, result: VehicleDispatch, reason: &'static str) -> VehicleDispatch {
        self.reason = reason;
        result
    }

    fn controller(&mut self, owner: VehicleFocus) {
        self.fc = Some(owner.fc);
        self.fc_is_primary = Some(owner.is_primary);
        self.focused_before = owner.focused_node;
    }

    fn focus_child(
        &mut self, mem: Memory, base: usize, owner: VehicleFocus, parent: usize, node: usize,
    ) -> TabFocusOutcome {
        use TabFocusOutcome::*;
        self.controller(owner);
        if owner.focused_node == Some(node) {
            self.focused_after = Some(node);
            return AlreadyFocused;
        }
        let Some(res) = resolve_quick_select_child(mem, base, parent, node) else {
            return UnavailableBeforeMutation;
        };
        let rva = if owner.is_primary { FN_SET_FOCUS_PRIMARY_RVA } else { FN_SET_FOCUS_SECONDARY_RVA };
        // ABI verified 0x14232f300 / 0x142a28820: SetFocus(RCX=fc*, RDX=FocusResult*, R8D=1) -> void.
        let called = unsafe { mem.call_win64(base + rva, &[owner.fc as u64, &res as *const _ as u64, 1]) };
        self.focused_after = get_focused_node_for_fc(mem, base, owner.fc, owner.is_primary);
        if called.is_ok() && self.focused_after == Some(node) {
            Changed
        } else {
            UnavailableBeforeMutation
        }
    }

    fn focus_quick_select_tab(&mut self, mem: Memory, base: usize, tab_node: usize) -> TabFocusOutcome {
        let Some(parent) = diagnostic_ptr(mem, tab_node + 0x70) else {
            return TabFocusOutcome::UnavailableBeforeMutation;
        };
        let Some(owner) = vehicle_focus(mem, base, tab_node, |ancestor, focused| {
            (unsafe { mem.read_val::<u32>(focused + 0x134) }).is_some_and(|h| vehicle_menu::TAB_NODES.contains(&h))
                || (ancestor == parent && diagnostic_ptr(mem, focused + 0x70) == Some(parent))
        }) else { return TabFocusOutcome::UnavailableBeforeMutation };
        self.focus_child(mem, base, owner, parent, tab_node)
    }

    fn prepare_step(
        &mut self, click: &crate::PendingVehicle, target: i32, read_index: impl FnOnce() -> Option<i32>,
    ) -> Result<i32, VehicleDispatch> {
        use VehicleDispatch::*;
        if let Some(walk) = click.walk {
            if self.list != Some(walk.list_ptr) || self.view != Some(walk.view_ptr)
                || self.fc != Some(walk.fc_ptr) || self.fc_is_primary != Some(walk.fc_is_primary)
            {
                return Err(self.outcome(Rejected, "controller_changed"));
            }
            // Wrapped children may have intermediate indices until both viewport flags settle.
            self.require_idle()?;
        }
        self.pub_before = read_index();
        let Some(before) = self.pub_before else {
            return Err(self.outcome(Rejected, "missing_focus_index"));
        };
        if before == target {
            return Err(self.outcome(ReachedTarget, "at_target"));
        }
        if click.walk.is_none() { self.require_idle()?; }
        if click.walk.is_some_and(|walk| before != walk.last_pub_idx) {
            return Err(self.outcome(Rejected, "external_movement"));
        }
        if click.steps_remaining == 0 {
            return Err(self.outcome(Rejected, "step_limit"));
        }
        Ok(before)
    }

    fn require_idle(&mut self) -> Result<(), VehicleDispatch> {
        match self.viewport.idle() {
            None => Err(self.outcome(VehicleDispatch::Rejected, "unreadable_viewport")),
            Some(false) => Err(self.outcome(VehicleDispatch::Busy, "animating")),
            Some(true) => Ok(()),
        }
    }

    fn after_step(
        &mut self, before: i32, target: i32, list: usize, view: usize, owner: VehicleFocus,
    ) -> VehicleDispatch {
        use VehicleDispatch::*;
        let changed = self.pub_after.filter(|&idx| idx != before);
        let animating = self.viewport.view_latch.is_some_and(|latch| latch & 1 != 0);
        let focus_changed = self.focused_after.is_some() && self.focused_after != owner.focused_node;
        if self.navigate_eax != Some(2) {
            return self.outcome(Rejected, "navigate_not_handled");
        }
        if changed.is_none() && !focus_changed && !animating {
            return self.outcome(Rejected, "no_movement");
        }
        if self.pub_after == Some(target) && self.viewport.idle() == Some(true) {
            return self.outcome(ReachedTarget, "at_target");
        }
        let observed = changed.or(self.viewport.view_anim_new.filter(|&idx| animating && idx >= 0));
        self.outcome(Stepped {
            target_pub_idx: target,
            observed_pub_idx: observed.unwrap_or(before),
            list_ptr: list,
            view_ptr: view,
            fc_ptr: owner.fc,
            fc_is_primary: owner.is_primary,
        }, "movement_observed")
    }

    fn publish(
        &mut self, focus: TabFocusOutcome, event: ScriptUiEvent, enqueue: impl FnOnce(ScriptUiEvent) -> bool,
    ) -> VehicleDispatch {
        // ABI verified 0x141f6bd30 -> 0x14233a700: changed focus already publishes the selection.
        if focus == TabFocusOutcome::Changed {
            self.outcome(VehicleDispatch::Submitted, "published_by_focus")
        } else if enqueue(event) {
            self.enqueued_event = Some(event);
            self.outcome(VehicleDispatch::Submitted, "enqueued")
        } else {
            self.outcome(VehicleDispatch::Busy, "queue_unavailable")
        }
    }
}

// ABI verified 0x4036c87: occupied slots store key & 0x7f, empty control is 0x80.
fn is_bucket_slot_occupied(ctrl: u8) -> bool {
    ctrl & 0x80 == 0
}

pub fn parse_bindings_dump_args(args: &[&str]) -> Result<(Option<u32>, bool), String> {
    match args {
        [] => return Ok((None, false)),
        ["all"] => return Ok((None, true)),
        [arg] => {
            if let Some(hex) = arg.strip_prefix("0x")
                && hex.bytes().all(|b| b.is_ascii_hexdigit())
                && let Ok(id) = u32::from_str_radix(hex, 16)
            {
                return Ok((Some(id), false));
            }
        }
        _ => {}
    }
    Err("usage: bindings_dump [all | 0x<type_id>]".into())
}

struct BindingLock<'a> {
    mem: Memory<'a>,
    base: usize,
    mgr: usize,
    released: &'a mut bool,
}

impl Drop for BindingLock<'_> {
    fn drop(&mut self) {
        // ABI verified 0x4e71270: (mgr_ptr) -> void, release on the acquiring thread.
        *self.released = unsafe {
            self.mem
                .call_win64(self.base + RVA_BINDING_MGR_UNLOCK, &[self.mgr as u64])
        }
        .inspect_err(|signal| eprintln!("viui: binding manager unlock failed (signal {signal})"))
        .is_ok();
    }
}

enum BindingTable {
    Objects,
    Types,
    Fields,
}

impl BindingTable {
    // Each bucket has 16 controls followed by 16 equally sized entries.
    fn walk(self, mem: Memory, owner: usize, mut visit: impl FnMut(usize, u32) -> bool) -> bool {
        let (counts, data, stride, limit) = match self {
            Self::Objects => (0x18, 0x20, 0x18, 2048),
            Self::Types => (0x10, 0x20, 0x10, 512),
            Self::Fields => (0, 0x10, 0x20, 128),
        };
        let Some(count) = (unsafe { mem.read_val::<u32>(owner + counts) }) else {
            return false;
        };
        let Some(expected) = (unsafe { mem.read_val::<u32>(owner + counts + 4) }) else {
            return false;
        };
        if expected == 0 {
            return true;
        }
        let Some(buckets) = diagnostic_ptr(mem, owner + data) else {
            return false;
        };
        let mut complete = count <= 512;
        let mut seen = 0;
        for i in 0..count.min(512) as usize {
            let bucket = buckets + i * (0x10 + 16 * stride);
            let mut controls = [0u8; 16];
            if !is_canonical_ptr(bucket) || !mem.read(bucket, &mut controls) {
                complete = false;
                continue;
            }
            for (slot, ctrl) in controls.into_iter().enumerate() {
                if !is_bucket_slot_occupied(ctrl) {
                    continue;
                }
                if seen == limit {
                    return false;
                }
                seen += 1;
                let entry = bucket + 0x10 + slot * stride;
                if let Some(key) = unsafe { mem.read_val::<u32>(entry) } {
                    complete &= visit(entry, key);
                } else {
                    complete = false;
                }
            }
        }
        complete && seen == expected
    }
}

fn quick_select_accepted(called: bool, ret: u32) -> bool {
    called && ret != 0
}

pub const WEAPON_WHEEL_TYPE: u32 = 0x9010_666b;

// ABI verified 0x1540f00/0x1540fd0/0x15415b0: managed handle resolution and callback-based field traversal.
// Keep the handle opaque. The console has no verified script context or typed result callback.
pub fn wheel_probe(registry: &serde_json::Value, wheel: &QuickSelectSnapshot) -> serde_json::Value {
    use serde_json::json;
    let type_id = format!("{WEAPON_WHEEL_TYPE:#010x}");
    let vt = format!("{RVA_SCRIPT_BINDING_OBJ_VT:#x}");
    let binding = registry["objects"].as_array().and_then(|rows| rows.iter().find(|row| {
        row["source_key"] == "0xaae9639c" && row["obj_source_key"] == "0xaae9639c"
            && row["vtbl_rva"] == vt && row["type_id"] == type_id
    }));
    let reflected = registry["types"].as_array()
        .and_then(|rows| rows.iter().find(|row| row["type_id"] == type_id))
        .and_then(|row| row["fields"].as_array());
    let fields = [
        ("_currentWeaponIndex", "0xe744678c"),
        ("_tabIndex", "0x57a72ee3"),
        ("_isCurrentTabWeapon", "0x19425199"),
        ("_isCurrentTabItem", "0x6000da26"),
        ("_currentItemIndex", "0x246c13cc"),
        ("_dropPromptEnabled", "0xd99c9328"),
        ("_usePromptEnabled", "0x7309617c"),
    ].map(|(name, key)| {
        let descriptor = reflected.and_then(|rows| rows.iter().find(|row| row["field_key"] == key));
        json!({ "name": name, "key": key, "descriptor": descriptor })
    });
    let selected = wheel.selected_slot.and_then(|i| wheel.slots.get(i));
    json!({
        "weapon_wheel_root": {
            "name": "WeaponWheelRoot",
            "binding": binding.map(|row| json!({
                "source_key": row["source_key"], "vtbl_rva": row["vtbl_rva"], "type_id": row["type_id"],
                "handle_present": row["managed_handle"].as_str().is_some_and(|h| h != "0x0"),
            })),
            "registry_truncated": registry["truncated"],
            "fields": fields,
            "values_deferred": "Managed field reads require a verified script context and result callback unavailable in this console probe.",
        },
        "quick_select": {
            "tab": format!("{:?}", wheel.tab), "selected_slot": wheel.selected_slot,
            "can_accept": selected.is_some_and(|slot| slot.can_accept),
            "prompts": wheel.prompts, "center_title": wheel.center_title,
        },
    })
}

impl HookBridge {
    /// Title thread only (outside the script tick, runtime lock, and scene manager lock).
    pub fn dump_binding_registry(
        &self,
        mem: Memory,
        filter_type: Option<u32>,
        include_all_fields: bool,
    ) -> serde_json::Value {
        use serde_json::json;
        let base = GAME_BASE.load(Ordering::Acquire);
        let manager = |global, vt| {
            if base == 0 {
                return None;
            }
            diagnostic_ptr(mem, base + global)
                .filter(|&mgr| diagnostic_ptr(mem, mgr) == Some(base + vt))
        };
        let binding = manager(RVA_BINDING_MGR, RVA_BINDING_MGR_VT);
        let mut objects = Vec::new();
        let mut native_budget = 1024;
        let mut referenced = HashSet::new();
        let mut locked = false;
        let mut released = false;
        let mut complete = false;
        if let Some(mgr) = binding {
            // ABI verified 0x4e734f0: (mgr_ptr) -> void, recursive thread-ownership acquire.
            locked = unsafe { mem.call_win64(base + RVA_BINDING_MGR_LOCK, &[mgr as u64]) }.is_ok();
            if locked {
                let _guard = BindingLock {
                    mem,
                    base,
                    mgr,
                    released: &mut released,
                };
                complete = BindingTable::Objects.walk(mem, mgr, |entry, source| {
                    let obj = diagnostic_ptr(mem, entry + 8);
                    let vt = obj
                        .and_then(|p| diagnostic_ptr(mem, p))
                        .and_then(|v| v.checked_sub(base));
                    let mut row = json!({
                        "source_key": format!("{source:#010x}"),
                        "vtbl_rva": vt.map(|r| format!("{r:#x}")),
                    });
                    let mut valid = vt.is_some();
                    let mut matches_filter = filter_type.is_none();
                    if let Some(p) = obj
                        && vt == Some(RVA_SCRIPT_BINDING_OBJ_VT)
                    {
                        let key = unsafe { mem.read_val::<u32>(p + 0x4a8) };
                        let handle = unsafe { mem.read_val::<u64>(p + 0x4c0) };
                        let id = unsafe { mem.read_val::<u32>(p + 0x4c8) };
                        referenced.extend(id);
                        if let Some(filter) = filter_type {
                            matches_filter = source == filter || key == Some(filter) || id == Some(filter);
                        }
                        if matches_filter {
                            row["obj_source_key"] = json!(key.map(|k| format!("{k:#010x}")));
                            row["managed_handle"] = json!(handle.map(|h| format!("{h:#x}")));
                            row["type_id"] = json!(id.map(|t| format!("{t:#010x}")));
                        }
                        valid = key.is_some() && handle.is_some() && id.is_some();
                    } else if let Some(filter) = filter_type {
                        let key = if let Some(p) = obj && vt == Some(RVA_NATIVE_BINDING_VT) {
                            unsafe { mem.read_val::<u32>(p + 0x4a8) }
                        } else {
                            None
                        };
                        matches_filter = source == filter || key == Some(filter);
                    }
                    if matches_filter {
                        if let Some(p) = obj && vt == Some(RVA_NATIVE_BINDING_VT) {
                            valid = native_binding_fields(p, &mut row, &mut native_budget, |at, buf| mem.read(at, buf));
                        }
                        objects.push(row);
                    }
                    valid
                });
            }
        }

        // Keep live provider fields ahead of script registry entries when the console trims output.
        objects.sort_by_key(|row| row.get("fields").is_none());
        // ABI verified 0x20f41d0/0x133bc10: title-thread console poll runs outside script tick.
        let type_mgr = manager(RVA_TYPE_MGR, RVA_TYPE_MGR_VT);
        let mut types = Vec::new();
        if let Some(mgr) = type_mgr {
            complete &= BindingTable::Types.walk(mem, mgr, |entry, id| {
                let desc = diagnostic_ptr(mem, entry + 8);
                let count = desc.and_then(|p| unsafe { mem.read_val::<u32>(p + 4) });
                let mut row = json!({ "type_id": format!("{id:#010x}"), "field_count": count });
                let mut valid = count.is_some();
                if include_all_fields || filter_type == Some(id) || referenced.contains(&id) {
                    let mut fields = Vec::new();
                    if let Some(p) = desc {
                        valid &= BindingTable::Fields.walk(mem, p, |field, key| {
                            let displacement = unsafe { mem.read_val::<u64>(field + 0x10) };
                            let meta = unsafe { mem.read_val::<u64>(field + 0x18) };
                            fields.push(json!({
                                "field_key": format!("{key:#010x}"), "displacement": displacement,
                                "type_meta": meta.map(|m| format!("{m:#x}")),
                            }));
                            displacement.is_some() && meta.is_some()
                        });
                    }
                    row["fields"] = serde_json::Value::Array(fields);
                }
                types.push(row);
                valid
            });
        }
        json!({
            "binding_mgr_vtable_ok": binding.is_some(), "type_mgr_vtable_ok": type_mgr.is_some(),
            "lock_acquired": locked, "lock_released": released,
            "object_count": objects.len(), "type_count": types.len(),
            "truncated": !complete || !released || type_mgr.is_none(),
            "objects": objects, "types": types,
        })
    }
}

impl HookBridge {
    pub fn has_visible_vehicle_center_anchor(&self, menu: &VehicleMenuSnapshot) -> bool {
        let Some(id) = menu.centered_cell else {
            return false;
        };
        let Some(cell) = menu.cells.iter().find(|c| c.id == id && c.centered) else {
            return false;
        };
        let Ok(frame) = ARTWORK.lock() else {
            return false;
        };
        frame.anchors.iter().any(|a| {
            a.generation == menu.generation
                && a.node_ptr == cell.node_ptr
                && a.alpha > 0.05
                && a.expected_texture.is_none_or(|t| t == cell.texture_key)
        })
    }
}

pub struct HookBridge {
    host: Option<Host>,
    installed: AtomicBool,
}

impl Default for HookBridge {
    fn default() -> Self {
        Self {
            host: None,
            installed: AtomicBool::new(false),
        }
    }
}

impl HookBridge {
    pub fn new(host: Host) -> Self {
        Self { host: Some(host), ..Self::default() }
    }

    /// Installs the pre-boot inside-channel radio volume hook (`LEVEL_SETTER` `0x4E6_3040`).
    /// MUST be called inside `NativeMod::init(host)` (`stage_entry` is only valid pre-boot).
    pub fn install_radio_volume_hook(&self, host: &Host) {
        if !check_title_build(host) {
            return;
        }
        let Some(image) = host.title() else { return };
        let base = image.base;
        let size = image.size as usize;
        let mem = host.memory();
        if base == 0 || size == 0 {
            return;
        }
        GAME_BASE.store(base, Ordering::Release);
        IMAGE_SIZE.store(size.max(0x800_0000), Ordering::Release);
        bind_reader(host);

        let (Some(setter), Some(inside)) = (
            image.address(RADIO_LEVEL_SETTER_RVA, RADIO_LEVEL_SETTER_HEAD.len().max(16)),
            image.address(RADIO_INSIDE_CALL_RVA, RADIO_INSIDE_CALL_CODE.len().max(16)),
        ) else {
            host.log(LogLevel::Warn, "viui: radio level setter RVA out of image bounds");
            return;
        };
        let mut setter_head = [0u8; RADIO_LEVEL_SETTER_HEAD.len()];
        let mut inside_code = [0u8; RADIO_INSIDE_CALL_CODE.len()];
        if !mem.read(setter, &mut setter_head)
            || !mem.read(inside, &mut inside_code)
            || setter_head != RADIO_LEVEL_SETTER_HEAD
            || inside_code != RADIO_INSIDE_CALL_CODE
        {
            host.log(
                LogLevel::Warn,
                "viui: radio level setter bytes differ; inside-channel volume hook skipped",
            );
            return;
        }
        let ok = unsafe {
            host.hooks().stage_entry(
                setter,
                &RADIO_LEVEL_SETTER_HEAD,
                hk_radio_level_before,
            )
        };
        RADIO_LEVEL_HOOKED.store(ok, Ordering::Release);
        if ok {
            host.log(
                LogLevel::Info,
                "viui: staged pre-boot inside-channel radio volume hook (0x4e63040)",
            );
        } else {
            host.log(
                LogLevel::Warn,
                "viui: failed to stage inside-channel radio volume hook (0x4e63040)",
            );
        }
    }

    pub fn ensure_installed(&self, host: &Host) {
        if self.installed.load(Ordering::Acquire) || !check_title_build(host) {
            return;
        }
        let base = host.title_base();
        if base == 0 {
            return;
        }
        GAME_BASE.store(base, Ordering::Release);
        IMAGE_SIZE.store(
            (host.title_image_size() as usize).max(0x800_0000),
            Ordering::Release,
        );
        bind_reader(host);

        install_checked_chain(
            host,
            "SetViewport",
            base + FN_SET_VIEWPORT_RVA,
            hk_set_viewport as *const () as usize,
            &ORIG_SET_VIEWPORT,
            &HANDLE_SET_VIEWPORT,
            SET_VIEWPORT_PROLOGUE,
        );
        install_checked_chain(
            host,
            "SyncTransform",
            base + FN_SYNC_TRANSFORM_RVA,
            hk_sync_transform as *const () as usize,
            &ORIG_SYNC_TRANSFORM,
            &HANDLE_SYNC_TRANSFORM,
            SYNC_TRANSFORM_PROLOGUE,
        );
        install_checked_chain(
            host,
            "SceneTreeUpdate",
            base + FN_SCENE_TREE_UPDATE_RVA,
            hk_scene_tree_update as *const () as usize,
            &ORIG_SCENE_TREE,
            &HANDLE_SCENE_TREE,
            SCENE_TREE_UPDATE_PROLOGUE,
        );
        install_checked_chain(
            host,
            "MinimapUpdateViewport",
            base + FN_MINIMAP_UPDATE_VP_RVA,
            hk_minimap_update_vp as *const () as usize,
            &ORIG_MINIMAP_UPDATE_VP,
            &HANDLE_MINIMAP_UPDATE_VP,
            MINIMAP_UPDATE_VP_PROLOGUE,
        );
        install_checked_chain(
            host,
            "UpdateColor",
            base + FN_UPDATE_COLOR_RVA,
            hk_update_color as *const () as usize,
            &ORIG_UPDATE_COLOR,
            &HANDLE_UPDATE_COLOR,
            UPDATE_COLOR_PROLOGUE,
        );
        install_checked_chain(
            host,
            "PageOnAttach",
            base + FN_PAGE_ON_ATTACH_RVA,
            hk_page_attach as *const () as usize,
            &ORIG_PAGE_ATTACH,
            &HANDLE_PAGE_ATTACH,
            PAGE_ON_ATTACH_PROLOGUE,
        );
        install_checked_chain(
            host,
            "PageOnDetach",
            base + FN_PAGE_ON_DETACH_RVA,
            hk_page_detach as *const () as usize,
            &ORIG_PAGE_DETACH,
            &HANDLE_PAGE_DETACH,
            PAGE_ON_DETACH_PROLOGUE,
        );
        transitions::install(host);
        // Install teardown first. The register/select hooks must never publish an
        // instance whose destructor we cannot observe.
        install_checked_chain(
            host,
            "SaveLoadDtor",
            base + FN_SAVELOAD_DTOR_RVA,
            hk_saveload_dtor as *const () as usize,
            &ORIG_SAVELOAD_DTOR,
            &HANDLE_SAVELOAD_DTOR,
            &[
                0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x89, 0xd7, 0x48, 0x89, 0xce,
            ],
        );
        if HANDLE_SAVELOAD_DTOR.load(Ordering::Acquire) != 0 {
            install_checked_chain(
                host,
                "SaveLoadSetMode",
                base + FN_SAVELOAD_SET_MODE_RVA,
                hk_saveload_set_mode as *const () as usize,
                &ORIG_SAVELOAD_SET_MODE,
                &HANDLE_SAVELOAD_SET_MODE,
                &[
                    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x89, 0x91, 0x08, 0x02, 0x00, 0x00,
                ],
            );
            install_checked_chain(
                host,
                "SaveLoadSelect",
                base + FN_SAVELOAD_SELECT_RVA,
                hk_saveload_select as *const () as usize,
                &ORIG_SAVELOAD_SELECT,
                &HANDLE_SAVELOAD_SELECT,
                &[
                    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x89, 0xd7, 0x48, 0x89, 0xce,
                ],
            );
            install_checked_chain(
                host,
                "SaveLoadRegister",
                base + FN_SAVELOAD_REGISTER_RVA,
                hk_saveload_register as *const () as usize,
                &ORIG_SAVELOAD_REGISTER,
                &HANDLE_SAVELOAD_REGISTER,
                &[
                    0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0, 1, 0, 0, 0x48, 0x89, 0xce,
                ],
            );
        }
        // Verify whole instructions through the host's chained detour API.
        // The destructor prefix ends before its first relative call.
        install_checked_chain(
            host,
            "HelpVmDtor",
            base + FN_HELP_VM_DTOR_RVA,
            hk_help_vm_dtor as *const () as usize,
            &ORIG_HELP_VM_DTOR,
            &HANDLE_HELP_VM_DTOR,
            &[0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce],
        );
        if HANDLE_HELP_VM_DTOR.load(Ordering::Acquire) != 0 {
            install_checked_chain(
                host,
                "HelpVmSelect",
                base + FN_HELP_VM_SELECT_RVA,
                hk_help_vm_select as *const () as usize,
                &ORIG_HELP_VM_SELECT,
                &HANDLE_HELP_VM_SELECT,
                &[
                    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xa8, 0, 0, 0,
                ],
            );
        }
        install_checked_chain(
            host,
            "TextLookup",
            base + FN_TEXT_LOOKUP_RVA,
            hk_text_lookup as *const () as usize,
            &ORIG_TEXT_LOOKUP,
            &HANDLE_TEXT_LOOKUP,
            TEXT_LOOKUP_PROLOGUE,
        );
        install_checked_chain(
            host,
            "SettingsSelectTab",
            base + FN_SELECT_TAB_RVA,
            hk_select_tab as *const () as usize,
            &ORIG_SELECT_TAB,
            &HANDLE_SELECT_TAB,
            SELECT_TAB_PROLOGUE,
        );
        install_checked_chain(
            host,
            "SpecialFxActivate",
            base + FN_SPECIAL_FX_ACTIVATE_RVA,
            hk_special_fx_activate as *const () as usize,
            &ORIG_TIMECYCLE_CHANNEL,
            &HANDLE_TIMECYCLE_CHANNEL,
            SPECIAL_FX_ACTIVATE_PROLOGUE,
        );
        install_checked_chain(
            host,
            "AnimPostFxPlay",
            base + FN_ANIMPOSTFX_PLAY_RVA,
            hk_animpostfx_play as *const () as usize,
            &ORIG_ANIMPOSTFX_PLAY,
            &HANDLE_ANIMPOSTFX_PLAY,
            ANIMPOSTFX_PLAY_PROLOGUE,
        );

        self.installed.store(true, Ordering::Release);
    }

    pub fn is_alert_active(&self) -> bool {
        ALERT_ACTIVE.load(Ordering::Acquire)
    }

    pub fn is_alert_custom(&self) -> bool {
        alert_custom_active()
    }

    pub fn set_alert_custom_mode(&self, active: bool) {
        let was_active = ALERT_CUSTOM_MODE.swap(active, Ordering::AcqRel);
        if was_active != active {
            PENDING_ALERT_DIRTY.store(true, Ordering::Release);
            PENDING_PHOTO_EXIT_DIRTY.store(true, Ordering::Release);
            PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
            if !active {
                PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
            }
        }
    }

    pub fn poll_alert_snapshot(&self, mem: Memory) -> AlertModalSnapshot {
        let base = GAME_BASE.load(Ordering::Acquire);
        let snapshot = alert_entries(mem, base)
            .and_then(|(_, entries, count)| {
                if count == 0 {
                    return photo_exit_dialog(mem, base);
                }
                let mut bytes = [0; ALERT_ENTRY_SIZE];
                if !mem.read(entries, &mut bytes) {
                    return None;
                }
                parse_alert_entry(
                    &bytes,
                    |address, limit| read_alert_string(mem, address, limit).unwrap_or_default(),
                    |hash| resolve_localized_text(mem, hash),
                )
            })
            .unwrap_or_default();
        if ALERT_ACTIVE.swap(snapshot.active, Ordering::AcqRel) != snapshot.active {
            PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
            PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
        }
        snapshot
    }

    /// Manager only. Validate the first live entry again immediately before publication.
    pub fn respond_alert(&self, mem: Memory, alert: &AlertModalSnapshot, confirm: bool) -> bool {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return false;
        }
        let AlertHandle::Manager(handle) = alert.handle else { return false };
        if !alert.can_respond(confirm) {
            return false;
        }
        let Some(bus) = (unsafe { mem.read_val::<usize>(base + GLOBAL_UI_EVENT_BUS_RVA) })
            .filter(|&p| p >= 0x10000)
        else {
            return false;
        };
        let ev = AlertActionEvent {
            vtable: base + VT_ALERT_ACTION_EVENT_RVA,
            handle,
            action_hash: if confirm {
                ALERT_ACT_PRIMARY
            } else {
                ALERT_ACT_SECONDARY
            },
            _pad1: 0,
        };
        #[repr(C, align(16))]
        struct WrapperBuf([u8; 0x30]);
        let mut wrapper = WrapperBuf([0u8; 0x30]);
        // ABI verified 0x1423c1ae0: (wrapper, channel=9, flags=0, opt_sender=0, payload) -> wrapper.
        let constructed = unsafe {
            mem.call_win64(
                base + FN_UI_EVENT_WRAPPER_CTOR_RVA,
                &[
                    wrapper.0.as_mut_ptr() as u64,
                    ALERT_EVENT_BUS_CHANNEL,
                    0,
                    0,
                    std::ptr::addr_of!(ev) as u64,
                ],
            )
        };
        if constructed.is_err() {
            return false;
        }
        let mut bytes = [0; ALERT_ENTRY_SIZE];
        let live = alert_entries(mem, base).is_some_and(|(_, entries, count)| {
            count > 0 && mem.read(entries, &mut bytes) && alert.matches_entry(&bytes)
        });
        // ABI verified 0x14224cd60: (bus, wrapper) -> void.
        let published = live && unsafe {
            mem.call_win64(
                base + FN_UI_EVENT_BUS_PUBLISH_RVA,
                &[bus as u64, wrapper.0.as_mut_ptr() as u64],
            )
        }.is_ok();
        // ABI verified 0x1423c1be0: (wrapper) -> void; frees cloned payload unless moved out.
        let _ = unsafe {
            mem.call_win64(
                base + FN_UI_EVENT_WRAPPER_DTOR_RVA,
                &[wrapper.0.as_mut_ptr() as u64],
            )
        };
        published
    }

    pub fn is_map_open(&self) -> bool {
        transitions::map_open()
    }

    pub fn is_pause_root_active(&self) -> bool {
        is_pause_root_active_fast()
    }

    /// Returns `true` when Pause root, any Pause subpage (e.g. Map), or Settings is attached.
    pub fn is_any_pause_menu_open(&self) -> bool {
        PAUSE_PAGE_PTR.load(Ordering::Acquire) != 0
            || SUBPAGE_COUNT.load(Ordering::Acquire) > 0
            || SETTINGS_PAGE_PTR.load(Ordering::Acquire) != 0
            || self.is_saveload_page_active()
            || self.is_help_page_active()
            || self.is_photo_page_active()
    }

    pub fn is_saveload_page_active(&self) -> bool {
        SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire)
    }

    pub fn is_saveload_custom(&self) -> bool {
        self.is_saveload_page_active() && SAVELOAD_CUSTOM_MODE.load(Ordering::Acquire)
    }

    pub fn set_saveload_custom_mode(&self, replace: bool) {
        update_saveload_visibility(replace && self.is_saveload_page_active());
    }

    pub fn saveload_current(&self, snap: &SaveLoadSnapshot) -> bool {
        snap.vm_attached
            && self.is_saveload_page_active()
            && SAVELOAD_GENERATION.load(Ordering::Acquire) == snap.generation
    }

    pub fn saveload_render_ready(&self) -> bool {
        HANDLE_SAVELOAD_SELECT.load(Ordering::Acquire) != 0
            && HANDLE_UPDATE_COLOR.load(Ordering::Acquire) != 0
            && HANDLE_SCENE_TREE.load(Ordering::Acquire) != 0
            && HANDLE_PAGE_DETACH.load(Ordering::Acquire) != 0
            && !self.saveload_covered()
    }

    // Leave native confirmation pages on top in control of input and rendering.
    pub fn saveload_covered(&self) -> bool {
        SAVELOAD_COVERED.load(Ordering::Acquire)
    }

    fn copy_saveload(&self) -> Option<(usize, SaveLoadSnapshot)> {
        if !self.is_saveload_page_active() {
            return None;
        }
        let _guard = SAVELOAD_LIFETIME.lock().ok()?;
        let vm = SAVELOAD_VM_PTR.load(Ordering::Acquire);
        let generation = SAVELOAD_GENERATION.load(Ordering::Acquire);
        let mut snap = read_saveload_vm(GAME_BASE.load(Ordering::Acquire), vm, safe_read_bytes)?;
        if !saveload_mode_allowed(
            SAVELOAD_MODE_KNOWN.load(Ordering::Acquire),
            snap.slot_count,
            HANDLE_SAVELOAD_SET_MODE.load(Ordering::Acquire) != 0,
        ) || generation != SAVELOAD_GENERATION.load(Ordering::Acquire) {
            return None;
        }
        snap.generation = generation;
        Some((vm, snap))
    }

    pub fn saveload_is_ready(&self, mem: Memory, is_load: bool) -> bool {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return false;
        }
        // ABI verified 0x1428bc2f0: (is_load: u32) -> bool in al.
        let ret = unsafe { mem.call_win64(base + FN_SAVELOAD_IS_READY_RVA, &[u64::from(is_load)]) };
        ret.inspect_err(|signal| eprintln!("viui: Save/Load readiness failed (signal {signal})"))
            .is_ok_and(|v| (v & 0xff) != 0)
    }

    pub fn saveload_snapshot(&self, mem: Memory) -> SaveLoadSnapshot {
        if let Some((_, mut snap)) = self.copy_saveload() {
            // Never hold the lifetime lock across engine calls.
            for row in &mut snap.slots {
                row.mission_title =
                    resolve_localized_text(mem, row.mission_key).unwrap_or_default();
                row.description =
                    resolve_localized_text(mem, row.description_key).unwrap_or_default();
            }
            if self.saveload_current(&snap) {
                snap.ready = !self.is_saveload_refreshing()
                    && self.saveload_is_ready(mem, snap.mode == "load");
                if snap.ready {
                    record_saveload_time(&SAVELOAD_T_READY_MS);
                }
                return snap;
            }
        }
        SaveLoadSnapshot {
            active: self.is_saveload_page_active(),
            ..Default::default()
        }
    }

    pub fn saveload_select(&self, mem: Memory, display_idx: u32) -> Result<(), String> {
        let Some((vm, snap)) = self.copy_saveload() else {
            return Err("saveload_select: stale or invalid selection".into());
        };
        if display_idx >= snap.slot_count
            || !self.is_saveload_custom()
            || self.saveload_covered()
            || !self.saveload_current(&snap)
        {
            return Err("saveload_select: stale or invalid selection".into());
        }
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return Err("Save/Load: title image unavailable".into());
        }
        // ABI verified 0x142397c20: (vm, zero-based display index) -> void.
        unsafe {
            mem.call_win64(
                base + FN_SAVELOAD_SELECT_RVA,
                &[vm as u64, display_idx as u64],
            )
        }.map(|_| ()).map_err(|signal| format!("saveload_select failed (signal {signal})"))
    }

    fn is_saveload_refreshing(&self) -> bool {
        refresh_stage().is_busy()
    }

    pub fn tick_saveload_refresh(&self, mem: Memory) {
        use SaveLoadRefreshStage::*;
        let mut stage = {
            let mut state = refresh_stage();
            if !state.is_busy() || state.check_cancel(
                self.is_saveload_page_active(),
                SAVELOAD_VM_PTR.load(Ordering::Acquire) != 0,
                monotonic_ms(),
            ) {
                return;
            }
            *state
        };
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return;
        }
        loop {
            // Engine calls can synchronously re-enter the VM and page hooks.
            let next = match stage {
                Idle => return,
                AwaitPark { is_load, .. } => {
                    // ABI verified 0x1428bc170: (is_load: u32) -> bool in al.
                    let advanced = unsafe {
                        mem.call_win64(base + FN_SAVELOAD_ADVANCE_AFTER_OP_RVA, &[u64::from(is_load)])
                    };
                    if !advanced.inspect_err(|signal| eprintln!("viui: Save/Load advanced failed (signal {signal})"))
                        .is_ok_and(|v| v as u8 != 0) {
                        return;
                    }
                    stage.advanced(0)
                }
                AwaitEnumPrep { is_load, .. } => {
                    let args = [u64::from(is_load)];
                    // ABI verified 0x1428bc1f0: (is_load: u32) -> bool in al.
                    let ready = unsafe { mem.call_win64(base + FN_SAVELOAD_IS_ENUM_PREP_READY_RVA, &args) };
                    if !ready.inspect_err(|signal| eprintln!("viui: Save/Load ready failed (signal {signal})"))
                        .is_ok_and(|v| v as u8 != 0) {
                        return;
                    }
                    // ABI verified 0x1428bc250: (is_load: u32) -> bool in al.
                    let started = unsafe { mem.call_win64(base + FN_SAVELOAD_START_ENUM_RVA, &args) };
                    if !started.inspect_err(|signal| eprintln!("viui: Save/Load started failed (signal {signal})"))
                        .is_ok_and(|v| v as u8 != 0) {
                        return;
                    }
                    stage.advanced(0)
                }
                AwaitReady { is_load, .. } => {
                    if !self.saveload_is_ready(mem, is_load) {
                        return;
                    }
                    publish_saveload_slots(mem, base, is_load)
                        .map_or(Idle, |prev_gen| stage.advanced(prev_gen))
                }
                AwaitReselect { target_slot, prev_gen, ticks_left } => {
                    if (SAVELOAD_GENERATION.load(Ordering::Acquire) != prev_gen || ticks_left <= 1)
                        && let Some((_, snap)) = self.copy_saveload()
                        && snap.slot_count > 0
                    {
                        let idx = snap.slots.iter().position(|row| row.physical_slot == target_slot)
                            .unwrap_or(0);
                        match self.saveload_select(mem, idx as u32) {
                            Ok(()) => stage.advanced(0),
                            Err(err) => {
                                eprintln!("viui: {err}");
                                Idle
                            }
                        }
                    } else if ticks_left <= 1 {
                        Idle
                    } else {
                        AwaitReselect { target_slot, prev_gen, ticks_left: ticks_left - 1 }
                    }
                }
            };
            let mut state = refresh_stage();
            if *state != stage {
                return;
            }
            *state = next;
            // Publish may have populated the VM synchronously.
            if !matches!(stage, AwaitReady { .. }) || next == Idle {
                return;
            }
            stage = next;
        }
    }

    pub fn saveload_action(&self, mem: Memory, physical_slot: u32, is_delete: bool) -> Result<(), String> {
        if self.is_saveload_refreshing() {
            return Err("Save/Load: refresh in progress".into());
        }
        let Some((_, snap)) = self.copy_saveload() else {
            return Err("Save/Load: no live snapshot".into());
        };
        let Some(op) = plan_saveload_exec(&snap, physical_slot, is_delete) else {
            return Err("Save/Load: invalid operation".into());
        };
        if !self.is_saveload_custom() || self.saveload_covered() || !self.saveload_current(&snap) {
            return Err("Save/Load: stale or covered page".into());
        }
        if !self.saveload_is_ready(mem, snap.mode == "load") {
            return Err("Save/Load: runner not ready".into());
        }
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return Err("Save/Load: title image unavailable".into());
        }
        let refresh = match op {
            SaveLoadExecOp::Save(slot) => {
                // ABI verified 0x1428bc000: (physical_slot: u32) -> void.
                let result = unsafe {
                    mem.call_win64(base + FN_SAVELOAD_EXEC_SAVE_RVA, &[u64::from(slot)])
                };
                result.map_err(|signal| format!("save failed (signal {signal})"))?;
                Some((false, slot))
            }
            SaveLoadExecOp::Delete {
                is_load_runner,
                physical_slot: slot,
            } => {
                // ABI verified 0x1428bbef0: (is_load_runner: u32, physical_slot: u32) -> bool in al.
                let result = unsafe {
                    mem.call_win64(
                        base + FN_SAVELOAD_EXEC_DELETE_RVA,
                        &[u64::from(is_load_runner), u64::from(slot)],
                    )
                };
                if result.map_err(|signal| format!("delete failed (signal {signal})"))? as u8 == 0 {
                    return Err("delete rejected by runner".into());
                }
                Some((is_load_runner, slot))
            }
            SaveLoadExecOp::Load(slot) => {
                // ABI verified 0x4ec8b50: () -> app manager*, load sequence at 0x27de396.
                let mgr = unsafe { mem.call_win64(base + FN_UIAPP_GET_MGR_RVA, &[]) }
                    .map_err(|signal| format!("app manager lookup failed (signal {signal})"))?;
                if !is_canonical_ptr(mgr as usize) {
                    return Err("load aborted: app manager unavailable".into());
                }
                // ABI verified 0x2308a30: (manager, pause hash, 0, 1) -> void.
                unsafe {
                    mem.call_win64(
                        base + FN_UIAPP_CLOSE_APP_RVA,
                        &[mgr, u64::from(PAUSE_UIAPP_CLOSE_HASH), 0, 1],
                    )
                }.map_err(|signal| format!("close pause failed (signal {signal})"))?;
                // ABI verified 0x14406b0: (flag: u8) -> void, clear before load.
                unsafe { mem.call_win64(base + FN_SAVELOAD_PRE_LOAD_RVA, &[0]) }
                    .map_err(|signal| format!("load preparation failed (signal {signal})"))?;
                // ABI verified 0x28bbf90: (physical_slot: u32) -> void.
                unsafe { mem.call_win64(base + FN_SAVELOAD_EXEC_LOAD_RVA, &[u64::from(slot)]) }
                    .map_err(|signal| format!("load failed (signal {signal})"))?;
                None
            }
        };
        if let Some((is_load, slot)) = refresh {
            let mut state = refresh_stage();
            if !state.is_busy() && self.saveload_current(&snap) {
                state.arm(is_load, slot, monotonic_ms());
            }
        }
        Ok(())
    }

    pub fn is_help_page_active(&self) -> bool {
        HELP_PAGE_ACTIVE.load(Ordering::Acquire)
    }

    pub fn is_help_topmost(&self) -> bool {
        self.is_help_page_active()
            && ATTACHED_PAGES
                .lock()
                .ok()
                .and_then(|pages| pages.last().map(|&(_, id)| id as u32 == HELP_APP_HASH))
                .unwrap_or(false)
    }

    pub fn is_photo_custom(&self) -> bool {
        photo_custom_active()
    }

    pub fn set_photo_custom_mode(&self, custom: bool) {
        update_photo_visibility(custom && self.is_photo_page_active());
    }

    pub fn is_photo_page_active(&self) -> bool {
        PHOTO_PAGE_ACTIVE.load(Ordering::Acquire)
    }

    pub fn photo_controls_blocked(&self) -> bool {
        self.is_alert_active() || photo_exit_handle(GAME_BASE.load(Ordering::Acquire)).is_some()
    }

    pub fn set_help_custom_mode(&self, replace: bool) {
        update_help_visibility(replace && self.is_help_page_active());
    }

    pub fn is_help_custom(&self) -> bool {
        self.is_help_page_active() && HELP_CUSTOM_MODE.load(Ordering::Acquire)
    }

    /// The entry count belongs to the current category. Check a tab change
    /// against the destination's accepted articles before entering the VM.
    pub fn help_select(&self, mem: Memory, cat: u32, ord: u32) -> Result<(), String> {
        let base = GAME_BASE.load(Ordering::Acquire);
        let vm = HELP_VM_PTR.load(Ordering::Acquire);
        if !self.is_help_custom() {
            return Err("help_select: stale or invalid selection".into());
        }
        let Some(snap) = live_help_vm(mem, base, vm, Some(cat)) else {
            return Err("help_select: stale or invalid selection".into());
        };
        if !valid_help_selection(&snap, cat, ord)
            || !self.is_help_custom()
            || HELP_VM_PTR.load(Ordering::Acquire) != vm
            || read_usize(vm) != Some(base + VT_HELP_VM_RVA)
        {
            return Err("help_select: stale or invalid selection".into());
        }
        // ABI verified 0x1423b1010: (vm: usize, category: i32, article_ordinal: i32, propagate: u8) -> void.
        unsafe {
            mem.call_win64(
                base + FN_HELP_SELECT_RVA,
                &[vm as u64, cat as u64, ord as u64, 1],
            )
        }.map(|_| ()).map_err(|signal| format!("help_select failed (signal {signal})"))
    }

    /// Resolve text on the game tick, outside the detours and the cache lock.
    pub fn help_dump_tags(&self, mem: Memory) -> serde_json::Value {
        let base = GAME_BASE.load(Ordering::Acquire);
        let vm = HELP_VM_PTR.load(Ordering::Acquire);
        let Some(snap) = live_help_vm(mem, base, vm, None) else {
            return serde_json::json!({ "vm_attached": false, "unique_tags": [] });
        };
        // Count each localized string once even if the current title is also a list label.
        let mut hashes = std::collections::BTreeSet::from([snap.title_hash, snap.description_hash]);
        hashes.extend(snap.categories.iter().map(|c| c.label_hash));
        for section in snap.sections {
            hashes.insert(section.label_hash);
            hashes.extend(section.articles.iter().map(|a| a.label_hash));
        }
        let texts = hashes.into_iter().filter_map(|hash| resolve_via_ctext_raw(mem, base, hash));
        serde_json::json!({ "vm_attached": true, "unique_tags": help_tags(texts) })
    }

    pub fn refresh_help_snapshot(&self, mem: Memory) {
        if !self.is_help_page_active() {
            return;
        }
        let vm = HELP_VM_PTR.load(Ordering::Acquire);
        let base = GAME_BASE.load(Ordering::Acquire);
        let mut next = live_help_vm(mem, base, vm, None);
        if let Some(snap) = &mut next {
            let text = |hash| {
                if hash == 0 {
                    String::new()
                } else {
                    resolve_localized_text(mem, hash).unwrap_or_default()
                }
            };
            // Avoid re-entering CText every tick for an unchanged article.
            if let Ok(previous) = HELP_VM_SNAPSHOT.lock()
                && let Some(old) = previous.as_ref()
            {
                if old.title_hash == snap.title_hash {
                    snap.title.clone_from(&old.title);
                }
                if old.description_hash == snap.description_hash {
                    snap.description.clone_from(&old.description);
                    snap.raw_resolved = old.raw_resolved;
                    if old.raw_resolved {
                        snap.raw_description.clone_from(&old.raw_description);
                    }
                }
            }
            if snap.title.is_empty() {
                snap.title = resolve_help_text(mem, snap.title_hash);
            }
            let key = snap.description_hash;
            snap.resolve_description(
                || resolve_via_ctext_raw(mem, base, key),
                || resolve_help_text(mem, key),
            );
            for category in &mut snap.categories {
                category.label = text(category.label_hash);
            }
            for section in &mut snap.sections {
                section.label = text(section.label_hash);
                for article in &mut section.articles {
                    article.label = text(article.label_hash);
                }
            }
        }
        if let Ok(mut snapshot) = HELP_VM_SNAPSHOT.lock()
            && self.is_help_page_active()
            && HELP_VM_PTR.load(Ordering::Acquire) == vm
        {
            *snapshot = next;
        }
    }

    pub fn help_snapshot(&self) -> HelpSnapshot {
        if let Ok(snapshot) = HELP_VM_SNAPSHOT.lock()
            && self.is_help_page_active()
            && let Some(snap) = snapshot.as_ref()
        {
            return snap.clone();
        }
        HelpSnapshot {
            active: self.is_help_page_active(),
            app_hash: HELP_APP_HASH,
            page_id: HELP_PAGE_ID,
            ..HelpSnapshot::default()
        }
    }

    pub fn photo_select_tab(&self, mem: Memory, index: u32) -> bool {
        let Some((base, ctrl, cur)) = with_photo_nodes(mem, |base, n| {
            // ABI verified 0x142a2f040: active signed tab index at +33c.
            let cur = (n.ctrl != 0)
                .then(|| unsafe { mem.read_val::<u32>(n.ctrl + 0x33c) })
                .flatten()
                .unwrap_or(0);
            (n.ctrl != 0 && index < n.count && index <= i32::MAX as u32).then_some((base, n.ctrl, cur))
        }) else {
            return false;
        };
        if index == cur {
            return true;
        }
        // ABI verified 0x142a2eb70: (tab_ctrl, target_index: i32, forward: u8) -> void.
        let forward = index > cur;
        let ok = unsafe {
            mem.call_win64(
                base + FN_TAB_CONTROL_SWITCH_TAB_RVA,
                &[ctrl as u64, index as u64, u64::from(forward)],
            )
        }
        .is_ok();
        if ok {
            let steps = index.abs_diff(cur);
            let flag = if forward { 0x10 } else { 0x20 };
            for _ in 0..steps {
                // ABI verified 0x142a2ea00 & 0x142a261a0: (tab_comp, owner_node, flags) -> u32.
                let _ = unsafe {
                    mem.call_win64(
                        base + FN_TAB_CONTROL_DISPATCH_BEHAVIOR_RVA,
                        &[(ctrl + 0x1d8) as u64, ctrl as u64, flag],
                    )
                };
            }
        }
        ok
    }

    pub fn photo_select_row(&self, mem: Memory, row_index: u32) -> bool {
        with_photo_nodes(mem, |base, n| {
            let row = photo_row_node(mem, n.grid, row_index)?;
            focus_chain(mem, base, n.grid, row, true).map(|chain| (base, chain))
        })
        .is_some_and(|(base, chain)| Self::apply_focus_chain(mem, base, chain))
            && with_photo_nodes(mem, |base, n| {
                photo_row_node(mem, n.grid, row_index)?;
                focused_photo_row(mem, base, n.grid)
            }) == Some(row_index)
    }

    fn focused_photo_bindings(&self, mem: Memory, index: u32) -> Option<PhotoBindings> {
        if !self.photo_select_row(mem, index) {
            return None;
        }
        // Focus notifications can rebuild the row. Resolve components again after the call.
        with_photo_nodes(mem, |base, n| {
            if focused_photo_row(mem, base, n.grid) != Some(index) {
                return None;
            }
            Some(photo_bindings(mem, photo_row_node(mem, n.grid, index)?))
        })
    }

    pub fn photo_row_uses_amount_action(&self, mem: Memory, row_index: u32) -> bool {
        with_photo_nodes(mem, |_, n| {
            let b = photo_bindings(mem, photo_row_node(mem, n.grid, row_index)?);
            Some(b.uses_amount_action())
        })
        .unwrap_or(false)
    }

    pub fn photo_drive_amount(&self, mem: Memory, natives: &dyn NativeBackend, dir: i8) -> bool {
        crate::photo_slider::submit_amount(natives, dir, |action| Self::is_action_enabled(mem, action))
    }

    pub fn photo_step_row(&self, mem: Memory, row_index: u32, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let Some(b) = self.focused_photo_bindings(mem, row_index) else {
            return false;
        };
        // Focusing can replace a discrete row with a continuous binding.
        if b.uses_amount_action() {
            return false;
        }
        if let Some(m) = b.mutator {
            return invoke_photo_mutator(mem, m, delta);
        }
        b.meter.is_none() && b.accept.is_some_and(|flow| invoke_photo_flow(mem, flow))
    }

    pub fn photo_set_row_frac(&self, mem: Memory, row_index: u32, frac: f32) -> bool {
        if !frac.is_finite() {
            return false;
        }
        let Some(b) = self.focused_photo_bindings(mem, row_index) else { return false };
        let Some(m) = b.mutator else { return false };
        // Stateless steppers have no verified numeric step. Only typed fields can define a drag.
        if m.2 == MutatorKind::Stateless {
            return false;
        }
        mutator_fields(mem, m.0, m.2)
            .and_then(|fields| compute_mutator_drag_delta(fields, b.meter, frac))
            .is_some_and(|delta| delta == 0 || invoke_photo_mutator(mem, m, delta))
    }

    pub fn photo_activate_row(&self, mem: Memory, index: u32) -> bool {
        let Some(b) = self.focused_photo_bindings(mem, index) else { return false };
        if let Some(flow) = b.accept {
            return invoke_photo_flow(mem, flow);
        }
        if b.uses_amount_action() {
            return false;
        }
        b.mutator.is_some_and(|m| invoke_photo_mutator(mem, m, 1))
    }

    pub fn photo_diag(&self, mem: Memory) -> serde_json::Value {
        fn dump_node_behaviors(mem: Memory, node: usize, filter_interesting: bool) -> Vec<serde_json::Value> {
            let mut out = Vec::new();
            // ABI verified 0x140c80c30: node component bag +78, array and u16 length.
            let Some(bag) = (unsafe { mem.read_val::<usize>(node + 0x78) }).filter(|&p| p >= 0x10000) else {
                return out;
            };
            let Some(arr) = (unsafe { mem.read_val::<usize>(bag) }).filter(|&p| p >= 0x10000) else {
                return out;
            };
            let cnt = unsafe { mem.read_val::<u16>(bag + 8) }.unwrap_or(0).min(32) as usize;
            for i in 0..cnt {
                let Some(comp) = (unsafe { mem.read_val::<usize>(arr + i * 8) }).filter(|&p| p >= 0x10000) else {
                    continue;
                };
                let Some(vt_rva) = (unsafe { mem.read_val::<usize>(comp) }).and_then(rva_if_image) else {
                    continue;
                };
                let is_target = matches!(
                    vt_rva,
                    VT_STEPPER_STATELESS_RVA | VT_COMP_BEHAVIOR_RVA | 0x631_4FE0 | 0x61B_EA00
                );
                // ABI verified 0x142332bb0 / 0x142329e60: behavior fields +38 hash, +40 ctx, +60/+68/+70 callbacks, +78 flow event.
                let (h38, ctx40, cb60, emit68, cb70, ev78) = unsafe {
                    (
                        mem.read_val::<u32>(comp + 0x38).unwrap_or(0),
                        mem.read_val::<usize>(comp + 0x40).unwrap_or(0),
                        mem.read_val::<usize>(comp + 0x60).unwrap_or(0),
                        mem.read_val::<usize>(comp + 0x68).unwrap_or(0),
                        mem.read_val::<usize>(comp + 0x70).unwrap_or(0),
                        mem.read_val::<u32>(comp + 0x78).unwrap_or(0),
                    )
                };
                if filter_interesting && !is_target && emit68 == 0 && ev78 == 0 {
                    continue;
                }
                let mut obj = serde_json::json!({
                    "vt_rva": format!("{vt_rva:#x}"),
                    "comp": format!("{comp:#x}"),
                });
                if is_target || emit68 != 0 || ev78 != 0 {
                    obj["hash_38"] = format!("{h38:#x}").into();
                    obj["flow_ctx_40"] = format!("{ctx40:#x}").into();
                    obj["cb60"] = format!("{cb60:#x}").into();
                    obj["emit68"] = format!("{emit68:#x}").into();
                    if emit68 >= 0x10000 {
                        // ABI verified 0x142329450: emit68+0x08 payload override, +0x10 i32 channel.
                        let payload = unsafe { mem.read_val::<usize>(emit68 + 0x08) }.unwrap_or(0);
                        let chan = unsafe { mem.read_val::<i32>(emit68 + 0x10) }.unwrap_or(-1);
                        obj["emit68_payload"] = format!("{payload:#x}").into();
                        obj["emit68_chan"] = format!("{chan:#x}").into();
                    }
                    obj["cb70"] = format!("{cb70:#x}").into();
                    if is_target && cb70 >= 0x10000 {
                        // ABI verified 0x142332bb0: cb70 is an object pointer whose vtable[+0x48] runs on step.
                        let cb_vt = unsafe { mem.read_val::<usize>(cb70) }.and_then(rva_if_image);
                        obj["cb70_vt_rva"] = cb_vt.map(|v| format!("{v:#x}")).into();
                        // ABI verified 0x141f6b590: this callback allocation ends at +0x18.
                        let words = if cb_vt == Some(0x61B_0AF0) { 3 } else { 6 };
                        let qwords: Vec<String> = (0..words)
                            .map(|qi| {
                                let v = unsafe { mem.read_val::<u64>(cb70 + qi * 8) }.unwrap_or(0);
                                format!("{v:#x}")
                            })
                            .collect();
                        obj["cb70_qwords"] = qwords.into();
                    }
                    obj["flow_ev_78"] = format!("{ev78:#x}").into();
                }
                out.push(obj);
            }
            out
        }

        let snapshot = with_photo_nodes(mem, |base, nodes| {
            let page = PHOTO_PAGE_PTR.load(Ordering::Acquire);
            let mut panel_ptr = 0usize;
            let mut tab_grid_ptr = 0usize;
            let mut tab0_ptr = 0usize;
            if page >= 0x10000 {
                walk_photo_nodes(mem, page, 12, |node, _, _| {
                    match unsafe { mem.read_val::<u64>(node + 0x80) } {
                        Some(PHOTO_PANEL_ID) => panel_ptr = node,
                        Some(PHOTO_TAB_GRID_ID) => {
                            tab_grid_ptr = node;
                            tab0_ptr = photo_children(mem, node, 4).next().map_or(0, |(_, c)| c);
                            return false;
                        }
                        Some(PHOTO_GRID_OVERLAY_ID) => return false,
                        _ => {}
                    }
                    true
                });
            }
            let page_behaviors = if page >= 0x10000 { dump_node_behaviors(mem, page, false) } else { Vec::new() };
            let panel_behaviors = if panel_ptr >= 0x10000 { dump_node_behaviors(mem, panel_ptr, false) } else { Vec::new() };
            let tab_ctrl_behaviors = if nodes.ctrl >= 0x10000 { dump_node_behaviors(mem, nodes.ctrl, false) } else { Vec::new() };
            let tab_grid_behaviors = if tab_grid_ptr >= 0x10000 { dump_node_behaviors(mem, tab_grid_ptr, false) } else { Vec::new() };
            let mut tab0_behaviors = Vec::new();
            if tab0_ptr >= 0x10000 {
                walk_photo_nodes(mem, tab0_ptr, 6, |n, _, _| {
                    tab0_behaviors.extend(dump_node_behaviors(mem, n, true));
                    true
                });
            }

            let mut rows = Vec::new();
            let mut owner = None;
            if nodes.grid != 0 {
                owner = focus_chain(mem, base, nodes.grid, nodes.grid, true).and_then(|chain| {
                    // ABI verified 0x142a294d0: scene node id at +80.
                    unsafe { mem.read_val::<u64>(chain[0].3 + 0x80) }
                });
                for (index, row) in photo_children(mem, nodes.grid, 32) {
                    let bindings = photo_bindings(mem, row);
                    let fields = bindings.mutator
                        .and_then(|(ptr, _, kind)| mutator_fields(mem, ptr, kind))
                        .unwrap_or_default();
                    let mut row_behaviors = Vec::new();
                    if index < 4 {
                        walk_photo_nodes(mem, row, 8, |n, _, _| {
                            row_behaviors.extend(dump_node_behaviors(mem, n, true));
                            true
                        });
                    }
                    rows.push((index, bindings, fields, row_behaviors));
                }
            }
            // ABI verified 0x142a2f040: active signed tab index at +33c, switcher refs at +310/+320/+330, state byte at +34d.
            let ctrl_info = (nodes.ctrl != 0).then(|| unsafe {
                (
                    mem.read_val::<i32>(nodes.ctrl + 0x33c),
                    mem.read_val::<usize>(nodes.ctrl + 0x310),
                    mem.read_val::<usize>(nodes.ctrl + 0x320),
                    mem.read_val::<usize>(nodes.ctrl + 0x330),
                    mem.read_val::<u8>(nodes.ctrl + 0x34d),
                )
            });
            let mut active_scenes = Vec::new();
            // ABI verified 0x14530d5e0: fwuiManager scene count at +0x1C, scene ptr array at +0x20.
            if let Some(mgr) = (unsafe { mem.read_val::<usize>(base + FWUI_MANAGER_RVA) }).filter(|&p| p >= 0x10000) {
                let sc_cnt = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }.unwrap_or(0).min(64) as usize;
                let sc_arr = unsafe { mem.read_val::<usize>(mgr + FWUI_MGR_SCENES_ARR_OFF) }.unwrap_or(0);
                if sc_arr >= 0x10000 {
                    for si in 0..sc_cnt {
                        let Some(scene) = (unsafe { mem.read_val::<usize>(sc_arr + si * 8) }).filter(|&p| p >= 0x10000) else {
                            continue;
                        };
                        let n_cnt = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }.unwrap_or(0).min(4096) as usize;
                        let n_arr = unsafe { mem.read_val::<usize>(scene + FWUI_SCENE_NODES_ARR_OFF) }.unwrap_or(0);
                        if n_arr < 0x10000 {
                            continue;
                        }
                        let mut app_hashes = Vec::new();
                        let mut texts = Vec::new();
                        for ni in 0..n_cnt {
                            let Some(node) = (unsafe { mem.read_val::<usize>(n_arr + ni * 8) }).filter(|&p| p >= 0x10000) else {
                                continue;
                            };
                            let id = unsafe { mem.read_val::<u64>(node + 0x80) }.unwrap_or(0);
                            let app = id as u32;
                            if app != 0 && !app_hashes.contains(&app) && app_hashes.len() < 16 {
                                app_hashes.push(app);
                            }
                            if texts.len() < 8
                                && unsafe { mem.read_val::<u8>(node + 0x155) } == Some(1)
                                && unsafe { mem.read_val::<usize>(node) }.and_then(rva_if_image) == Some(VT_FWUI_TEXT_RVA)
                            {
                                let s = read_photo_node_text(mem, node);
                                let up = s.to_ascii_uppercase();
                                let hit = app != PHOTO_APP_HASH
                                    || up.contains("EXIT")
                                    || up.contains("UNSAVED")
                                    || up.contains("PHOTO")
                                    || up == "YES"
                                    || up == "NO";
                                if !s.is_empty() && hit {
                                    texts.push(serde_json::json!({
                                        "app_hash": format!("{app:#x}"),
                                        "node_id": format!("{id:#x}"),
                                        "text": s,
                                    }));
                                }
                            }
                        }
                        if !texts.is_empty() || app_hashes.iter().any(|&a| a == PHOTO_APP_HASH) {
                            active_scenes.push(serde_json::json!({
                                "scene_idx": si,
                                "app_hashes": app_hashes.iter().map(|a| format!("{a:#x}")).collect::<Vec<_>>(),
                                "texts": texts,
                            }));
                        }
                    }
                }
            }
            Some((nodes, ctrl_info, owner, rows, page_behaviors, panel_behaviors, tab_ctrl_behaviors, tab_grid_behaviors, tab0_behaviors, active_scenes))
        });
        let Some((nodes, ctrl_info, owner, rows, page_behaviors, panel_behaviors, tab_ctrl_behaviors, tab_grid_behaviors, tab0_behaviors, active_scenes)) = snapshot else {
            return serde_json::Value::Null;
        };
        let (idx, c310, c320, c330, c34d) = match ctrl_info {
            Some((i, a, b, c, d)) => (
                i,
                a.map(|v| format!("{v:#x}")),
                b.map(|v| format!("{v:#x}")),
                c.map(|v| format!("{v:#x}")),
                d,
            ),
            None => (None, None, None, None, None),
        };
        let rows = rows.into_iter().map(|(index, bindings, fields, row_behaviors)| {
            let mut data = serde_json::json!(fields);
            data["index"] = index.into();
            data["mutator_vt_rva"] = bindings.mutator.map(|m| format!("{:#x}", m.1)).into();
            data["has_accept"] = bindings.accept.is_some().into();
            data["component_vtable_rvas"] = bindings.components.into_iter().map(|v| format!("{v:#x}")).collect::<Vec<_>>().into();
            if index < 4 {
                data["behaviors"] = row_behaviors.into();
            }
            data
        }).collect::<Vec<_>>();
        serde_json::json!({
            "tab_ctrl_ptr": format!("{:#x}", nodes.ctrl), "tab_ctrl_idx": idx,
            "tab_ctrl_310": c310, "tab_ctrl_320": c320,
            "tab_ctrl_330": c330, "tab_ctrl_34d": c34d,
            "row_grid_ptr": format!("{:#x}", nodes.grid),
            "fc_owner_id": owner.map(|v| format!("{v:#x}")),
            "page_behaviors": page_behaviors,
            "panel_behaviors": panel_behaviors,
            "tab_ctrl_behaviors": tab_ctrl_behaviors,
            "tab_grid_behaviors": tab_grid_behaviors,
            "tab0_behaviors": tab0_behaviors,
            "active_scenes": active_scenes,
            "rows": rows,
        })
    }

    pub fn photo_telemetry(&self, mem: Memory) -> PhotoTelemetrySnapshot {
        let base = GAME_BASE.load(Ordering::Acquire);
        let (clock, stamp, status) = if base != 0 {
            unsafe {
                (
                    mem.read_val::<u32>(base + RVA_ENGINE_CLOCK),
                    mem.read_val::<u32>(base + RVA_PHOTO_MODE_ACTIVE_FRAME),
                    mem.read_val::<i32>(base + RVA_PHOTO_TAKE_STATUS_FALLBACK),
                )
            }
        } else {
            (None, None, None)
        };
        let mut snap = PhotoTelemetrySnapshot {
            active: self.is_photo_page_active(),
            clock: clock.unwrap_or_default(),
            last_active_stamp: stamp.unwrap_or_default(),
            activity_delta: clock
                .zip(stamp)
                .map_or(u32::MAX, |(c, s)| photo_activity_delta(c, s)),
            take_status_fallback: status.unwrap_or_default(),
            filter: read_photo_filter(base, |addr, out| mem.read(addr, out)),
            ..PhotoTelemetrySnapshot::default()
        };
        if snap.active && base != 0
            && let Some(mgr) = (unsafe { mem.read_val::<usize>(base + FWUI_MANAGER_RVA) })
                .filter(|&p| p >= 0x10000)
        {
            let lock = (mgr + FWUI_MGR_LOCK_OFF) as u64;
            // ABI verified 0x140004b40: (lock_ptr) -> void.
            if unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock]) }.is_ok() {
                let page = PHOTO_PAGE_PTR.load(Ordering::Acquire);
                if page >= 0x10000 {
                    read_photo_scene(mem, base, page, &mut snap);
                }
                // ABI verified 0x144d9dab0: (lock_ptr) -> void.
                release_native_lock(mem, base, lock);
            }
            snap.prompts = self.read_prompts_bar(mem).entries.into_iter().map(|prompt| {
                PhotoPromptSnapshot {
                    label: prompt.label, key: prompt.keys.join(" / "),
                    node_id: prompt.node_id, action_hashes: prompt.action_hashes,
                }
            }).collect();
        }
        snap
    }

    // Only owned evidence leaves the manager lock. Never retain a grid or row pointer.
    fn drawer_evidence(&self, mem: Memory, base: usize, page: usize) -> Option<DrawerEvidence> {
        let mut grids = Vec::new();
        let mut visited = 0;
        collect_pause_grids_dfs(mem, base, page, 0, &mut visited, &mut grids);
        if visited > 512 {
            return None;
        }
        let mut evidence = DrawerEvidence::default();
        for (grid, id) in grids {
            let rows = pause_grid_rows(mem, grid)?;
            if !matches!(id, PAUSE_GRID_ID | GAME_GRID_ID)
                && !rows.iter().any(|&(_, row)| matches!(row, GAME_SAVE_ID | GAME_LOAD_ID | GAME_NEW_ID))
            {
                continue;
            }
            // ABI verified 0x142a2b090: effective visibility at +0x155, independent of tint.
            if unsafe { mem.read_val::<u8>(grid + 0x155) }? == 0 {
                continue;
            }
            // Require a complete walk even when visibility alone suggests an owner.
            let chain = focus_chain(mem, base, grid, grid, true)?;
            let &(fc, _, primary, owner, _) = chain.first()?;
            let focused = get_focused_node_for_fc(mem, base, fc, primary);
            if id == GAME_GRID_ID {
                // A parent controller can own the visible grid before a row gains focus.
                let ancestors = &chain[usize::from(owner == grid)..];
                evidence.game_focused |= !ancestors.is_empty()
                    && ancestors.iter().all(|&(fc, _, primary, _, target)| {
                        get_focused_node_for_fc(mem, base, fc, primary) == Some(target)
                    });
            }
            for (row, row_id) in rows {
                // ABI verified 0x142a2b090: effective visibility at +0x155.
                let visible = unsafe { mem.read_val::<u8>(row + 0x155) }? != 0;
                evidence.observe_row(
                    id, row_id, visible,
                    || extract_row_flow_action(mem, row).map(|(event, _)| event),
                    || focused == Some(row) && self.is_pause_node_focused(mem, grid, row),
                )?;
            }
        }
        Some(evidence)
    }

    pub fn observe_pause_drawer(&self) -> PauseDrawerObservation {
        self.pause_drawer_snapshot().0
    }

    fn pause_drawer_snapshot(&self) -> (PauseDrawerObservation, Option<DrawerEvidence>) {
        use PauseDrawerObservation::*;
        let generation = transitions::generation();
        let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
        if page == 0 {
            return (Detached, None);
        }
        let base = GAME_BASE.load(Ordering::Acquire);
        let Some(mem) = self.host.as_ref().map(Host::memory).filter(|_| base != 0 && page >= 0x10000) else {
            return (Unknown, None);
        };
        let current = || generation == transitions::generation()
            && page == PAUSE_PAGE_PTR.load(Ordering::Acquire);
        let observation = with_fwui_manager(mem, base, |_| {
            // ABI verified 0x142a294d0: scene node ID at +0x80.
            if !current() || unsafe { mem.read_val::<u64>(page + 0x80) }? != PAUSE_PAGE_ID {
                return None;
            }
            let uncovered = pause_uncovered();
            let evidence = if uncovered { self.drawer_evidence(mem, base, page) } else { None };
            let stable = current() && uncovered == pause_uncovered();
            stable.then(|| (classify_pause_drawer(true, true, !uncovered, evidence), evidence))
        });
        observation.filter(|_| current()).unwrap_or((Unknown, None))
    }

    pub fn is_game_interactive(&self) -> bool {
        game_interactive()
    }

    pub fn set_pause_yielding(&self, yielding: bool) {
        self.update_pause_yielding(yielding, transitions::handoff);
    }

    fn update_pause_yielding(&self, yielding: bool, handoff: impl FnOnce()) {
        let generation = transitions::generation();
        if PAUSE_YIELDING.swap(yielding, Ordering::AcqRel) != yielding {
            PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
            if !yielding && REPLACE_ESC_MENU.load(Ordering::Acquire) && is_pause_root_active_fast() {
                transitions::first_root(generation);
                handoff();
            }
        }
        if yielding {
            self.set_game_custom_mode(false);
        }
    }

    pub fn is_pause_subdrawer_active(&self) -> bool {
        PAUSE_SUBDRAWER_ACTIVE.load(Ordering::Acquire)
    }

    pub fn set_pack_submenu_hooks(&self, game: bool, help: bool, saveload: bool, photo: bool) {
        PACK_HAS_GAME_HOOK.store(game, Ordering::Release);
        PACK_HAS_HELP_HOOK.store(help, Ordering::Release);
        PACK_HAS_SAVELOAD_HOOK.store(saveload, Ordering::Release);
        PACK_HAS_PHOTO_HOOK.store(photo, Ordering::Release);
    }

    pub fn set_pause_subdrawer_active(active: bool) {
        if active {
            let arm = MOD_ENABLED.load(Ordering::Relaxed)
                && REPLACE_ESC_MENU.load(Ordering::Acquire)
                && !PAUSE_YIELDING.load(Ordering::Acquire)
                && PACK_HAS_GAME_HOOK.load(Ordering::Acquire);
            if GAME_CUSTOM_MODE.swap(arm, Ordering::AcqRel) != arm {
                PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
            }
        } else if GAME_CUSTOM_MODE.swap(false, Ordering::AcqRel) {
            PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
        }
        if PAUSE_SUBDRAWER_ACTIVE.swap(active, Ordering::AcqRel) != active {
            transitions::page_changing();
            if !active && REPLACE_ESC_MENU.load(Ordering::Acquire) && is_pause_root_active_fast() {
                transitions::first_root(transitions::generation());
            }
            transitions::handoff();
        }
    }

    pub fn set_game_custom_mode(&self, custom: bool) {
        if GAME_CUSTOM_MODE.swap(custom, Ordering::AcqRel) != custom {
            PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
        }
    }

    pub fn saveload_debug_info(&self) -> SaveLoadDebugInfo {
        let click = SAVELOAD_T_CLICK_MS.load(Ordering::Acquire);
        let attach = SAVELOAD_T_ATTACH_MS.load(Ordering::Acquire);
        let relative = |t: u64| {
            [click, attach].into_iter()
                .find(|&start| start != 0 && t >= start)
                .map(|start| t - start)
        };
        SaveLoadDebugInfo {
            page_ptr: SAVELOAD_PAGE_PTR.load(Ordering::Acquire),
            vm_ptr: SAVELOAD_VM_PTR.load(Ordering::Acquire),
            active: self.is_saveload_page_active(),
            covered: self.saveload_covered(),
            custom_mode: self.is_saveload_custom(),
            set_mode_hooked: HANDLE_SAVELOAD_SET_MODE.load(Ordering::Acquire) != 0,
            mode_known: SAVELOAD_MODE_KNOWN.load(Ordering::Acquire),
            refresh_stage: refresh_stage().stage_name(),
            visible_flash_frames: SAVELOAD_VISIBLE_FLASH_FRAMES.load(Ordering::Acquire),
            attach_ms: relative(attach),
            vm_reg_ms: relative(SAVELOAD_T_VM_REG_MS.load(Ordering::Acquire)),
            set_mode_ms: relative(SAVELOAD_T_SET_MODE_MS.load(Ordering::Acquire)),
            ready_ms: relative(SAVELOAD_T_READY_MS.load(Ordering::Acquire)),
        }
    }

    pub fn attached_page_ids(&self) -> Vec<String> {
        ATTACHED_PAGES
            .lock()
            .map(|pages| pages.iter().map(|(_, id)| format!("{id:#018x}")).collect())
            .unwrap_or_default()
    }

    pub fn is_settings_open(&self) -> bool {
        SETTINGS_PAGE_PTR.load(Ordering::Acquire) != 0
    }

    pub fn settings_vm_ptr(&self) -> usize {
        SETTINGS_VM_PTR.load(Ordering::Acquire)
    }

    pub fn settings_is_pengvin(&self) -> bool {
        SETTINGS_IS_PENGVIN.load(Ordering::Acquire)
    }

    pub fn set_settings_is_pengvin(&self, is_pengvin: bool) {
        SETTINGS_IS_PENGVIN.store(is_pengvin, Ordering::Release);
    }

    pub fn set_custom_settings_mode(&self, on: bool, _mem: Memory) {
        if SETTINGS_CUSTOM_MODE.swap(on, Ordering::SeqCst) != on {
            transitions::page_changing();
        }
        PENDING_SETTINGS_DIRTY.store(true, Ordering::Release);
        LAST_SETTINGS_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
    }

    pub fn set_pengvin_custom_mode(&self, on: bool, _mem: Memory) {
        if PENGVIN_CUSTOM_MODE.swap(on, Ordering::SeqCst) != on {
            transitions::page_changing();
        }
        PENDING_SETTINGS_DIRTY.store(true, Ordering::Release);
        LAST_SETTINGS_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
    }

    pub fn is_pengvin_custom(&self) -> bool {
        SETTINGS_IS_PENGVIN.load(Ordering::Acquire)
            && SETTINGS_PAGE_PTR.load(Ordering::Acquire) != 0
            && PENGVIN_CUSTOM_MODE.load(Ordering::Acquire)
    }

    /// Requests a UI-thread alpha re-sync of the stock Settings page (no cross-thread SetVisible!).
    pub fn apply_settings_visibility(&self, _mem: Memory) {
        let is_pengvin = SETTINGS_IS_PENGVIN.load(Ordering::Acquire);
        let custom_on = if is_pengvin {
            PENGVIN_CUSTOM_MODE.load(Ordering::Acquire)
        } else {
            SETTINGS_CUSTOM_MODE.load(Ordering::Acquire)
        };
        let hide_stock = u32::from(
            MOD_ENABLED.load(Ordering::Relaxed)
                && custom_on
                && SETTINGS_PAGE_PTR.load(Ordering::Acquire) != 0,
        );
        if LAST_SETTINGS_HIDDEN_STATE.swap(hide_stock, Ordering::AcqRel) != hide_stock {
            PENDING_SETTINGS_DIRTY.store(true, Ordering::Release);
        }
    }

    /// Requests UI-thread alpha re-sync of stock HUD Vitals & Top-Right nodes when Modular HUD
    /// takeover state changes. Never gates state changes on Pause/Settings being closed so
    /// toggling Modular HUD `Off` inside ESC Pause always restores vanilla HUD immediately.
    pub fn sync_modular_hud_visibility(&self, mem: Memory, modular_hud_enabled: bool) {
        MODULAR_HUD_HIDE_VANILLA.store(modular_hud_enabled, Ordering::Release);
        let hide = u32::from(MOD_ENABLED.load(Ordering::Relaxed) && modular_hud_enabled);
        if LAST_HUD_HIDDEN_STATE.swap(hide, Ordering::AcqRel) != hide {
            if MINIMAP_SCENE_PTR.load(Ordering::Acquire) < 0x10000
                || HUD_VITALS_BARS_PTR.load(Ordering::Acquire) < 0x10000
            {
                let _ = self.discover_minimap_node(mem);
            }
            HUD_RESTORE.request();
        }
    }

    /// True if a native modal/subpage opened on top of Settings (e.g. Restore All confirmation or
    /// display calibration) so VIUI can temporarily reveal the stock UI until dismissed.
    pub fn is_settings_modal_open(&self) -> bool {
        SETTINGS_PAGE_PTR.load(Ordering::Acquire) != 0 && SUBPAGE_COUNT.load(Ordering::Acquire) > 1
    }

    /// Suppresses or restores `HUD_QUICK_SELECT`'s native time-dilation/blur channels (`0x0A`/`0x0B`).
    pub fn set_wheel_suppress_native_fx(&self, suppress: bool) {
        WHEEL_SUPPRESS_NATIVE_FX.store(suppress, Ordering::Release);
    }

    /// Suppresses or restores `HUD_QUICK_SELECT`'s radial blur + CA `AnimPostFX` (`0x9BE6_63D3` / `0xE10C_9173`).
    pub fn set_wheel_suppress_blur(&self, suppress: bool) {
        WHEEL_SUPPRESS_BLUR.store(suppress, Ordering::Release);
    }

    /// Locks or unlocks the engine's script time-scale byte (`0x098F_8278`). While `1`,
    /// `MISC::SET_TIME_SCALE` (`0x143e957b9`) ignores writes and per-frame update (`0x142226622`)
    /// snaps Slot 1 back to `1.0f`.
    pub fn set_wheel_script_timescale_lock(&self, mem: Memory, lock: bool) {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return;
        }
        if lock {
            if !WHEEL_SCRIPT_TIMESCALE_LOCKED.load(Ordering::Acquire) {
                let cur =
                    unsafe { mem.read_val::<u8>(base + RVA_TIMESCALE_SCRIPT_LOCK) }.unwrap_or(1);
                if cur == 0 {
                    // ABI verified 0x143e957b9 / 0x142226622: u8 lock byte at base + 0x098F_8278.
                    let _ = unsafe { mem.write(base + RVA_TIMESCALE_SCRIPT_LOCK, &[1u8]) };
                    WHEEL_SCRIPT_TIMESCALE_LOCKED.store(true, Ordering::Release);
                }
            }
        } else if WHEEL_SCRIPT_TIMESCALE_LOCKED.swap(false, Ordering::AcqRel) {
            // ABI verified 0x143e957b9 / 0x142226622: release script time-scale lock.
            let _ = unsafe { mem.write(base + RVA_TIMESCALE_SCRIPT_LOCK, &[0u8]) };
        }
    }

    /// Overrides both Slot 1 (`0x06DD_88F4`, script `SET_TIME_SCALE` used by `HUD_QUICK_SELECT`)
    /// and Slot 2 (`0x06DD_88F8`, UI wheel slot), then recomputes effective time-scale
    /// (`0x06DF_5B80`) across all 7 slots (`0x06DD_88F0..0x06DD_8908`).
    pub fn override_wheel_timescale(&self, mem: Memory, scale: f32) {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 || !scale.is_finite() {
            return;
        }
        let clamped = scale.clamp(0.10, 1.0);
        // ABI verified 0x143e957c2: Slot 1 f32 script time-scale at base + 0x06DD_88F4.
        let _ = unsafe { mem.write(base + RVA_TIMESCALE_SCRIPT_SLOT, &clamped.to_le_bytes()) };
        // ABI verified 0x1422592d5: Slot 2 f32 UI wheel slow-mo slot at base + 0x06DD_88F8.
        let _ = unsafe { mem.write(base + RVA_TIMESCALE_WHEEL_SLOT, &clamped.to_le_bytes()) };
        let max_mode = unsafe { mem.read_val::<u32>(base + RVA_TIMESCALE_MAX_MODE) }.unwrap_or(0) != 0;
        let mut eff = if max_mode { 0.0_f32 } else { f32::INFINITY };
        for i in 0..7usize {
            let slot_val = unsafe { mem.read_val::<f32>(base + RVA_TIMESCALE_SLOTS + i * 4) }
                .filter(|v| v.is_finite())
                .unwrap_or(1.0);
            eff = if max_mode {
                eff.max(slot_val)
            } else {
                eff.min(slot_val)
            };
        }
        if eff.is_finite() {
            // ABI verified 0x1422593e4 / 0x1422594a4: effective f32 time-scale at base + 0x06DF_5B80.
            let _ = unsafe { mem.write(base + RVA_TIMESCALE_EFFECTIVE, &eff.to_le_bytes()) };
        }
    }

    /// Reads `(script_slot1_scale, effective_scale)` for live console diagnostics.
    pub fn read_timescale_debug(&self, mem: Memory) -> (f32, f32) {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return (1.0, 1.0);
        }
        let slot1 = unsafe { mem.read_val::<f32>(base + RVA_TIMESCALE_SCRIPT_SLOT) }
            .filter(|v| v.is_finite())
            .unwrap_or(1.0);
        let eff = unsafe { mem.read_val::<f32>(base + RVA_TIMESCALE_EFFECTIVE) }
            .filter(|v| v.is_finite())
            .unwrap_or(1.0);
        (slot1, eff)
    }

    /// Reads all 7 engine time-scale slots (`0x06DD_88F0..0x06DD_8908`), effective time-scale
    /// (`0x06DF_5B80`), and the script time-scale lock byte (`0x098F_8278`).
    pub fn read_timescale_slots_debug(&self, mem: Memory) -> ([f32; 7], f32, bool) {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return ([1.0; 7], 1.0, false);
        }
        let mut slots = [1.0_f32; 7];
        for (i, slot) in slots.iter_mut().enumerate() {
            *slot = unsafe { mem.read_val::<f32>(base + RVA_TIMESCALE_SLOTS + i * 4) }
                .filter(|v| v.is_finite())
                .unwrap_or(1.0);
        }
        let eff = unsafe { mem.read_val::<f32>(base + RVA_TIMESCALE_EFFECTIVE) }
            .filter(|v| v.is_finite())
            .unwrap_or(1.0);
        let locked =
            unsafe { mem.read_val::<u8>(base + RVA_TIMESCALE_SCRIPT_LOCK) }.unwrap_or(0) != 0;
        (slots, eff, locked)
    }

    /// Reads read-only `CTimeCycle` modifier indices & stack mask (`0x0AB4_BB04`, `0x0AB4_BB0C`, `0x0AB4_BB58`).
    pub fn read_timecycle_debug(&self, mem: Memory) -> (i32, i32, u64) {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return (-1, -1, 0);
        }
        let script_idx =
            unsafe { mem.read_val::<i32>(base + RVA_TIMECYCLE_SCRIPT_IDX) }.unwrap_or(-1);
        let trans_idx =
            unsafe { mem.read_val::<i32>(base + RVA_TIMECYCLE_TRANS_IDX) }.unwrap_or(-1);
        let stack_mask =
            unsafe { mem.read_val::<u64>(base + RVA_TIMECYCLE_STACK_MASK) }.unwrap_or(0);
        (script_idx, trans_idx, stack_mask)
    }

    /// Reads live localized value strings directly from alpha-hidden `SETTINGS_APP_HASH` rows
    /// (`title_text -> value_text`) so `TPL_INT_B` / `TPL_CTRL_SCHEME` / enum settings display
    /// authentic engine strings instead of raw integer indices.
    pub fn read_settings_live_row_values(&self, mem: Memory) -> HashMap<String, String> {
        self.read_settings_live_row_values_with_bounds(mem).0
    }

    /// Reads live localized value strings from visible `SETTINGS_APP_HASH` rows along with the
    /// bottom-most visible row container node (used to gently advance virtualized lists).
    pub fn read_settings_live_row_values_with_bounds(
        &self,
        mem: Memory,
    ) -> (HashMap<String, String>, Option<usize>) {
        let mut out = HashMap::new();
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 || SETTINGS_PAGE_PTR.load(Ordering::Acquire) == 0 {
            return (out, None);
        }
        let Some(mgr) = (unsafe { mem.read_val::<usize>(base + FWUI_MANAGER_RVA) })
            .filter(|&p| p >= 0x10000)
        else {
            return (out, None);
        };
        let lock_addr = (mgr + FWUI_MGR_LOCK_OFF) as u64;
        // ABI verified 0x140004b40: (lock_ptr) -> void.
        if unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock_addr]) }.is_err() {
            return (out, None);
        }

        let scene_count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }
            .unwrap_or(0)
            .min(32) as usize;
        let scenes_arr =
            unsafe { mem.read_val::<usize>(mgr + FWUI_MGR_SCENES_ARR_OFF) }.unwrap_or(0);
        let text_vt = base + RVA_FWUI_TEXT_VT;

        let read_rect = |w: usize| -> [f32; 4] {
            let mut raw = [0u8; 16];
            if mem.read(w + 0x118, &mut raw) {
                let f0 = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                let f1 = f32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
                let f2 = f32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
                let f3 = f32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
                [f2, f3, f0, f1]
            } else {
                [0.0; 4]
            }
        };
        let read_text = |w: usize| -> Result<String, u32> {
            let ptr = unsafe { mem.read_val::<usize>(w + 0x190) }.unwrap_or(0);
            if ptr >= 0x10000 {
                let mut buf = [0u8; 160];
                if mem.read(ptr, &mut buf) {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    let s = strip_markup(&String::from_utf8_lossy(&buf[..end]));
                    if !s.is_empty() {
                        return Ok(s);
                    }
                }
            }
            // ABI verified 0x140b853c0: fwuiText localized GXT2 key hash at +0x198.
            let loc_hash = unsafe { mem.read_val::<u32>(w + 0x198) }.unwrap_or(0);
            Err(loc_hash)
        };

        let mut labels = Vec::new();
        let find_exact_row = |start: usize| -> Option<(usize, f32)> {
            let mut cur = start;
            let mut best: Option<(usize, f32, f32)> = None;
            for _ in 0..12 {
                let p = unsafe { mem.read_val::<usize>(cur + 0x70) }.unwrap_or(0);
                if p < 0x10000 || p == cur {
                    break;
                }
                let r = read_rect(p);
                if r[3] > 260.0 {
                    break;
                }
                if (750.0..=2600.0).contains(&r[2])
                    && (75.0..=230.0).contains(&r[3])
                    && best.is_none_or(|(_, bw, _)| r[2] > bw)
                {
                    best = Some((p, r[2], r[1]));
                }
                cur = p;
            }
            best.map(|(p, _, y)| (p, y))
        };
        if scenes_arr >= 0x10000 {
            for s_idx in 0..scene_count {
                let Some(scene) = (unsafe { mem.read_val::<usize>(scenes_arr + s_idx * 8) })
                    .filter(|&p| p >= 0x10000)
                else {
                    continue;
                };
                let node_count = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }
                    .unwrap_or(0)
                    .min(4096) as usize;
                let nodes_arr =
                    unsafe { mem.read_val::<usize>(scene + FWUI_SCENE_NODES_ARR_OFF) }.unwrap_or(0);
                if node_count == 0 || nodes_arr < 0x10000 {
                    continue;
                }
                let Some(root_node) =
                    (unsafe { mem.read_val::<usize>(nodes_arr) }).filter(|&p| p >= 0x10000)
                else {
                    continue;
                };
                if unsafe { mem.read_val::<u32>(root_node + 0x80) } != Some(SETTINGS_APP_HASH) {
                    continue;
                }
                for idx in 0..node_count {
                    let Some(w) = (unsafe { mem.read_val::<usize>(nodes_arr + idx * 8) })
                        .filter(|&p| p >= 0x10000)
                    else {
                        continue;
                    };
                    if unsafe { mem.read_val::<usize>(w) }.unwrap_or(0) != text_vt {
                        continue;
                    }
                    if unsafe { mem.read_val::<u8>(w + 0x155) } != Some(1) {
                        continue;
                    }
                    let r = read_rect(w);
                    if r[2] <= 0.5 || r[3] <= 0.5 {
                        continue;
                    }
                    if let Some((row_node, row_y)) = find_exact_row(w) {
                        labels.push((row_node, row_y, r[0], read_text(w)));
                    }
                }
                break;
            }
        }
        // ABI verified 0x144d9dab0: (lock_ptr) -> void. Resolve text only after unlock.
        if !release_native_lock(mem, base, lock_addr) {
            return (out, None);
        }
        let mut grouped_rows: HashMap<usize, Vec<(f32, String)>> = HashMap::new();
        let mut max_y_row: Option<(usize, f32)> = None;
        for (row_node, row_y, x, text) in labels {
            let t = text.unwrap_or_else(|key| resolve_localized_text(mem, key).unwrap_or_default());
            if t.is_empty() || t.len() > 80 {
                continue;
            }
            grouped_rows.entry(row_node).or_default().push((x, t));
            if max_y_row.is_none_or(|(_, my)| row_y > my) {
                max_y_row = Some((row_node, row_y));
            }
        }

        // For each outermost row container (`750 <= w <= 2600, 75 <= h <= 230`), pair leftmost
        // title text with the rightmost non-counter, non-punctuation localized value text.
        for (_row, mut texts) in grouped_rows {
            if texts.len() < 2 {
                continue;
            }
            texts.sort_by(|a, b| a.0.total_cmp(&b.0));
            let title = texts[0].1.trim().to_owned();
            let title_x = texts[0].0;
            if title.is_empty() {
                continue;
            }
            for (vx, raw_val) in texts.into_iter().skip(1).rev() {
                let val = raw_val.trim();
                if vx <= title_x + 40.0
                    || val.is_empty()
                    || title.eq_ignore_ascii_case(val)
                    || matches!(val, "/" | "<" | ">" | "-" | "•")
                    || val.chars().all(|c| c.is_ascii_digit())
                {
                    continue;
                }
                out.insert(title, val.to_owned());
                break;
            }
        }
        (out, max_y_row.map(|(n, _)| n))
    }

    /// Focuses a specific `HUD_QUICK_SELECT` slot card node directly via its owning FocusController.
    pub fn focus_quick_select_slot(&self, mem: Memory, slot_node: usize) -> bool {
        if !is_canonical_ptr(slot_node) {
            return false;
        }
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return false;
        }
        let primary_ty = unsafe { mem.read_val::<u32>(base + PRIMARY_FC_TYPE_RVA) }.unwrap_or(0);
        let secondary_ty =
            unsafe { mem.read_val::<u32>(base + SECONDARY_FC_TYPE_RVA) }.unwrap_or(0);
        let mut cur = slot_node;
        for _ in 0..6 {
            let Some(parent) = (unsafe { mem.read_val::<usize>(cur + 0x70) })
                .filter(|&p| is_canonical_ptr(p) && p != cur)
            else {
                break;
            };
            if let Some((fc, set_rva, is_primary)) =
                find_fc_on_node(mem, base, parent, primary_ty, secondary_ty)
            {
                let Some(res) = resolve_quick_select_child(mem, base, parent, cur) else { return false };
                let matches_target = || {
                    get_focused_node_for_fc(mem, base, fc, is_primary) == Some(cur)
                        && diagnostic_ptr(mem, cur + 0x70) == Some(parent)
                        && resolve_quick_select_child(mem, base, parent, cur)
                            .is_some_and(|now| now.child_idx == res.child_idx && now.data_idx == res.data_idx)
                };
                if matches_target() { return true; }
                // ABI verified 0x14232f300 / 0x142a28820: (fc, &res, flags) -> void.
                return unsafe {
                    mem.call_win64(
                        base + set_rva,
                        &[fc as u64, std::ptr::addr_of!(res) as u64, 1],
                    )
                }
                .is_ok() && matches_target();
            }
            cur = parent;
        }
        false
    }

    pub fn native_vitals_recently_visible(&self, max_age_ms: u64) -> bool {
        let seen = LAST_NATIVE_VITALS_SEEN_MS.load(Ordering::Acquire);
        seen > 0 && monotonic_ms().saturating_sub(seen) <= max_age_ms
    }

    pub fn native_top_right_recently_visible(&self, max_age_ms: u64) -> bool {
        let seen = LAST_NATIVE_TOP_RIGHT_SEEN_MS.load(Ordering::Acquire);
        seen > 0 && monotonic_ms().saturating_sub(seen) <= max_age_ms
    }

    pub fn pause_tree_diag(&self, mem: Memory) -> serde_json::Value {
        let base = GAME_BASE.load(Ordering::Acquire);
        let provider = read_pause_provider(mem, base);
        let capture = if base == 0 {
            None
        } else {
            with_fwui_manager(mem, base, |mgr| pause_tree::capture(mem, base, mgr))
        };
        // The text dictionary has its own lock. Never resolve keys or build JSON under fwuiManager.
        let manager_ok = capture.is_some();
        let mut tree = capture.unwrap_or_default();
        for scene in &mut tree.scenes {
            for text in &mut scene.texts {
                if text.label.is_empty() && text.key_198 != 0 {
                    text.label = resolve_localized_text(mem, text.key_198).unwrap_or_default();
                }
            }
        }
        serde_json::json!({
            "provider": provider.map(PauseProviderSnapshot::diagnostic),
            "manager_ok": manager_ok,
            "pause_page_ptr": PAUSE_PAGE_PTR.load(Ordering::Acquire),
            "scenes": tree.scenes,
            "failures": tree.failures + usize::from(!manager_ok),
            "truncated": tree.truncated,
        })
    }

    /// Preserve every grid and its rows, including hidden, Store and unclassified items.
    pub fn pause_diag(&self, mem: Memory) -> serde_json::Value {
        let generation = transitions::generation();
        let (observation, evidence) = self.pause_drawer_snapshot();
        let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
        let provider = read_pause_provider(mem, GAME_BASE.load(Ordering::Acquire));
        let mut grids: Vec<(usize, u64, Vec<serde_json::Value>)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![(page, None::<usize>, 0)];
        while let Some((node, mut owner, depth)) = stack.pop() {
            if seen.len() >= 2048 {
                break;
            }
            if node < 0x10000 || depth > 16 || !seen.insert(node) {
                continue;
            }
            let Some(vt) = (unsafe { mem.read_val::<usize>(node) }).and_then(rva_if_image) else {
                continue;
            };
            if matches!(vt, VT_BG_RECT_RVA | VT_FWUI_IMAGE_RVA | VT_FWUI_TEXT_RVA) {
                continue;
            }
            if vt == VT_FWUI_GRID_RVA {
                if grids.len() >= 64 {
                    continue;
                }
                let id = unsafe { mem.read_val::<u64>(node + 0x80) }.unwrap_or_default();
                owner = Some(grids.len());
                grids.push((node, id, Vec::new()));
            } else if pause_container(vt) && let Some(index) = owner {
                let (grid_ptr, grid_id, items) = &mut grids[index];
                let id = unsafe { mem.read_val::<u64>(node + 0x80) }.unwrap_or_default();
                let row = pause_row_info(mem, provider.as_ref(), *grid_ptr, *grid_id, node, id);
                let vis_154 = unsafe { mem.read_val::<u8>(node + 0x154) };
                let vis_155 = unsafe { mem.read_val::<u8>(node + 0x155) };
                items.push(serde_json::json!({
                    "item_ptr": format!("{node:#x}"), "item_id": format!("{id:#018x}"),
                    "vis_154": vis_154, "vis_155": vis_155, "label": row.label,
                    "event_hash": format!("{:#010x}", row.event_hash),
                    "flow_ctx": format!("{:#x}", row.flow_ctx), "kind": row.kind.as_str(),
                    "game_action": row.game_action, "actionable": row.actionable(),
                    "flags_148": row.flags_148, "enabled_153": row.enabled_153,
                    "provider_available": row.provider_available, "accept_override_50": row.accept_override_50,
                    "accept_stock_gate": row.accept_stock_gate,
                    "accept_script_channel": row.accept_script_channel, "accept_script_msg": row.accept_script_msg,
                    "components": pause_component_rvas(mem, node),
                }));
            }
            for child in pause_children(mem, node).rev() {
                stack.push((child, owner, depth + 1));
            }
        }
        let grids: Vec<_> = grids.into_iter().map(|(ptr, id, items)| serde_json::json!({
            "grid_ptr": format!("{ptr:#x}"), "grid_id": format!("{id:#018x}"), "items": items,
        })).collect();
        let status = transitions::status();
        serde_json::json!({
            "generation": generation,
            "attached_page_ids": self.attached_page_ids(),
            "subpage_count": SUBPAGE_COUNT.load(Ordering::Acquire),
            "saveload_page_ptr": format!("{:#x}", SAVELOAD_PAGE_PTR.load(Ordering::Acquire)),
            "saveload_active": SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire),
            "drawer_observation": format!("{observation:?}"),
            "drawer_evidence": evidence,
            "pause_yielding": PAUSE_YIELDING.load(Ordering::Acquire),
            "game_subdrawer_active": self.is_pause_subdrawer_active(),
            "game_interactive": game_interactive(),
            "pause_app_hidden_now": pause_app_hidden_now(),
            "last_pause_hidden_state": LAST_PAUSE_HIDDEN_STATE.load(Ordering::Acquire),
            "pending_pause_vis_sync": PENDING_PAUSE_VIS_SYNC.load(Ordering::Acquire),
            "curtain_active": status["curtain_active"],
            "closing_active": status["closing_active"],
            "close_handoff_remaining_ms": status["close_handoff_remaining_ms"],
            "handoff_remaining_ms": status["handoff_remaining_ms"],
            "pause_page_ptr": format!("{page:#x}"), "pause_root_active": self.is_pause_root_active(),
            "subdrawer_active": self.is_pause_subdrawer_active(),
            "provider": provider.map(PauseProviderSnapshot::diagnostic),
            "activity": self.pause_rows_with_provider(mem, provider).1,
            "page_components": pause_component_rvas(mem, page), "grids": grids,
        })
    }

    /// Snapshots all visible `fwuiListItem` rows across every `fwuiGrid` under `PAUSE_PAGE_PTR`,
    /// extracting live labels from `fwuiText + 0x190` and classifying contextual mission rows.
    pub fn snapshot_pause_rows(&self, mem: Memory) -> Vec<PauseRowInfo> {
        self.pause_rows_with_provider(mem, self.pause_provider(mem)).0
    }

    pub fn pause_provider(&self, mem: Memory) -> Option<PauseProviderSnapshot> {
        read_pause_provider(mem, GAME_BASE.load(Ordering::Acquire))
    }

    pub fn pause_rows_with_provider(&self, mem: Memory, provider: Option<PauseProviderSnapshot>) -> (Vec<PauseRowInfo>, PauseActivitySnapshot) {
        let base = GAME_BASE.load(Ordering::Acquire);
        let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
        if base == 0 || page < 0x10000 {
            return Default::default();
        }
        with_fwui_manager(mem, base, |_| {
            if PAUSE_PAGE_PTR.load(Ordering::Acquire) != page {
                return None;
            }
            Some(Self::read_pause_rows(mem, base, page, provider))
        }).unwrap_or_default()
    }

    fn read_pause_rows(
        mem: Memory, base: usize, page: usize, provider: Option<PauseProviderSnapshot>,
    ) -> (Vec<PauseRowInfo>, PauseActivitySnapshot) {
        let mut visited = 0usize;
        let mut grids = Vec::new();
        collect_pause_grids_dfs(mem, base, page, 0, &mut visited, &mut grids);
        // Put the primary `PAUSE_GRID_ID` first, then any secondary/mission grids.
        grids.sort_by_key(|&(_, gid)| if gid == PAUSE_GRID_ID { 0u8 } else { 1u8 });

        let mut out = Vec::new();
        let mut activity = PauseActivitySnapshot::default();
        for (grid, grid_id) in grids {
            let mission = grid_id == MISSION_GRID_ID;
            let parent = mission.then(|| mission_parent(mem, grid)).flatten();
            if mission && parent.is_none() {
                continue;
            }
            for (item, id) in pause_grid_rows(mem, grid).unwrap_or_default() {
                if mission {
                    if pause_ptr(mem, item).and_then(rva_if_image) != Some(VT_FWUI_CONTAINER_RVA)
                        || unsafe { mem.read_val::<u8>(item + 0x155) } != Some(1)
                    {
                        continue;
                    }
                } else if !matches!(id, GAME_SAVE_ID | GAME_LOAD_ID | GAME_NEW_ID)
                    && (unsafe { mem.read_val::<u8>(item + 0x154) } != Some(1)
                        || unsafe { mem.read_val::<u8>(item + 0x155) } != Some(1))
                {
                    continue;
                }
                let row = pause_row_info(mem, provider.as_ref(), grid, grid_id, item, id);
                if let Some(parent) = parent {
                    if !row.is_mission || !row.actionable() || !row.vis_155 || row.flags_148 & 0x400 != 0
                        || !(row.enabled_153 || row.accept_override_50) || row.accept_stock_gate != Some(true)
                    {
                        continue;
                    }
                    if !activity.is_active() {
                        (activity.chapter, activity.title) = mission_header(mem, parent);
                    }
                    activity.actions.push(row.clone());
                }
                if row.kind != PauseRowKind::Spacer {
                    out.push(row);
                }
            }
        }
        (out, activity)
    }

    pub fn dispatch_pause_accept(&self, mem: Memory, row: &PauseRowInfo) -> (bool, u32) {
        let base = GAME_BASE.load(Ordering::Acquire);
        let game = row.game_accept();
        if base == 0 || (!game && (row.kind != PauseRowKind::Mission || row.grid_id != MISSION_GRID_ID)) {
            return (false, 0);
        }
        let target = with_fwui_manager(mem, base, |_| {
            let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
            let mut grids = Vec::new();
            collect_pause_grids_dfs(mem, base, page, 0, &mut 0, &mut grids);
            let (grid, _) = grids.into_iter().find(|&(ptr, id)| ptr == row.grid_ptr && id == row.grid_id)?;
            if !game { mission_parent(mem, grid)?; }
            let item = pause_children(mem, grid).find(|&p| p == row.item_ptr
                && unsafe { mem.read_val::<u64>(p + 0x80) } == Some(row.id))?;
            let item_vt = if game { VT_FWUI_LIST_ITEM_RVA } else { VT_FWUI_CONTAINER_RVA };
            if pause_ptr(mem, item)? != base + item_vt
                || unsafe { mem.read_val::<u8>(item + 0x155) }? != 1
                || unsafe { mem.read_val::<u32>(item + 0x148) }? & 0x400 != 0
            {
                return None;
            }
            let comp = find_row_accept(mem, item, 0, &mut 0, &|comp| {
                let gate = accept_gate(mem, comp);
                let script = accept_script(mem, comp);
                (gate.owner_ptr.is_some() && gate.computed_stock_gate
                    && script == (row.accept_script_channel, row.accept_script_msg)
                    && row_component_flow(mem, comp).unwrap_or_default() == (row.event_hash, row.flow_ctx))
                    .then_some(comp)
            })?;
            let nav_key = unsafe { mem.read_val::<u32>(comp + 0xa0) }.unwrap_or(0);
            let ancestor = if nav_key != 0 {
                let owner = pause_ptr(mem, comp + 0x30).and_then(|bag| pause_ptr(mem, bag + 0x10));
                let mut type_id = unsafe { mem.read_val::<u32>(base + RVA_ACCEPT_ANCESTOR_TYPE_ID) }.unwrap_or(0);
                owner.filter(|_| type_id != 0).and_then(|owner_ptr| {
                    // ABI verified 0x142a26980: (node*, &type_id:u32) -> ancestor* walking +0x70 parent chain.
                    let raw = unsafe {
                        mem.call_win64(
                            base + RVA_FIND_ANCESTOR_OF_TYPE,
                            &[owner_ptr as u64, (&raw mut type_id) as u64],
                        )
                    }
                    .ok()? as usize;
                    (raw >= 0x10000).then_some(raw)
                })
            } else {
                None
            };
            Some((comp, nav_key, ancestor))
        });
        let Some((comp, nav_key, ancestor)) = target else { return (false, 0) };
        let mut nav_sent = false;
        if nav_key != 0
            && let Some(ancestor_ptr) = ancestor
        {
            let ev = AcceptNavEvent::new(base, nav_key);
            // ABI verified 0x140591110: (node*, event*) -> void, calls vt[+0x80] then 0x14530e210(node+0x78, event).
            nav_sent = unsafe {
                mem.call_win64(
                    base + RVA_SEND_NODE_EVENT,
                    &[ancestor_ptr as u64, (&raw const ev) as u64],
                )
            }
            .is_ok();
        }
        let (invoked, ret) = Self::invoke_accept(mem, base, comp);
        (invoked || nav_sent, if ret != 0 { ret } else if nav_sent { 1 } else { 0 })
    }

    fn invoke_accept(mem: Memory, base: usize, comp: usize) -> (bool, u32) {
        if base == 0 {
            return (false, 0);
        }
        // The manager lock is released before Accept can re-enter the scene manager.
        // ABI verified 0x14232cc00, 0x14232c791, 0x1458ca660: (comp: *fwuiBehaviorAccept, flags: u32=0x08) -> u32.
        match unsafe { mem.call_win64(base + RVA_ACCEPT_TRY_INVOKE, &[comp as u64, 0x08]) } {
            Ok(ret) => (true, ret as u32),
            Err(_) => (false, 0),
        }
    }

    /// Dispatches a live `PauseRowInfo` directly through `TriggerFlowAction` (`0x230BB90`).
    pub fn activate_pause_row_diag(&self, mem: Memory, row: &PauseRowInfo) -> (bool, u32, u32) {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 || row.kind == PauseRowKind::Mission || !row.actionable() || row.event_hash == 0 || row.flow_ctx < 0x10000 {
            return (false, 0, 0);
        }
        if row.kind == PauseRowKind::GameSubdrawer
            && (game_row_action(row.id, row.event_hash).is_none()
                || !self.is_pause_subdrawer_active())
        {
            return (false, 0, 0);
        }
        // Confirm live membership and the complete action identity under the scene lock.
        // Release before dispatch: the flow may synchronously detach this page.
        if with_fwui_manager(mem, base, |_| {
            let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
            if !is_canonical_ptr(page) { return None; }
            let mut grids = Vec::new();
            collect_pause_grids_dfs(mem, base, page, 0, &mut 0, &mut grids);
            if !grids.contains(&(row.grid_ptr, row.grid_id))
                || !pause_grid_rows(mem, row.grid_ptr)?.contains(&(row.item_ptr, row.id))
            {
                return None;
            }
            (extract_row_flow_action(mem, row.item_ptr) == Some((row.event_hash, row.flow_ctx)))
                .then_some(())
        }).is_none() {
            return (false, 0, 0);
        }
        if !transitions::flow_ready(mem, row.flow_ctx, row.event_hash) {
            return (false, 0, 0);
        }
        transitions::navigate(core_pause_target(row.id), row.game_action);
        let ev = row.event_hash;
        // ABI verified 0x14230bb90: event pointer, flow context, flags in R8B.
        let rc = unsafe {
            mem.call_win64(
                base + FN_TRIGGER_FLOW_ACTION_RVA,
                &[
                    std::ptr::addr_of!(ev) as u64,
                    row.flow_ctx as u64,
                    u64::from(TRIGGER_FLOW_FLAGS),
                ],
            )
        };
        match rc {
            Ok(v) => {
                let code = v as u32;
                if code == 1 && matches!(row.id, GAME_SAVE_ID | GAME_LOAD_ID) {
                    reset_saveload_timings(monotonic_ms().max(1));
                }
                (code == 1, code, ev)
            }
            Err(_) => (false, u32::MAX, ev),
        }
    }

    /// Requests focus for a core row's verified Enter handoff.
    pub fn focus_pause_node(&self, mem: Memory, grid: usize, node: usize) -> bool {
        let base = GAME_BASE.load(Ordering::Acquire);
        with_fwui_manager(mem, base, |_| {
            if !pause_children(mem, grid).any(|p| p == node) { return None; }
            focus_chain(mem, base, grid, node, false)
        }).is_some_and(|chain| Self::apply_focus_chain(mem, base, chain))
    }

    fn apply_focus_chain(mem: Memory, base: usize, chain: FocusChain) -> bool {
        if base == 0 {
            return false;
        }
        let mut ok = true;
        for (fc, set_rva, is_primary, container, target_child) in chain.into_iter().rev() {
            if get_focused_node_for_fc(mem, base, fc, is_primary) == Some(target_child) {
                continue;
            }
            let mut child_idx = -1i32;
            let mut data_idx = -1i32;
            let mut col = -1i32;
            let mut row = -1i32;
            // ABI verified 0x142a294d0: container, target, four output i32 indices.
            if unsafe {
                mem.call_win64(
                    base + FN_RESOLVE_NODE_INDICES_RVA,
                    &[
                        container as u64,
                        target_child as u64,
                        std::ptr::addr_of_mut!(child_idx) as u64,
                        std::ptr::addr_of_mut!(data_idx) as u64,
                        std::ptr::addr_of_mut!(col) as u64,
                        std::ptr::addr_of_mut!(row) as u64,
                    ],
                )
            }.is_err() {
                return false;
            }
            let res = FocusResult {
                node: target_child,
                child_idx,
                data_idx,
                col,
                row,
            };
            // ABI verified 0x14232f300: primary or secondary (0x142a28820) FC, FocusResult*, notify.
            ok &= unsafe {
                mem.call_win64(
                    base + set_rva,
                    &[fc as u64, std::ptr::addr_of!(res) as u64, 1],
                )
            }
            .is_ok();
        }
        ok
    }

    /// Verifies that `node` is currently focused inside `grid` and along any ancestor
    /// `FocusController` chain before forwarding one Enter to the title.
    pub fn is_pause_node_focused(&self, mem: Memory, grid: usize, node: usize) -> bool {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 || grid < 0x10000 || node < 0x10000 {
            return false;
        }
        with_fwui_manager(mem, base, |_| {
            if !pause_children(mem, grid).any(|p| p == node) { return None; }
            let chain = focus_chain(mem, base, grid, node, false)?;
            Some(chain.into_iter().all(|(fc, _, primary, _, target)| {
                get_focused_node_for_fc(mem, base, fc, primary) == Some(target)
            }))
        }).unwrap_or(false)
    }

    /// Diagnostic summary of `FocusController` state for logging when `subdrawer_focus` fails.
    pub fn diagnose_pause_focus(&self, mem: Memory, grid: usize, node: usize) -> String {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 || grid < 0x10000 || node < 0x10000 {
            return "invalid args hops=0 reached_root=false".to_owned();
        }
        with_fwui_manager(mem, base, |_| {
            pause_children(mem, grid).find(|&child| child == node)?;
            Some(Self::pause_focus_details(mem, base, grid, node))
        }).unwrap_or_else(|| "pause focus unavailable".to_owned())
    }

    fn pause_focus_details(mem: Memory, base: usize, grid: usize, node: usize) -> String {
        if base == 0 {
            return String::new();
        }
        let grid_id = unsafe { mem.read_val::<u64>(grid + 0x80) }.unwrap_or(0);
        let node_id = unsafe { mem.read_val::<u64>(node + 0x80) }.unwrap_or(0);
        let primary_ty = unsafe { mem.read_val::<u32>(base + PRIMARY_FC_TYPE_RVA) }.unwrap_or(0);
        let secondary_ty =
            unsafe { mem.read_val::<u32>(base + SECONDARY_FC_TYPE_RVA) }.unwrap_or(0);
        let mut walk = FocusWalk::default();
        let mut detail = format!("grid_id={grid_id:#018x} node_id={node_id:#018x}");
        let mut found = false;
        pause_focus_chain_valid_with(
            grid, node, false, &mut walk,
            // ABI verified 0x142a294d0: enclosing scene node at +0x70.
            |owner| unsafe { mem.read_val::<usize>(owner + 0x70) },
            |owner| find_fc_on_node(mem, base, owner, primary_ty, secondary_ty),
            |fc, _, primary, owner, target| {
                let focused = get_focused_node_for_fc(mem, base, fc, primary).unwrap_or(0);
                if owner == grid {
                    found = true;
                    detail.push_str(&format!(" grid_fc_found=true focused_in_grid={focused:#x} want={node:#x}"));
                } else {
                    detail.push_str(&format!(" pfc_match={}({focused:#x} want={target:#x})", focused == target));
                }
                focused == target
            },
        );
        if !found {
            detail.push_str(" grid_fc_found=false");
        }
        format!("{detail} hops={} reached_root={}", walk.hops, walk.reached_root)
    }

    /// Resolves `(grid_ptr, item_ptr)` for a static `PauseNavTarget` fallback entry.
    pub fn resolve_pause_target_node(
        &self,
        mem: Memory,
        target: PauseNavTarget,
    ) -> Option<(usize, usize)> {
        let base = GAME_BASE.load(Ordering::Acquire);
        let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
        if base == 0 || page < 0x10000 {
            return None;
        }
        let mut visited = 0usize;
        let grid = find_pause_grid_dfs(mem, base, page, 0, &mut visited)?;
        // A secondary action can occupy a former core position during transitions.
        let (item, _) = pause_grid_rows(mem, grid)?
            .into_iter()
            .find(|&(_, id)| core_pause_target(id) == Some(target))?;
        Some((grid, item))
    }

    /// Dumps all live Pause grid rows as compact JSON for debugging (`viui pause_rows`).
    pub fn dump_pause_rows(&self, mem: Memory) -> String {
        let base = GAME_BASE.load(Ordering::Acquire);
        let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
        if base == 0 || page < 0x10000 {
            return r#"{"error":"pause page not attached"}"#.to_owned();
        }
        let provider = self.pause_provider(mem);
        let rows = with_fwui_manager(mem, base, |_| {
            if PAUSE_PAGE_PTR.load(Ordering::Acquire) != page {
                return None;
            }
            let rows = Self::read_pause_rows(mem, base, page, provider).0;
            Some(rows.into_iter().map(|r| {
                let vt = diagnostic_ptr(mem, r.item_ptr).and_then(rva_if_image).unwrap_or(0);
                let children = unsafe { mem.read_val::<u32>(r.item_ptr + 0x16c) }.unwrap_or(0);
                let visible = unsafe { mem.read_val::<u8>(r.item_ptr + 0x154) }.unwrap_or(0);
                (r, vt, children, visible)
            }).collect::<Vec<_>>())
        });
        let Some(rows) = rows else { return r#"{"error":"pause snapshot unavailable"}"#.to_owned() };
        let mut out = Vec::with_capacity(rows.len());
        for (idx, (r, vt_rva, nch, self_vis)) in rows.into_iter().enumerate() {
            let vis = u8::from(r.vis_155);
            out.push(serde_json::json!({
                "idx": idx,
                "label": r.label,
                "grid_id": format!("{:#018x}", r.grid_id),
                "kind": r.kind.as_str(),
                "game_action": r.game_action,
                "is_mission": r.is_mission,
                "is_danger": r.is_danger,
                "self_vis": self_vis,
                "vis": vis,
                "grid_ptr": format!("{:#x}", r.grid_ptr),
                "ptr": format!("{:#x}", r.item_ptr),
                "id": format!("{:#018x}", r.id),
                "vt": format!("{vt_rva:#x}"),
                "children": nch,
                "event": format!("{:#010x}", r.event_hash),
                "flow_ctx": format!("{:#x}", r.flow_ctx),
            }));
        }
        serde_json::json!({
            "pause_page": format!("{page:#x}"),
            "subdrawer_active": PAUSE_SUBDRAWER_ACTIVE.load(Ordering::Acquire),
            "row_count": out.len(),
            "rows": out,
        })
        .to_string()
    }

    /// Inspects both `PROMPT_TABLE` (`0x7BC_5DD8`) and `PROMPT_MANAGER` (`0x9E2_5800`) to detect
    /// real visible + enabled `Tab` / vehicle trunk loadout prompts while ignoring passive ambient
    /// slots during normal gameplay.
    pub fn inspect_prompts(&self, mem: Memory) -> PromptDiagnostics {
        let mut diag = PromptDiagnostics::default();
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return diag;
        }

        let mut saw_tab_cap = false;
        let mut saw_wheel_prompt = false;
        // Check 1: Instructional button table drawn on screen (`PROMPT_TABLE`).
        if let Some(header) = (unsafe { mem.read_val::<usize>(base + PROMPT_TABLE_RVA) })
            .filter(|&p| p >= 0x10000)
        {
            let entries = unsafe { mem.read_val::<usize>(header) }.unwrap_or(0);
            let stride = unsafe { mem.read_val::<u32>(header + 0x8) }.unwrap_or(0) as usize;
            let cap = unsafe { mem.read_val::<u32>(header + 0xC) }.unwrap_or(0) as usize;
            if entries >= 0x10000 && stride == PROMPT_TABLE_ENTRY_SIZE && (1..=64).contains(&cap) {
                for i in 0..cap {
                    let e = entries + i * stride;
                    let drawn = unsafe { mem.read_val::<u32>(e + 0x4C) } == Some(1);
                    let live = unsafe { mem.read_val::<u32>(e + 0x10) }
                        .is_some_and(|v| v != u32::MAX);
                    if !(drawn && live) {
                        continue;
                    }
                    let picture = unsafe { mem.read_val::<u32>(e) }.unwrap_or(0);
                    let action = unsafe { mem.read_val::<u32>(e + 0x8) }.unwrap_or(0);
                    let usable = unsafe { mem.read_val::<u32>(e + 0x38) }
                        .is_some_and(|flags| (flags & 0x2) != 0);
                    diag.drawn_count += 1;
                    if diag.drawn_entries.len() < 8 {
                        diag.drawn_entries.push((picture, action, usable));
                    }
                    if usable && picture == TAB_KEY_CAP {
                        saw_tab_cap = true;
                    }
                }
            }
        }

        // Check 2: Active `CPrompt` objects in `PROMPT_MANAGER`.
        if let Some(mgr) = (unsafe { mem.read_val::<usize>(base + PROMPT_MANAGER_RVA) })
            .filter(|&p| p >= 0x10000)
            && let Some(arr) = (unsafe { mem.read_val::<usize>(mgr + PROMPT_ACTIVE_ARRAY_OFF) })
                .filter(|&p| p >= 0x10000)
            && let Some(cnt) = unsafe { mem.read_val::<u16>(mgr + PROMPT_ACTIVE_COUNT_OFF) }
        {
            let wheel_ids = cached_wheel_input_ids(mem, base);
            let limit = (cnt as usize).min(64);
            for i in 0..limit {
                let Some(p) = (unsafe { mem.read_val::<usize>(arr + i * 8) })
                    .filter(|&addr| addr >= 0x10000)
                else {
                    continue;
                };
                let enabled = unsafe { mem.read_val::<u64>(p + CPROMPT_ATTRS_OFF) }
                    .is_some_and(|a| (a & 1) != 0);
                let visible = unsafe { mem.read_val::<u32>(p + CPROMPT_VISIBLE_OFF) }
                    .is_some_and(|v| (v & 1) != 0);
                let deactivating = unsafe { mem.read_val::<u32>(p + CPROMPT_STATE_FLAGS_OFF) }
                    .is_some_and(|s| (s & 0x08) != 0);
                let label_hash =
                    unsafe { mem.read_val::<u32>(p + CPROMPT_LABEL_HASH_OFF) }.unwrap_or(0);
                if !(enabled && visible && !deactivating && label_hash != 0) {
                    continue;
                }
                diag.active_cprompt_count += 1;
                let label = resolve_localized_text(mem, label_hash);
                if diag.active_cprompt_labels.len() < 8 {
                    diag.active_cprompt_labels.push(
                        label
                            .clone()
                            .unwrap_or_else(|| format!("{label_hash:#010x}")),
                    );
                }
                let acnt = unsafe { mem.read_val::<u32>(p + CPROMPT_ACTION_COUNT_OFF) }
                    .unwrap_or(0)
                    .min(4) as usize;
                for k in 0..acnt {
                    let slot = unsafe { mem.read_val::<u32>(p + CPROMPT_ACTIONS_OFF + k * 4) }
                        .unwrap_or(0);
                    let input_id = (slot & 0xFFFF) as u16;
                    let group = ((slot >> 16) & 0xFF) as u8;
                    if wheel_ids.contains(&(input_id, group)) {
                        saw_wheel_prompt = true;
                    }
                }
                if let Some(ref text) = label {
                    let low = text.to_ascii_lowercase();
                    let is_trunk_kw = low.contains("trunk")
                        || low.contains("loadout")
                        || low.contains("stash")
                        || low.contains("boot")
                        || low.contains("cargo");
                    if is_trunk_kw {
                        diag.trunk_prompt_active = true;
                    }
                }
            }
        }

        // Only pass `Tab` through for non-trunk, non-wheel world prompts; vehicle trunk & wheel
        // prompts open VIUI's custom wheel instead of bouncing into the vanilla wheel!
        diag.wheel_prompt_active = saw_wheel_prompt;
        diag.tab_prompt_active =
            !diag.trunk_prompt_active && !saw_wheel_prompt && saw_tab_cap;
        diag
    }

    /// Detects whether any native radial wheel action (`WHEEL_ACTIONS`) is currently active in
    /// the title's control action array (`0xAB7_7BD4` / `0xAB7_7BD8`).
    pub fn is_native_wheel_active(&self, mem: Memory) -> bool {
        Self::any_action_active(mem, &WHEEL_ACTIONS)
    }

    // ABI verified 0x1441cb983: count, array, stride 0x160. 0x1416f6b36 tests
    // +0x158 bit 1 and 0x141a17438 reads the u32 action hash at +0x128.
    fn active_actions(mem: Memory) -> Option<impl Iterator<Item = u32>> {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return None;
        }
        let count = unsafe { mem.read_val::<u32>(base + ACTION_COUNT_RVA) }? as usize;
        if count == 0 || count > ACTION_MAX {
            return None;
        }
        let arr = unsafe { mem.read_val::<usize>(base + ACTION_ARRAY_RVA) }
            .filter(|&p| p >= 0x10000)?;
        arr.checked_add(count * ACTION_STRIDE)?;
        Some((0..count).filter_map(move |i| {
            let entry = arr + i * ACTION_STRIDE;
            let flags = unsafe { mem.read_val::<u32>(entry + 0x158) }?;
            if (flags & 2) == 0 {
                return None;
            }
            unsafe { mem.read_val::<u32>(entry + 0x128) }
        }))
    }

    // ABI verified 0x1441cb983: same read-only ActionTable walk as active_activity_reason.
    pub fn dump_active_actions(&self, mem: Memory) -> Vec<String> {
        Self::active_actions(mem)
            .into_iter()
            .flatten()
            .map(|hash| format!("{hash:#010x}"))
            .collect()
    }

    // ABI verified 0x1416f6b36: active_actions filters on the +0x158 enable bit.
    fn any_action_active(mem: Memory, actions: &[u32]) -> bool {
        Self::active_actions(mem).is_some_and(|mut hashes| hashes.any(|h| actions.contains(&h)))
    }

    /// Returns the active workout/gym, minigame, hotwire, or cellphone reason in the title's
    /// `ActionTable` (`0xAB7_7BD4` / `0xAB7_7BD8`) so Modular HUD temporarily yields to vanilla.
    ///
    /// Matches `crates/rico/src/keyboard_events/screen.rs:109-120`
    /// and `keyboard_events.rs:1438,1457-1522,4096`: gym and trigger minigames are gated with
    /// `!walking` (`!on(PLAY_ACTION)`).
    // ABI verified 0x141a17438: active_actions yields the u32 hash at +0x128.
    pub fn active_activity_reason(&self, mem: Memory) -> Option<&'static str> {
        // ABI verified rico/keyboard_events/screen.rs:109: INPUT_MOVE_UP_ONLY (`walking` guard).
        const PLAY_ACTION: u32 = 0x8FD0_15D8;
        // ABI verified rico/keyboard_events/screen.rs:111: INPUT_VEH_ACCELERATE.
        const VEH_ACCEL_ACTION: u32 = 0x5B9F_D4E2;
        // ABI verified rico/keyboard_events.rs:1522: on only while phone is up.
        const CELLPHONE_ZOOM: u32 = joaat_lower("INPUT_CELLPHONE_ZOOM");
        // ABI verified rico/keyboard_events.rs:1519: gym & minigame quit action.
        const SCRIPT_LT: u32 = joaat_lower("INPUT_SCRIPT_LT");
        const SCRIPT_RT: u32 = joaat_lower("INPUT_SCRIPT_RT");
        const MINIGAME_QUIT: u32 = joaat_lower("INPUT_MINIGAME_QUIT");
        const MINIGAME_LEFT: u32 = joaat_lower("INPUT_MINIGAME_LEFT_ACTION");
        const MINIGAME_RIGHT: u32 = joaat_lower("INPUT_MINIGAME_RIGHT_ACTION");

        let mut walking = false;
        let mut veh_accel = false;
        let mut phone = false;
        let mut hotwire = false;
        let mut script_lt = false;
        let mut script_rt = false;
        let mut mg_quit = false;
        let mut mg_left = false;
        let mut mg_right = false;

        for hash in Self::active_actions(mem)? {
            match hash {
                PLAY_ACTION => walking = true,
                VEH_ACCEL_ACTION => veh_accel = true,
                CELLPHONE_ZOOM => phone = true,
                HOTWIRE_ACTION => hotwire = true,
                SCRIPT_LT => script_lt = true,
                SCRIPT_RT => script_rt = true,
                MINIGAME_QUIT => mg_quit = true,
                MINIGAME_LEFT => mg_left = true,
                MINIGAME_RIGHT => mg_right = true,
                _ => {}
            }
        }

        if phone {
            Some("cellphone")
        } else if hotwire {
            Some("hotwire")
        } else if !walking && script_lt && script_rt && mg_quit {
            Some("gym_workout")
        } else if !walking && !veh_accel && (mg_left || mg_right) {
            Some("minigame")
        } else {
            None
        }
    }

    /// Detects active workout/gym, minigame, hotwire, or cellphone actions in the title's
    /// `ActionTable` so Modular HUD temporarily yields to vanilla.
    #[allow(dead_code)]
    pub fn is_minigame_or_activity_active(&self, mem: Memory) -> bool {
        self.active_activity_reason(mem).is_some()
    }

    /// Reads the wheel's authoritative FocusController selection outside the fwuiManager lock.
    fn quick_select_focused_slot(&self, mem: Memory, base: usize, slots: &[QuickSelectSlot; 8]) -> Option<usize> {
        if base == 0 || !vehicle_menu::is_weapon_page(self.read_quick_select_header(mem)) {
            return None;
        }
        let seed = slots.iter().find(|s| is_canonical_ptr(s.node_ptr))?.node_ptr;
        let primary_ty = unsafe { mem.read_val::<u32>(base + PRIMARY_FC_TYPE_RVA) }.unwrap_or(0);
        let secondary_ty = unsafe { mem.read_val::<u32>(base + SECONDARY_FC_TYPE_RVA) }.unwrap_or(0);
        let mut fc_info = None;
        let mut cur = seed;
        for _ in 0..6 {
            let Some(parent) = diagnostic_ptr(mem, cur + 0x70).filter(|&p| p != cur) else {
                break;
            };
            if let Some(found) = find_fc_on_node(mem, base, parent, primary_ty, secondary_ty) {
                fc_info = Some((parent, found));
                break;
            }
            cur = parent;
        }
        let (fc_owner, (fc, _set_rva, is_primary)) = fc_info?;
        let focused = get_focused_node_for_fc(mem, base, fc, is_primary)?;
        // Match the focused node directly or as an ancestor strictly below `fc_owner`.
        for (i, slot) in slots.iter().enumerate() {
            if !is_canonical_ptr(slot.node_ptr) {
                continue;
            }
            let mut n = slot.node_ptr;
            for _ in 0..6 {
                if n == focused {
                    return Some(i);
                }
                if n == fc_owner {
                    break;
                }
                let Some(p) = diagnostic_ptr(mem, n + 0x70).filter(|&p| p != n && p != fc_owner) else {
                    break;
                };
                n = p;
            }
        }
        None
    }

    // ABI verified 0x14501bdd0 / 0x1441cc45f: 0x160 stride, hash +0x128, enabled bit 1 at +0x158.
    fn is_action_enabled(mem: Memory, action_hash: u32) -> bool {
        Self::any_action_active(mem, &[action_hash])
    }

    // ABI verified 0x141b96760: queue, QUICK_SELECT_CHANNEL, 24-byte event for the focused card.
    pub fn activate_or_focus_wheel_item(&self, mem: Memory, target: QuickSelectTarget) -> WheelActivateResult {
        use WheelActivateResult::*;
        if !vehicle_menu::is_weapon_page(self.read_quick_select_header(mem)) {
            return Rejected;
        }
        let wheel = self.read_quick_select(mem);
        if !wheel.open || wheel.target(target.index) != Some(target) {
            return Rejected;
        }
        if wheel.selected_slot != Some(target.index) {
            return if self.focus_quick_select_slot(mem, target.node) { FocusPending } else { Rejected };
        }
        let ok = if Self::is_action_enabled(mem, ACTION_WHEEL_USE) {
            enqueue_ui_event(mem, QUICK_SELECT_CHANNEL, ScriptUiEvent::USE_ITEM)
        } else {
            self.activate_quick_select_slot(mem, target.node)
        };
        if ok { Dispatched } else { Rejected }
    }

    pub fn wheel_event(&self, mem: Memory, action: crate::weapon_panel::QuickSelectAction) -> bool {
        use crate::weapon_panel::QuickSelectAction::*;
        let event = match action {
            ToggleTab => ScriptUiEvent::TOGGLE,
            UseHealth => ScriptUiEvent::HEALTH,
            ActivateItem(target) => {
                return self.activate_or_focus_wheel_item(mem, target) == WheelActivateResult::Dispatched;
            }
        };
        vehicle_menu::is_weapon_page(self.read_quick_select_header(mem))
            && enqueue_ui_event(mem, QUICK_SELECT_CHANNEL, event)
    }

    pub fn activate_quick_select_slot(&self, mem: Memory, node: usize) -> bool {
        if !vehicle_menu::is_weapon_page(self.read_quick_select_header(mem))
            || !self.focus_quick_select_slot(mem, node) { return false; }
        let base = GAME_BASE.load(Ordering::Acquire);
        let component = with_fwui_manager(mem, base, |_| {
            find_row_accept(mem, node, 0, &mut 0, &|comp| {
                accept_gate(mem, comp).computed_stock_gate.then_some(comp)
            })
        });
        component.is_some_and(|comp| {
            // ABI verified 0x232cc00: (RCX=comp, EDX=flags=8) -> EAX (nonzero=accepted)
            let (called, ret) = Self::invoke_accept(mem, base, comp);
            quick_select_accepted(called, ret)
        })
    }

    pub(super) fn carousel_click_delta(
        cells: &[vehicle_menu::CarouselCell],
        target_id: usize,
        center_id: Option<usize>,
    ) -> Option<i32> {
        let center_id = center_id?;
        let mut visible: Vec<(usize, f32)> = cells
            .iter()
            .filter(|c| c.intersects_viewport)
            .map(|c| (c.id, c.effective_rect.x + c.effective_rect.w * 0.5))
            .collect();
        visible.sort_by(|a, b| a.1.total_cmp(&b.1));
        let center_pos = visible.iter().position(|&(id, _)| id == center_id)?;
        let target_pos = visible.iter().position(|&(id, _)| id == target_id)?;
        Some(target_pos as i32 - center_pos as i32)
    }

    fn find_quick_select_tab_node(mem: Memory, base: usize, tab_hash: u32) -> Option<usize> {
        Self::quick_select_nodes(mem, base, [tab_hash])[0]
    }

    // Collect diagnostic roots together under one manager lock. Controller reads and
    // mutations happen only after the lock is released.
    fn quick_select_nodes<const N: usize>(mem: Memory, base: usize, hashes: [u32; N]) -> [Option<usize>; N] {
        with_fwui_manager(mem, base, |mgr| {
            let count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }?.min(32) as usize;
            let scenes = diagnostic_ptr(mem, mgr + FWUI_MGR_SCENES_ARR_OFF)?;
            let mut found = [None; N];
            for i in 0..count {
                let Some(scene) = diagnostic_ptr(mem, scenes + i * 8) else { continue };
                let Some(nodes) = diagnostic_ptr(mem, scene + FWUI_SCENE_NODES_ARR_OFF) else { continue };
                let Some(root) = diagnostic_ptr(mem, nodes) else { continue };
                if unsafe { mem.read_val::<u32>(root + 0x80) } != Some(HUD_QUICK_SELECT_HASH) {
                    continue;
                }
                let len = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }? as usize;
                if !(1..=4096).contains(&len) {
                    return None;
                }
                for idx in 0..len {
                    let Some(node) = diagnostic_ptr(mem, nodes + idx * 8) else { continue };
                    if unsafe { mem.read_val::<u32>(node + 0x80) } == Some(HUD_QUICK_SELECT_HASH)
                        && let Some(hash) = unsafe { mem.read_val::<u32>(node + 0x134) }
                        && let Some(slot) = hashes.iter().position(|&id| id == hash)
                        && found[slot].is_none() && visible_in_scene(mem, node, scene, root)
                    {
                        found[slot] = Some(node);
                        if found.iter().all(Option::is_some) { return Some(found); }
                    }
                }
                if found.iter().any(Option::is_some) { break; }
            }
            Some(found)
        }).unwrap_or([None; N])
    }

    pub(super) fn vehicle_event(
        &self, mem: Memory, menu: &VehicleMenuSnapshot, click: &crate::PendingVehicle, trace: &mut VehicleTrace,
    ) -> VehicleDispatch {
        use vehicle_menu::{MenuAction::*, VehicleMenuTab::*};
        use VehicleDispatch::*;
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 || self.quick_select_owner() != QuickSelectOwner::Vehicle
            || self.read_quick_select_header(mem) != Some(vehicle_menu::MAIN_PAGE)
        {
            return trace.outcome(Rejected, "inactive_page");
        }
        let enqueue = |event| enqueue_ui_event(mem, QUICK_SELECT_CHANNEL, event);
        match click.action {
            Tab(i) => {
                let target = [Vehicle, Radio, OnDemand][i as usize];
                if menu.tab == target {
                    return trace.outcome(Submitted, "active_tab");
                }
                let focus = Self::find_quick_select_tab_node(mem, base, vehicle_menu::TAB_NODES[i as usize])
                    .map(|node| trace.focus_quick_select_tab(mem, base, node))
                    .unwrap_or(TabFocusOutcome::UnavailableBeforeMutation);
                trace.publish(focus, ScriptUiEvent::tab(i), enqueue)
            }
            Primary => trace.publish(TabFocusOutcome::UnavailableBeforeMutation, ScriptUiEvent::PRIMARY, enqueue),
            Select(id, _) => {
                // A wrapped child can have a new handle or texture on every step. Reacquire the
                // list from the live snapshot before touching any saved controller address.
                let selection = if click.walk.is_some() {
                    menu.cells.iter().find_map(|cell| carousel_item(mem, base, cell))
                } else {
                    carousel_item(mem, base, &menu.cells[id - 1])
                };
                let Some((item, list)) = selection else { return trace.outcome(Rejected, "invalid_item") };
                trace.list = Some(list);
                let Some(view) = carousel_view(mem, base, list) else { return trace.outcome(Rejected, "invalid_view") };
                trace.view = Some(view);
                trace.viewport = CarouselViewport::read(mem, view);
                let owner = vehicle_focus(mem, base, list, |_, node| carousel_child(mem, list, node));
                let target = click.walk.map(|w| w.target_pub_idx)
                    .or_else(|| carousel_publication_index(mem, base, item));
                trace.target_pub = target;
                let Some(target) = target else { return trace.outcome(Rejected, "missing_target_index") };
                if click.direction == 0 {
                    let focus = if let Some(owner) = owner {
                        trace.pub_before = owner.focused_node.and_then(|n| carousel_publication_index(mem, base, n));
                        let focus = trace.focus_child(mem, base, owner, list, item);
                        trace.pub_after = trace.focused_after.filter(|&n| carousel_child(mem, list, n))
                            .and_then(|n| carousel_publication_index(mem, base, n));
                        focus
                    } else {
                        TabFocusOutcome::UnavailableBeforeMutation
                    };
                    return trace.publish(focus, ScriptUiEvent::carousel(target as u32), enqueue);
                }
                let Some(owner) = owner else { return trace.outcome(Rejected, "no_unique_carousel_controller") };
                trace.controller(owner);
                let before = match trace.prepare_step(click, target, || {
                    owner.focused_node.and_then(|n| carousel_publication_index(mem, base, n))
                }) {
                    Ok(before) => before,
                    Err(outcome) => return outcome,
                };
                let navigate = if owner.is_primary { FN_NAVIGATE_FOCUS_PRIMARY_RVA } else { FN_NAVIGATE_FOCUS_SECONDARY_RVA };
                // ABI verified 0x14232ffc0 / 0x142a29b60: Navigate(RCX=fc*, EDX=i32 dx, R8D=0) -> EAX=u32.
                trace.navigate_eax = unsafe {
                    mem.call_win64(base + navigate, &[owner.fc as u64, click.direction as u32 as u64, 0])
                }.ok().map(|eax| eax as u32);
                trace.focused_after = get_focused_node_for_fc(mem, base, owner.fc, owner.is_primary);
                trace.pub_after = trace.focused_after.filter(|&n| carousel_child(mem, list, n))
                    .and_then(|n| carousel_publication_index(mem, base, n));
                trace.viewport = CarouselViewport::read(mem, view);
                trace.after_step(before, target, list, view, owner)
            }
        }
    }

    pub(super) fn vehicle_menu_diag(&self, mem: Memory) -> serde_json::Value {
        use serde_json::json;
        let base = GAME_BASE.load(Ordering::Acquire);
        let page = self.read_quick_select_header(mem);
        let [vehicle, radio, demand] = vehicle_menu::TAB_NODES;
        let [list, a, b, c] = Self::quick_select_nodes(mem, base, [0x01d5_b133, vehicle, radio, demand]);
        let chain = |start: Option<usize>| {
            start.into_iter().flat_map(|node| quick_select_ancestors(mem, node)).map(|node| {
                json!({
                    "node": node,
                    "hash": unsafe { mem.read_val::<u32>(node + 0x134) },
                    "vt_rva": diagnostic_ptr(mem, node).and_then(rva_if_image),
                    "component_vts": pause_component_rvas(mem, node),
                    "controllers": vehicle_controllers(mem, base, node).collect::<Vec<_>>(),
                })
            }).collect::<Vec<_>>()
        };
        let list = list.filter(|&n| diagnostic_ptr(mem, n) == Some(base + RVA_FWUI_LIST_VT));
        let view = list.and_then(|list| diagnostic_ptr(mem, list + 0x70))
            .filter(|&v| diagnostic_ptr(mem, v) == Some(base + RVA_RADIO_VIEWPORT_VT));
        let tabs: Vec<_> = [a, b, c].into_iter().zip(vehicle_menu::TAB_NODES)
            .map(|(node, hash)| json!({"hash": hash, "ancestors": chain(node)})).collect();
        json!({
            "page": page,
            "carousel": chain(list),
            "tabs": tabs,
            "viewport": view.map(|v| CarouselViewport::read(mem, v)),
        })
    }

    /// Build and validate off-lock, then publish the owner, valid nodes and parents together.
    /// Individual invalid anchors are dropped rather than reverting the entire wheel to native.
    pub fn publish_artwork(&self, owner: QuickSelectOwner, generation: u64, anchors: Vec<NativeArtworkAnchor>) {
        let mut valid_anchors = Vec::with_capacity(anchors.len());
        let mut ancestors = HashSet::new();
        for anchor in anchors {
            let mut cur = anchor.node_ptr;
            if anchor.generation != generation
                || !is_canonical_ptr(cur)
                || valid_anchors.iter().any(|a: &NativeArtworkAnchor| a.node_ptr == cur)
                || !vehicle_menu::valid_rect(anchor.dest)
                || !anchor.alpha.is_finite()
                || read_usize(cur).and_then(rva_if_image) != Some(VT_FWUI_IMAGE_RVA)
                || read_u32(cur + 0x80) != Some(HUD_QUICK_SELECT_HASH)
                || anchor.expected_texture.is_some_and(|key| read_u64(cur + 0x178) != Some(key))
                || (owner == QuickSelectOwner::Vehicle
                    && read_u32(cur + 0x134) != Some(vehicle_menu::CAROUSEL_IMAGE))
            {
                continue;
            }
            let mut local_ancestors = Vec::new();
            let mut chain_ok = true;
            if owner == QuickSelectOwner::Vehicle {
                for hash in [Some(0x9b78_84f6), None, Some(0x01d5_b133), Some(0x36f9_5c45), Some(0x9fc0_6d07)] {
                    let Some(parent) = read_usize(cur + 0x70).filter(|&p| {
                        is_canonical_ptr(p) && hash.is_none_or(|h| read_u32(p + 0x134) == Some(h))
                    }) else {
                        chain_ok = false;
                        break;
                    };
                    local_ancestors.push(parent);
                    cur = parent;
                }
            }
            if !chain_ok {
                continue;
            }
            for _ in 0..64 {
                let Some(parent) = read_usize(cur + 0x70).filter(|&p| is_canonical_ptr(p) && p != cur) else {
                    break;
                };
                if local_ancestors.contains(&parent) {
                    break;
                }
                local_ancestors.push(parent);
                cur = parent;
            }
            ancestors.extend(local_ancestors);
            valid_anchors.push(anchor);
        }
        artwork_frame().replace(ArtworkFrame { owner, generation, anchors: valid_anchors, ancestors });
    }

    pub fn quick_select_owner(&self) -> QuickSelectOwner {
        artwork_frame().owner
    }

    pub fn quick_select_children_recently_visible(&self, max_age_ms: u64) -> bool {
        let last = QS_CHILDREN_VISIBLE_MS.load(Ordering::Acquire);
        last != 0 && monotonic_ms().saturating_sub(last) <= max_age_ms
    }

    pub fn set_quick_select_owner(&self, owner: QuickSelectOwner) {
        artwork_frame().replace(ArtworkFrame { owner, ..Default::default() });
    }

    pub fn set_quick_select_owner_preserving_anchors(&self, owner: QuickSelectOwner) {
        let mut frame = artwork_frame();
        if frame.owner != owner {
            let next = ArtworkFrame { owner, ..Default::default() };
            frame.replace(next);
        }
    }

    pub fn clear_quick_select_anchors(&self, owner: QuickSelectOwner) {
        artwork_frame().replace(ArtworkFrame { owner, ..Default::default() });
    }

    pub fn settings_tab_index(&self) -> usize {
        SETTINGS_TAB_IDX.load(Ordering::Acquire) as usize
    }

    pub fn set_settings_sidebar(&self, on: bool, mem: Memory) {
        SETTINGS_SIDEBAR_ON.store(on, Ordering::SeqCst);
        self.dirty_all(mem);
    }

    /// Jumps the live native Settings screen directly to `target_index` via `SettingsVM::SelectTab`.
    pub fn select_settings_tab(&self, mem: Memory, target_index: usize) -> bool {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return false;
        }
        let vm = SETTINGS_VM_PTR.load(Ordering::Acquire);
        let selected = with_settings_vm(mem, vm, || {
            if target_index >= settings_tab_count(mem, vm)? {
                return None;
            }
            let active = vm + SETTINGS_VM_TAB_IDX_OFF;
            if unsafe { mem.read_val::<u32>(active) }? != target_index as u32 {
                // ABI verified 0x1422cd730: (observable int*, index, flags) -> void.
                unsafe {
                    mem.call_win64(base + FN_SET_OBSERVABLE_INT_RVA, &[active as u64, target_index as u64, 0])
                }.ok()?;
                // ABI verified 0x14239d1b0: (SettingsVM*) -> void, select active tab.
                unsafe { mem.call_win64(base + FN_SELECT_TAB_RVA, &[vm as u64]) }.ok()?;
                // ABI verified 0x14239b480: (SettingsVM*) -> void, refresh detail panel.
                if let Err(signal) = unsafe { mem.call_win64(base + FN_REFRESH_SETTINGS_INFO_RVA, &[vm as u64]) } {
                    eprintln!("viui: Settings info refresh failed (signal {signal})");
                    return None;
                }
            }
            (unsafe { mem.read_val::<u32>(active) }? == target_index as u32).then_some(())
        });
        if selected.is_some() {
            SETTINGS_TAB_IDX.store(target_index as u32, Ordering::Release);
        }
        selected.is_some()
    }

    pub fn set_replace_esc_menu(&self, replace: bool, _mem: Memory) {
        if REPLACE_ESC_MENU.swap(replace, Ordering::SeqCst) != replace {
            self.set_pause_yielding(true);
            if !replace {
                transitions::clear_curtain();
                transitions::clear_pinned_stream_groups();
            }
            transitions::page_changing();
        }
        LAST_PAUSE_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
        PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
    }

    /// Queue a UI-thread alpha refresh whenever any suppression owner changes visibility.
    pub fn apply_pause_visibility(&self) {
        let hide_stock = u32::from(pause_app_hidden_now());
        if LAST_PAUSE_HIDDEN_STATE.swap(hide_stock, Ordering::AcqRel) != hide_stock {
            PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
        }
    }

    fn resolve_pause_game_flow_ctx(&self, mem: Memory, base: usize, target_id: u64) -> Option<usize> {
        let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
        let mut grids = Vec::new();
        collect_pause_grids_dfs(mem, base, page, 0, &mut 0, &mut grids);
        // Hidden Game rows still own their accept behavior at the Pause root.
        let mut fallback = None;
        for (grid, id) in grids {
            for (item, row_id) in pause_grid_rows(mem, grid).unwrap_or_default() {
                if row_id == target_id {
                    if let Some((_, ctx)) = extract_row_flow_action(mem, item) {
                        return Some(ctx);
                    }
                } else if id == PAUSE_GRID_ID && fallback.is_none() {
                    fallback = extract_row_flow_action(mem, item).map(|(_, ctx)| ctx);
                }
            }
        }
        fallback
    }

    /// Dispatches a native Pause sidebar entry directly through `TriggerFlowAction` (`0x230BB90`),
    /// returning `(ok, raw_rc, event_hash)`. A zero event means no dispatch.
    pub fn activate_pause_target_diag(&self, mem: Memory, target: PauseNavTarget) -> (bool, u32, u32) {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return (false, 0, 0);
        }
        let action = with_fwui_manager(mem, base, |_| {
            if let Some((id, event)) = direct_game_nav_event(target) {
                if !PAUSE_SUBDRAWER_ACTIVE.load(Ordering::Acquire) {
                    return None;
                }
                self.resolve_pause_game_flow_ctx(mem, base, id).map(|ctx| (event, ctx))
            } else {
                self.resolve_pause_target_node(mem, target)
                    .and_then(|(_, item)| extract_row_flow_action(mem, item))
            }
        });
        let Some((event_hash, flow_ctx)) = action else {
            return (false, 0, 0);
        };
        if !transitions::flow_ready(mem, flow_ctx, event_hash) {
            return (false, 0, 0);
        }
        transitions::navigate(Some(target), None);
        // ABI verified 0x14230bb90: RCX=&event_hash, RDX=flow_ctx, R8B=flags, EAX=1 on acceptance.
        let rc = unsafe {
            mem.call_win64(
                base + FN_TRIGGER_FLOW_ACTION_RVA,
                &[
                    std::ptr::addr_of!(event_hash) as u64,
                    flow_ctx as u64,
                    u64::from(TRIGGER_FLOW_FLAGS),
                ],
            )
        };
        match rc {
            Ok(v) => {
                let code = v as u32;
                if code == 1 && matches!(target, PauseNavTarget::SaveGame | PauseNavTarget::LoadGame) {
                    reset_saveload_timings(monotonic_ms().max(1));
                }
                (code == 1, code, event_hash)
            }
            Err(_) => (false, u32::MAX, event_hash),
        }
    }

    /// Closes the native Pause menu directly via `TriggerFlowAction(&PAUSE_CLOSE_EVENT, flow_ctx, 0x40)`,
    /// returning the raw acceptance code.
    pub fn resume_pause_menu_diag(&self, mem: Memory) -> u32 {
        let base = GAME_BASE.load(Ordering::Acquire);
        let page = PAUSE_PAGE_PTR.load(Ordering::Acquire);
        if base == 0 || page < 0x10000 {
            return 0;
        }
        let Some((_, flow_ctx)) = with_fwui_manager(mem, base, |_| {
            if PAUSE_PAGE_PTR.load(Ordering::Acquire) != page { return None; }
            let grid = find_pause_grid_dfs(mem, base, page, 0, &mut 0)?;
            pause_grid_rows(mem, grid)?.into_iter()
                .find_map(|(item, _)| extract_row_flow_action(mem, item))
        }) else {
            return 0;
        };
        if !transitions::flow_ready(mem, flow_ctx, PAUSE_CLOSE_EVENT) {
            return 0;
        }
        let close_event = PAUSE_CLOSE_EVENT;
        // ABI verified 0x14230bb90: &close_event, flow context, R8B flags -> EAX acceptance.
        let rc = unsafe {
            mem.call_win64(
                base + FN_TRIGGER_FLOW_ACTION_RVA,
                &[
                    std::ptr::addr_of!(close_event) as u64,
                    flow_ctx as u64,
                    u64::from(TRIGGER_FLOW_FLAGS),
                ],
            )
        };
        rc.map_or(u32::MAX, |v| v as u32)
    }

    pub fn set_enabled(&self, enabled: bool, mem: Memory) {
        if !enabled {
            self.set_pause_yielding(true);
            Self::set_pause_subdrawer_active(false);
            transitions::clear_curtain();
            transitions::cancel_close();
            transitions::clear_pinned_stream_groups();
            transitions::page_changing();
            self.set_saveload_custom_mode(false);
            self.set_photo_custom_mode(false);
            self.set_alert_custom_mode(false);
            ALERT_ACTIVE.store(false, Ordering::Release);
            self.set_help_custom_mode(false);
            self.set_pengvin_custom_mode(false, mem);
        }
        MOD_ENABLED.store(enabled, Ordering::SeqCst);
        self.apply_pause_visibility();
        self.dirty_all(mem);
    }

    pub fn sync_pack(&self, theme: &ResolvedTheme, layout: &HudLayout, mem: Memory) {
        TINT_ENABLED.store(theme.fwui_tint_enabled, Ordering::Release);
        BG_CXFORM_ABGR.store(
            theme.fwui_bg_tint.to_cxform_abgr(theme.fwui_tint_strength),
            Ordering::Release,
        );
        ACCENT_CXFORM_ABGR.store(
            theme.fwui_accent.to_cxform_abgr(theme.fwui_tint_strength),
            Ordering::Release,
        );
        DIRECT_ACCENT_ABGR.store(theme.fwui_accent.to_abgr_u32(), Ordering::Release);
        CUSTOM_WANTED_STARS_ACTIVE.store(theme.wanted_style.is_custom(), Ordering::Release);
        HUD_HELP_TIPS_HIDE_BG.store(
            layout
                .find("hud_help_tips")
                .is_some_and(|e| e.show_background == Some(false)),
            Ordering::Release,
        );

        HUD_SMS_MODIFIED.store(
            layout.find("hud_sms").is_some_and(|e| e.is_modified()),
            Ordering::Release,
        );
        if let Ok(mut guard) = ACTIVE_LAYOUT.lock() {
            *guard = layout.elements.clone();
        }
        self.dirty_all(mem);
    }

    /// Scans active `fwuiManager` scenes (`0x999_ABA0`) for `fwuiMinimap` (`VT_FWUI_MINIMAP_RVA`).
    /// Safe to call from `tick()` / `dirty_all()` ONLY (never inside an `fwui` detour).
    pub fn discover_minimap_node(&self, mem: Memory) -> bool {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return false;
        }
        let Some(mgr) = (unsafe { mem.read_val::<usize>(base + FWUI_MANAGER_RVA) })
            .filter(|&p| p >= 0x10000)
        else {
            return false;
        };
        let lock_addr = (mgr + FWUI_MGR_LOCK_OFF) as u64;
        if unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock_addr]) }.is_err() {
            return false;
        }

        let mut found = false;
        let scene_count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }
            .unwrap_or(0)
            .min(32) as usize;
        let scenes_arr = unsafe { mem.read_val::<usize>(mgr + FWUI_MGR_SCENES_ARR_OFF) }.unwrap_or(0);
        if scenes_arr >= 0x10000 {
            for s_idx in 0..scene_count {
                let Some(scene) = (unsafe { mem.read_val::<usize>(scenes_arr + s_idx * 8) })
                    .filter(|&p| p >= 0x10000)
                else {
                    continue;
                };
                let node_count = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }
                    .unwrap_or(0)
                    .min(4096) as usize;
                let nodes_arr =
                    unsafe { mem.read_val::<usize>(scene + FWUI_SCENE_NODES_ARR_OFF) }.unwrap_or(0);
                if nodes_arr < 0x10000 {
                    continue;
                }
                // Pass 1: discover HUD quadrant roots first regardless of array ordering.
                let mut scene_quad_ptr = 0usize;
                for n_idx in 0..node_count {
                    let Some(node) = (unsafe { mem.read_val::<usize>(nodes_arr + n_idx * 8) })
                        .filter(|&p| p >= 0x10000)
                    else {
                        continue;
                    };
                    let id = unsafe { mem.read_val::<u64>(node + 0x80) }.unwrap_or(0);
                    if id == HUD_VITALS_NODE_ID {
                        HUD_VITALS_PTR.store(node, Ordering::Release);
                        HUD_VITALS_SLOT.store(n_idx as u32, Ordering::Release);
                    } else if id == HUD_VITALS_BARS_ID {
                        HUD_VITALS_BARS_PTR.store(node, Ordering::Release);
                    } else if id == HUD_TOP_RIGHT_NODE_ID {
                        HUD_TOP_RIGHT_PTR.store(node, Ordering::Release);
                        HUD_TOP_RIGHT_SLOT.store(n_idx as u32, Ordering::Release);
                    } else if id == HUD_WEAPON_AMMO_ID {
                        HUD_WEAPON_AMMO_PTR.store(node, Ordering::Release);
                    } else if id == HUD_MONEY_GRID_ID {
                        HUD_MONEY_GRID_PTR.store(node, Ordering::Release);
                    } else if id == HUD_WANTED_STARS_ID {
                        HUD_WANTED_STARS_PTR.store(node, Ordering::Release);
                    } else if id == HUD_WANTED_INFO_ID {
                        HUD_WANTED_INFO_PTR.store(node, Ordering::Release);
                    } else if id == HUD_BOTTOM_RIGHT_QUAD_ID {
                        HUD_BOTTOM_RIGHT_PTR.store(node, Ordering::Release);
                        HUD_BOTTOM_RIGHT_SLOT.store(n_idx as u32, Ordering::Release);
                        if HUD_CALLS_TARGET_PTR.load(Ordering::Acquire) < 0x10000 {
                            HUD_CALLS_TARGET_PTR.store(node, Ordering::Release);
                            HUD_CALLS_TARGET_SLOT.store(n_idx as u32, Ordering::Release);
                        }
                    } else if id == HUD_MINIMAP_QUAD_ID {
                        HUD_MINIMAP_QUAD_PTR.store(node, Ordering::Release);
                        HUD_MINIMAP_QUAD_SLOT.store(n_idx as u32, Ordering::Release);
                        scene_quad_ptr = node;
                    }
                }
                // Pass 2: locate `fwuiMinimap` and select the highest ancestor strictly below
                // `HUD_MINIMAP_QUAD_PTR` that supports `SyncTransform` (or `fwuiMinimap` itself).
                let quad_ptr = if scene_quad_ptr >= 0x10000 {
                    scene_quad_ptr
                } else {
                    HUD_MINIMAP_QUAD_PTR.load(Ordering::Acquire)
                };
                for n_idx in 0..node_count {
                    let Some(node) = (unsafe { mem.read_val::<usize>(nodes_arr + n_idx * 8) })
                        .filter(|&p| p >= 0x10000)
                    else {
                        continue;
                    };
                    if unsafe { mem.read_val::<usize>(node) }.and_then(rva_if_image)
                        != Some(VT_FWUI_MINIMAP_RVA)
                    {
                        continue;
                    }
                    let target = minimap_target(node);
                    let mut target_slot = n_idx;
                    if target >= 0x10000 && target != node {
                        for k in 0..node_count {
                            if unsafe { mem.read_val::<usize>(nodes_arr + k * 8) } == Some(target) {
                                target_slot = k;
                                break;
                            }
                        }
                    }
                    let mut wrapper = node;
                    let mut cur = node;
                    for _ in 0..6 {
                        let Some(parent) = (unsafe { mem.read_val::<usize>(cur + 0x70) })
                            .filter(|&p| p >= 0x10000 && p != cur)
                        else {
                            break;
                        };
                        if quad_ptr >= 0x10000 && parent == quad_ptr {
                            break;
                        }
                        if let Some([pw, _]) = read_f32_pair(parent + 0x118)
                            && pw >= 1400.0
                        {
                            break;
                        }
                        if node_supports_sync_transform(mem, parent) {
                            wrapper = parent;
                        }
                        cur = parent;
                    }
                    let mut wrapper_slot = n_idx;
                    if wrapper != node {
                        for k in 0..node_count {
                            if unsafe { mem.read_val::<usize>(nodes_arr + k * 8) } == Some(wrapper) {
                                wrapper_slot = k;
                                break;
                            }
                        }
                    }
                    MINIMAP_SCENE_PTR.store(scene, Ordering::Release);
                    MINIMAP_SCENE_IDX.store(s_idx as u32, Ordering::Release);
                    MINIMAP_NODE_PTR.store(node, Ordering::Release);
                    MINIMAP_NODE_SLOT.store(n_idx as u32, Ordering::Release);
                    MINIMAP_TARGET_PTR.store(target, Ordering::Release);
                    MINIMAP_TARGET_SLOT.store(target_slot as u32, Ordering::Release);
                    MINIMAP_WRAPPER_PTR.store(wrapper, Ordering::Release);
                    MINIMAP_WRAPPER_SLOT.store(wrapper_slot as u32, Ordering::Release);
                    MINIMAP_ALPHA_DIRTY.store(true, Ordering::Release);

                    // Collect non-minimap direct children of `HUD_MINIMAP_QUAD_PTR` (SMS/feed)
                    // that support `SyncTransform` and are not ancestors of `fwuiMinimap`.
                    let mut mm_ancestors = Vec::with_capacity(8);
                    let mut a = node;
                    for _ in 0..8 {
                        if a < 0x10000 {
                            break;
                        }
                        mm_ancestors.push(a);
                        let Some(p) = (unsafe { mem.read_val::<usize>(a + 0x70) })
                            .filter(|&p| p >= 0x10000 && p != a)
                        else {
                            break;
                        };
                        a = p;
                    }
                    let mut sms_nodes = Vec::new();
                    if quad_ptr >= 0x10000 {
                        for k in 0..node_count {
                            let Some(cand) = (unsafe { mem.read_val::<usize>(nodes_arr + k * 8) })
                                .filter(|&p| p >= 0x10000)
                            else {
                                continue;
                            };
                            if cand == quad_ptr
                                || cand == wrapper
                                || mm_ancestors.contains(&cand)
                                || match_ancestor(cand, wrapper, 0).is_some()
                            {
                                continue;
                            }
                            if match_ancestor(cand, quad_ptr, 0).is_some()
                                && node_supports_sync_transform(mem, cand)
                            {
                                sms_nodes.push((cand, k));
                            }
                        }
                    }
                    if let Ok(mut g) = HUD_SMS_NODES.lock() {
                        *g = sms_nodes;
                    }
                    let br_ptr = HUD_BOTTOM_RIGHT_PTR.load(Ordering::Acquire);
                    if br_ptr >= 0x10000 && HUD_CALLS_TARGET_PTR.load(Ordering::Acquire) < 0x10000 {
                        HUD_CALLS_TARGET_PTR.store(br_ptr, Ordering::Release);
                        HUD_CALLS_TARGET_SLOT.store(
                            HUD_BOTTOM_RIGHT_SLOT.load(Ordering::Acquire),
                            Ordering::Release,
                        );
                    }
                    found = true;
                }
            }
        }

        release_native_lock(mem, base, lock_addr);
        found
    }

    /// Dumps the live `fwui` scene containing `fwuiMinimap` (or a specified `scene_filter` index)
    /// as compact JSON listing the minimap node, its `+0x2C8` target, and up to 64 top-level
    /// visible HUD container nodes.
    pub fn dump_hud_tree(&self, mem: Memory, scene_filter: Option<usize>) -> String {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return r#"{"error":"no base"}"#.to_owned();
        }
        let Some(mgr) = (unsafe { mem.read_val::<usize>(base + FWUI_MANAGER_RVA) })
            .filter(|&p| p >= 0x10000)
        else {
            return r#"{"error":"no fwuiManager"}"#.to_owned();
        };
        let lock_addr = (mgr + FWUI_MGR_LOCK_OFF) as u64;
        if unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock_addr]) }.is_err() {
            return r#"{"error":"lock failed"}"#.to_owned();
        }

        let scene_count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }
            .unwrap_or(0)
            .min(32) as usize;
        let scenes_arr = unsafe { mem.read_val::<usize>(mgr + FWUI_MGR_SCENES_ARR_OFF) }.unwrap_or(0);
        let mut scenes_json = Vec::new();
        let mut minimap_scene_nodes = Vec::new();
        let mut minimap_scene_index: Option<usize> = None;

        if scenes_arr >= 0x10000 {
            for s_idx in 0..scene_count {
                let Some(scene) = (unsafe { mem.read_val::<usize>(scenes_arr + s_idx * 8) })
                    .filter(|&p| p >= 0x10000)
                else {
                    continue;
                };
                let node_count = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }
                    .unwrap_or(0)
                    .min(4096) as usize;
                let nodes_arr =
                    unsafe { mem.read_val::<usize>(scene + FWUI_SCENE_NODES_ARR_OFF) }.unwrap_or(0);
                let flags_arr =
                    unsafe { mem.read_val::<usize>(scene + FWUI_SCENE_FLAGS_ARR_OFF) }.unwrap_or(0);
                let mut has_minimap = false;
                let mut mm_node = 0usize;
                let mut mm_target = 0usize;
                if nodes_arr >= 0x10000 {
                    for i in 0..node_count {
                        let Some(node) = (unsafe { mem.read_val::<usize>(nodes_arr + i * 8) })
                            .filter(|&p| p >= 0x10000)
                        else {
                            continue;
                        };
                        if unsafe { mem.read_val::<usize>(node) }.and_then(rva_if_image)
                            == Some(VT_FWUI_MINIMAP_RVA)
                        {
                            has_minimap = true;
                            mm_node = node;
                            mm_target =
                                unsafe { mem.read_val::<usize>(node + 0x2C8) }.unwrap_or(0);
                            minimap_scene_index = Some(s_idx);
                            break;
                        }
                    }
                }
                scenes_json.push(serde_json::json!({
                    "idx": s_idx,
                    "scene": format!("{scene:#x}"),
                    "nodes": node_count,
                    "has_minimap": has_minimap,
                }));
                let should_dump = match scene_filter {
                    Some(want) => s_idx == want,
                    None => has_minimap,
                };
                if should_dump && nodes_arr >= 0x10000 {
                    for i in 0..node_count {
                        if minimap_scene_nodes.len() >= 66 {
                            break;
                        }
                        let Some(node) = (unsafe { mem.read_val::<usize>(nodes_arr + i * 8) })
                            .filter(|&p| p >= 0x10000)
                        else {
                            continue;
                        };
                        let is_mm = node == mm_node || (mm_target >= 0x10000 && node == mm_target);
                        let vis = unsafe { mem.read_val::<u8>(node + 0x155) }.unwrap_or(0);
                        let size = read_f32_pair(node + 0x118);
                        let parent = unsafe { mem.read_val::<usize>(node + 0x70) }.unwrap_or(0);
                        if !is_mm {
                            let Some([w, h]) = size else { continue };
                            if vis == 0 || w <= 20.0 || h <= 20.0 {
                                continue;
                            }
                            let parent_wide = parent >= 0x10000
                                && read_f32_pair(parent + 0x118)
                                    .is_some_and(|[pw, _]| pw >= 1200.0);
                            if !parent_wide {
                                continue;
                            }
                        }
                        let vt_rva = unsafe { mem.read_val::<usize>(node) }
                            .and_then(rva_if_image)
                            .unwrap_or(0);
                        let id = unsafe { mem.read_val::<u64>(node + 0x80) }.unwrap_or(0);
                        let pos = read_f32_pair(node + 0x120);
                        let sflag = if flags_arr >= 0x10000 {
                            unsafe { mem.read_val::<u8>(flags_arr + i) }.unwrap_or(0)
                        } else {
                            0
                        };
                        minimap_scene_nodes.push(serde_json::json!({
                            "i": i,
                            "mm": is_mm,
                            "ptr": format!("{node:#x}"),
                            "vt": format!("{vt_rva:#x}"),
                            "id": format!("{id:#018x}"),
                            "parent": format!("{parent:#x}"),
                            "pos": pos,
                            "size": size,
                            "vis": vis,
                            "flag": sflag,
                        }));
                    }
                }
            }
        }

        let mut minimap_chain = Vec::new();
        let mm_start = MINIMAP_NODE_PTR.load(Ordering::Acquire);
        if mm_start >= 0x10000 {
            let mut cur = mm_start;
            for _ in 0..8 {
                if cur < 0x10000 {
                    break;
                }
                let vt = unsafe { mem.read_val::<usize>(cur) }.unwrap_or(0);
                let vt_rva = rva_if_image(vt).unwrap_or(0);
                let vt_f8 = if vt >= 0x10000 {
                    unsafe { mem.read_val::<usize>(vt + 0xF8) }
                        .and_then(rva_if_image)
                        .unwrap_or(0)
                } else {
                    0
                };
                let id = unsafe { mem.read_val::<u64>(cur + 0x80) }.unwrap_or(0);
                let parent = unsafe { mem.read_val::<usize>(cur + 0x70) }.unwrap_or(0);
                let pos = read_f32_pair(cur + 0x120);
                let size = read_f32_pair(cur + 0x118);
                let vis = unsafe { mem.read_val::<u8>(cur + 0x155) }.unwrap_or(0);
                let disp_d0 = unsafe { mem.read_val::<usize>(cur + 0xD0) }.unwrap_or(0);
                let f148 = unsafe { mem.read_val::<u32>(cur + 0x148) }.unwrap_or(0);
                let sync_ok = node_supports_sync_transform(mem, cur);
                minimap_chain.push(serde_json::json!({
                    "ptr": format!("{cur:#x}"),
                    "vt": format!("{vt_rva:#x}"),
                    "vt_f8": format!("{vt_f8:#x}"),
                    "id": format!("{id:#018x}"),
                    "parent": format!("{parent:#x}"),
                    "pos": pos,
                    "size": size,
                    "vis": vis,
                    "disp_d0": format!("{disp_d0:#x}"),
                    "f148": format!("{f148:#x}"),
                    "sync_ok": sync_ok,
                }));
                if parent < 0x10000 || parent == cur {
                    break;
                }
                cur = parent;
            }
        }

        let mut top_left_children = Vec::new();
        let mut top_right_children = Vec::new();
        let mut bottom_left_children = Vec::new();
        let mut bottom_right_children = Vec::new();
        let tl_quad = HUD_VITALS_PTR.load(Ordering::Acquire);
        let tr_quad = HUD_TOP_RIGHT_PTR.load(Ordering::Acquire);
        let bl_quad = HUD_MINIMAP_QUAD_PTR.load(Ordering::Acquire);
        let br_quad = HUD_BOTTOM_RIGHT_PTR.load(Ordering::Acquire);
        if tl_quad >= 0x10000 {
            collect_hud_children_json(mem, tl_quad, 0, &mut top_left_children);
        }
        if tr_quad >= 0x10000 {
            collect_hud_children_json(mem, tr_quad, 0, &mut top_right_children);
        }
        if bl_quad >= 0x10000 {
            collect_hud_children_json(mem, bl_quad, 0, &mut bottom_left_children);
        }
        if br_quad >= 0x10000 {
            collect_hud_children_json(mem, br_quad, 0, &mut bottom_right_children);
        }

        release_native_lock(mem, base, lock_addr);

        let mm_wrapper = MINIMAP_WRAPPER_PTR.load(Ordering::Acquire);
        let mm_quad = HUD_MINIMAP_QUAD_PTR.load(Ordering::Acquire);
        let calls_ptr = HUD_CALLS_TARGET_PTR.load(Ordering::Acquire);
        serde_json::json!({
            "scene_count": scene_count,
            "minimap_scene_idx": minimap_scene_index,
            "minimap_node": format!("{:#x}", MINIMAP_NODE_PTR.load(Ordering::Acquire)),
            "minimap_target": format!("{:#x}", MINIMAP_TARGET_PTR.load(Ordering::Acquire)),
            "minimap_wrapper": format!("{mm_wrapper:#x}"),
            "hud_vitals_quad": format!("{tl_quad:#x}"),
            "hud_top_right_quad": format!("{tr_quad:#x}"),
            "hud_minimap_quad": format!("{mm_quad:#x}"),
            "hud_bottom_right_quad": format!("{br_quad:#x}"),
            "hud_calls_target": format!("{calls_ptr:#x}"),
            "top_left_children": top_left_children,
            "top_right_children": top_right_children,
            "bottom_left_children": bottom_left_children,
            "bottom_right_children": bottom_right_children,
            "minimap_chain": minimap_chain,
            "scenes": scenes_json,
            "nodes": minimap_scene_nodes,
        })
        .to_string()
    }

    /// Returns a compact read-only summary of all active `fwuiManager` scenes for `wheel_probe`.
    pub fn dump_scene_summary(&self, mem: Memory) -> serde_json::Value {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return serde_json::json!([]);
        }
        let Some(mgr) = (unsafe { mem.read_val::<usize>(base + FWUI_MANAGER_RVA) })
            .filter(|&p| p >= 0x10000)
        else {
            return serde_json::json!([]);
        };
        let lock_addr = (mgr + FWUI_MGR_LOCK_OFF) as u64;
        if unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock_addr]) }.is_err() {
            return serde_json::json!([]);
        }
        let mut out = Vec::new();
        let scene_count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }
            .unwrap_or(0)
            .min(32) as usize;
        let scenes_arr = unsafe { mem.read_val::<usize>(mgr + FWUI_MGR_SCENES_ARR_OFF) }.unwrap_or(0);
        if scenes_arr >= 0x10000 {
            for s_idx in 0..scene_count {
                let Some(scene) = (unsafe { mem.read_val::<usize>(scenes_arr + s_idx * 8) })
                    .filter(|&p| p >= 0x10000)
                else {
                    continue;
                };
                let node_count = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }
                    .unwrap_or(0)
                    .min(4096) as usize;
                let nodes_arr =
                    unsafe { mem.read_val::<usize>(scene + FWUI_SCENE_NODES_ARR_OFF) }.unwrap_or(0);
                let root_id = if node_count > 0 && nodes_arr >= 0x10000 {
                    unsafe { mem.read_val::<usize>(nodes_arr) }
                        .filter(|&p| p >= 0x10000)
                        .and_then(|root| unsafe { mem.read_val::<u64>(root + 0x80) })
                        .unwrap_or(0)
                } else {
                    0
                };
                out.push(serde_json::json!({
                    "idx": s_idx,
                    "nodes": node_count,
                    "root_id": format!("{root_id:#018x}"),
                }));
            }
        }
        release_native_lock(mem, base, lock_addr);
        serde_json::json!(out)
    }

    /// Toggles alpha-hiding of the stock bottom-right instructional prompts scene (`0xE8EA_183F`)
    /// on the UI thread while keeping its native logic and `fwuiText` bindings 100% active.
    pub fn set_hide_stock_prompts_bar(&self, hide: bool) {
        let prev = HIDE_STOCK_PROMPTS_BAR.swap(hide, Ordering::AcqRel);
        if prev != hide {
            PROMPTS_RESTORE_TICKS.store(PROMPTS_RESTORE_DEFAULT_TICKS, Ordering::Release);
        }
    }

    /// Reads the live bottom-right instructional prompts directly from `fwui` scene `0xE8EA_183F`
    /// paired with drawn `PROMPT_TABLE` (`0x7BC_5DD8`) key-cap picture IDs.
    pub fn read_prompts_bar(&self, mem: Memory) -> PromptsBarSnapshot {
        self.capture_prompts_bar(mem, None)
    }

    fn capture_prompts_bar(
        &self,
        mem: Memory,
        mut dump: Option<&mut PromptsDiagnostics>,
    ) -> PromptsBarSnapshot {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return PromptsBarSnapshot::default();
        }

        // Only a sibling icon can select a drawn action. Unrelated wheel controls
        // and entries without an action can never supply a global fallback.
        let mut caps = PromptCaps::default();
        if let Some(header) =
            (unsafe { mem.read_val::<usize>(base + PROMPT_TABLE_RVA) }).filter(|&p| p >= 0x10000)
        {
            let entries = unsafe { mem.read_val::<usize>(header) }.unwrap_or(0);
            let stride = unsafe { mem.read_val::<u32>(header + 0x8) }.unwrap_or(0) as usize;
            let cap = unsafe { mem.read_val::<u32>(header + 0xC) }.unwrap_or(0) as usize;
            if entries >= 0x10000 && stride == PROMPT_TABLE_ENTRY_SIZE && (1..=64).contains(&cap) {
                for i in 0..cap {
                    let e = entries + i * stride;
                    let drawn = unsafe { mem.read_val::<u32>(e + 0x4C) } == Some(1);
                    let live = unsafe { mem.read_val::<u32>(e + 0x10) }.is_some_and(|v| v != u32::MAX);
                    if !(drawn && live) {
                        continue;
                    }
                    let action = unsafe { mem.read_val::<u32>(e + 0x8) }.unwrap_or(0);
                    let picture = unsafe { mem.read_val::<u32>(e) }.unwrap_or(0);
                    caps.insert(action, picture);
                    if let Some(out) = dump.as_deref_mut() {
                        let flags = unsafe { mem.read_val::<u32>(e + 0x38) }.unwrap_or(0);
                        out.table.push(serde_json::json!({
                            "i": i, "picture": picture, "cap": decode_key_cap(picture),
                            "action": format!("{action:#010x}"), "flags": format!("{flags:#x}"),
                        }));
                    }
                }
            }
        }

        let Some(mgr) =
            (unsafe { mem.read_val::<usize>(base + FWUI_MANAGER_RVA) }).filter(|&p| p >= 0x10000)
        else {
            return PromptsBarSnapshot::default();
        };
        let lock_addr = (mgr + FWUI_MGR_LOCK_OFF) as u64;
        // ABI verified 0x140004b40: (lock_ptr) -> void.
        if unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock_addr]) }.is_err() {
            return PromptsBarSnapshot::default();
        }

        let scene_count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }
            .unwrap_or(0)
            .min(32) as usize;
        let scenes_arr =
            unsafe { mem.read_val::<usize>(mgr + FWUI_MGR_SCENES_ARR_OFF) }.unwrap_or(0);

        let read_rect = |w: usize| -> [f32; 4] {
            let mut raw = [0u8; 16];
            if mem.read(w + 0x118, &mut raw) {
                let f0 = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                let f1 = f32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
                let f2 = f32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
                let f3 = f32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
                [f2, f3, f0, f1]
            } else {
                [0.0; 4]
            }
        };

        let read_text = |w: usize| -> String {
            let ptr = unsafe { mem.read_val::<usize>(w + 0x190) }.unwrap_or(0);
            if ptr >= 0x10000 {
                let mut buf = [0u8; 160];
                if mem.read(ptr, &mut buf) {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    let raw = String::from_utf8_lossy(&buf[..end]);
                    let s = strip_markup(&raw);
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
            // ABI verified 0x140b853c0: fwuiText localized GXT2 key hash at +0x198.
            let loc_hash = unsafe { mem.read_val::<u32>(w + 0x198) }.unwrap_or(0);
            if loc_hash != 0 {
                return resolve_localized_text(mem, loc_hash).unwrap_or_default();
            }
            String::new()
        };

        let mut parent_ids = HashMap::new();
        let mut rows = Vec::new();
        if scenes_arr >= 0x10000 {
            let text_vt = base + RVA_FWUI_TEXT_VT;
            let icon_vt = base + RVA_FWUI_PROMPT_ICON_VT;
            let read_cstr_at = |addr: usize| -> String {
                if addr < 0x10000 {
                    return String::new();
                }
                let mut buf = [0u8; 96];
                if !mem.read(addr, &mut buf) {
                    return String::new();
                }
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                String::from_utf8_lossy(&buf[..end]).into_owned()
            };
            for s_idx in 0..scene_count {
                let Some(scene) = (unsafe { mem.read_val::<usize>(scenes_arr + s_idx * 8) })
                    .filter(|&p| p >= 0x10000)
                else {
                    continue;
                };
                let node_count = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }
                    .unwrap_or(0)
                    .min(512) as usize;
                let nodes_arr =
                    unsafe { mem.read_val::<usize>(scene + FWUI_SCENE_NODES_ARR_OFF) }.unwrap_or(0);
                if node_count == 0 || nodes_arr < 0x10000 {
                    continue;
                }
                let Some(root_node) =
                    (unsafe { mem.read_val::<usize>(nodes_arr) }).filter(|&p| p >= 0x10000)
                else {
                    continue;
                };
                if unsafe { mem.read_val::<u32>(root_node + 0x80) } != Some(PROMPTS_BAR_APP_HASH) {
                    continue;
                }
                for idx in 0..node_count {
                    let Some(w) = (unsafe { mem.read_val::<usize>(nodes_arr + idx * 8) })
                        .filter(|&p| p >= 0x10000)
                    else {
                        continue;
                    };
                    let vt = unsafe { mem.read_val::<usize>(w) }.unwrap_or(0);
                    let relevant = vt == text_vt || vt == icon_vt;
                    let inspect = dump.is_some() && unsafe { mem.read_val::<u8>(w + 0x155) } == Some(1);
                    let visible = relevant && visible_in_scene(mem, w, scene, root_node);
                    if !visible && !inspect {
                        continue;
                    }
                    let r = read_rect(w);
                    let included = visible && r[2] > 0.5 && r[3] > 0.5;
                    if !included && !inspect {
                        continue;
                    }
                    let parent = unsafe { mem.read_val::<usize>(w + 0x70) }.unwrap_or(0);
                    let row_key = if parent >= 0x10000 { parent } else { w };
                    let id = *parent_ids.entry(row_key).or_insert_with(|| {
                        rows.push(PromptRow {
                            x: f32::INFINITY,
                            ..Default::default()
                        });
                        rows.len() - 1
                    });
                    let text = (vt == text_vt).then(|| read_text(w));
                    let raw = (vt == icon_vt).then(|| {
                        // ABI verified 0x1422cb600: prompt icon widget C-string key token at +0x160.
                        let str_ptr = unsafe { mem.read_val::<usize>(w + 0x160) }.unwrap_or(0);
                        read_cstr_at(str_ptr)
                    });
                    let icon = raw.as_deref().map(PromptIcon::parse);
                    if inspect && let Some(out) = dump.as_deref_mut() {
                        let vt_rva = rva_if_image(vt).unwrap_or(0);
                        let name = unsafe { mem.read_val::<u32>(w + 0x134) }.unwrap_or(0);
                        let p_name = if parent >= 0x10000 {
                            unsafe { mem.read_val::<u32>(parent + 0x134) }.unwrap_or(0)
                        } else {
                            0
                        };
                        out.nodes.push(serde_json::json!({
                            "i": idx, "vt": format!("{vt_rva:#x}"),
                            "name": format!("{name:#010x}"), "p": format!("{p_name:#010x}"),
                            "parent_id": id, "rect": r.map(f32::round), "included": included,
                            "text": text,
                            "icon": icon.as_ref().zip(raw.as_deref()).map(|(i, s)| i.diagnostic(s, &caps)),
                        }));
                    }
                    if included {
                        let row = &mut rows[id];
                        row.x = row.x.min(r[0]);
                        if let Some(t) = text
                            && !t.is_empty()
                            && !row.labels.iter().any(|x| x.eq_ignore_ascii_case(&t))
                        {
                            // ABI verified 0x142a294d0: label node ID at +0x80, never a pointer.
                            if row.labels.is_empty() {
                                row.node_id = unsafe { mem.read_val::<u64>(w + 0x80) };
                            }
                            row.labels.push(t);
                        }
                        if let Some(icon) = icon {
                            row.icons.push(icon);
                        }
                    }
                }
                break;
            }
        }

        // ABI verified 0x144d9dab0: (lock_ptr) -> void.
        release_native_lock(mem, base, lock_addr);

        assemble_prompt_rows(rows, &caps)
    }

    /// The table, visible nodes and parsed rows all come from one capture.
    pub fn dump_prompts_bar(&self, mem: Memory) -> serde_json::Value {
        if GAME_BASE.load(Ordering::Acquire) == 0 {
            return serde_json::json!({ "error": "no_game_base" });
        }
        let mut dump = PromptsDiagnostics::default();
        let parsed = self.capture_prompts_bar(mem, Some(&mut dump));
        serde_json::json!({
            "hide_active": HIDE_STOCK_PROMPTS_BAR.load(Ordering::Acquire),
            "prompt_table": dump.table,
            "scene_nodes_count": dump.nodes.len(),
            "scene_nodes": dump.nodes,
            "parsed": parsed.entries.iter().map(|e| serde_json::json!({
                "label": e.label,
                "keys": e.keys,
                "node_id": e.node_id.map(|id| format!("{id:#018x}")),
                "action_hashes": e.action_hashes,
            })).collect::<Vec<_>>(),
        })
    }

    /// Reads the live 1:1 `QuickSelectSnapshot` directly from `HUD_QUICK_SELECT` (`0x2c790e9c`)
    /// in `FWUI_MANAGER` — zero inventory heuristics, 100% faithful to the engine's active tab,
    /// 8 radial slots, car-stored outfits, medicine cards, weapon stats, and prompts.
    pub fn read_quick_select(&self, mem: Memory) -> QuickSelectSnapshot {
        self.quick_select_snapshot(mem, None)
    }

    fn quick_select_snapshot(&self, mem: Memory, labels: Option<&HashMap<u32, String>>) -> QuickSelectSnapshot {
        let mut snap = QuickSelectSnapshot::default();
        if !vehicle_menu::is_weapon_page(self.read_quick_select_header(mem)) {
            return snap;
        }
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return snap;
        }
        let Some(mgr) = (unsafe { mem.read_val::<usize>(base + FWUI_MANAGER_RVA) })
            .filter(|&p| p >= 0x10000)
        else {
            return snap;
        };
        let lock_addr = (mgr + FWUI_MGR_LOCK_OFF) as u64;
        // ABI verified 0x140004b40: (lock_ptr) -> void.
        if unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock_addr]) }.is_err() {
            return snap;
        }

        let scene_count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }
            .unwrap_or(0)
            .min(32) as usize;
        let scenes_arr =
            unsafe { mem.read_val::<usize>(mgr + FWUI_MGR_SCENES_ARR_OFF) }.unwrap_or(0);

        let chain_visible = |mut w: usize, root_a: usize, root_b: usize| -> bool {
            for _ in 0..64 {
                if unsafe { mem.read_val::<u8>(w + 0x155) } != Some(1) {
                    return false;
                }
                if w == root_a || w == root_b {
                    return true;
                }
                let Some(parent) = (unsafe { mem.read_val::<usize>(w + 0x70) })
                    .filter(|&p| p >= 0x10000)
                else {
                    return false;
                };
                w = parent;
            }
            false
        };

        let read_rect = |w: usize| -> [f32; 4] {
            let mut raw = [0u8; 16];
            if mem.read(w + 0x118, &mut raw) {
                let f0 = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                let f1 = f32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
                let f2 = f32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
                let f3 = f32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
                [f2, f3, f0, f1]
            } else {
                [0.0; 4]
            }
        };

        let mut missing_labels = HashSet::new();
        let mut saved_center_title = String::new();
        let mut saved_center_subtitle = String::new();
        let mut read_text = |w: usize| -> String {
            let ptr = unsafe { mem.read_val::<usize>(w + 0x190) }.unwrap_or(0);
            if ptr >= 0x10000 {
                let mut buf = [0u8; 160];
                if mem.read(ptr, &mut buf) {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    let raw = String::from_utf8_lossy(&buf[..end]);
                    let s = strip_markup(&raw);
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
            // ABI verified 0x140b853c0: fwuiText localized GXT2 key hash at +0x198.
            let loc_hash = unsafe { mem.read_val::<u32>(w + 0x198) }.unwrap_or(0);
            if loc_hash != 0 {
                if let Some(label) = labels.and_then(|m| m.get(&loc_hash)) {
                    return label.clone();
                }
                if let Some(label) = lookup_cached_label(loc_hash) {
                    return label;
                }
                missing_labels.insert(loc_hash);
            }
            String::new()
        };

        if scenes_arr >= 0x10000 {
            for s_idx in 0..scene_count {
                let Some(scene) = (unsafe { mem.read_val::<usize>(scenes_arr + s_idx * 8) })
                    .filter(|&p| p >= 0x10000)
                else {
                    continue;
                };
                let node_count = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }
                    .unwrap_or(0)
                    .min(4096) as usize;
                let nodes_arr =
                    unsafe { mem.read_val::<usize>(scene + FWUI_SCENE_NODES_ARR_OFF) }.unwrap_or(0);
                if node_count == 0 || nodes_arr < 0x10000 {
                    continue;
                }
                let Some(root_node) =
                    (unsafe { mem.read_val::<usize>(nodes_arr) }).filter(|&p| p >= 0x10000)
                else {
                    continue;
                };
                if unsafe { mem.read_val::<u32>(root_node + 0x80) } != Some(HUD_QUICK_SELECT_HASH) {
                    continue;
                }

                let root_ctx = scene + 0x18;
                let root_rect = read_rect(root_ctx);
                let rw = root_rect[2].max(1.0);
                let rh = root_rect[3].max(1.0);

                let text_vt = base + RVA_FWUI_TEXT_VT;
                let image_vt = base + RVA_FWUI_IMAGE_VT;
                let list_vt = base + RVA_FWUI_LIST_VT;

                // Dynamically discover the 8 active radial slot cards (`name == 0xBC32_6DFD`,
                // `parent == 0x9B78_84F6`) filtered to the wheel geometry (`w >= 250, h >= 150`,
                // excluding bottom-left Medicine cards) and map each card to its exact clockwise
                // sector `0..8` by angle around `(rw * 0.5, rh * 0.5)`.
                let mut slot_cards: Vec<(usize, usize)> = Vec::with_capacity(8); // (node_idx, sector)
                let mut radio_carousel_visible = false;
                let mut inactive_tab_pill_x: Option<f32> = None;
                let mut med_candidates: Vec<(f32, String)> = Vec::new();
                let mut med_icon_candidates: Vec<(f32, usize)> = Vec::new();

                for idx in 0..node_count {
                    let Some(w) = (unsafe { mem.read_val::<usize>(nodes_arr + idx * 8) })
                        .filter(|&p| p >= 0x10000)
                    else {
                        continue;
                    };
                    let vt = unsafe { mem.read_val::<usize>(w) }.unwrap_or(0);
                    if vt != image_vt && vt != text_vt && vt != list_vt {
                        continue;
                    }
                    if !chain_visible(w, root_ctx, root_node) {
                        continue;
                    }
                    let name = unsafe { mem.read_val::<u32>(w + 0x134) }.unwrap_or(0);
                    if vt == list_vt && name == RADIO_CAROUSEL_LIST_NAME {
                        radio_carousel_visible = true;
                        continue;
                    }
                    let parent = unsafe { mem.read_val::<usize>(w + 0x70) }.unwrap_or(0);
                    let p_name = if parent >= 0x10000 {
                        unsafe { mem.read_val::<u32>(parent + 0x134) }.unwrap_or(0)
                    } else {
                        0
                    };
                    if vt == image_vt && name == 0xBC32_6DFD && p_name == 0xCD32_37EA {
                        // Top tab bar inactive dark pill: over ITEMS (`x > rw*0.5`) when WEAPONS
                        // is active, over WEAPONS (`x < rw*0.5`) when ITEMS is active.
                        let r = read_rect(w);
                        if r[1] < rh * 0.25 && r[2] > 40.0 {
                            inactive_tab_pill_x = Some(r[0] + r[2] * 0.5);
                        }
                    } else if vt == image_vt && name == 0xBC32_6DFD && p_name == 0x9B78_84F6 {
                        let r = read_rect(w);
                        let card_cx = r[0] + r[2] * 0.5;
                        let card_cy = r[1] + r[3] * 0.5;
                        let nx = card_cx / rw;
                        let ny = card_cy / rh;
                        if r[2] >= 240.0 && r[3] >= 140.0 && (0.25..=0.75).contains(&nx) && ny <= 0.85 {
                            let dx = card_cx - rw * 0.5;
                            let dy = card_cy - rh * 0.5;
                            let span = std::f32::consts::TAU / 8.0;
                            let mut a = dy.atan2(dx) + std::f32::consts::FRAC_PI_2 + span * 0.5;
                            a = a.rem_euclid(std::f32::consts::TAU);
                            let sector = ((a / span).floor() as usize).min(7);
                            if !slot_cards.iter().any(|&(_, s)| s == sector) {
                                slot_cards.push((idx, sector));
                            }
                        }
                    } else if vt == text_vt && p_name == 0x428D_3E17 {
                        let t = read_text(w);
                        if !t.is_empty() {
                            if name == 0x09F0_5251 {
                                snap.center_title = t;
                            } else if name == 0x8606_E983 {
                                snap.center_subtitle = t;
                            }
                        }
                    } else if vt == text_vt && p_name == 0x350D_59FD && name == 0x036E_9394 {
                        let r = read_rect(w);
                        let nx = (r[0] + r[2] * 0.5) / rw;
                        let ny = (r[1] + r[3] * 0.5) / rh;
                        if nx < 0.25 && ny > 0.80 {
                            let t = read_text(w);
                            if !t.is_empty() {
                                med_candidates.push((r[0], t));
                            }
                        }
                    } else if vt == image_vt && name != 0xBC32_6DFD {
                        let r = read_rect(w);
                        let nx = (r[0] + r[2] * 0.5) / rw;
                        let ny = (r[1] + r[3] * 0.5) / rh;
                        let has_tex = unsafe { mem.read_val::<u64>(w + 0x178) }.unwrap_or(0) != 0;
                        if has_tex && nx < 0.25 && ny > 0.80 && r[2] >= 24.0 && r[3] >= 24.0 {
                            med_icon_candidates.push((r[0], w));
                        }
                    }
                }

                if !is_weapon_quick_select_scene(radio_carousel_visible, slot_cards.len()) {
                    snap = QuickSelectSnapshot::default();
                    break;
                }
                snap.open = true;
                snap.scene = scene;

                // Active tab: if the dark inactive pill sits on the left (`WEAPONS`), `ITEMS` is active.
                if let Some(pill_cx) = inactive_tab_pill_x {
                    snap.tab = if pill_cx < rw * 0.5 {
                        QuickSelectTab::Items
                    } else {
                        QuickSelectTab::Weapons
                    };
                }

                // Read each discovered radial slot (stride = 63 widgets/slot) into its true sector.
                let mut slot_ranges: Vec<(usize, usize)> = Vec::with_capacity(slot_cards.len());
                let mut slot_focus_candidates: Vec<(usize, bool, bool, Option<usize>, bool)> = Vec::with_capacity(slot_cards.len());
                for (i_card, &(start, sector)) in slot_cards.iter().enumerate() {
                    let next_bound = slot_cards
                        .get(i_card + 1)
                        .map(|&(idx, _)| idx)
                        .unwrap_or(start + 63);
                    let end = (start + 63).min(next_bound).min(node_count);
                    slot_ranges.push((start, end));

                    let mut value_texts: Vec<String> = Vec::new();
                    let mut cycle_texts: Vec<String> = Vec::new();
                    let mut icon_node_ptr: usize = 0;
                    let mut icon_texture = 0;
                    let mut occupied = false;
                    let mut has_badge = false;
                    let mut is_selected = false;
                    for idx in start..end {
                        let Some(w) = (unsafe { mem.read_val::<usize>(nodes_arr + idx * 8) })
                            .filter(|&p| p >= 0x10000)
                        else {
                            continue;
                        };
                        let vis = chain_visible(w, root_ctx, root_node);
                        let vt = unsafe { mem.read_val::<usize>(w) }.unwrap_or(0);
                        let name = unsafe { mem.read_val::<u32>(w + 0x134) }.unwrap_or(0);
                        let parent = unsafe { mem.read_val::<usize>(w + 0x70) }.unwrap_or(0);
                        let p_name = if parent >= 0x10000 {
                            unsafe { mem.read_val::<u32>(parent + 0x134) }.unwrap_or(0)
                        } else {
                            0
                        };
                        if vt == text_vt && p_name == 0x2066_D0BD {
                            let t = read_text(w);
                            if !t.is_empty() {
                                cycle_texts.push(t);
                            }
                            if vis {
                                is_selected = true;
                            }
                            continue;
                        }
                        if !vis {
                            continue;
                        }
                        if vt == image_vt {
                            let texture = unsafe { mem.read_val::<u64>(w + 0x178) }.unwrap_or(0);
                            if name == 0xFDFA_48E7 && texture != 0 {
                                icon_texture = texture;
                                occupied = true;
                                icon_node_ptr = w;
                            } else if name == 0xB524_15FE && texture != 0 {
                                has_badge = true;
                            }
                        } else if vt == text_vt {
                            let t = read_text(w);
                            if !t.is_empty() {
                                value_texts.push(t);
                            }
                        }
                    }
                    let val_str = if value_texts.len() == 2
                        && value_texts[0].chars().all(|c| c.is_ascii_digit())
                        && value_texts[1].chars().all(|c| c.is_ascii_digit())
                    {
                        format!("{} / {}", value_texts[0], value_texts[1])
                    } else {
                        value_texts.join(" ")
                    };
                    if !val_str.is_empty() {
                        occupied = true;
                    }
                    let cyc_str = cycle_texts.concat();
                    let (cycle_index, cycle_total) = if occupied {
                        let raw = cyc_str.trim();
                        if let Some((a, b)) = raw.split_once('/')
                            && let (Ok(ai), Ok(bi)) = (a.trim().parse::<u32>(), b.trim().parse::<u32>())
                            && (1..=bi).contains(&ai)
                        {
                            (ai, bi)
                        } else {
                            (0, 0)
                        }
                    } else {
                        (0, 0)
                    };
                    let sublabel = match (val_str.is_empty(), cycle_total > 1) {
                        (false, true) => format!("{val_str}  ({cycle_index} / {cycle_total})"),
                        (false, false) => val_str,
                        (true, true) => format!("({cycle_index} / {cycle_total})"),
                        (true, false) => String::new(),
                    };
                    let card_img =
                        unsafe { mem.read_val::<usize>(nodes_arr + start * 8) }.unwrap_or(0);
                    let card_parent = if card_img >= 0x10000 {
                        unsafe { mem.read_val::<usize>(card_img + 0x70) }.unwrap_or(0)
                    } else {
                        0
                    };
                    let node_ptr = if card_parent >= 0x10000 {
                        card_parent
                    } else {
                        card_img
                    };
                    let count_text = value_texts
                        .first()
                        .filter(|s| s.chars().all(|c| c.is_ascii_digit()))
                        .cloned()
                        .unwrap_or_default();
                    // ABI verified 0x14230afe0: focus behavior +41 is updated
                    // before notification. A single-item card has no cycle text.
                    // Record parent separately so a shared ancestor can never poison all 8 slots.
                    let focused = |node| matches!(tab_focus(mem, base, node), Some([_, 1]));
                    let parent_ptr = diagnostic_ptr(mem, node_ptr + 0x70);
                    let self_focused = focused(node_ptr);
                    let parent_focused = parent_ptr.is_some_and(focused);
                    slot_focus_candidates.push((sector, is_selected, self_focused, parent_ptr, parent_focused));
                    snap.slots[sector] = QuickSelectSlot {
                        node_ptr,
                        icon_node_ptr,
                        icon_texture,
                        occupied,
                        has_badge,
                        sublabel,
                        count_text,
                        cycle_index,
                        cycle_total,
                        ..Default::default()
                    };
                }
                let mut selection_evidence = 0u8;
                for &(sector, is_selected, self_focused, parent_ptr, parent_focused) in &slot_focus_candidates {
                    let unique_parent_focus = parent_focused
                        && parent_ptr.is_some_and(|p| {
                            slot_focus_candidates
                                .iter()
                                .filter(|c| c.3 == Some(p))
                                .count()
                                == 1
                        });
                    if is_selected || self_focused || unique_parent_focus {
                        selection_evidence |= 1 << sector;
                    }
                }
                saved_center_title = snap.center_title.clone();
                saved_center_subtitle = snap.center_subtitle.clone();
                snap.bind_selection(selection_evidence);
                // Bottom-left Medicine quick-use cards sorted left-to-right ([F], [G]).
                med_candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
                med_icon_candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (m_idx, (_, qty_text)) in med_candidates.into_iter().take(2).enumerate() {
                    let icon_node_ptr = med_icon_candidates
                        .get(m_idx)
                        .map(|&(_, p)| p)
                        .unwrap_or(0);
                    snap.medicine[m_idx] = QuickSelectMedicine {
                        present: true,
                        qty_text,
                        icon_node_ptr,
                    };
                }

                // Collect weapon stats and bottom prompt texts outside the discovered slot blocks.
                for idx in 0..node_count {
                    if slot_ranges.iter().any(|&(s, e)| idx >= s && idx < e) {
                        continue;
                    }
                    let Some(w) = (unsafe { mem.read_val::<usize>(nodes_arr + idx * 8) })
                        .filter(|&p| p >= 0x10000)
                    else {
                        continue;
                    };
                    if unsafe { mem.read_val::<usize>(w) }.unwrap_or(0) != text_vt {
                        continue;
                    }
                    if !chain_visible(w, root_ctx, root_node) {
                        continue;
                    }
                    let t = read_text(w);
                    if t.is_empty() {
                        continue;
                    }
                    let r = read_rect(w);
                    let nx = (r[0] + r[2] * 0.5) / rw;
                    let ny = (r[1] + r[3] * 0.5) / rh;
                    if ny > 0.88 && (0.25..=0.72).contains(&nx) {
                        if snap.prompts.len() < 6 {
                            snap.prompts.push(t);
                        }
                    } else if nx > 0.72 && ny > 0.58 && snap.stats_lines.len() < 8 {
                        snap.stats_lines.push(t);
                    }
                }
                break;
            }
        }

        // ABI verified 0x144d9dab0: (lock_ptr) -> void.
        if !release_native_lock(mem, base, lock_addr) {
            return QuickSelectSnapshot::default();
        }
        // Prefer the authoritative FocusController query outside the fwuiManager lock
        // so single-item and empty wedges always reflect live native focus.
        if snap.open
            && let Some(fc_idx) = self.quick_select_focused_slot(mem, base, &snap.slots)
            && snap.selected_slot != Some(fc_idx)
        {
            if let Some(prev) = snap.selected_slot {
                snap.slots[prev].item_name.clear();
                snap.slots[prev].subtitle.clear();
            }
            snap.center_title = saved_center_title;
            snap.center_subtitle = saved_center_subtitle;
            snap.bind_selection(1 << fc_idx);
        }
        for slot in &mut snap.slots {
            slot.can_accept = false;
        }
        if let Some(index) = snap.selected_slot {
            let slot = &mut snap.slots[index];
            let node = slot.node_ptr;
            slot.can_accept = Self::is_action_enabled(mem, ACTION_WHEEL_USE)
                || with_fwui_manager(mem, base, |_| {
                    find_row_accept(mem, node, 0, &mut 0, &|comp| {
                        accept_gate(mem, comp).computed_stock_gate.then_some(())
                    })
                }).is_some();
        }
        // Localized tab/slot markers affect activation. On a cold cache, resolve
        // hashes outside the lock and take one fresh snapshot without retaining nodes.
        if labels.is_none() && !missing_labels.is_empty() {
            let resolved: HashMap<_, _> = missing_labels.into_iter().filter_map(|key| {
                resolve_localized_text(mem, key).map(|text| (key, text))
            }).collect();
            if !resolved.is_empty() {
                return self.quick_select_snapshot(mem, Some(&resolved));
            }
        }
        snap
    }

    /// Custom rendering needs suppression, transform and restoration hooks together.
    pub fn quick_select_ready(&self) -> bool {
        [&ORIG_UPDATE_COLOR, &ORIG_SYNC_TRANSFORM, &ORIG_SCENE_TREE]
            .into_iter()
            .all(|hook| hook.load(Ordering::Acquire) != 0)
    }

    /// ABI verified 0x5229570/0x52295a0: HUD visibility, substate and active state.
    pub fn read_quick_select_header(&self, mem: Memory) -> Option<u32> {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return None;
        }
        let Some(hud_mgr) =
            (unsafe { mem.read_val::<usize>(base + RVA_UI_HUD_MGR) }).filter(|&p| is_canonical_ptr(p))
        else {
            return None;
        };
        let entries = diagnostic_ptr(mem, hud_mgr + 0x20)?;
        let count = unsafe { mem.read_val::<u16>(hud_mgr + 0x28) }.unwrap_or(0) as usize;
        if !(1..=4096).contains(&count) {
            return None;
        }
        let (mut lo, mut hi) = (0usize, count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let entry = entries + mid * 16;
            let h = unsafe { mem.read_val::<u32>(entry) }?;
            if h < HUD_QUICK_SELECT_HASH {
                lo = mid + 1;
            } else if h > HUD_QUICK_SELECT_HASH {
                hi = mid;
            } else {
                if let Some(comp) =
                    (unsafe { mem.read_val::<usize>(entry + 8) }).filter(|&p| is_canonical_ptr(p))
                {
                    let state = unsafe { mem.read_val::<u8>(comp + 0x3A) }?;
                    let sub = unsafe { mem.read_val::<u16>(comp + 0x38) }?;
                    let vis = unsafe { mem.read_val::<u32>(comp + 0x34) }?;
                    if state != 2 || sub != 0 || (vis & 2 == 0 && vis & 1 != 0) {
                        return None;
                    }
                    // ABI verified 0x2307af0/0x4df8430/0x1a03f20: embedded controller.
                    let controller = comp + 0x18;
                    if diagnostic_ptr(mem, comp)? != base + 0x61b0250
                        || diagnostic_ptr(mem, controller)? != base + 0x61a9af0
                    {
                        return None;
                    }
                    // ABI verified 0x131c350/0x2307b45: the top stack entry owns the active page.
                    let stack = diagnostic_ptr(mem, controller + 8)?;
                    let top = unsafe { mem.read_val::<u32>(stack + 4) }?.checked_sub(1)?;
                    let pages = diagnostic_ptr(mem, stack + 8)?;
                    let page = diagnostic_ptr(mem, pages + top as usize * 8)?;
                    return unsafe { mem.read_val::<u32>(page + 8) };
                }
                break;
            }
        }
        None
    }

    pub fn read_vehicle_menu_snapshot(&self, mem: Memory, generation: u64) -> Option<VehicleMenuSnapshot> {
        let page = self.read_quick_select_header(mem)?;
        if !matches!(page, vehicle_menu::MAIN_PAGE | vehicle_menu::EPISODES_PAGE) {
            return None;
        }
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return None;
        }
        let mgr = diagnostic_ptr(mem, base + FWUI_MANAGER_RVA)?;
        let lock = (mgr + FWUI_MGR_LOCK_OFF) as u64;
        // ABI verified 0x140004b40: (lock_ptr) -> void.
        unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock]) }.ok()?;
        let scene = collect_vehicle_scene(mem, base, mgr);
        // ABI verified 0x144d9dab0: (lock_ptr) -> void.
        release_native_lock(mem, base, lock).then_some(())?;
        let (mut scene, localized) = scene?;
        // Text bank resolution can take a separate lock. Never nest it under the scene lock.
        for (i, hash) in localized {
            scene.widgets[i].text = resolve_localized_text(mem, hash).unwrap_or_default();
        }
        if self.read_quick_select_header(mem)? != page {
            return None;
        }
        scene.extract(page, generation)
    }

    /// Diagnostics are opt-in. Keep the last open dump without serializing gameplay ticks.
    pub fn capture_open_quick_select(&self, snap: &serde_json::Value) {
        if snap["hud_shown"] != true || snap["active_page_hash"] == "0x8d96deb4" {
            return;
        }
        if snap.get("visible_texts_count").and_then(|v| v.as_u64()).unwrap_or(0) > 0
            && let Ok(mut g) = LAST_OPEN_QUICK_SELECT.lock()
        {
            *g = Some(snap.clone());
        }
    }

    /// Returns the most recently captured open-wheel snapshot, if any.
    pub fn last_open_quick_select(&self) -> Option<serde_json::Value> {
        LAST_OPEN_QUICK_SELECT.lock().ok().and_then(|g| g.clone())
    }

    /// Read-only diagnostic dump of the live `HUD_QUICK_SELECT` (`0x2c790e9c`) `fwui` widget tree
    /// and `UI_HUD_MGR` open state for 1:1 Weapon/Item/Trunk Wheel ViewModel mapping.
    pub fn dump_quick_select(&self, mem: Memory) -> serde_json::Value {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return serde_json::json!({ "error": "no_game_base" });
        }

        // 1. Read UI_HUD_MGR (0x0999_ABD8) entry for HUD_QUICK_SELECT (0x2c790e9c).
        let mut hud_shown = false;
        let mut active_page_hash = None;
        let mut xmenu_components = Vec::new();
        let mut component_bytes = 2;
        let mut station_images = Vec::new();
        let mut radio_viewports = Vec::new();
        let mut all_lists = Vec::new();
        let mut list_children = Vec::new();
        let mut comp_vtbl_28_rva = None;
        let mut controller_vtbl_rva = None;
        let mut controller_fallback_page = None;
        let mut page_stack_hashes = Vec::new();
        let mut comp_sub = 0;
        let mut comp_vtbl_rva: usize = 0;
        let mut comp_state: u8 = 0;
        let mut comp_vis: u32 = 0;
        if let Some(hud_mgr) = (unsafe { mem.read_val::<usize>(base + RVA_UI_HUD_MGR) })
            .filter(|&p| is_canonical_ptr(p))
        {
            let entries = unsafe { mem.read_val::<usize>(hud_mgr + 0x20) }.unwrap_or(0);
            let count = unsafe { mem.read_val::<u16>(hud_mgr + 0x28) }.unwrap_or(0) as usize;
            if entries >= 0x10000 && (1..=4096).contains(&count) {
                let (mut lo, mut hi) = (0usize, count);
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    let entry = entries + mid * 16;
                    let h = unsafe { mem.read_val::<u32>(entry) }.unwrap_or(0);
                    if h < HUD_QUICK_SELECT_HASH {
                        lo = mid + 1;
                    } else if h > HUD_QUICK_SELECT_HASH {
                        hi = mid;
                    } else {
                        if let Some(comp) = (unsafe { mem.read_val::<usize>(entry + 8) })
                            .filter(|&p| is_canonical_ptr(p))
                        {
                            let vt = unsafe { mem.read_val::<usize>(comp) }.unwrap_or(0);
                            comp_vtbl_rva = vt.saturating_sub(base);
                            // ABI verified 0x2307af0/0x4df8430: app vtable +0x28 returns embedded controller at +0x18.
                            if is_canonical_ptr(vt) {
                                comp_vtbl_28_rva = diagnostic_ptr(mem, vt + 0x28)
                                    .and_then(|v| v.checked_sub(base));
                            }
                            if comp_vtbl_28_rva == Some(0x4df8430) {
                                let controller = comp + 0x18;
                                controller_vtbl_rva = diagnostic_ptr(mem, controller)
                                    .and_then(|v| v.checked_sub(base));
                                // ABI verified 0x6affb0/0x2307af0/0x131c350: stack of page pointers, fallback +0x18.
                                controller_fallback_page = unsafe { mem.read_val::<u32>(controller + 0x18) };
                                if let Some(stack) = diagnostic_ptr(mem, controller + 8)
                                    && let Some(count) = unsafe { mem.read_val::<u32>(stack + 4) }
                                    && let Some(entries) = diagnostic_ptr(mem, stack + 8)
                                {
                                    // Preserve the top page even when the stack exceeds the dump cap.
                                    for idx in count.saturating_sub(16)..count {
                                        active_page_hash = diagnostic_ptr(mem, entries + idx as usize * 8)
                                            .and_then(|page| unsafe { mem.read_val::<u32>(page + 8) });
                                        page_stack_hashes.push(active_page_hash.map(|h| format!("{h:#010x}")));
                                    }
                                }
                            }
                            // ABI verified 0x5229570/0x52295a0: controller visibility +0x1c, sub +0x20, state +0x22.
                            comp_state = unsafe { mem.read_val::<u8>(comp + 0x3A) }.unwrap_or(0);
                            comp_sub = unsafe { mem.read_val::<u16>(comp + 0x38) }.unwrap_or(0);
                            comp_vis = unsafe { mem.read_val::<u32>(comp + 0x34) }.unwrap_or(0);
                            hud_shown = comp_state == 2
                                && comp_sub == 0
                                && (comp_vis & 2 != 0 || comp_vis & 1 == 0);
                        }
                        break;
                    }
                }
            }
        }

        // 2. Walk HUD_QUICK_SELECT scene inside FWUI_MANAGER (0x0999_ABA0).
        let Some(mgr) = (unsafe { mem.read_val::<usize>(base + FWUI_MANAGER_RVA) })
            .filter(|&p| is_canonical_ptr(p))
        else {
            return serde_json::json!({ "hud_shown": hud_shown, "error": "no_fwui_mgr" });
        };
        let lock_addr = (mgr + FWUI_MGR_LOCK_OFF) as u64;
        // ABI verified 0x140004b40: (lock_ptr) -> void.
        if unsafe { mem.call_win64(base + FN_LOCK_ACQUIRE_RVA, &[lock_addr]) }.is_err() {
            return serde_json::json!({ "hud_shown": hud_shown, "error": "lock_failed" });
        }

        let mut scene_nodes_total = 0usize;
        let mut visible_texts = Vec::new();
        let mut visible_images = Vec::new();
        let mut visible_lists = Vec::new();
        let mut root_rect = [0.0_f32; 4];

        let scene_count = unsafe { mem.read_val::<u32>(mgr + FWUI_MGR_SCENE_COUNT_OFF) }
            .unwrap_or(0)
            .min(32) as usize;
        let scenes_arr =
            unsafe { mem.read_val::<usize>(mgr + FWUI_MGR_SCENES_ARR_OFF) }.unwrap_or(0);

        let chain_visible = |mut w: usize, root: usize| -> bool {
            for _ in 0..64 {
                if unsafe { mem.read_val::<u8>(w + 0x155) } != Some(1) {
                    return false;
                }
                if w == root {
                    return true;
                }
                let Some(parent) = (unsafe { mem.read_val::<usize>(w + 0x70) })
                    .filter(|&p| is_canonical_ptr(p))
                else {
                    return false;
                };
                w = parent;
            }
            false
        };

        let read_rect = |w: usize| -> [f32; 4] {
            let mut raw = [0u8; 16];
            if mem.read(w + 0x118, &mut raw) {
                let f0 = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                let f1 = f32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
                let f2 = f32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
                let f3 = f32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
                [f2, f3, f0, f1] // [x, y, w, h]
            } else {
                [0.0; 4]
            }
        };

        let read_cstr = |ptr: usize| -> String {
            if ptr < 0x10000 {
                return String::new();
            }
            let mut buf = [0u8; 160];
            if !mem.read(ptr, &mut buf) {
                return String::new();
            }
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            String::from_utf8_lossy(&buf[..end]).into_owned()
        };

        if scenes_arr >= 0x10000 {
            for s_idx in 0..scene_count {
                let Some(scene) = (unsafe { mem.read_val::<usize>(scenes_arr + s_idx * 8) })
                    .filter(|&p| is_canonical_ptr(p))
                else {
                    continue;
                };
                let node_count = unsafe { mem.read_val::<u32>(scene + FWUI_SCENE_NODE_COUNT_OFF) }
                    .unwrap_or(0)
                    .min(4096) as usize;
                let nodes_arr =
                    unsafe { mem.read_val::<usize>(scene + FWUI_SCENE_NODES_ARR_OFF) }.unwrap_or(0);
                if node_count == 0 || nodes_arr < 0x10000 {
                    continue;
                }
                let Some(root_node) =
                    (unsafe { mem.read_val::<usize>(nodes_arr) }).filter(|&p| is_canonical_ptr(p))
                else {
                    continue;
                };
                if unsafe { mem.read_val::<u32>(root_node + 0x80) } != Some(HUD_QUICK_SELECT_HASH) {
                    continue;
                }

                scene_nodes_total = node_count;
                let node_indices: std::collections::HashMap<_, _> = (0..node_count)
                    .filter_map(|i| pause_ptr(mem, nodes_arr + i * 8).map(|w| (w, i)))
                    .collect();
                let root_ctx = scene + 0x18;
                root_rect = read_rect(root_ctx);

                let text_vt = base + RVA_FWUI_TEXT_VT;
                let image_vt = base + RVA_FWUI_IMAGE_VT;
                let list_vt = base + RVA_FWUI_LIST_VT;
                let viewport_vt = base + RVA_RADIO_VIEWPORT_VT;
                let carousel_name = 0x01D5_B133;

                for i in 0..node_count {
                    let Some(w) = (unsafe { mem.read_val::<usize>(nodes_arr + i * 8) })
                        .filter(|&p| is_canonical_ptr(p))
                    else {
                        continue;
                    };
                    if unsafe { mem.read_val::<u32>(w + 0x80) } != Some(HUD_QUICK_SELECT_HASH) {
                        continue;
                    }
                    let vt = unsafe { mem.read_val::<usize>(w) }.unwrap_or(0);
                    let vis = chain_visible(w, root_ctx) || chain_visible(w, root_node);
                    let name = unsafe { mem.read_val::<u32>(w + 0x134) }.unwrap_or(0);
                    if list_children.len() < 128 && let Some(parent) = diagnostic_ptr(mem, w + 0x70)
                        && (diagnostic_ptr(mem, parent) == Some(list_vt)
                            || vt == base + VT_FWUI_LIST_ITEM_RVA)
                    {
                        list_children.push(serde_json::json!({
                            "node": format!("{w:#x}"), "parent": format!("{parent:#x}"),
                            "child_pos": quick_select_position(mem, w),
                            "typed_index": read_typed_data_index(mem, base, w),
                            "published_index": null,
                        }));
                    }
                    if matches!(name, 0xa43d_a9d0 | 0x7207_4564 | 0x7f74_e03f | 0x01d5_b133
                        | 0x7757_a19b | 0x6fe9_db26 | 0x5f79_9f7e) || (vis && name == 0xadc9_6cb3)
                    {
                        let entry = serde_json::json!({
                            "hash": format!("{name:#010x}"), "index": i, "visible": vis,
                            "node": format!("{w:#x}"), "child_pos": quick_select_position(mem, w),
                            "typed_index": read_typed_data_index(mem, base, w),
                            "vt": pause_component_rvas(mem, w)
                        });
                        let size = entry.to_string().len() + 1;
                        if component_bytes + size < 4096 {
                            component_bytes += size;
                            xmenu_components.push(entry);
                        }
                    }
                    let parent = diagnostic_ptr(mem, w + 0x70).unwrap_or(0);
                    let p_name = if parent >= 0x10000 {
                        unsafe { mem.read_val::<u32>(parent + 0x134) }.unwrap_or(0)
                    } else {
                        0
                    };
                    let gp = if parent >= 0x10000 {
                        diagnostic_ptr(mem, parent + 0x70).unwrap_or(0)
                    } else {
                        0
                    };
                    let gp_name = if gp >= 0x10000 {
                        unsafe { mem.read_val::<u32>(gp + 0x134) }.unwrap_or(0)
                    } else {
                        0
                    };

                    if vt == text_vt {
                        let txt_ptr = unsafe { mem.read_val::<usize>(w + 0x190) }.unwrap_or(0);
                        let mut txt = read_cstr(txt_ptr);
                        // ABI verified 0x140b853c0: fwuiText localized GXT2 key hash at +0x198.
                        let loc_hash = unsafe { mem.read_val::<u32>(w + 0x198) }.unwrap_or(0);
                        if txt.is_empty() && loc_hash != 0 {
                            txt = resolve_localized_text(mem, loc_hash)
                                .unwrap_or_else(|| format!("#{loc_hash:#010x}"));
                        }
                        if (vis || !txt.is_empty()) && visible_texts.len() < 240 {
                            let r = read_rect(w);
                            visible_texts.push(serde_json::json!({
                                "i": i,
                                "vis": vis,
                                "name": format!("{name:#010x}"),
                                "p": format!("{p_name:#010x}"),
                                "gp": format!("{gp_name:#010x}"),
                                "rect": [r[0].round(), r[1].round(), r[2].round(), r[3].round()],
                                "text": txt,
                            }));
                        }
                    } else if vt == image_vt {
                        // ABI verified 0x619dba0: fwuiImage resource at +0x178. Preserve trailing raw words for diagnostics.
                        let tex = unsafe { mem.read_val::<u64>(w + 0x178) }.unwrap_or(0);
                        let station = name == 0xFDFA_48E7;
                        let mut ancestors = Vec::new();
                        let mut under_radio_carousel = false;
                        let mut under_generic_list = false;
                        let mut ancestor = parent;
                        for _ in 0..8 {
                            if !is_canonical_ptr(ancestor) {
                                break;
                            }
                            let hash = unsafe { mem.read_val::<u32>(ancestor + 0x134) }.unwrap_or(0);
                            let vt = diagnostic_ptr(mem, ancestor).unwrap_or(0);
                            under_radio_carousel |= hash == carousel_name || vt == viewport_vt;
                            under_generic_list |= vt == list_vt;
                            if ancestors.len() < 4 {
                                ancestors.push((ancestor, hash, vt));
                            }
                            let Some(next) = diagnostic_ptr(mem, ancestor + 0x70) else { break };
                            ancestor = next;
                        }
                        if station || under_radio_carousel {
                            let ancestry: Vec<_> = ancestors.into_iter().map(|(p, hash, vt)| {
                                serde_json::json!({
                                    "i": node_indices.get(&p), "name": format!("{hash:#010x}"),
                                    "vt_rva": vt.checked_sub(base).map(|v| format!("{v:#x}")),
                                    "vis": chain_visible(p, root_ctx) || chain_visible(p, root_node),
                                    "rect": read_rect(p),
                                })
                            }).collect();
                            let parent_child_index = quick_select_position(mem, w);
                            let typed_index = read_typed_data_index(mem, base, w);
                            // ABI verified 0x22ca513/0x22ca536/0x22ca53d: +198 qword, +190 dword, +188 qword.
                            let img_188 = unsafe { mem.read_val::<u64>(w + 0x188) };
                            let img_190 = unsafe { mem.read_val::<u32>(w + 0x190) };
                            let img_198 = unsafe { mem.read_val::<u64>(w + 0x198) };
                            station_images.push(serde_json::json!({
                                "name_hash": format!("{name:#010x}"), "visible": vis,
                                "tex_key": format!("{tex:#x}"), "parent_index": node_indices.get(&parent),
                                "child_index": i, "i": i, "rect": read_rect(w),
                                "under_radio_carousel": under_radio_carousel,
                                "under_generic_list": under_generic_list,
                                "ancestry": ancestry,
                                "parent_child_index": parent_child_index,
                                "node": format!("{w:#x}"), "child_pos": parent_child_index,
                                "typed_index": typed_index, "cell_typed_index": typed_index,
                                "img_188": img_188.map(|v| format!("{v:#x}")),
                                "img_190": img_190.map(|v| format!("{v:#x}")),
                                "img_198": img_198.map(|v| format!("{v:#x}")),
                            }));
                        }
                        if vis && visible_images.len() < 80 {
                            let r = read_rect(w);
                            visible_images.push(serde_json::json!({
                                "i": i,
                                "name": format!("{name:#010x}"),
                                "p": format!("{p_name:#010x}"),
                                "rect": [r[0].round(), r[1].round(), r[2].round(), r[3].round()],
                                "has_tex": tex != 0,
                                "tex_key": format!("{tex:#x}"),
                                "station_image": station,
                            }));
                        }
                    } else if vt == viewport_vt {
                        radio_viewports.push(serde_json::json!({
                            "i": i, "name": format!("{name:#010x}"), "vis": vis,
                            "rect": read_rect(w), "p": format!("{p_name:#010x}"),
                        }));
                    } else if vt == list_vt && (vis || name == carousel_name) {
                        let cnt = unsafe { mem.read_val::<u32>(w + 0x1C4) }.unwrap_or(0);
                        let r = read_rect(w);
                        all_lists.push(serde_json::json!({
                            "i": i, "name": format!("{name:#010x}"), "p": format!("{p_name:#010x}"),
                            "vis": vis, "count": cnt, "rect": r,
                        }));
                        if !vis || visible_lists.len() >= 32 {
                            continue;
                        }
                        visible_lists.push(serde_json::json!({
                            "i": i,
                            "name": format!("{name:#010x}"),
                            "p": format!("{p_name:#010x}"),
                            "count": cnt,
                            "rect": [r[0].round(), r[1].round(), r[2].round(), r[3].round()],
                        }));
                    }
                }
                break;
            }
        }

        // ABI verified 0x144d9dab0: (lock_ptr) -> void.
        release_native_lock(mem, base, lock_addr);
        serde_json::json!({
            "hud_shown": hud_shown,
            "active_page_hash": active_page_hash.map(|hash| format!("{hash:#010x}")),
            "xmenu_components": xmenu_components,
            "station_images": station_images,
            "radio_viewports": radio_viewports,
            "all_lists": all_lists,
            "list_children": list_children,
            "comp_vtbl_28_rva": comp_vtbl_28_rva.map(|v| format!("{v:#x}")),
            "controller_vtbl_rva": controller_vtbl_rva.map(|v| format!("{v:#x}")),
            "controller_fallback_page": controller_fallback_page.map(|h| format!("{h:#010x}")),
            "comp_sub": comp_sub,
            "page_stack_hashes": page_stack_hashes,
            "comp_vtbl_rva": format!("{comp_vtbl_rva:#x}"),
            "comp_state": comp_state,
            "comp_vis": format!("{comp_vis:#x}"),
            "scene_nodes": scene_nodes_total,
            "root_rect": root_rect,
            "visible_texts_count": visible_texts.len(),
            "visible_texts": visible_texts,
            "visible_images_count": visible_images.len(),
            "visible_images": visible_images,
            "visible_lists": visible_lists,
        })
    }

    pub fn has_minimap_node(&self) -> bool {
        MINIMAP_NODE_PTR.load(Ordering::Acquire) >= 0x10000
            && MINIMAP_WRAPPER_PTR.load(Ordering::Acquire) >= 0x10000
    }

    pub fn dirty_all(&self, mem: Memory) {
        let base = GAME_BASE.load(Ordering::Acquire);
        if base == 0 {
            return;
        }
        // Only flag movie wrappers (safe single-byte write) and queue UI-thread scene dirtying!
        for i in 0..MOVIE_SLOTS {
            let Some(wrapper) =
                (unsafe { mem.read_val::<usize>(base + MOVIE_TABLE_RVA + i * MOVIE_REC) })
            else {
                continue;
            };
            if wrapper < 0x10000
                || unsafe { mem.read_val::<usize>(wrapper) } != Some(base + WRAPPER_VT_RVA)
            {
                continue;
            }
            if let Some(cur) = unsafe { mem.read_val::<u8>(wrapper + 0xCC) } {
                let _ = unsafe { mem.write(wrapper + 0xCC, &[cur | 0x40]) };
            }
        }
        if !self.has_minimap_node() {
            let _ = self.discover_minimap_node(mem);
        }
        PENDING_MINIMAP_DIRTY.store(true, Ordering::Release);
        HUD_RESTORE.request();
        if SETTINGS_PAGE_PTR.load(Ordering::Acquire) != 0 {
            PENDING_SETTINGS_DIRTY.store(true, Ordering::Release);
        }
        if PAUSE_PAGE_PTR.load(Ordering::Acquire) != 0 {
            PENDING_PAUSE_VIS_SYNC.store(true, Ordering::Release);
        }
    }

    pub fn discovered_movies(&self) -> Vec<u32> {
        DISCOVERED_MOVIES
            .lock()
            .map(|l| l.clone())
            .unwrap_or_default()
    }

    /// Script thread only. Stationary nodes can be discovered after their last color
    /// update. Read the actual computed alpha under the scene lock, even at boot.
    pub fn refresh_minimap_alpha(&self, mem: Memory) {
        let base = GAME_BASE.load(Ordering::Acquire);
        let node = MINIMAP_NODE_PTR.load(Ordering::Acquire);
        if base == 0 || node < 0x10000 {
            return;
        }
        if !MINIMAP_ALPHA_DIRTY.swap(false, Ordering::AcqRel)
            && MINIMAP_VISIBLE_ALPHA.load(Ordering::Acquire) > 12
        {
            return;
        }
        let alpha = with_fwui_manager(mem, base, |_| {
            // ABI verified 0x1833c20: fwuiMinimap vtable at +0, viewport target at +0x2c8.
            if read_usize(node).and_then(rva_if_image) != Some(VT_FWUI_MINIMAP_RVA) {
                return None;
            }
            let target = minimap_target(node);
            MINIMAP_TARGET_PTR.store(target, Ordering::Release);
            if target >= 0x10000 && !minimap_visible(target) {
                return None;
            }
            let wrapper = match_ancestor(node, minimap_move_target(), 0).filter(|&p| p != node);
            // Separate target visibility from geometry validity so a hidden/collapsed target
            // always suppresses alpha, and verify live vtable/parent ownership before color().
            let live_target = (target >= 0x10000)
                .then_some(target)
                .filter(|&t| {
                    read_usize(t).and_then(rva_if_image).is_some()
                        && t.checked_add(0x70).and_then(read_usize).is_some_and(|p| p >= 0x10000)
                });
            let mut alpha = 255;
            for p in [Some(node), wrapper, live_target].into_iter().flatten() {
                if !minimap_visible(p) {
                    return None;
                }
                alpha = alpha.min((fwui_node_color(mem, base, p) >> 24) as u8);
            }
            Some(alpha)
        });
        MINIMAP_VISIBLE_ALPHA.store(alpha.unwrap_or(0), Ordering::Release);
    }

    pub fn live_minimap_rect(&self, max_age_ms: u64) -> Option<MinimapLiveRect> {
        let target = MINIMAP_TARGET_PTR.load(Ordering::Acquire);
        let native = sample_native_viewport(target);
        if self.is_any_pause_menu_open() || self.is_map_open()
            || MINIMAP_VISIBLE_ALPHA.load(Ordering::Acquire) <= 12
        {
            return None;
        }
        if target != 0 || minimap_move_target() != 0 || MINIMAP_NODE_PTR.load(Ordering::Acquire) != 0 {
            return sample_minimap_frame(target, native.is_some());
        }
        let (live, seen, _) = (*LAST_MINIMAP_LIVE_RECT.lock().ok()?)?;
        (monotonic_ms().saturating_sub(seen) <= max_age_ms).then_some(live)
    }

    pub fn minimap_diagnostics(&self, hooks: &mut serde_json::Value, expanded: bool) {
        sample_native_viewport(MINIMAP_TARGET_PTR.load(Ordering::Acquire));
        let native = LAST_NATIVE_VIEWPORT.lock().ok().and_then(|v| *v);
        let source = LAST_MINIMAP_LIVE_RECT.lock().ok().and_then(|v| v.map(|r| r.2));
        let stage = |ptr: &AtomicUsize| {
            sample_minimap_node_rect(ptr.load(Ordering::Acquire)).map(|(norm, _)| norm)
        };
        hooks["minimap_sample_source"] = source.into();
        hooks["minimap_wrapper_norm"] = stage(&MINIMAP_WRAPPER_PTR).into();
        hooks["minimap_target_norm"] = stage(&MINIMAP_TARGET_PTR).into();
        hooks["minimap_node_norm"] = stage(&MINIMAP_NODE_PTR).into();
        hooks["minimap_native_viewport_norm"] = native.map(|v| v.0).into();
        hooks["minimap_native_viewport_age_ms"] = native.map(|v| monotonic_ms().saturating_sub(v.1)).into();
        hooks["minimap_visible_alpha"] = MINIMAP_VISIBLE_ALPHA.load(Ordering::Acquire).into();
        hooks["minimap_expanded"] = expanded.into();
    }

    pub fn stats(&self) -> HookStats {
        let last_minimap_rect = LAST_MINIMAP_STAGE_RECT.lock().ok().and_then(|g| *g);
        let live = self.live_minimap_rect(1200);
        HookStats {
            set_viewport_hooked: HANDLE_SET_VIEWPORT.load(Ordering::Acquire) != 0,
            map_vp_hooked: HANDLE_SYNC_TRANSFORM.load(Ordering::Acquire) != 0,
            scene_tree_hooked: HANDLE_SCENE_TREE.load(Ordering::Acquire) != 0,
            scene_tree_calls: SCENE_TREE_CALLS.load(Ordering::Relaxed),
            update_color_hooked: HANDLE_UPDATE_COLOR.load(Ordering::Acquire) != 0,
            page_hooks_installed: HANDLE_PAGE_ATTACH.load(Ordering::Acquire) != 0
                && HANDLE_PAGE_DETACH.load(Ordering::Acquire) != 0,
            text_cache_size: TEXT_CACHE
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(HashMap::len))
                .unwrap_or(0),
            pause_open: PAUSE_PAGE_PTR.load(Ordering::Acquire) != 0,
            pause_root_active: is_pause_root_active_fast(),
            subpage_count: SUBPAGE_COUNT.load(Ordering::Acquire),
            settings_open: SETTINGS_PAGE_PTR.load(Ordering::Acquire) != 0,
            replace_esc_menu: REPLACE_ESC_MENU.load(Ordering::Acquire),
            set_viewport_calls: SET_VIEWPORT_CALLS.load(Ordering::Relaxed),
            set_viewport_modified: SET_VIEWPORT_MODIFIED.load(Ordering::Relaxed),
            map_vp_calls: MAP_VP_CALLS.load(Ordering::Relaxed),
            map_vp_modified: MAP_VP_MODIFIED.load(Ordering::Relaxed),
            minimap_vp_calls: MINIMAP_VP_UPDATE_CALLS.load(Ordering::Relaxed),
            minimap_vp_modified: MINIMAP_VP_UPDATE_MODIFIED.load(Ordering::Relaxed),
            minimap_node: MINIMAP_NODE_PTR.load(Ordering::Acquire),
            minimap_target: MINIMAP_TARGET_PTR.load(Ordering::Acquire),
            minimap_wrapper: MINIMAP_WRAPPER_PTR.load(Ordering::Acquire),
            minimap_scene_idx: MINIMAP_SCENE_IDX.load(Ordering::Acquire),
            hud_vitals_ptr: HUD_VITALS_PTR.load(Ordering::Acquire),
            hud_vitals_bars_ptr: HUD_VITALS_BARS_PTR.load(Ordering::Acquire),
            hud_top_right_ptr: HUD_TOP_RIGHT_PTR.load(Ordering::Acquire),
            hud_weapon_ammo_ptr: HUD_WEAPON_AMMO_PTR.load(Ordering::Acquire),
            hud_money_grid_ptr: HUD_MONEY_GRID_PTR.load(Ordering::Acquire),
            hud_wanted_stars_ptr: HUD_WANTED_STARS_PTR.load(Ordering::Acquire),
            hud_wanted_info_ptr: HUD_WANTED_INFO_PTR.load(Ordering::Acquire),
            hud_minimap_quad_ptr: HUD_MINIMAP_QUAD_PTR.load(Ordering::Acquire),
            hud_calls_ptr: HUD_CALLS_TARGET_PTR.load(Ordering::Acquire),
            hud_sms_count: HUD_SMS_NODES.lock().map(|l| l.len()).unwrap_or(0),
            hud_nodes_modified: HUD_NODES_MODIFIED.load(Ordering::Relaxed),
            radio_level_hooked: RADIO_LEVEL_HOOKED.load(Ordering::Acquire),
            radio_level_calls: RADIO_LEVEL_CALLS.load(Ordering::Relaxed),
            radio_level_last_db: f32::from_bits(RADIO_LEVEL_LAST_DB_BITS.load(Ordering::Relaxed)),
            timecycle_hooked: HANDLE_TIMECYCLE_CHANNEL.load(Ordering::Acquire) != 0,
            timecycle_blocked: TIMECYCLE_BLOCKED.load(Ordering::Relaxed),
            postfx_hooked: HANDLE_ANIMPOSTFX_PLAY.load(Ordering::Acquire) != 0,
            postfx_blocked: POSTFX_BLOCKED.load(Ordering::Relaxed),
            last_postfx_hash: LAST_POSTFX_HASH.load(Ordering::Relaxed),
            recent_postfx: RECENT_POSTFX.lock().map(|l| l.clone()).unwrap_or_default(),
            last_minimap_rect,
            live_minimap_rect: live.map(|r| r.norm),
            live_minimap_expanded: live.is_some_and(|r| r.expanded),
            update_color_calls: UPDATE_COLOR_CALLS.load(Ordering::Relaxed),
            update_color_tinted: UPDATE_COLOR_TINTED.load(Ordering::Relaxed),
            tracked_nodes: TRACKED_NODES.lock().map(|l| l.len()).unwrap_or(0),
            last_settings_vp: LAST_SETTINGS_VP.lock().ok().and_then(|g| *g),
        }
    }

    pub fn uninstall(&self, host: &Host) {
        trace::uninstall(host);
        transitions::uninstall(host);
        self.set_alert_custom_mode(false);
        ALERT_ACTIVE.store(false, Ordering::Release);
        MODULAR_HUD_HIDE_VANILLA.store(false, Ordering::SeqCst);
        SETTINGS_CUSTOM_MODE.store(false, Ordering::SeqCst);
        REPLACE_ESC_MENU.store(false, Ordering::SeqCst);
        HookBridge::set_pause_subdrawer_active(false);
        PAUSE_YIELDING.store(false, Ordering::Release);
        MOD_ENABLED.store(false, Ordering::SeqCst);
        PENDING_PAUSE_VIS_SYNC.store(false, Ordering::Release);
        PENDING_SETTINGS_DIRTY.store(false, Ordering::Release);
        HUD_RESTORE.clear();
        PENDING_MINIMAP_DIRTY.store(false, Ordering::Release);
        self.set_quick_select_owner(QuickSelectOwner::Native);
        PENDING_QUICK_SELECT_DIRTY.store(false, Ordering::Release);
        HIDE_STOCK_PROMPTS_BAR.store(false, Ordering::SeqCst);
        PROMPTS_RESTORE_TICKS.store(0, Ordering::Release);
        PROMPTS_RESTORE.clear();
        WHEEL_SUPPRESS_NATIVE_FX.store(false, Ordering::SeqCst);
        WHEEL_SUPPRESS_BLUR.store(false, Ordering::SeqCst);
        if WHEEL_SCRIPT_TIMESCALE_LOCKED.swap(false, Ordering::AcqRel) {
            let base = GAME_BASE.load(Ordering::Acquire);
            if base != 0 {
                // ABI verified 0x143e957b9 / 0x142226622: ensure unload never leaves script time-scale locked.
                let _ = unsafe { host.memory().write(base + RVA_TIMESCALE_SCRIPT_LOCK, &[0u8]) };
            }
        }
        PAUSE_PAGE_PTR.store(0, Ordering::Release);
        SAVELOAD_PAGE_ACTIVE.store(false, Ordering::Release);
        SAVELOAD_MODE_KNOWN.store(false, Ordering::Release);
        refresh_stage().cancel();
        SAVELOAD_COVERED.store(false, Ordering::Release);
        SAVELOAD_PAGE_PTR.store(0, Ordering::Release);
        set_saveload_vm(None, 0);
        update_saveload_visibility(false);
        PENDING_SAVELOAD_DIRTY.store(false, Ordering::Release);
        LAST_SAVELOAD_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
        HELP_CUSTOM_MODE.store(false, Ordering::Release);
        HELP_PAGE_PTR.store(0, Ordering::Release);
        HELP_PAGE_ACTIVE.store(false, Ordering::Release);
        clear_help_vm(None);
        PENDING_HELP_DIRTY.store(false, Ordering::Release);
        LAST_HELP_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
        PHOTO_PAGE_PTR.store(0, Ordering::Release);
        PHOTO_PAGE_ACTIVE.store(false, Ordering::Release);
        update_photo_visibility(false);
        PENDING_PHOTO_DIRTY.store(false, Ordering::Release);
        LAST_PHOTO_HIDDEN_STATE.store(u32::MAX, Ordering::Release);
        SETTINGS_PAGE_PTR.store(0, Ordering::Release);
        SUBPAGE_COUNT.store(0, Ordering::Release);
        MINIMAP_NODE_PTR.store(0, Ordering::Release);
        MINIMAP_TARGET_PTR.store(0, Ordering::Release);
        MINIMAP_SCENE_PTR.store(0, Ordering::Release);
        HUD_VITALS_PTR.store(0, Ordering::Release);
        HUD_VITALS_SLOT.store(u32::MAX, Ordering::Release);
        HUD_VITALS_BARS_PTR.store(0, Ordering::Release);
        HUD_TOP_RIGHT_PTR.store(0, Ordering::Release);
        HUD_TOP_RIGHT_SLOT.store(u32::MAX, Ordering::Release);
        HUD_WEAPON_AMMO_PTR.store(0, Ordering::Release);
        HUD_MONEY_GRID_PTR.store(0, Ordering::Release);
        HUD_WANTED_STARS_PTR.store(0, Ordering::Release);
        HUD_WANTED_INFO_PTR.store(0, Ordering::Release);
        CUSTOM_WANTED_STARS_ACTIVE.store(true, Ordering::Release);
        HUD_HELP_TIPS_HIDE_BG.store(false, Ordering::Release);
        HUD_BOTTOM_RIGHT_PTR.store(0, Ordering::Release);
        HUD_BOTTOM_RIGHT_SLOT.store(u32::MAX, Ordering::Release);
        HUD_CALLS_TARGET_PTR.store(0, Ordering::Release);
        HUD_CALLS_TARGET_SLOT.store(u32::MAX, Ordering::Release);
        HUD_MINIMAP_QUAD_PTR.store(0, Ordering::Release);
        HUD_MINIMAP_QUAD_SLOT.store(u32::MAX, Ordering::Release);
        MINIMAP_WRAPPER_PTR.store(0, Ordering::Release);
        MINIMAP_WRAPPER_SLOT.store(u32::MAX, Ordering::Release);
        if let Ok(mut g) = HUD_SMS_NODES.lock() {
            g.clear();
        }
        HUD_SMS_MODIFIED.store(false, Ordering::Release);
        RADIO_VOL_OVERRIDE_BITS.store(u32::MAX, Ordering::Release);
        MINIMAP_SCENE_IDX.store(u32::MAX, Ordering::Release);
        MINIMAP_NODE_SLOT.store(u32::MAX, Ordering::Release);
        MINIMAP_TARGET_SLOT.store(u32::MAX, Ordering::Release);
        if let Ok(mut g) = LAST_MINIMAP_STAGE_RECT.lock() {
            *g = None;
        }
        if let Ok(mut g) = MINIMAP_LAYOUT.lock() {
            *g = None;
        }
        if let Ok(mut g) = LAST_NATIVE_VIEWPORT.lock() {
            *g = None;
        }
        if let Ok(mut g) = LAST_MINIMAP_LIVE_RECT.lock() {
            *g = None;
        }
        MINIMAP_VISIBLE_ALPHA.store(0, Ordering::Release);
        let detours = host.hooks();
        for slot in [
            &HANDLE_SET_VIEWPORT,
            &HANDLE_SYNC_TRANSFORM,
            &HANDLE_SCENE_TREE,
            &HANDLE_MINIMAP_UPDATE_VP,
            &HANDLE_UPDATE_COLOR,
            &HANDLE_PAGE_ATTACH,
            &HANDLE_PAGE_DETACH,
            &HANDLE_SAVELOAD_REGISTER,
            &HANDLE_SAVELOAD_SET_MODE,
            &HANDLE_SAVELOAD_SELECT,
            &HANDLE_SAVELOAD_DTOR,
            &HANDLE_HELP_VM_SELECT,
            &HANDLE_HELP_VM_DTOR,
            &HANDLE_TEXT_LOOKUP,
            &HANDLE_SELECT_TAB,
            &HANDLE_TIMECYCLE_CHANNEL,
            &HANDLE_ANIMPOSTFX_PLAY,
        ] {
            let h = slot.swap(0, Ordering::AcqRel);
            if h != 0 {
                detours.remove(h);
            }
        }
        *READER.write().unwrap_or_else(|e| e.into_inner()) = None;
        GAME_BASE.store(0, Ordering::Release);
        RADIO_LEVEL_HOOKED.store(false, Ordering::Release);
        self.installed.store(false, Ordering::Release);
    }
}

fn collect_hud_children_json(
    mem: Memory,
    node: usize,
    depth: u32,
    out: &mut Vec<serde_json::Value>,
) {
    if depth >= 3 || out.len() >= 36 {
        return;
    }
    let nch = unsafe { mem.read_val::<u32>(node + 0x16C) }.unwrap_or(0).min(24) as usize;
    let arr = unsafe { mem.read_val::<usize>(node + 0x170) }.unwrap_or(0);
    if arr < 0x10000 {
        return;
    }
    for i in 0..nch {
        if out.len() >= 36 {
            break;
        }
        let Some(child) = (unsafe { mem.read_val::<usize>(arr + i * 8) })
            .filter(|&p| p >= 0x10000)
        else {
            continue;
        };
        let vt = unsafe { mem.read_val::<usize>(child) }.unwrap_or(0);
        let vt_rva = rva_if_image(vt).unwrap_or(0);
        let vt_f8 = if vt >= 0x10000 {
            unsafe { mem.read_val::<usize>(vt + 0xF8) }
                .and_then(rva_if_image)
                .unwrap_or(0)
        } else {
            0
        };
        let id = unsafe { mem.read_val::<u64>(child + 0x80) }.unwrap_or(0);
        let pos = read_f32_pair(child + 0x120);
        let size = read_f32_pair(child + 0x118);
        let vis = unsafe { mem.read_val::<u8>(child + 0x155) }.unwrap_or(0);
        let sync_ok = node_supports_sync_transform(mem, child);
        let mut lv = 0usize;
        let label = find_fwui_text_label_dfs(mem, child, 0, &mut lv).unwrap_or_default();
        out.push(serde_json::json!({
            "depth": depth + 1,
            "ptr": format!("{child:#x}"),
            "id": format!("{id:#018x}"),
            "vt": format!("{vt_rva:#x}"),
            "vt_f8": format!("{vt_f8:#x}"),
            "pos": pos,
            "size": size,
            "vis": vis,
            "sync_ok": sync_ok,
            "label": label,
        }));
        if depth < 2 {
            collect_hud_children_json(mem, child, depth + 1, out);
        }
    }
}

pub(crate) fn install_checked_chain(
    host: &Host,
    name: &str,
    target: usize,
    detour: usize,
    orig_slot: &AtomicUsize,
    handle_slot: &AtomicU64,
    expected: &[u8],
) {
    if expected.is_empty() || expected.len() > 32 {
        host.log(LogLevel::Warn, &format!("viui: missing {name} prologue, skipping detour"));
        return;
    }
    // Each caller supplies its verified entry, detour and static trampoline slot.
    match unsafe { host.hooks().install_checked(name, target, expected, detour, orig_slot) } {
        Ok(handle) => {
            handle_slot.store(handle, Ordering::Release);
            host.log(LogLevel::Info,
                &format!("viui: chained {name} detour installed (handle={handle})"));
        }
        Err(rc) => host.log(LogLevel::Warn,
            &format!("viui: {name} detour unavailable (rc={rc})")),
    }
}

pub(crate) fn is_weapon_quick_select_scene(
    radio_carousel_visible: bool,
    slot_card_count: usize,
) -> bool {
    !radio_carousel_visible && slot_card_count > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_verified_title_timestamp_is_supported() {
        assert!(is_supported_title_timestamp(1_794_606_036));
        for other in [0, 1_794_606_035, 1_794_606_037, u32::MAX] {
            assert!(!is_supported_title_timestamp(other));
        }
    }

    #[test]
    fn checked_detours_use_bounded_prologues() {
        let prologues: [&[u8]; 11] = [
            SET_VIEWPORT_PROLOGUE,
            SYNC_TRANSFORM_PROLOGUE,
            SCENE_TREE_UPDATE_PROLOGUE,
            MINIMAP_UPDATE_VP_PROLOGUE,
            UPDATE_COLOR_PROLOGUE,
            PAGE_ON_ATTACH_PROLOGUE,
            PAGE_ON_DETACH_PROLOGUE,
            TEXT_LOOKUP_PROLOGUE,
            SELECT_TAB_PROLOGUE,
            SPECIAL_FX_ACTIVATE_PROLOGUE,
            ANIMPOSTFX_PLAY_PROLOGUE,
        ];
        for bytes in prologues {
            assert!((5..=32).contains(&bytes.len()));
        }
    }


    #[test]
    fn detour_boundary_preserves_success_and_contains_panics() {
        assert_eq!(guard_detour(|| 42usize), 42);
        guard_detour::<()>(|| panic!("unit"));
        assert_eq!(guard_detour::<u32>(|| panic!("integer")), 0);
        assert_eq!(guard_detour::<f32>(|| panic!("float")), 0.0);
        assert!(guard_detour::<*const u8>(|| panic!("pointer")).is_null());
        assert!(guard_detour::<*mut u8>(|| panic!("pointer")).is_null());
    }

    #[test]
    fn native_provider_reads_parents_and_stops_on_bad_offsets_cycles_and_budget() {
        let mut memory = vec![0u8; 0x9000];
        let put = |buf: &mut [u8], at: usize, value: u64| {
            buf[at..at + 8].copy_from_slice(&value.to_le_bytes());
        };
        put(&mut memory, 0x4a8, 77);
        put(&mut memory, 0x4b0, 0x11000);
        put(&mut memory, 0x4b8, 0x12000);
        put(&mut memory, 0x2008, 0x13000);
        put(&mut memory, 0x3020, 0x14000);
        put(&mut memory, 0x3028, 1);
        put(&mut memory, 0x4000, 0x15000);
        put(&mut memory, 0x5008, 0x16000);
        put(&mut memory, 0x6010, 4);
        put(&mut memory, 0x6018, 55);
        put(&mut memory, 0x1004, 0x3f800000);
        let dump = |memory: &[u8], mut budget| {
            let mut row = serde_json::json!({});
            let ok = native_binding_fields(0x10000, &mut row, &mut budget, |addr, out| {
                let start = addr - 0x10000;
                out.copy_from_slice(&memory[start..start + out.len()]);
                true
            });
            (ok, row)
        };
        let (ok, row) = dump(&memory, 1);
        assert!(ok);
        assert_eq!(row["fields"][0]["depth"], 1);
        assert_eq!(row["fields"][0]["f32"], 1.0);
        assert_eq!(row["fields"][0]["field_key"], "0x00000037");
        assert!(!dump(&memory, 0).0);
        put(&mut memory, 0x3008, 0x12000);
        assert!(!dump(&memory, 2).0);
        put(&mut memory, 0x3008, 0);
        put(&mut memory, 0x6010, u64::MAX);
        assert!(!dump(&memory, 1).0);
        put(&mut memory, 0x4000, 0x8000_0000_0000);
        assert!(!dump(&memory, 1).0);
    }

    #[test]
    fn stripped_help_fallback_retries_raw_until_resolved() {
        let mut snap = HelpSnapshot { description_hash: 9, ..Default::default() };
        snap.resolve_description(|| None, || "plain".into());
        assert_eq!(snap.description, "plain");
        assert!(!snap.raw_resolved && snap.raw_description.is_empty());
        snap.resolve_description(|| Some("~ICON_FUEL~".into()), || unreachable!());
        assert!(snap.raw_resolved);
        assert_eq!(snap.raw_description, "~ICON_FUEL~");
        assert_eq!(snap.description, "Fuel");
        snap.resolve_description(|| unreachable!(), || unreachable!());
    }

    #[test]
    fn bucket_control_uses_high_bit() {
        assert!(!is_bucket_slot_occupied(0x80));
        assert!((0..=0x7f).all(is_bucket_slot_occupied));
        assert!((0x81..=0xff).all(|c| !is_bucket_slot_occupied(c)));
    }

    #[test]
    fn canonical_user_pointer_bounds() {
        assert!(!is_canonical_ptr(0));
        assert!(!is_canonical_ptr(0xffff));
        assert!(is_canonical_ptr(0x10000));
        assert!(is_canonical_ptr(0x0000_7fff_ffff_ffff));
        assert!(!is_canonical_ptr(0x0000_8000_0000_0000));
        assert!(!is_canonical_ptr(usize::MAX));
    }

    #[test]
    fn quick_select_requires_successful_call_and_nonzero_accept() {
        assert!(!quick_select_accepted(false, 1));
        assert!(!quick_select_accepted(true, 0));
        assert!(quick_select_accepted(true, 2));
    }

    #[test]
    fn wheel_probe_matches_managed_metadata_without_exposing_handles() {
        use serde_json::json;
        let mut registry = json!({
            "objects": [{
                "source_key": "0xaae9639c", "obj_source_key": "0xaae9639c",
                "vtbl_rva": "0x61ab800", "type_id": "0x9010666b", "managed_handle": "0xabc123"
            }],
            "types": [{"type_id": "0x9010666b", "fields": [
                {"field_key": "0x7309617c", "displacement": 12, "type_meta": "0x1"}
            ]}]
        });
        let mut wheel = QuickSelectSnapshot {
            tab: QuickSelectTab::Items, selected_slot: Some(2), center_title: "Item".into(),
            prompts: vec!["Use".into()], ..Default::default()
        };
        wheel.slots[2].can_accept = true;
        let report = wheel_probe(&registry, &wheel);
        let root = &report["weapon_wheel_root"];
        assert_eq!(root["binding"]["handle_present"], true);
        assert!(!report.to_string().contains("0xabc123"));
        assert_eq!(root["fields"].as_array().unwrap().len(), 7);
        assert!(root["fields"][0]["descriptor"].is_null());
        assert_eq!(root["fields"][6]["descriptor"]["displacement"], 12);
        assert_eq!(report["quick_select"], json!({
            "tab": "Items", "selected_slot": 2, "center_title": "Item",
            "prompts": ["Use"], "can_accept": true
        }));
        for key in ["source_key", "obj_source_key", "vtbl_rva", "type_id"] {
            let saved = registry["objects"][0][key].take();
            assert!(wheel_probe(&registry, &wheel)["weapon_wheel_root"]["binding"].is_null());
            registry["objects"][0][key] = saved;
        }
    }

    #[test]
    fn bindings_dump_arguments() {
        assert_eq!(parse_bindings_dump_args(&[]), Ok((None, false)));
        assert_eq!(parse_bindings_dump_args(&["all"]), Ok((None, true)));
        assert_eq!(parse_bindings_dump_args(&["0x1234abcd"]), Ok((Some(0x1234abcd), false)));
        for arg in ["", "invalid", "123", "0x", "0x+1", "0x1g", "0x100000000"] {
            assert!(parse_bindings_dump_args(&[arg]).is_err());
        }
        assert!(parse_bindings_dump_args(&["all", "0x42"]).is_err());
    }

    #[test]
    fn direct_game_events_only_for_game_actions() {
        use PauseNavTarget::*;
        assert_eq!(direct_game_nav_event(SaveGame), Some((GAME_SAVE_ID, GAME_SAVE_EVENT)));
        assert_eq!(direct_game_nav_event(LoadGame), Some((GAME_LOAD_ID, GAME_LOAD_EVENT)));
        assert_eq!(direct_game_nav_event(NewGame), Some((GAME_NEW_ID, GAME_NEW_EVENT)));
        for target in [Game, Map, Help, Settings, PhotoStudio, Pengvin, ExitGame] {
            assert_eq!(direct_game_nav_event(target), None);
        }
    }

    static PAGE_STATE_TEST: Mutex<()> = Mutex::new(());

    fn with_yielding_pause(run: impl FnOnce(&HookBridge)) {
        let _guard = PAGE_STATE_TEST.lock().unwrap();
        let hooks = HookBridge::default();
        let page = PAUSE_PAGE_PTR.swap(0x12000, Ordering::AcqRel);
        let yielding = PAUSE_YIELDING.swap(true, Ordering::AcqRel);
        let dirty = PENDING_PAUSE_VIS_SYNC.swap(false, Ordering::AcqRel);
        let hidden = LAST_PAUSE_HIDDEN_STATE.swap(0, Ordering::AcqRel);
        run(&hooks);
        transitions::clear_curtain();
        transitions::cancel_close();
        LAST_PAUSE_HIDDEN_STATE.store(hidden, Ordering::Release);
        PENDING_PAUSE_VIS_SYNC.store(dirty, Ordering::Release);
        PAUSE_PAGE_PTR.store(page, Ordering::Release);
        PAUSE_YIELDING.store(yielding, Ordering::Release);
    }

    fn assert_pause_sync(hooks: &HookBridge, hidden: bool, dirty: bool) {
        hooks.apply_pause_visibility();
        assert_eq!(LAST_PAUSE_HIDDEN_STATE.load(Ordering::Acquire), u32::from(hidden));
        assert_eq!(PENDING_PAUSE_VIS_SYNC.swap(false, Ordering::AcqRel), dirty);
        hooks.apply_pause_visibility();
        assert!(!PENDING_PAUSE_VIS_SYNC.load(Ordering::Acquire));
    }

    #[test]
    fn submenu_detach_unknown_curtain_expiry_restores_stock_pause() {
        with_yielding_pause(|hooks| {
            track_submenu_attach(0x14000, HELP_PAGE_ID);
            hooks.set_help_custom_mode(true);
            assert_pause_sync(hooks, true, true);
            track_submenu_detach(0x14000);
            transitions::arm_curtain_for_pause_open();
            assert_eq!(hooks.observe_pause_drawer(), PauseDrawerObservation::Unknown);
            assert_pause_sync(hooks, true, false);
            transitions::expire_curtain();
            assert_pause_sync(hooks, false, true);
        });
    }

    #[test]
    fn covered_game_drawer_curtain_expiry_restores_stock_pause() {
        with_yielding_pause(|hooks| {
            PAUSE_SUBDRAWER_ACTIVE.store(true, Ordering::Release);
            SUBPAGE_COUNT.store(1, Ordering::Release);
            transitions::arm_curtain();
            assert!(!game_interactive());
            assert_pause_sync(hooks, true, true);
            transitions::expire_curtain();
            assert_pause_sync(hooks, false, true);
            SUBPAGE_COUNT.store(0, Ordering::Release);
            PAUSE_SUBDRAWER_ACTIVE.store(false, Ordering::Release);
        });
    }

    #[test]
    fn confirmed_root_after_child_detach_remains_suppressed() {
        with_yielding_pause(|hooks| {
            track_submenu_attach(0x14000, HELP_PAGE_ID);
            transitions::arm_curtain();
            assert_pause_sync(hooks, true, true);
            track_submenu_detach(0x14000);
            hooks.update_pause_yielding(false, || {});
            assert!(is_pause_root_active_fast());
            assert_pause_sync(hooks, true, true);
            transitions::expire_curtain();
            assert_pause_sync(hooks, true, false);
        });
    }

    #[test]
    fn closing_expiry_refreshes_attached_pause() {
        with_yielding_pause(|hooks| {
            transitions::with_closing_window(|expire| {
                assert_pause_sync(hooks, true, true);
                expire();
                assert_pause_sync(hooks, false, true);
            });
        });
    }

    #[test]
    fn stock_mode_and_map_never_retain_custom_suppression() {
        with_yielding_pause(|hooks| {
            PAUSE_YIELDING.store(false, Ordering::Release);
            assert_pause_sync(hooks, true, true);
            REPLACE_ESC_MENU.store(false, Ordering::Release);
            assert_pause_sync(hooks, false, true);
            REPLACE_ESC_MENU.store(true, Ordering::Release);
            assert_pause_sync(hooks, true, true);
            transitions::attaching(0x15000, Some(transitions::MAP_PAGE_ID));
            assert!(transitions::map_open());
            assert_pause_sync(hooks, false, true);
            transitions::detaching(0x15000);
        });
    }

    #[test]
    fn saveload_pages_survive_parent_reset_and_detach_in_either_order() {
        let _guard = PAGE_STATE_TEST.lock().unwrap();
        for (first, last) in [(0x21000, 0x22000), (0x22000, 0x21000)] {
            let mut pages = ATTACHED_PAGES.lock().unwrap();
            for page in [0x21000, 0x22000] {
                let id = (page as u64) << 32 | u64::from(SAVELOAD_APP_HASH);
                track_submenu_attach(page, id);
                pages.push((page, id));
                recompute_subpage_count(&pages);
            }
            reset_pause_pages(&mut pages);
            recompute_subpage_count(&pages);
            drop(pages);
            assert_eq!(SUBPAGE_COUNT.load(Ordering::Acquire), 2);
            assert_eq!(SAVELOAD_PAGE_PTR.load(Ordering::Acquire), 0x22000);
            unsafe { hk_page_detach(first) };
            assert_eq!(SUBPAGE_COUNT.load(Ordering::Acquire), 1);
            assert_eq!(SAVELOAD_PAGE_PTR.load(Ordering::Acquire), last);
            assert!(SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire));
            assert!(!SAVELOAD_COVERED.load(Ordering::Acquire));
            unsafe { hk_page_detach(last) };
            assert_eq!(SUBPAGE_COUNT.load(Ordering::Acquire), 0);
            assert_eq!(SAVELOAD_PAGE_PTR.load(Ordering::Acquire), 0);
            assert!(!SAVELOAD_PAGE_ACTIVE.load(Ordering::Acquire));
        }
    }

    #[test]
    fn confirmed_custom_pause_root_rearms_handoff_once_after_attach() {
        let _guard = PAGE_STATE_TEST.lock().unwrap();
        let hooks = HookBridge::default();
        let page = PAUSE_PAGE_PTR.swap(0x12000, Ordering::AcqRel);
        let yielding = PAUSE_YIELDING.swap(true, Ordering::AcqRel);
        let dirty = PENDING_PAUSE_VIS_SYNC.load(Ordering::Acquire);
        let mut handoffs = 0;
        for state in [true, false, false] {
            hooks.update_pause_yielding(state, || {
                assert!(is_pause_root_active_fast());
                handoffs += 1;
            });
        }
        PAUSE_PAGE_PTR.store(page, Ordering::Release);
        PAUSE_YIELDING.store(yielding, Ordering::Release);
        PENDING_PAUSE_VIS_SYNC.store(dirty, Ordering::Release);
        assert_eq!(handoffs, 1);
    }

    #[test]
    fn help_tags_count_adjacent_tokens_and_keep_unicode_context() {
        let tags = help_tags(["é ~A~~B~ tail".to_owned(), "~A~ ~~ ~unfinished".to_owned()].into_iter());
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0]["tag"], "~A~");
        assert_eq!(tags[0]["count"], 2);
        assert_eq!(tags[0]["sample"], "é ~A~~B~ tail");
        assert_eq!(tags[1]["tag"], "~B~");
        assert_eq!(tags[1]["count"], 1);
    }

    #[test]
    fn notification_sequence_excludes_queued_and_popped_pages() {
        assert_eq!(notification_id(0, 0, 0), None);
        assert_eq!(notification_id(2, 2, u32::MAX), None);
        assert_eq!(notification_id(3, 2, 5), None);
        assert_eq!(notification_id(2, 2, 0), Some(2));
        assert_eq!(notification_id(3, 9, 0), Some(9));
    }

    #[test]
    fn alert_source_survives_numeric_handle_collisions_and_reopen() {
        let photo = AlertHandle::PhotoExit(7);
        assert_ne!(photo, AlertHandle::Manager(7));
        assert_ne!(photo, AlertHandle::PhotoExit(8));
        for (handle, source, value) in [
            (photo, "photo_exit", 7),
            (AlertHandle::Manager(u64::MAX), "manager", u64::MAX),
        ] {
            let alert = AlertModalSnapshot { handle, active: true, button_hashes: [1, 2, 0, 0, 0], ..Default::default() };
            let json = serde_json::json!(alert);
            assert_eq!(json["source"], source);
            assert_eq!(json["handle"], value);
            assert_eq!(alert.can_render(), source == "manager");
        }
    }

    #[test]
    fn custom_alert_hides_only_replaced_pause_without_other_pages() {
        for mask in 0u8..128 {
            let hidden = pause_hidden_under_custom_alert(
                mask & 1 != 0,
                mask & 2 != 0,
                if mask & 4 != 0 { 0x21000 } else { 0 },
                if mask & 8 != 0 { 0x22000 } else { 0 },
                mask & 16 != 0,
                mask & 32 != 0,
                mask & 64 != 0,
            );
            assert_eq!(hidden, mask == 0b000_0111, "page flags {mask:07b}");
        }
    }

    #[test]
    fn kind_seven_mission_confirmation_needs_no_photo_page() {
        let mut dialog = PhotoExitDialog::default();
        dialog.text(PHOTO_EXIT_TITLE, 0x31000, "Quit Mission?".into());
        dialog.text(PHOTO_EXIT_BODY, 0x31000, "Any unsaved progress will be lost.".into());
        dialog.text(PHOTO_EXIT_YES, 0x22000, "Yes".into());
        dialog.text(PHOTO_EXIT_NO, 0x21000, "No".into());
        dialog.icons = vec![(0x21000, 13), (0x22000, 14)];

        let alert = dialog.into_snapshot(7);
        assert!(!alert.can_render() && alert.has_cancel);
        assert_eq!(alert.handle, AlertHandle::PhotoExit(7));
        assert_eq!(alert.title, "Quit Mission?");
        assert_eq!(alert.body, "Any unsaved progress will be lost.");
        assert_eq!(alert.confirm_label, "Yes");
        assert_eq!(alert.cancel_label, "No");
        assert_eq!(alert.prompt_actions, Some([14, 13]));
        assert!(!alert.can_respond(true) && !alert.can_respond(false));
    }

    #[test]
    fn photo_exit_binds_localized_labels_and_actions_by_sibling() {
        let mut d = PhotoExitDialog::default();
        d.snapshot.handle = AlertHandle::PhotoExit(3);
        d.snapshot.active = true;
        d.text(PHOTO_EXIT_NO, 0x21000, "Nein".into());
        d.text(PHOTO_EXIT_BODY, 0x31000, "Text".into());
        d.text(PHOTO_EXIT_TITLE, 0x31000, "Titel".into());
        assert!(!d.snapshot.can_render());
        d.text(PHOTO_EXIT_YES, 0x22000, "Ja".into());
        d.text(PHOTO_HEADING_ID, 0x22000, "Ignored".into());
        assert!(!d.snapshot.can_render());
        assert_eq!(d.snapshot.title, "Titel");
        assert_eq!(d.snapshot.body, "Text");
        assert_eq!(d.snapshot.confirm_label, "Ja");
        assert_eq!(d.snapshot.cancel_label, "Nein");
        d.icons = vec![(0x21000, 13), (0x22000, 14), (0x23000, 15)];
        d.snapshot.prompt_actions = d.actions();
        assert_eq!(d.snapshot.prompt_actions, Some([14, 13]));
        assert!(!d.snapshot.can_render());
        assert!(!d.snapshot.can_respond(true) && !d.snapshot.can_respond(false));
        d.icons.push((0x21000, 16));
        assert_eq!(d.actions(), None);
        d.icons = vec![(0x21000, 14), (0x22000, 14)];
        assert_eq!(d.actions(), None);
        d.icons.clear();
        assert_eq!(d.actions(), None);
    }

    #[test]
    fn host_key_caps_cover_numpad_and_combined_controls() {
        for (picture, cap) in (192..=205).zip([
            "NUM5",
            "NUM6",
            "NUM7",
            "NUM8",
            "NUM9",
            "NUM*",
            "NUM+",
            "NUM-",
            "NUM.",
            "NUM/",
            "?",
            "WHEEL",
            "SHIFT/CTRL",
            "LIFT",
        ]) {
            assert_eq!(decode_key_cap(picture), Some(cap));
        }
        for unknown in [0, 99, 206, u32::MAX] {
            assert_eq!(decode_key_cap(unknown), None);
        }
    }

    fn prompt_row(x: f32, label: &str, tokens: &[&str]) -> PromptRow {
        PromptRow {
            node_id: None,
            x,
            labels: vec![label.into()],
            icons: tokens.iter().map(|t| PromptIcon::parse(t)).collect(),
        }
    }

    #[test]
    fn prompt_action_retains_distinct_caps_in_table_order_and_dump() {
        let mut caps = PromptCaps::default();
        for picture in [150, 206, 149, 150] {
            caps.insert(1, picture);
        }
        caps.insert(0, 126);
        let token = " INPUTHC_0x1 ";
        let icon = PromptIcon::parse(token);
        assert_eq!(
            icon.diagnostic(token, &caps),
            serde_json::json!({
                "raw_token": token, "normalized_token": "INPUTHC_0x1", "action_hash": "0x00000001",
                "pictures": [150, 149], "caps": ["2", "1"],
            })
        );
        let rows = vec![prompt_row(0.0, "WEAR STYLE", &[token, token, "1"])];
        let snapshot = assemble_prompt_rows(rows, &caps);
        assert_eq!(snapshot.entries[0].keys, ["2", "1"]);
        assert_eq!(snapshot.entries[0].action_hashes, [1]);
    }

    #[test]
    fn adjacent_prompt_duplicates_require_matching_label_and_keys() {
        let rows = vec![
            prompt_row(0.0, "DROP", &["E"]),
            prompt_row(1.0, "DROP", &["F"]),
            prompt_row(2.0, "drop", &["F"]),
        ];
        let entries = assemble_prompt_rows(rows, &PromptCaps::default()).entries;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].keys, ["E"]);
        assert_eq!(entries[1].keys, ["F"]);
    }

    #[test]
    fn lone_prompt_fallback_requires_a_unique_matching_sibling_action() {
        let mut caps = PromptCaps::default();
        caps.insert(1, 126);
        let resolve = |caps: &PromptCaps, icons: &[&str]| {
            assemble_prompt_rows(vec![prompt_row(0.0, "Label", icons)], caps)
                .entries
                .remove(0)
                .keys
        };
        for icons in [
            &[][..],
            &[""],
            &["INPUTHC_0x2"],
            &["INPUTHC_bad"],
            &["~INPUTHC_0x2~"],
        ] {
            assert!(resolve(&caps, icons).is_empty());
        }
        assert_eq!(resolve(&caps, &["~INPUTHC_0x1~"]), ["E"]);
        caps.insert(1, 127);
        assert!(resolve(&caps, &["~INPUTHC_0x1~"]).is_empty());
        assert!(resolve(&caps, &[]).is_empty());
    }

    #[test]
    fn prompts_keep_sibling_keys_in_scene_order_after_horizontal_sort() {
        let mut caps = PromptCaps::default();
        for (action, picture) in [(1, 149), (2, 150), (3, 102), (4, 126), (5, 127)] {
            caps.insert(action, picture);
        }
        let rows = vec![
            prompt_row(90.0, "TAKE AMMO PACK", &["INPUTHC_0x5"]),
            prompt_row(50.0, "DROP", &["INPUTHC_0x3"]),
            prompt_row(10.0, "WEAR STYLE", &["INPUTHC_0x1", "INPUTHC_0x2"]),
            prompt_row(20.0, "", &["INPUTHC_0x5"]),
            prompt_row(60.0, "STOW LONGARMS", &["INPUTHC_0X4"]),
        ];
        let entries = assemble_prompt_rows(rows, &caps).entries;
        assert_eq!(entries.len(), 4);
        for (entry, (label, keys)) in entries.iter().zip([
            ("WEAR STYLE", &["1", "2"][..]),
            ("DROP", &["BKSP"]),
            ("STOW LONGARMS", &["E"]),
            ("TAKE AMMO PACK", &["F"]),
        ]) {
            assert_eq!(entry.label, label);
            assert_eq!(entry.keys, keys);
        }
    }

    #[test]
    fn prompt_actions_require_nonzero_hash_tokens() {
        assert_eq!(prompt_token_action("INPUTHC_0xE7d49e21"), Some(0xe7d4_9e21));
        assert_eq!(prompt_token_action("INPUTHC_0X00000010"), Some(16));
        for invalid in ["", "ESC", "INPUTHC_0x", "INPUTHC_0x0", "INPUTHC_0x+1",
                        "INPUTHC_0x123456789", "INPUTHC_0x12z", "INPUT_0x12"] {
            assert_eq!(prompt_token_action(invalid), None);
        }
    }

    #[test]
    fn alert_mask_and_each_button_are_checked_before_immediate_dispatch() {
        let parse = |bytes: &[u8]| parse_alert_entry(bytes, |_, _| unreachable!(), |_| None).unwrap();
        let mut entry = [0; ALERT_ENTRY_SIZE];
        entry[0] = 9;
        entry[0x34] = 11;
        let single = parse(&entry);
        assert!(single.can_respond(true) && !single.can_respond(false));
        entry[0x38] = 22;
        let two = parse(&entry);
        assert!(two.can_respond(true) && two.can_respond(false));
        assert!(two.matches_entry(&entry));
        assert!(!single.matches_entry(&entry));
        entry[0x48] = 0xe0;
        assert_eq!(parse(&entry).hold_mask, 0);
        assert!(two.matches_entry(&entry));
        for bit in 0..5 {
            entry[0x48] = 1 << bit;
            let hold = parse(&entry);
            assert!(!hold.can_render() && !hold.can_respond(true) && !hold.can_respond(false));
            assert!(!two.same_buttons(&hold) && !two.matches_entry(&entry));
        }
        entry[0x48] = 0;
        for i in 0..5 {
            let mut changed = entry;
            changed[0x34 + i * 4] = 99;
            let alert = parse(&changed);
            assert_eq!(alert.button_hashes[i], 99);
            assert_eq!(alert.can_render(), i < 2);
            assert!(!two.same_buttons(&alert) && !two.matches_entry(&changed));
        }
        entry[0] = 10;
        assert!(!two.matches_entry(&entry));
    }

    #[test]
    fn alert_entry_resolves_text_and_labels() {
        let mut bytes = [0; ALERT_ENTRY_SIZE];
        bytes[..8].copy_from_slice(&0x1234_5678_9abc_def0_u64.to_le_bytes());
        bytes[8..16].copy_from_slice(&0x11000_u64.to_le_bytes());
        bytes[16..24].copy_from_slice(&0x12000_u64.to_le_bytes());
        bytes[0x2C..0x30].copy_from_slice(&1_u32.to_le_bytes());
        bytes[0x30..0x34].copy_from_slice(&2_u32.to_le_bytes());
        bytes[0x34..0x38].copy_from_slice(&3_u32.to_le_bytes());
        bytes[0x38..0x3C].copy_from_slice(&4_u32.to_le_bytes());
        bytes[0x48] = 2;
        bytes[0x54] = 1;

        let alert = parse_alert_entry(
            &bytes,
            |address, limit| match (address, limit) {
                (0x11000, 256) => "Direct title".into(),
                (0x12000, 1024) => String::new(),
                _ => panic!("unexpected string read"),
            },
            |hash| match hash {
                2 => Some("Localized body".into()),
                3 => Some("Apply".into()),
                4 => Some("Keep current".into()),
                _ => panic!("unexpected hash lookup"),
            },
        )
        .unwrap();
        assert!(alert.active && alert.has_cancel);
        assert_eq!(alert.handle, AlertHandle::Manager(0x1234_5678_9abc_def0));
        assert_eq!(alert.title, "Direct title");
        assert_eq!(alert.body, "Localized body");
        assert_eq!(alert.confirm_label, "Apply");
        assert_eq!(alert.cancel_label, "Keep current");
        assert_eq!(alert.hold_mask, 2);
        assert!(alert.auto_dismiss);
        bytes[0x54] = 0;
        let flow_alert = parse_alert_entry(
            &bytes,
            |address, limit| match (address, limit) {
                (0x11000, 256) => "Direct title".into(),
                (0x12000, 1024) => String::new(),
                _ => panic!("unexpected string read"),
            },
            |hash| match hash {
                2 => Some("Localized body".into()),
                3 => Some("Apply".into()),
                4 => Some("Keep current".into()),
                _ => panic!("unexpected hash lookup"),
            },
        )
        .unwrap();
        assert!(!flow_alert.auto_dismiss);
    }

    #[test]
    fn alert_entry_defaults_and_rejects_malformed_length() {
        let mut bytes = [0; ALERT_ENTRY_SIZE];
        let parse = |bytes: &[u8]| parse_alert_entry(bytes, |_, _| unreachable!(), |_| None);
        let alert = parse(&bytes).unwrap();
        assert_eq!(alert.confirm_label, "Confirm");
        assert_eq!(alert.cancel_label, "Cancel");
        assert!(alert.has_cancel);
        bytes[0x34..0x38].copy_from_slice(&1_u32.to_le_bytes());
        assert!(!parse(&bytes).unwrap().has_cancel);
        assert!(parse(&bytes[..ALERT_ENTRY_SIZE - 1]).is_none());
        assert!(parse(&[0; ALERT_ENTRY_SIZE + 1]).is_none());
    }

    #[test]
    fn minimap_frame_prefers_inner_target_and_falls_back_to_wrapper_then_node() {
        let target = [0.016667, 0.759259, 0.217187, 0.214815];
        let wrapper = [-0.004167, 0.722222, 0.258854, 0.288889];
        let node = [0.01, 0.71, 0.26, 0.28];
        let sample = |t, w| minimap_frame_rect(t, w, Some(node), None).unwrap();
        let (live, source) = sample(Some(target), Some(wrapper));
        assert_eq!(source, "target");
        assert_eq!(live.norm, target);
        for bad in [None, Some([0.; 4]), Some([f32::NAN; 4]), Some([0., 0., 0.9, 0.2])] {
            assert_eq!(sample(bad, Some(wrapper)).0, normalized_minimap_rect(wrapper).unwrap());
            assert_eq!(sample(bad, None).0.norm, node);
        }
    }

    #[test]
    fn minimap_layout_transforms_inner_inset_before_clipping_wrapper() {
        let original = [-0.01, 0.72, 0.26, 0.30];
        let moved = [0.35, 0.12, 0.39, 0.45];
        let layout = Some((original, moved));
        let target = [0.01, 0.76, 0.22, 0.22];
        let (live, source) = minimap_frame_rect(Some(target), None, None, layout).unwrap();
        assert_eq!(source, "layout_target");
        for (v, expected) in live.norm.into_iter().zip([0.38, 0.18, 0.33, 0.33]) {
            assert!((v - expected).abs() < 1e-5);
        }
        assert!(!live.expanded);
        let fallback = minimap_frame_rect(None, None, None, layout).unwrap().0;
        assert_eq!(fallback.norm, moved);
        assert!(!fallback.expanded);
    }

    #[test]
    fn expanded_minimap_survives_double_scale_and_screen_clipping() {
        let native = [0.01, 0.4, 0.390625, 0.35];
        for (x, expected) in [(0.01, 0.78125), (0.75, 0.25)] {
            let moved = [x, 0.1, 0.78125, 0.7];
            for target in [Some(native), None] {
                let (live, _) = minimap_frame_rect(target, None, None, Some((native, moved))).unwrap();
                assert!(live.expanded);
                assert_eq!(live.norm[2], expected);
            }
            assert!(minimap_frame_rect(None, None, None, Some((moved, native))).is_none());
        }
    }

    #[test]
    fn live_minimap_rect_clears_when_alpha_is_hidden() {
        let _guard = PAGE_STATE_TEST.lock().unwrap();
        let prev_alpha = MINIMAP_VISIBLE_ALPHA.swap(0, Ordering::AcqRel);
        let prev_rect = LAST_MINIMAP_LIVE_RECT.lock().unwrap().take();
        let prev_pause = PAUSE_PAGE_PTR.swap(0, Ordering::AcqRel);

        let rect = normalize_stage_minimap_rect(100.0, 1400.0, 600.0, 420.0, 3840.0, 2160.0)
            .expect("valid stage minimap rect");
        assert!(!rect.expanded);
        assert_eq!(HookBridge::default().live_minimap_rect(1200), None);

        *LAST_MINIMAP_LIVE_RECT.lock().unwrap() = Some((rect, monotonic_ms(), "wrapper"));
        assert_eq!(HookBridge::default().live_minimap_rect(1200), None);
        MINIMAP_VISIBLE_ALPHA.store(255, Ordering::Release);
        assert_eq!(HookBridge::default().live_minimap_rect(1200), Some(rect));

        // Expired + low alpha must stay None even if a stale rect remains.
        *LAST_MINIMAP_LIVE_RECT.lock().unwrap() = Some((rect, 0, "wrapper"));
        MINIMAP_VISIBLE_ALPHA.store(12, Ordering::Release);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert_eq!(HookBridge::default().live_minimap_rect(1), None);

        PAUSE_PAGE_PTR.store(prev_pause, Ordering::Release);
        MINIMAP_VISIBLE_ALPHA.store(prev_alpha, Ordering::Release);
        *LAST_MINIMAP_LIVE_RECT.lock().unwrap() = prev_rect;
    }

    #[test]
    fn drawer_requires_current_uncovered_page_and_complete_ancestry() {
        use PauseDrawerObservation::*;
        assert_eq!(classify_pause_drawer(false, true, false, None), Detached);
        assert_eq!(classify_pause_drawer(true, true, true, None), Covered);
        assert_eq!(classify_pause_drawer(true, true, false, None), Unknown);
        let stale = DrawerEvidence { game_visible: true, ..Default::default() };
        assert_eq!(classify_pause_drawer(true, false, false, Some(stale)), Unknown);
    }

    #[test]
    fn drawer_ignores_hidden_game_rows_even_with_retained_focus() {
        use PauseDrawerObservation::*;
        for (id, event) in [
            (GAME_SAVE_ID, GAME_SAVE_EVENT),
            (GAME_LOAD_ID, GAME_LOAD_EVENT),
            (GAME_NEW_ID, GAME_NEW_EVENT),
        ] {
            let mut rows = DrawerEvidence::default();
            rows.observe_row(PAUSE_GRID_ID, SETTINGS_ITEM_ID, true, || None, || true).unwrap();
            rows.observe_row(GAME_GRID_ID, id, false, || Some(event), || true).unwrap();
            assert_eq!(classify_pause_drawer(true, true, false, Some(rows)), Root);

            let mut rows = DrawerEvidence::default();
            assert!(rows.observe_row(GAME_GRID_ID, id, true, || Some(0), || true).is_none());
            rows.observe_row(GAME_GRID_ID, id, true, || Some(event), || true).unwrap();
            assert_eq!(classify_pause_drawer(true, true, false, Some(rows)), Game);
        }
    }

    #[test]
    fn drawer_rejects_conflicting_focus_or_missing_visibility() {
        use PauseDrawerObservation::*;
        let classify = |root_visible, root_focused, game_visible, game_focused| {
            classify_pause_drawer(true, true, false, Some(DrawerEvidence {
                root_visible, root_focused, game_visible, game_focused,
            }))
        };
        assert_eq!(classify(true, true, false, false), Root);
        assert_eq!(classify(true, false, false, false), Root);
        assert_eq!(classify(false, false, false, true), Game);
        assert_eq!(classify(true, false, true, true), Game);
        assert_eq!(classify(false, false, true, false), Game);
        assert_eq!(classify(true, true, true, false), Unknown);
        assert_eq!(classify(false, false, false, false), Unknown);
    }

    #[test]
    fn active_alert_suppresses_pause_root() {
        let _guard = PAGE_STATE_TEST.lock().unwrap();
        let previous_page = PAUSE_PAGE_PTR.swap(0x40000, Ordering::AcqRel);
        let pause_before_alert = is_pause_root_active_fast();
        let previous_alert = ALERT_ACTIVE.swap(true, Ordering::AcqRel);
        let pause_during_alert = is_pause_root_active_fast();
        ALERT_ACTIVE.store(previous_alert, Ordering::Release);
        PAUSE_PAGE_PTR.store(previous_page, Ordering::Release);
        assert!(pause_before_alert);
        assert!(!pause_during_alert);
    }

    #[test]
    fn should_hide_pause_app_covers_yielding_submenus_and_curtain() {
        // Covered by custom submenu
        assert!(should_hide_pause_app(true, true, 0x20000, false, false, false, true, false, false));
        // Curtain active during Pause open or inter-page swap
        assert!(should_hide_pause_app(true, true, 0x20000, false, false, false, false, true, false));
        // Unknown/yielding drawer WITHOUT custom screen or curtain leaves stock Pause visible
        assert!(!should_hide_pause_app(true, true, 0x20000, false, false, false, false, false, false));
        // Map open never hides Pause via this rule
        assert!(!should_hide_pause_app(true, true, 0x20000, true, true, true, true, true, true));
        // Stock ESC mode never hides Pause
        assert!(!should_hide_pause_app(true, false, 0x20000, false, true, true, true, true, true));
        // Disabled mod never hides Pause
        assert!(!should_hide_pause_app(false, true, 0x20000, false, true, true, true, true, true));
        // No Pause page attached
        assert!(!should_hide_pause_app(true, true, 0, false, true, true, true, true, true));
    }

    #[test]
    fn native_minimap_normalizes_each_component_against_immediate_parent() {
        assert_eq!(native_minimap_viewport(0), None);
        assert_eq!(normalize_native_viewport([-5., 30.], [300., 40.], [200., 40.]),
            Some([0., 0.75, 1., 1.]));
        for bad in [0., -1., f32::NAN, f32::INFINITY] {
            assert_eq!(normalize_native_viewport([1.; 2], [1.; 2], [bad, 2.]), None);
            assert_eq!(normalize_native_viewport([1.; 2], [1.; 2], [2., bad]), None);
        }
        assert_eq!(normalize_native_viewport([f32::NAN; 2], [1.; 2], [2.; 2]), None);
        assert_eq!(normalize_native_viewport([1.; 2], [f32::INFINITY; 2], [2.; 2]), None);
    }

    #[test]
    fn minimap_stage_rect_normalizes_and_detects_expanded() {
        let normal = normalize_stage_minimap_rect(-16.0, 1560.0, 994.0, 624.0, 3840.0, 2160.0)
            .expect("normal minimap");
        assert_eq!(normal.norm[0], 0.0);
        assert!((normal.norm[1] - 1560.0 / 2160.0).abs() < 1e-5);
        assert!((normal.norm[2] - (994.0 - 16.0) / 3840.0).abs() < 1e-5);
        assert!((normal.norm[3] - 600.0 / 2160.0).abs() < 1e-5);
        assert!(!normal.expanded);

        let expanded =
            normalize_stage_minimap_rect(40.0, 1200.0, 1500.0, 800.0, 3840.0, 2160.0).unwrap();
        assert!(expanded.expanded);
    }

    #[test]
    fn minimap_stage_rect_rejects_bad_buffers_and_degenerate_rects() {
        assert_eq!(
            normalize_stage_minimap_rect(0.0, 0.0, 100.0, 100.0, 32.0, 720.0),
            None
        );
        assert_eq!(
            normalize_stage_minimap_rect(0.0, 0.0, 0.0, 100.0, 1280.0, 720.0),
            None
        );
        assert_eq!(
            normalize_stage_minimap_rect(0.0, 0.0, f32::NAN, 100.0, 1280.0, 720.0),
            None
        );
        assert_eq!(
            normalize_stage_minimap_rect(0.0, 0.0, 1200.0, 600.0, 1280.0, 720.0),
            None
        );
    }

    #[test]
    fn radio_volume_gain_db_matches_reference_curve() {
        assert_eq!(radio_volume_gain_db(0.0), -100.0);
        assert!((radio_volume_gain_db(0.75) - 0.0).abs() < 0.01);
        assert!((radio_volume_gain_db(1.0) - 2.498).abs() < 0.05);
        assert!((radio_volume_gain_db(0.5) - (-3.522)).abs() < 0.05);
        assert!((radio_volume_gain_db(0.25) - (-9.542)).abs() < 0.05);
        assert!((radio_volume_gain_db(0.1) - (-17.501)).abs() < 0.05);
    }

    #[test]
    fn script_event_layout_and_publishers() {
        use std::mem::{offset_of, size_of};
        assert_eq!(ACTION_WHEEL_USE, 0xca85_6cec);
        assert_eq!(ScriptUiEvent::USE_ITEM, ScriptUiEvent::new(0xb841_988c, 0, 0x6281_a577));
        assert_eq!(size_of::<ScriptUiEvent>(), 24);
        assert_eq!([offset_of!(ScriptUiEvent, kind), offset_of!(ScriptUiEvent, index),
            offset_of!(ScriptUiEvent, message_id), offset_of!(ScriptUiEvent, pad0),
            offset_of!(ScriptUiEvent, extra), offset_of!(ScriptUiEvent, pad1)], [0,4,8,12,16,20]);
        assert_eq!(QUICK_SELECT_CHANNEL, 0x2c790e9c);
        for (event, kind, index, msg) in [
            (ScriptUiEvent::TOGGLE, 0xb841988c, 0, 0xb2afb678),
            (ScriptUiEvent::USE_ITEM, 0xb841988c, 0, 0x6281a577),
            (ScriptUiEvent::HEALTH, 0xb841988c, 0, 0x1a7f217d),
            (ScriptUiEvent::PRIMARY, 0xb841988c, 2, 0x2732313e),
            (ScriptUiEvent::tab(1), 0x984750e7, 1, 0x77d5b725),
            (ScriptUiEvent::carousel(4), 0x984750e7, 4, 0x25f3c684),
        ] {
            assert_eq!(event, ScriptUiEvent { kind, index, message_id: msg, pad0: 0, extra: 0, pad1: 0 });
        }
    }

    #[test]
    fn only_live_game_root_routes_to_game_accept() {
        let mut row = test_pause_core(0x2455b2a6770f1a11);
        assert!(row.game_accept());
        row.id = GAME_SAVE_ID;
        assert!(!row.game_accept());
        row.id = 0x2455b2a6770f1a11;
        row.grid_id = GAME_GRID_ID;
        assert!(!row.game_accept());
    }

    #[test]
    fn wheel_center_requires_unique_native_selection_and_fresh_identity() {
        let mut wheel = QuickSelectSnapshot {
            open: true,
            center_title: "Unarmed".into(),
            center_subtitle: "In Hand".into(),
            ..Default::default()
        };
        for index in [2, 7] {
            wheel.slots[index].occupied = true;
            wheel.slots[index].node_ptr = 0x20000 + index * 64;
        }
        wheel.slots[7].count_text = "3".into();
        for mask in [0, 1, (1 << 2) | (1 << 7)] {
            let mut ambiguous = wheel.clone();
            ambiguous.bind_selection(mask);
            assert!(ambiguous.selection().is_none() && ambiguous.center_title.is_empty());
            assert!(ambiguous.slots[7].item_name.is_empty());
        }
        wheel.bind_selection(1 << 2);
        let target = wheel.selection().unwrap();
        assert_eq!(target.index, 2);
        assert_eq!(wheel.slots[2].subtitle, "In Hand");
        assert_eq!(wheel.slots[2].item_name, "Unarmed");
        wheel.slots[2].cycle_index += 1;
        assert_ne!(wheel.selection(), Some(target));
        wheel.slots[2].cycle_index -= 1;
        wheel.slots[2].icon_texture = 9;
        assert_ne!(wheel.selection(), Some(target));
    }

    #[test]
    fn weapon_quick_select_guard_rejects_radio_and_empty_scenes() {
        assert!(!is_weapon_quick_select_scene(true, 8));
        assert!(!is_weapon_quick_select_scene(false, 0));
        assert!(is_weapon_quick_select_scene(false, 8));
    }

    #[test]
    fn converter_accessor_vtable_offsets_and_type_info_write_6_bytes() {
        assert_eq!(std::mem::offset_of!(ConverterAccessorVtable, get_ptr), 0x50);
        assert_eq!(std::mem::offset_of!(ConverterAccessorVtable, get_size), 0x58);
        assert_eq!(std::mem::offset_of!(ConverterAccessorVtable, get_type), 0x60);
        assert_eq!(std::mem::offset_of!(ConverterAccessorVtable, get_info), 0x68);

        let val: i32 = 42;
        let acc = ConverterAccessor {
            vtable: &CONVERTER_ACCESSOR_VTABLE,
            data_ptr: (&val as *const i32).cast(),
            data_size: 4,
            par_type: 0x05,
            info: ConverterTypeInfo {
                subtype: 9,
                kind: 1,
                ns: 0xFF,
            },
        };
        let mut buf = [0xAAu8; 8];
        let ret = unsafe { (CONVERTER_ACCESSOR_VTABLE.get_info)(&acc, buf.as_mut_ptr()) };
        assert_eq!(ret, buf.as_mut_ptr());
        assert_eq!(&buf[0..4], &9u32.to_le_bytes());
        assert_eq!(buf[4], 1);
        assert_eq!(buf[5], 0xFF);
        assert_eq!(buf[6], 0xAA);
        assert_eq!(buf[7], 0xAA);
    }

    #[test]
    fn converter_markup_preserves_button_tokens_and_strips_colors() {
        assert_eq!(format_converter_markup("~r~High~s~"), Some("High".into()));
        assert_eq!(
            format_converter_markup("~PAD_L3~ + ~PAD_R3~"),
            Some("L3 + R3".into())
        );
        assert_eq!(format_converter_markup("~PAD_R3~"), Some("R3".into()));
        assert_eq!(
            format_converter_markup("~INPUT_FRONTEND_LS~+~INPUT_FRONTEND_RS~"),
            Some("L3 + R3".into())
        );
        assert_eq!(
            format_converter_markup("~INPUT_FRONTEND_SELECT~"),
            Some("Select".into())
        );
    }

    #[test]
    fn pause_focus_checks_deep_ownership_cycles_and_depth_limit() {
        let grid = 0x20000;
        let check = |depth, end, focused| {
            pause_focus_chain_valid_with(
                grid, grid - 1, false, &mut FocusWalk::default(),
                |owner| Some(if owner == grid + depth { end } else { owner + 1 }),
                |owner| [grid, grid + 10].contains(&owner).then_some((owner, 0, true)),
                |_, _, _, owner, target| target == if owner == grid { grid - 1 } else { focused },
            )
        };
        assert!(check(12, 0, grid));
        assert!(check(32, 0, grid));
        assert!(!check(33, 0, grid));
        assert!(!check(12, grid + 2, grid));
        assert!(!check(12, 0, grid + 1));
    }

    #[test]
    fn pause_rows_prioritize_core_and_exact_spacer_over_mission_fallback() {
        for id in [
            0x7EA7_5D29_770F_1A11,
            0x2455_B2A6_770F_1A11,
            0x8F20_3E8D_770F_1A11,
            0xD59D_F070_770F_1A11,
            SETTINGS_ITEM_ID,
            PENGVIN_ITEM_ID,
            EXIT_ITEM_ID,
        ] {
            assert_eq!(classify_pause_row(1, id, 0, "Retry"), (PauseRowKind::Core, None));
        }
        assert_eq!(
            classify_pause_row(1, GAME_SPACER_ID, 0, ""),
            (PauseRowKind::Spacer, None)
        );
        for (event, label) in [(0, " "), (1, "")] {
            assert_eq!(
                classify_pause_row(1, GAME_SPACER_ID, event, label),
                (PauseRowKind::Spacer, None)
            );
        }
    }

    #[test]
    fn game_rows_require_their_own_accept_event_on_every_grid() {
        for (id, event, action) in [
            (GAME_SAVE_ID, GAME_SAVE_EVENT, "save"),
            (GAME_LOAD_ID, GAME_LOAD_EVENT, "load"),
            (GAME_NEW_ID, GAME_NEW_EVENT, "new"),
        ] {
            for grid in [PAUSE_GRID_ID, 1] {
                assert_eq!(
                    classify_pause_row(grid, id, event, action),
                    (PauseRowKind::GameSubdrawer, Some(action))
                );
                for mismatch in [0, event ^ 1] {
                    assert_eq!(
                        classify_pause_row(grid, id, mismatch, "Replay"),
                        (PauseRowKind::Unknown, None)
                    );
                }
            }
        }
    }

    #[test]
    fn blank_pause_labels_are_always_spacers() {
        for grid in [PAUSE_GRID_ID, 0xe665_ba5f_770f_1a11] {
            for id in [0, SETTINGS_ITEM_ID, GAME_SAVE_ID] {
                for label in ["", "  "] {
                    assert_eq!(
                        classify_pause_row(grid, id, GAME_SAVE_EVENT, label),
                        (PauseRowKind::Spacer, None)
                    );
                }
            }
        }
    }

    #[test]
    fn pause_mission_requires_verified_grid() {
        assert!(pause_container(0x631_00a0));
        assert!(pause_container(0x631_0470));
        assert!(!pause_container(VT_FWUI_GRID_RVA));
        assert!(is_dangerous_pause_row(MISSION_QUIT_ITEM_ID));
        assert!(!is_dangerous_pause_row(0xa755_3c61_770f_1a11));
        assert_eq!(classify_pause_row(0xe665_ba5f_770f_1a11, 0x834b_1a67_770f_1a11, 0, "Exit Game").0, PauseRowKind::Unknown);
        assert_eq!(classify_pause_row(MISSION_GRID_ID, MISSION_QUIT_ITEM_ID, 0, "Salir").0, PauseRowKind::Mission);
        for (grid, label) in [(PAUSE_GRID_ID, "Retry Checkpoint"), (1, "Race")] {
            assert_eq!(classify_pause_row(grid, 0, 0, label), (PauseRowKind::Unknown, None));
        }
        assert_eq!(
            classify_pause_row(PAUSE_GRID_ID, 0, GAME_SAVE_EVENT, "Save"),
            (PauseRowKind::Unknown, None)
        );
    }

    #[test]
    fn collapsed_game_rows_obey_provider_and_accept_gate() {
        for (id, available) in [(GAME_SAVE_ID, false), (GAME_LOAD_ID, true), (GAME_NEW_ID, true)] {
            let mut row = test_pause_core(id);
            row.kind = PauseRowKind::GameSubdrawer;
            row.event_hash = match id { GAME_SAVE_ID => GAME_SAVE_EVENT, GAME_LOAD_ID => GAME_LOAD_EVENT, _ => GAME_NEW_EVENT };
            row.flow_ctx = 0x10000;
            row.vis_155 = false;
            row.flags_148 = 0xf00;
            row.provider_available = Some(available);
            row.enabled_153 = available;
            row.accept_stock_gate = Some(available);
            assert_eq!(row.actionable(), available);
            row.accept_stock_gate = Some(false);
            assert!(!row.actionable());
        }
    }

    #[test]
    fn pause_core_requires_native_availability() {
        let mut row = test_pause_core(0xD59D_F070_770F_1A11);
        row.provider_available = Some(false);
        assert!(!row.actionable());
        row.provider_available = Some(true);
        assert!(row.actionable());
        row.enabled_153 = false;
        assert!(!row.actionable());
        row.accept_override_50 = true;
        row.accept_stock_gate = Some(true);
        assert!(row.actionable());
        row.flags_148 = 0x400;
        assert!(!row.actionable());
        row.flags_148 = 0;
        row.vis_155 = false;
        assert!(!row.actionable());
        row.vis_155 = true;
        row.accept_stock_gate = Some(false);
        assert!(!row.actionable());
        for id in [SETTINGS_ITEM_ID, PENGVIN_ITEM_ID] {
            assert!(test_pause_core(id).actionable());
        }
    }

    #[test]
    fn pause_provider_maps_independent_bytes() {
        let mut provider = PauseProviderSnapshot {
            app_ptr: 0, controller_ptr: 0, app_vt_rva: 0, controller_vt_rva: 0, bytes: [0; 14],
        };
        for (id, index) in [
            (0x7EA7_5D29_770F_1A11, 0), (0x8F20_3E8D_770F_1A11, 1),
            (GAME_SAVE_ID, 6), (GAME_LOAD_ID, 7), (GAME_NEW_ID, 8),
            (0xD59D_F070_770F_1A11, 9),
        ] {
            assert_eq!(provider.row_available(id), Some(false));
            provider.bytes[index] = 1;
            assert_eq!(provider.row_available(id), Some(true));
            provider.bytes[index] = 0;
        }
        provider.bytes[12] = 0;
        assert!(!provider.exit_game_visible());
        assert_eq!(provider.row_available(EXIT_ITEM_ID), None);
        for id in [SETTINGS_ITEM_ID, PENGVIN_ITEM_ID, 0x2455_B2A6_770F_1A11, EXIT_ITEM_ID] {
            assert_eq!(provider.row_available(id), None);
        }
    }

    #[test]
    fn pause_row_actionability_checks_flow_or_eligible_mission_behavior() {
        let mut row = test_pause_core(0);
        assert!(row.actionable());
        row.label = "Retry".into();
        for kind in [PauseRowKind::GameSubdrawer, PauseRowKind::Mission] {
            row.kind = kind;
            row.event_hash = 0;
            row.flow_ctx = 0x10000;
            assert!(!row.actionable());
            row.event_hash = GAME_LOAD_EVENT;
            assert!(row.actionable());
            row.flow_ctx = 0xffff;
            assert!(!row.actionable());
        }
        row.has_accept_behavior = true;
        assert!(row.actionable());
        row.label.clear();
        assert!(!row.actionable());
        row.flow_ctx = 0x10000;
        for kind in [PauseRowKind::Unknown, PauseRowKind::Spacer] {
            row.kind = kind;
            assert!(!row.actionable());
        }
    }

    #[test]
    fn submenu_detach_preserves_replacements_and_unrelated_pages() {
        let hooks = HookBridge::default();
        let _guard = PAGE_STATE_TEST.lock().unwrap();
        track_submenu_attach(0x11000, HELP_PAGE_ID);
        track_submenu_attach(0x12000, PHOTO_PAGE_ID);
        track_submenu_attach(0x13000, HELP_PAGE_ID);
        let attach_vm = || {
            HELP_VM_PTR.store(0x15000, Ordering::Release);
            *HELP_VM_SNAPSHOT.lock().unwrap() = Some(HelpSnapshot {
                active: true,
                vm_attached: true,
                ..HelpSnapshot::default()
            });
        };
        attach_vm();
        hooks.set_help_custom_mode(true);
        assert!(hooks.is_help_custom());
        assert!(PENDING_HELP_DIRTY.swap(false, Ordering::AcqRel));
        hooks.set_help_custom_mode(true);
        assert!(!PENDING_HELP_DIRTY.load(Ordering::Acquire));
        hooks.set_help_custom_mode(false);
        assert!(PENDING_HELP_DIRTY.load(Ordering::Acquire));
        assert!(!hooks.is_help_custom());
        hooks.set_help_custom_mode(true);
        clear_help_vm(Some(0x14000));
        track_submenu_detach(0x11000);
        assert!(hooks.help_snapshot().vm_attached);
        assert!(hooks.is_help_custom());
        clear_help_vm(Some(0x15000));
        assert!(!hooks.is_help_custom());
        assert!(hooks.help_snapshot().active && !hooks.help_snapshot().vm_attached);
        assert_eq!(HELP_VM_PTR.load(Ordering::Acquire), 0);
        attach_vm();
        assert_eq!(HELP_PAGE_PTR.load(Ordering::Acquire), 0x13000);
        track_submenu_detach(0x13000);
        assert!(!hooks.is_help_page_active());
        assert_eq!(HELP_VM_PTR.load(Ordering::Acquire), 0);
        assert!(HELP_VM_SNAPSHOT.lock().unwrap().is_none());
        assert_eq!(HELP_PAGE_PTR.load(Ordering::Acquire), 0);
        assert!(hooks.is_photo_page_active());
        track_submenu_detach(0x12000);
        assert!(!hooks.is_photo_page_active());
        assert_eq!(PHOTO_PAGE_PTR.load(Ordering::Acquire), 0);
    }

    #[test]
    fn help_inline_keys_and_icons_survive_mixed_prose_and_paragraphs() {
        let raw =
            "~r~Focus~s~ by pressing ~KEY_ALT~~n~~n~like ~ICON_HEALTH~ ~ICON_STAMINA~ ~ICON_FOCUS~";
        assert_eq!(
            decode_markup(raw, true),
            "Focus by pressing [Alt]\n\nlike [HEALTH] [STAMINA] [FOCUS]"
        );
        assert_eq!(
            decode_markup("~INPUT_FRONTEND_SELECT~ [Alt]", true),
            "[Select] [Alt]"
        );
        assert_eq!(decode_localized_markup("~r~Title~s~"), "Title");
    }

    #[test]
    fn saveload_reads_owned_rows_and_rejects_partial_or_wrong_objects() {
        let base = 0x140000000usize;
        let ctrl = 0x11000usize;
        let mut data = [0u8; 0x1000];
        let put = |buf: &mut [u8], off: usize, n: usize| {
            buf[off..off + 8].copy_from_slice(&n.to_le_bytes());
        };
        put(&mut data, 0, base + VT_SAVELOAD_CTRL_RVA);
        data[0x80 + 0xf0] = 2;
        data[0x80 + 0xf4] = 2;
        put(&mut data, 0x80 + 0xf8, ctrl + 0x400);
        data[0x80 + 0x208] = 1;
        data[0x80 + 0x210 + 0x30] = 7;
        for (i, slot) in [15, 7].into_iter().enumerate() {
            let r = 0x500 + i * 0x70;
            put(&mut data, 0x400 + 8 * i, ctrl + r);
            put(&mut data, r, base + VT_SAVELOAD_ROW_RVA);
            data[r + 0x30] = slot;
            put(&mut data, r + 0x38, ctrl + 0x600);
            put(&mut data, r + 0x40, ctrl + 0x700);
            put(&mut data, r + 0x48, ctrl + 0x800);
            data[r + 0x50] = 32;
            data[r + 0x60] = 64;
            data[r + 0x64..r + 0x68].copy_from_slice(&0x7C59_01EFu32.to_le_bytes());
            data[r + 0x6a..r + 0x6d].copy_from_slice(&[0, 1, 1]);
        }
        let title = "(Autosave) Hill (69%)";
        data[0x600..0x600 + title.len()].copy_from_slice(title.as_bytes());
        data[0x700..0x705].copy_from_slice(b"05/02");
        data[0x800..0x805].copy_from_slice(b"19:41");
        let parse = |buf: &[u8]| {
            read_saveload_vm(base, ctrl + 0x80, |addr, out| {
                let i = addr - ctrl;
                out.copy_from_slice(&buf[i..i + out.len()]);
                true
            })
        };
        let snap = parse(&data).unwrap();
        assert_eq!(
            (snap.mode, snap.slot_count, snap.selected_index),
            ("load", 2, 2)
        );
        let row = &snap.slots[0];
        data[0x600..0x700].fill(b'x');
        assert!(parse(&data).is_none());
        assert_eq!(row.title, title);
        assert_eq!((row.date.as_str(), row.time.as_str()), ("05/02", "19:41"));
        assert!(row.is_autosave && !row.is_damaged && row.can_action && row.can_delete);
        assert_eq!((row.index, row.physical_slot, row.action), (1, 15, "load"));
        assert_eq!((row.mission_key, row.description_key), (32, 64));
        data[0x600] = 0;
        for off in [0, 0x570, 0x80 + 0xf4, 0x80 + 0x208] {
            data[off] ^= 0x40;
            assert!(parse(&data).is_none());
            data[off] ^= 0x40;
        }
    }

    #[test]
    fn saveload_confirms_physical_slots_and_checks_live_permissions() {
        let mut page = SaveLoadSnapshot {
            mode: "load",
            ready: true,
            slots: vec![SaveLoadSlotSnapshot {
                index: 1,
                physical_slot: 15,
                action: "load",
                can_action: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(plan_saveload_exec(&page, 0, false), None);
        assert_eq!(plan_saveload_exec(&page, 1, false), None);
        assert_eq!(plan_saveload_exec(&page, 15, true), None);
        assert_eq!(
            plan_saveload_exec(&page, 15, false),
            Some(SaveLoadExecOp::Load(15))
        );
        page.slots[0].can_delete = true;
        assert_eq!(
            plan_saveload_exec(&page, 15, true),
            Some(SaveLoadExecOp::Delete {
                is_load_runner: true,
                physical_slot: 15,
            })
        );
        page.slots[0].can_delete = false;
        page.mode = "save";
        assert_eq!(plan_saveload_exec(&page, 15, false), None);
        page.slots[0].physical_slot = 0;
        for action in ["save", "overwrite"] {
            page.slots[0].action = action;
            assert_eq!(
                plan_saveload_exec(&page, 0, false),
                Some(SaveLoadExecOp::Save(0))
            );
        }
        page.slots[0].can_action = false;
        page.slots[0].can_delete = true;
        assert_eq!(plan_saveload_exec(&page, 0, false), None);
        assert_eq!(
            plan_saveload_exec(&page, 0, true),
            Some(SaveLoadExecOp::Delete {
                is_load_runner: false,
                physical_slot: 0,
            })
        );
    }

    #[test]
    fn saveload_mode_gating_prevents_stale_save_header() {
        assert!(!saveload_mode_allowed(false, 0, true));
        assert!(saveload_mode_allowed(true, 0, true));
        assert!(saveload_mode_allowed(false, 1, true));
        assert!(saveload_mode_allowed(false, 0, false));
    }

    #[test]
    fn saveload_refresh_machine_drives_full_handshake_and_cancels_on_detach() {
        use SaveLoadRefreshStage::*;
        let mut stage = Idle;
        assert!(!stage.is_busy());
        stage.arm(true, 7, 100);
        assert!(matches!(stage, AwaitPark { .. }));
        assert!(stage.is_busy());
        stage = stage.advanced(0);
        assert!(matches!(stage, AwaitEnumPrep { .. }));
        stage = stage.advanced(0);
        assert_eq!(stage, AwaitReady { is_load: true, target_slot: 7, started_ms: 100 });
        assert!(!stage.check_cancel(true, true, 15_100));
        let mut expired = stage;
        assert!(expired.check_cancel(true, true, 15_101));
        assert_eq!(expired, Idle);
        stage = stage.advanced(42);
        assert_eq!(stage, AwaitReselect { target_slot: 7, prev_gen: 42, ticks_left: 30 });
        assert_eq!(stage.advanced(0), Idle);
        assert!(stage.check_cancel(false, true, 200));
        assert_eq!(stage, Idle);
        stage.arm(false, 1, 200);
        assert!(stage.check_cancel(true, false, 201));
        assert_eq!(stage, Idle);
    }

    #[test]
    fn saveload_visibility_and_teardown_follow_the_owning_instance() {
        let hooks = HookBridge::default();
        let _guard = PAGE_STATE_TEST.lock().unwrap();
        let enabled = MOD_ENABLED.swap(true, Ordering::Relaxed);
        let pack = PACK_HAS_SAVELOAD_HOOK.swap(true, Ordering::AcqRel);
        SAVELOAD_MODE_KNOWN.store(true, Ordering::Release);
        track_submenu_attach(0x41000, u64::from(SAVELOAD_APP_HASH));
        assert!(hooks.is_saveload_custom());
        assert!(!SAVELOAD_MODE_KNOWN.load(Ordering::Acquire));
        assert_eq!(SAVELOAD_VM_PTR.load(Ordering::Acquire), 0);
        hooks.set_saveload_custom_mode(true);
        assert!(hooks.is_saveload_custom());

        let controller = 0x10000 + VT_SAVELOAD_CTRL_RVA;
        let read = move |addr, out: &mut [u8]| {
            if addr != 0x42000 || out.len() != 8 {
                return false;
            }
            out.copy_from_slice(&controller.to_le_bytes());
            true
        };
        let base = GAME_BASE.swap(0x10000, Ordering::AcqRel);
        let reader = READER.write().unwrap().replace(Box::new(read));
        set_saveload_vm(None, 0x42080);
        *READER.write().unwrap() = reader;
        GAME_BASE.store(base, Ordering::Release);
        assert_eq!(SAVELOAD_VM_PTR.load(Ordering::Acquire), 0x42080);
        assert!(hooks.is_saveload_custom());
        let info = hooks.saveload_debug_info();
        assert_eq!(info.attach_ms, Some(0));
        assert!(info.vm_reg_ms.is_some());
        PAUSE_PAGE_PTR.store(0x40000, Ordering::Release);
        assert!(!hooks.is_pause_root_active());
        *ATTACHED_PAGES.lock().unwrap() = vec![
            (0x40500, 1),
            (0x41000, u64::from(SAVELOAD_APP_HASH)),
            (0x45000, 2),
        ];
        // Pause can detach underneath an open native confirmation.
        unsafe { hk_page_detach(0x40000) };
        assert!(hooks.saveload_covered());
        unsafe { hk_page_detach(0x45000) };
        assert!(!hooks.saveload_covered());
        hooks.set_saveload_custom_mode(true);
        assert!(hooks.is_saveload_custom());
        assert!(PENDING_SAVELOAD_DIRTY.swap(false, Ordering::AcqRel));
        hooks.set_saveload_custom_mode(true);
        assert!(!PENDING_SAVELOAD_DIRTY.load(Ordering::Acquire));
        set_saveload_vm(Some(0x43080), 0);
        track_submenu_detach(0x44000);
        assert!(hooks.is_saveload_custom());
        set_saveload_vm(Some(0x42080), 0);
        assert_eq!(SAVELOAD_VM_PTR.load(Ordering::Acquire), 0);
        assert!(!hooks.is_saveload_custom());
        assert!(PENDING_SAVELOAD_DIRTY.load(Ordering::Acquire));
        unsafe { hk_page_detach(0x41000) };
        assert_eq!(SUBPAGE_COUNT.load(Ordering::Acquire), 0);
        assert!(!hooks.is_saveload_page_active());
        assert_eq!(hooks.saveload_debug_info().vm_reg_ms, info.vm_reg_ms);
        MOD_ENABLED.store(enabled, Ordering::Relaxed);
        PACK_HAS_SAVELOAD_HOOK.store(pack, Ordering::Release);
    }

    #[test]
    fn help_text_keeps_long_paragraphs_and_split_codepoints() {
        let raw = format!(
            "\n{}é~n~~n~{}\nTip: Keep going~n~",
            "a".repeat(510),
            "b".repeat(1000)
        );
        for wide in [false, true] {
            let mut data = if wide {
                raw.encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>()
            } else {
                raw.as_bytes().to_vec()
            };
            data.resize(4096, 0);
            let result = read_localized_string(0x11000, wide, |addr, out| {
                let start = addr - 0x11000;
                out.copy_from_slice(&data[start..start + out.len()]);
                true
            });
            assert_eq!(
                decode_localized_markup(&result.unwrap()),
                raw.replace("~n~", "\n")
            );
        }
    }

    #[test]
    fn help_ordinals_skip_null_and_locked_nodes_across_groups() {
        let read = |addr: usize, out: &mut [u8]| {
            match addr {
                0x1006c | 0x2006c | 0x3006c => {
                    let (count, ptr) = match addr {
                        0x1006c => (3u32, 0x40000usize),
                        0x2006c => (3, 0x50000),
                        _ => (1, 0x60000),
                    };
                    out[..4].copy_from_slice(&count.to_le_bytes());
                    out[4..].copy_from_slice(&ptr.to_le_bytes());
                }
                0x40000 => out.copy_from_slice(&0x20000usize.to_le_bytes()),
                0x40008 => out.copy_from_slice(&0x21000usize.to_le_bytes()),
                0x40010 => out.copy_from_slice(&0x30000usize.to_le_bytes()),
                0x50000 => out.fill(0),
                0x50008 => out.copy_from_slice(&0x70000usize.to_le_bytes()),
                0x50010 => out.copy_from_slice(&0x71000usize.to_le_bytes()),
                0x60000 => out.copy_from_slice(&0x72000usize.to_le_bytes()),
                0x20000 | 0x21000 | 0x30000 | 0x70000 | 0x71000 | 0x72000 => {
                    assert!(out.len() <= 0x68);
                    out[0x18] = (addr >> 12) as u8;
                    out[0x1c] = if addr == 0x72000 { 9 } else { 8 };
                    out[0x20] = 10;
                    out[0x24] = 11;
                    out[0x58] = u8::from(matches!(addr, 0x21000 | 0x70000 | 0x72000));
                }
                _ => panic!("unexpected child read {addr:x}"),
            }
            true
        };
        let reader = HelpReader {
            read,
            unlocked: |_, id| Some(id == 9),
        };
        let category = HelpNode {
            address: 0x10000,
            source_index: 1,
            id: 1,
            label_hash: 2,
        };
        let sections = reader.sections(&category).unwrap();
        assert_eq!(sections.len(), 2);
        let rows: Vec<_> = sections
            .iter()
            .flat_map(|group| &group.articles)
            .map(|row| (row.id, row.ordinal, row.label_hash))
            .collect();
        assert_eq!(rows, [(0x71, 0, 10), (0x72, 1, 10)]);
        let mut snap = HelpSnapshot {
            sections,
            primary_index: 1,
            entry_count: 2,
            source_count: 3,
            primary_count: 2,
            categories: vec![HelpCategorySnapshot {
                source_index: 1,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(valid_help_selection(&snap, 1, 1));
        assert!(!valid_help_selection(&snap, 1, 2));
        assert!(!valid_help_selection(&snap, 0, 0));
        assert!(!valid_help_selection(&snap, u32::MAX, 0));
        snap.entry_count = 1;
        assert!(!valid_help_selection(&snap, 1, 1));
        snap.primary_index = 0;
        assert!(valid_help_selection(&snap, 1, 1));
    }

    #[test]
    fn help_vm_checks_identity_and_preserves_sparse_category_indices() {
        let base = 0x140000000usize;
        let mut vm = [0; 0x690];
        vm[..8].copy_from_slice(&(base + VT_HELP_VM_RVA).to_le_bytes());
        vm[0x20..0x28].copy_from_slice(&0x20000usize.to_le_bytes());
        for (offset, value) in [
            (0x1c, 48u32),
            (0x11c, 9),
            (0x354, u32::MAX),
            (0x44c, 12),
            (0x544, 4),
            (0x658, 0),
            (0x65c, 33),
            (0x678, 3),
            (0x684, 1),
            (0x688, 2),
        ] {
            vm[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let read = |addr, out: &mut [u8]| {
            match addr {
                0x10000 => out.copy_from_slice(&vm),
                0x20000 => out.fill(0),
                0x20008 => out.copy_from_slice(&0x30000usize.to_le_bytes()),
                0x20010..=0x20178 => out.copy_from_slice(&0x40000usize.to_le_bytes()),
                0x30000 | 0x40000 => {
                    let (id, unlock, label) = if addr == 0x30000 { (1, 7, 0) } else { (2, 8, 9) };
                    out[0x18] = id;
                    out[0x1c] = unlock;
                    out[0x20] = label;
                }
                0x3006c => out.fill(0),
                _ => return false,
            }
            true
        };
        let snapshot = |base, vm| read_help_vm(base, vm, read, |_, _| None, None);
        assert!(snapshot(base, 0).is_none());
        assert!(snapshot(base, 0x11000).is_none());
        assert!(snapshot(base + 8, 0x10000).is_none());
        let s = snapshot(base, 0x10000).unwrap();
        assert_eq!(
            (s.source_count, s.primary_count, s.entry_count),
            (48, 9, 12)
        );
        assert_eq!((s.detail_count, s.effective_detail_count), (4, 3));
        assert_eq!(
            (s.primary_index, s.secondary_index, s.derived_index),
            (1, 2, -1)
        );
        assert_eq!((s.title_hash, s.description_hash), (0, 33));
        assert_eq!(s.categories.len(), 47);
        assert_eq!(s.categories[0].source_index, 1);
        assert_eq!(s.categories[0].id, 1);
        assert_eq!(s.categories[0].label_hash, 7);
        assert_eq!(s.categories[1].label_hash, 9);
    }

    #[test]
    fn classify_mutator_vt_matches_concrete_components() {
        use MutatorKind::*;
        for (vt, kind) in [
            (0x61b7360, I32),
            (0x61b74b0, F32),
            (0x61b75b0, F64),
            (0x61b7700, I64),
            (0x61b86f0, ClampI32),
            (0x61b8870, ClampF32),
            (0x61b89a0, ClampF64),
            (0x61b8b20, ClampU64),
            (0x61b98b0, Stateless),
        ] {
            assert_eq!(classify_mutator_vt(vt), Some(kind));
        }
        assert_eq!(classify_mutator_vt(VT_FWUI_METER_RVA), None);
    }
    #[test]
    fn compute_mutator_drag_delta_tracks_native_ranges() {
        for step in [
            2i32 as f64,
            0.5f32 as f64,
            0.25f64,
            1i64 as f64,
            4u64 as f64,
        ] {
            let mut f = MutatorFields {
                cur: Some(4.),
                step: Some(step),
                ..Default::default()
            };
            for bounded in [false, true] {
                if bounded {
                    f.min = Some(0.);
                    f.max = Some(9.);
                    f.max_inclusive = Some(false);
                }
                for (frac, diff) in [(-1., -4.), (0., -4.), (0.5, 0.), (1., 4.), (2., 4.)] {
                    assert_eq!(
                        compute_mutator_drag_delta(f, Some([0., 8., 3.]), frac),
                        Some((diff / step) as i32)
                    );
                }
            }
            f.max_inclusive = Some(true);
            assert_eq!(
                compute_mutator_drag_delta(f, None, 1.),
                Some((5. / step).round() as i32)
            );
            assert_eq!(compute_mutator_drag_delta(f, None, f32::NAN), None);
            assert_eq!(compute_mutator_drag_delta(f, None, f32::INFINITY), None);
            for bad in [0., f64::NAN] {
                f.step = Some(bad);
                assert_eq!(compute_mutator_drag_delta(f, None, 0.), None);
            }
        }
    }

    #[test]
    fn drag_on_wrapping_range_does_not_cross_endpoint() {
        let fields = MutatorFields {
            cur: Some(4.), step: Some(3.), min: Some(0.), max: Some(9.),
            wrap: Some(true), max_inclusive: Some(true),
        };
        assert_eq!(compute_mutator_drag_delta(fields, None, 1.), Some(1));
        assert_eq!(compute_mutator_drag_delta(fields, None, 0.), Some(-1));
    }

    #[test]
    fn photo_meter_normalizes_unidirectional_and_centered_ranges() {
        let mut row = PhotoRowSnapshot::default();
        set_photo_meter(&mut row, [0., 1., 0., 0.75, 1.]);
        assert!(row.has_meter);
        assert_eq!((row.meter_frac, row.meter_start_frac), (0.75, 0.));
        set_photo_meter(&mut row, [-1., 1., 0., -0.5, 0.5]);
        assert_eq!((row.meter_frac, row.meter_start_frac, row.meter_target), (0.25, 0.5, 0.5));
        set_photo_meter(&mut row, [-1., 1., 0., 2., 0.]);
        assert_eq!(row.meter_frac, 1.);

        for fields in [[0., 0., 0., 0., 0.], [0., 1., 0., f32::NAN, 1.]] {
            let mut row = PhotoRowSnapshot::default();
            set_photo_meter(&mut row, fields);
            assert!(!row.has_meter);
        }
    }

    #[test]
    fn photo_focus_requires_one_row_with_a_valid_chain_to_the_grid() {
        let rows = [(0, 0x20000), (1, 0x30000)];
        let parent = |node| match node {
            0x40000 => Some(0x30000),
            0x30000 | 0x20000 => Some(0x10000),
            0x50000 => Some(0x50000),
            _ => None,
        };
        assert_eq!(unique_photo_row(0x10000, 0x20000, &rows, parent), Some(0));
        assert_eq!(unique_photo_row(0x10000, 0x40000, &rows, parent), Some(1));
        assert_eq!(unique_photo_row(0x10000, 0x50000, &rows, parent), None);
        assert_eq!(unique_photo_row(0x10000, 0x60000, &rows, parent), None);
        assert_eq!(unique_photo_row(0x10000, 0x40000, &[rows[1], rows[1]], parent), None);
    }

    #[test]
    fn photo_amount_routing_requires_a_stateless_stepper_with_a_meter() {
        let vt = VT_STEPPER_STATELESS_RVA;
        let mut bindings = PhotoBindings {
            mutator: Some((0, vt, classify_mutator_vt(vt).unwrap())),
            ..Default::default()
        };
        for (label, meter) in [
            ("Speed", Some([10., 100., 100.])),
            ("Roll", Some([0., 100., 50.])),
            ("Field of View", Some([0., 100., 50.])),
            ("Aperture", Some([0., 100., 50.])),
            ("Focus Distance", Some([0., 100., 50.])),
            ("Grid", None),
            ("Aspect Ratio", None),
        ] {
            bindings.meter = meter;
            assert_eq!(bindings.uses_amount_action(), meter.is_some(), "{label}");
        }
        bindings.meter = Some([0., 100., 50.]);
        bindings.mutator = None;
        assert!(!bindings.uses_amount_action());
        bindings.mutator = Some((0, VT_MUTATOR_I32_RVA, MutatorKind::I32));
        assert!(!bindings.uses_amount_action());
    }

    #[test]
    fn photo_row_text_does_not_set_selection_or_eligibility() {
        let classify = |labels: &[&str], has_meter| {
            let texts: Vec<_> = labels.iter().map(|label| label.to_string()).collect();
            let mut row = PhotoRowSnapshot { has_meter, ..PhotoRowSnapshot::default() };
            classify_photo_row(&mut row, &texts);
            row
        };
        let row = classify(&["Aperture", "0.5"], true);
        assert_eq!((row.kind, row.label.as_str(), row.value.as_str()), ("slider", "Aperture", "0.5"));
        assert!(!row.selected && !row.disabled);
        let row = classify(&["Grid", "oN"], false);
        assert_eq!((row.kind, row.toggle_on, row.value.as_str()), ("toggle", true, "On"));
        let row = classify(&["Grid", "OFF"], false);
        assert_eq!((row.kind, row.toggle_on, row.value.as_str()), ("toggle", false, "Off"));
        let row = classify(&["Filter", "Warm", "2", "/", "5"], false);
        assert_eq!((row.kind, row.enum_index, row.enum_count, row.value.as_str()), ("enum", 2, 5, "Warm"));
        let row = classify(&["Light", "Empty Slot"], false);
        assert_eq!((row.kind, row.value.as_str()), ("slot", "Empty Slot"));
        assert!(!row.selected && !row.disabled);
        let mut row = PhotoRowSnapshot { disabled: true, ..Default::default() };
        classify_photo_row(&mut row, &["Grid".into()]);
        assert!(row.disabled && !row.selected);
    }

    #[test]
    fn photo_grid_branch_preserves_the_overlay_and_its_descendants() {
        let read = |node| match node {
            0x11000 => Some((PHOTO_GRID_OVERLAY_ID, 0x13000)),
            0x12000 => Some((0, 0x11000)),
            0x13000 => Some((PHOTO_PAGE_ID, 0)),
            0x14000 => Some((PHOTO_PANEL_ID, 0x13000)),
            0x15000 => Some((0, 0x15000)),
            _ => None,
        };
        assert!(node_has_ancestor_id_with(0x11000, PHOTO_GRID_OVERLAY_ID, read));
        assert!(node_has_ancestor_id_with(0x12000, PHOTO_GRID_OVERLAY_ID, read));
        assert!(!node_has_ancestor_id_with(0x14000, PHOTO_GRID_OVERLAY_ID, read));
        assert!(!node_has_ancestor_id_with(0x15000, PHOTO_GRID_OVERLAY_ID, read));
    }

    #[test]
    fn photo_filter_reads_only_a_valid_object_and_uses_verified_offsets() {
        let base = 0x140000000usize;
        let mut object = [0u8; 0x436];
        object[0x390..0x394].copy_from_slice(&2f32.to_le_bytes());
        object[0x3b0..0x3b4].copy_from_slice(&6f32.to_le_bytes());
        object[0x414..0x418].copy_from_slice(&0.5f32.to_le_bytes());
        object[0x424..0x428].copy_from_slice(&1u32.to_le_bytes());
        object[0x428..0x42c].copy_from_slice(&300u32.to_le_bytes());
        object[0x435] = 8;
        let sample = |ptr: usize| {
            read_photo_filter(base, |addr, out| {
                match addr {
                    0x1498c14c8 => out.copy_from_slice(&ptr.to_le_bytes()),
                    0x20390 => out.copy_from_slice(&object[0x390..]),
                    _ => return false,
                }
                true
            })
        };
        assert!(sample(0).is_none());
        assert!(sample(0x30000).is_none());
        assert!(sample(usize::MAX).is_none());
        let filter = sample(0x20000).unwrap();
        assert_eq!(filter.f00, 4.);
        assert_eq!(filter.duration_ms, Some(300));
        assert!(filter.f18.is_none());
    }

    #[test]
    fn photo_filter_rejects_invalid_and_non_finite_data() {
        let build = |base, target, progress, flags| {
            build_photo_filter_snapshot(base, target, progress, 1, 80, flags)
        };
        assert!(build([0.; 8], [1.; 8], 0.5, 0xf7).is_none());
        assert!(build([0.; 8], [1.; 8], f32::INFINITY, 8).is_none());
        assert!(build([0.; 8], [f32::NAN; 8], 0.5, 8).is_none());
        assert!(build([f32::NEG_INFINITY; 8], [1.; 8], 0.5, 8).is_none());
        assert!(build([f32::MIN; 8], [f32::MAX; 8], 0.5, 8).is_none());
        let mut base = [1.; 8];
        base[6] = f32::NAN;
        assert!(build_photo_filter_snapshot(base, [0.; 8], 0., 0, 0, 8).is_none());
        assert!(build(base, [0.; 8], 0.5, 8).unwrap().f18.is_none());
    }

    #[test]
    fn photo_filter_returns_all_immediate_lanes_and_only_seven_during_transition() {
        let base = [0., 1., 2., 3., 4., 5., 6., 7.];
        let target = base.map(|v| v + 4.);
        let s = build_photo_filter_snapshot(base, target, 0.5, 0, 90, 8).unwrap();
        assert!(!s.transitioning && s.duration_ms.is_none());
        assert_eq!(
            [
                s.f00,
                s.f04,
                s.f08,
                s.f0c,
                s.f10,
                s.f14,
                s.f18.unwrap(),
                s.f1c
            ],
            base
        );
        for (progress, expected) in [(-0.5, 0.), (0.25, 0.25), (2., 1.)] {
            let s = build_photo_filter_snapshot(base, target, progress, 1, 90, 0x18).unwrap();
            assert!(s.transitioning && s.f18.is_none());
            assert_eq!(s.duration_ms, Some(90));
            assert_eq!(s.progress, expected);
            assert_eq!(
                [s.f00, s.f04, s.f08, s.f0c, s.f10, s.f14, s.f1c],
                [0., 1., 2., 3., 4., 5., 7.].map(|v| v + 4. * expected)
            );
        }
    }

    #[test]
    fn photo_activity_delta_returns_sentinel_on_borrow() {
        assert_eq!(photo_activity_delta(42, 42), 0);
        assert_eq!(photo_activity_delta(42, 35), 7);
        assert_eq!(photo_activity_delta(35, 42), u32::MAX);
        assert_eq!(photo_activity_delta(0, u32::MAX), u32::MAX);
    }

    #[test]
    fn accept_nav_event_matches_native_layout() {
        assert_eq!(std::mem::size_of::<AcceptNavEvent>(), 16);
        assert_eq!(std::mem::offset_of!(AcceptNavEvent, payload), 8);
        let back = AcceptNavEvent::new(0x1000, ACCEPT_BACK_KEY);
        assert_eq!(back.vtbl, (0x1000 + RVA_ACCEPT_BACK_EVENT_VT) as u64);
        assert_eq!(back.payload, 1);
        let nav = AcceptNavEvent::new(0x1000, 0x1234_5678);
        assert_eq!(nav.vtbl, (0x1000 + RVA_ACCEPT_NAV_EVENT_VT) as u64);
        assert_eq!(nav.payload, 0x1234_5678);
    }

    #[test]
    fn known_core_pause_labels_resolve_canonically() {
        assert_eq!(known_core_pause_label(0x7EA7_5D29_770F_1A11), Some("Map"));
        assert_eq!(known_core_pause_label(0x2455_B2A6_770F_1A11), Some("Game"));
        assert_eq!(known_core_pause_label(0x8F20_3E8D_770F_1A11), Some("Help"));
        assert_eq!(known_core_pause_label(0xD59D_F070_770F_1A11), Some("Photo"));
        assert_eq!(known_core_pause_label(SETTINGS_ITEM_ID), Some("Settings"));
        assert_eq!(known_core_pause_label(PENGVIN_ITEM_ID), Some("PengVIn"));
        assert_eq!(known_core_pause_label(EXIT_ITEM_ID), Some("Exit"));
        assert_eq!(known_core_pause_label(0xEB64_30A1_770F_1A11), None);
        assert_eq!(known_core_pause_label(0), None);
    }

    fn carousel_controller(ancestor: usize, focused_node: usize) -> VehicleFocus {
        VehicleFocus {
            ancestor, fc: ancestor + 100, is_primary: true,
            bag_owner: Some(ancestor), focused_node: Some(focused_node),
        }
    }

    #[test]
    fn stock_carousel_resolves_only_one_owning_ancestor() {
        let list = 10;
        let view = 20;
        let root = 30;
        let item = 40;
        let tab = 50;
        let resolve = |components: &[(usize, u32, usize)]| {
            let candidates = components.iter().filter_map(|&(node, vt, focused)| {
                let is_primary = match vt {
                    0x61b9f10 => true,
                    0x6314eb0 => false,
                    _ => return None,
                };
                Some(VehicleFocus { is_primary, ..carousel_controller(node, focused) })
            });
            unique_vehicle_focus(candidates, |_, focused| focused == item)
        };
        let mut inventory = vec![(list, 0x61a9ef0, 0), (list, 0x6316fb0, 0), (root, 0x61b9f10, tab)];
        assert_eq!(resolve(&inventory), None);
        inventory.push((view, 0x61b9f10, item));
        assert_eq!(resolve(&inventory), Some(carousel_controller(view, item)));
        inventory.push((root, 0x6314eb0, item));
        assert_eq!(resolve(&inventory), None);
        inventory.remove(3);
        assert_eq!(resolve(&inventory), Some(VehicleFocus {
            is_primary: false, ..carousel_controller(root, item)
        }));
        let wrong = VehicleFocus { bag_owner: Some(list), ..carousel_controller(view, item) };
        assert_eq!(unique_vehicle_focus([wrong].into_iter(), |_, _| true), None);
    }

    #[test]
    fn tab_and_center_publish_exactly_once() {
        use TabFocusOutcome::*;
        for event in [ScriptUiEvent::tab(0), ScriptUiEvent::tab(1), ScriptUiEvent::tab(2), ScriptUiEvent::carousel(17)] {
            for focus in [AlreadyFocused, UnavailableBeforeMutation, Changed] {
                let mut trace = VehicleTrace::default();
                let mut events = Vec::new();
                assert_eq!(trace.publish(focus, event, |e| { events.push(e); true }), VehicleDispatch::Submitted);
                if focus == Changed {
                    assert!(events.is_empty());
                    assert!(trace.enqueued_event.is_none());
                } else {
                    assert_eq!(events, [event]);
                    assert_eq!(trace.enqueued_event, Some(event));
                }
            }
        }
        let mut trace = VehicleTrace::default();
        assert_eq!(trace.publish(UnavailableBeforeMutation, ScriptUiEvent::PRIMARY, |_| false), VehicleDispatch::Busy);
        assert_eq!(trace.enqueued_event, None);
    }

    #[test]
    fn carousel_requires_idle_latch_and_zero_shift() {
        for (latch, shift, idle) in [
            (Some(0), Some(0), Some(true)), (Some(2), Some(0), Some(true)),
            (Some(255), Some(0), Some(false)), (Some(0), Some(-1), Some(false)),
            (Some(2), Some(1), Some(false)), (None, Some(0), None), (Some(0), None, None),
        ] {
            assert_eq!(carousel_viewport_idle(latch, shift), idle);
        }
    }

    #[test]
    fn navigate_requires_handled_and_real_movement() {
        use VehicleDispatch::*;
        let owner = carousel_controller(20, 40);
        let mut trace = VehicleTrace {
            focused_after: Some(40), pub_after: Some(7),
            viewport: CarouselViewport {
                view_latch: Some(0), view_shift: Some(0), ..Default::default()
            },
            ..Default::default()
        };
        for eax in [None, Some(0), Some(1), Some(2)] {
            trace.navigate_eax = eax;
            assert_eq!(trace.after_step(7, 8, 10, 20, owner), Rejected);
        }
        trace.pub_after = Some(8);
        trace.navigate_eax = Some(1);
        assert_eq!(trace.after_step(7, 8, 10, 20, owner), Rejected);
        trace.navigate_eax = Some(2);
        assert_eq!(trace.after_step(7, 8, 10, 20, owner), ReachedTarget);
        trace.pub_after = None;
        trace.focused_after = None;
        assert_eq!(trace.after_step(7, 8, 10, 20, owner), Rejected);
        trace.viewport.view_latch = Some(1);
        trace.viewport.view_anim_new = Some(8);
        assert!(matches!(trace.after_step(7, 8, 10, 20, owner), Stepped { observed_pub_idx: 8, .. }));
        trace.pub_after = Some(0);
        assert!(matches!(trace.after_step(7, 8, 10, 20, owner), Stepped { observed_pub_idx: 0, .. }));
    }

    #[test]
    fn wheel_dispatches_one_horizontal_step_and_never_retries_unconfirmed_movement() {
        let menu = vehicle_menu::tests::snapshot(vehicle_menu::VehicleMenuTab::Radio);
        let radio = crate::state::RadioSnapshot::default();
        let mut input = crate::VehicleInput::default();
        for wheel in [-1, 1] {
            let pointer = crate::input::PointerFrame { x: 640., y: 50., wheel, ..Default::default() };
            let action = menu.pointer_action(pointer, 1280., 720., true).unwrap();
            for eax in [0, 1, 2] {
                input.capture(&menu, action, "wheel");
                let result = input.dispatch_vehicle_action(&menu, &radio, |click, trace| {
                    assert_eq!((click.direction, click.steps_remaining), (-wheel as i8, 1));
                    trace.viewport.view_latch = Some(0);
                    trace.viewport.view_shift = Some(0);
                    let target = 7 - wheel;
                    assert_eq!(trace.prepare_step(click, target, || Some(7)), Ok(7));
                    trace.navigate_eax = Some(eax);
                    trace.pub_after = Some(7);
                    trace.focused_after = Some(40);
                    trace.after_step(7, target, 10, 20, carousel_controller(20, 40))
                });
                assert!(result.is_none());
                assert!(input.pending.is_none());
                assert_eq!(input.trace.back().unwrap()["outcome"], "Rejected");
            }
        }
    }

    #[test]
    fn carousel_walk_tracks_logical_target_across_rotation_and_aborts_on_drift() {
        use VehicleDispatch::*;
        use vehicle_menu::{MenuAction::Select, VehicleMenuTab::Radio};
        let radio = crate::state::RadioSnapshot::default();
        for direction in [-1, 1] {
            let mut menu = vehicle_menu::tests::snapshot(Radio);
            let id = menu.cells.iter().find(|c| {
                HookBridge::carousel_click_delta(&menu.cells, c.id, menu.centered_cell) == Some(direction * 2)
            }).unwrap().id;
            let mut input = crate::VehicleInput::default();
            input.capture(&menu, Select(id, None), "click");
            let (before, intermediate, target) = if direction == 1 { (9, 0, 1) } else { (0, 9, 8) };
            let owner = carousel_controller(20, 40);
            input.dispatch_vehicle_action(&menu, &radio, |click, trace| {
                assert_eq!(click.direction, direction as i8);
                assert_eq!(click.steps_remaining, 2);
                trace.viewport.view_latch = Some(1);
                trace.viewport.view_anim_new = Some(intermediate);
                trace.navigate_eax = Some(2);
                trace.after_step(before, target, 10, 20, owner)
            });
            let started = input.pending.unwrap();
            let live = || {
                let mut trace = VehicleTrace { list: Some(10), view: Some(20), ..Default::default() };
                trace.controller(owner);
                trace.viewport.view_latch = Some(0);
                trace.viewport.view_shift = Some(0);
                trace
            };
            assert_eq!(started.steps_remaining, 1);
            let walk = started.walk.unwrap();
            assert_eq!((walk.target_pub_idx, walk.last_pub_idx), (target, intermediate));
            menu.cells[id - 1].texture_key ^= 1;
            menu.cells[id - 1].node_ptr += 32;
            menu.cells[id - 1].intersects_viewport = false;
            menu.generation += 1;
            input.dispatch_vehicle_action(&menu, &radio, |click, trace| {
                *trace = live();
                trace.viewport.view_latch = Some(1);
                trace.prepare_step(click, target, || panic!("moving index")).unwrap_err()
            });
            assert_eq!(input.pending.unwrap().steps_remaining, 1);
            assert_eq!(input.pending.unwrap().busy_ticks_left, crate::CAROUSEL_STEP_BUSY_TICKS - 1);
            for (at, expected) in [(3, Rejected), (target, ReachedTarget)] {
                input.pending = Some(started);
                input.dispatch_vehicle_action(&menu, &radio, |click, trace| {
                    *trace = live();
                    let outcome = trace.prepare_step(click, target, || Some(at)).unwrap_err();
                    assert_eq!(outcome, expected);
                    outcome
                });
                assert!(input.pending.is_none());
            }
            input.pending = Some(started);
            input.dispatch_vehicle_action(&menu, &radio, |click, trace| {
                assert_eq!(click.walk, Some(walk));
                assert_eq!(click.direction, direction as i8);
                *trace = live();
                assert_eq!(trace.prepare_step(click, target, || Some(intermediate)), Ok(intermediate));
                trace.viewport.view_latch = Some(1);
                trace.pub_after = Some(target);
                trace.navigate_eax = Some(2);
                trace.after_step(intermediate, target, 10, 20, owner)
            });
            let final_step = input.pending.unwrap();
            assert_eq!(final_step.steps_remaining, 0);
            assert_eq!(final_step.busy_ticks_left, crate::CAROUSEL_STEP_BUSY_TICKS);
            input.dispatch_vehicle_action(&menu, &radio, |click, trace| {
                *trace = live();
                trace.prepare_step(click, target, || Some(target)).unwrap_err()
            });
            assert!(input.pending.is_none());
            assert_eq!(input.trace.back().unwrap()["outcome"], "ReachedTarget");
            let exhausted = crate::PendingVehicle { steps_remaining: 0, ..started };
            assert_eq!(live().prepare_step(&exhausted, target, || Some(intermediate)), Err(Rejected));
            for ptr in ["list", "view", "fc", "type"] {
                let mut stale = live();
                match ptr {
                    "list" => stale.list = Some(11),
                    "view" => stale.view = Some(21),
                    "fc" => stale.fc = Some(77),
                    _ => stale.fc_is_primary = Some(false),
                }
                assert_eq!(stale.prepare_step(&started, target, || panic!("stale pointer")), Err(Rejected));
            }
            for change in ["page", "tab", "release"] {
                let mut changed = menu.clone();
                input.pending = Some(started);
                match change {
                    "page" => changed.page_hash = vehicle_menu::EPISODES_PAGE,
                    "tab" => changed.tab = vehicle_menu::VehicleMenuTab::Vehicle,
                    _ => input.cancel("x_released"),
                }
                input.dispatch_vehicle_action(&changed, &radio, |_, _| panic!("canceled walk"));
                assert!(input.pending.is_none());
            }
        }
    }

    #[test]
    fn carousel_click_delta_follows_visual_horizontal_order() {
        let cell = |id: usize, x: f32, visible: bool| vehicle_menu::CarouselCell {
            id,
            widget_hash: id as u32,
            node_ptr: 0x10000 + id * 0x100,
            texture_key: 1,
            raw_rect: Rect::new(x, 0.0, 100.0, 100.0),
            effective_rect: Rect::new(x, 0.0, 100.0, 100.0),
            intersects_viewport: visible,
            centered: false,
        };
        // Deliberately wrapped order in the backing slice.
        let cells = [
            cell(1, 500.0, true),
            cell(2, 620.0, true),
            cell(3, 140.0, true),
            cell(4, 260.0, true),
            cell(5, 380.0, true),
            cell(6, -120.0, false),
        ];
        assert_eq!(HookBridge::carousel_click_delta(&cells, 5, Some(5)), Some(0));
        assert_eq!(HookBridge::carousel_click_delta(&cells, 1, Some(5)), Some(1));
        assert_eq!(HookBridge::carousel_click_delta(&cells, 2, Some(5)), Some(2));
        assert_eq!(HookBridge::carousel_click_delta(&cells, 4, Some(5)), Some(-1));
        assert_eq!(HookBridge::carousel_click_delta(&cells, 3, Some(5)), Some(-2));
        assert_eq!(HookBridge::carousel_click_delta(&cells, 6, Some(5)), None);
        assert_eq!(HookBridge::carousel_click_delta(&cells, 1, Some(6)), None);
        assert_eq!(HookBridge::carousel_click_delta(&cells, 6, Some(6)), None);
        assert_eq!(HookBridge::carousel_click_delta(&cells, 1, None), None);
    }
}

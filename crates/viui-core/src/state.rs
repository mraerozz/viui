//! Decoupled game-state provider for VIUI panels:
//! - Live Vehicle state & control commands
//! - Live Radio station enumeration, active tuning, volume, and skip commands
//! - Live Weapon inventory, ammo counts, and instant equip commands

use crate::radio_library::{LibraryCommand, RadioLibrary, RepeatMode, Track};
use std::sync::Arc;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use crate::host::title::{Memory, Natives};

use crate::fwui_hooks::{lookup_cached_label, resolve_localized_text};

// Verified build 1.0.2.1 Ped & Vehicle natives.
const H_PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
const H_GET_VEHICLE_PED_IS_USING: u64 = 0xE5D1_5782_9F6B_52FE;
const H_GET_IS_VEHICLE_ENGINE_RUNNING: u64 = 0xD336_13CF_E552_CF8A;
// ABI verified 0x4a93160: vehicle [u64; 2], on, instant, disable_auto_start.
const H_SET_VEHICLE_ENGINE_ON: u64 = 0x3465_D187_49B3_05EB;
const H_GET_HEADLIGHT_STATE: u64 = 0x869C_1F48_18C6_90F1;
// ABI verified 0x4a8fb40: vehicle [u64; 2], mode:u32, u32, u32.
const H_SET_HEADLIGHT_STATE_OF_VEHICLE: u64 = 0x4F5D_183C_846C_FE99;
const H_SET_VEHICLE_INDICATOR_LIGHTS: u64 = 0x1561_A233_A564_614A;
const H_GET_VEHICLE_DOOR_LOCK_STATUS: u64 = 0xB0DB_962C_3798_02EB;
const H_SET_VEHICLE_DOORS_LOCKED: u64 = 0xF8A2_AA26_6908_7595;
const H_GET_VEHICLE_DOOR_ANGLE_RATIO: u64 = 0x098A_5D55_219F_EBD4;
// ABI verified 0x4a92e20: vehicle [u64; 2], index, bool, bool.
const H_SET_VEHICLE_DOOR_OPEN: u64 = 0x5B98_DBED_AAF3_1C6D;
// ABI verified 0x4a92e90: vehicle [u64; 2], index, bool.
const H_SET_VEHICLE_DOOR_SHUT: u64 = 0xE02F_15F6_95C3_DB46;
const H_IS_VEHICLE_A_CONVERTIBLE: u64 = 0x4393_C2F1_8484_220C;
const H_GET_CONVERTIBLE_ROOF_STATE: u64 = 0xB0FD_0B99_6326_BA85;
// ABI verified 0x4a8baf0: vehicle [u64; 2], bool.
const H_LOWER_CONVERTIBLE_ROOF: u64 = 0x2B04_D92D_74EB_602D;
// ABI verified 0x4a8c8c0: vehicle [u64; 2], bool.
const H_RAISE_CONVERTIBLE_ROOF: u64 = 0x7B97_9FB6_14C5_499E;

// ABI verified 0x4a8da70: vehicle [u64; 2], window index u32.
const H_ROLL_DOWN_WINDOW: u64 = 0x295C_2A6C_00FD_3840;
// ABI verified 0x4a8db30: vehicle [u64; 2], window index u32.
const H_ROLL_UP_WINDOW: u64 = 0xDA11_EA31_D6B9_4BA3;
// ABI verified 0x4a8dad0: vehicle [u64; 2].
const H_ROLL_DOWN_WINDOWS: u64 = 0x96BA_A334_B9DD_FC73;

// Verified build 1.0.2.1 Radio natives.
const H_DOES_PLAYER_VEH_HAVE_RADIO: u64 = 0x0045_375E_EF69_681D;
const H_GET_NUM_UNLOCKED_RADIO_STATIONS: u64 = 0xAF1F_E218_0E9D_F134;
const H_GET_PLAYER_RADIO_STATION_INDEX: u64 = 0x3F95_236C_1750_883B;
const H_GET_RADIO_STATION_NAME: u64 = 0xFB93_5746_4D71_35EA;
const H_GET_PLAYER_RADIO_STATION_HASH: u64 = 0x0329_D4DB_2FC4_C2D5;
// ABI verified 0x144bf3ff0: entity handle [u64; 2], raw_state:bool in cell 2 -> bool.
const H_GET_ENTITY_RADIO_IS_ON: u64 = 0x2D6C_7D8A_7350_6B74;
// ABI verified 0x144bf40d0: entity handle [u64; 2] -> playing station hash u32 (receiver+0x1C0).
const H_GET_ENTITY_RADIO_STATION: u64 = 0x3834_62BD_52AD_0E50;
// ABI verified 0x4bf4140: entity [u64; 2] -> tuned hash u32 (0x4c0876f, receiver+0x380).
const H_GET_ENTITY_TUNED_RADIO_STATION: u64 = 0x54A9_D57A_BE78_4094;
// ABI verified 0x04BF66A0 -> 0x04C064C0: [] -> bool (local player receiver+0x38c == 3).
const H_IS_RADIO_RETUNING: u64 = 0xB5DE_B19A_5EAE_58C6;
// ABI verified 0x4bf27c0: entity [u64; 2], station hash u32, bool, bool -> submitted bool.
const H_CHANGE_ENTITY_RADIO_STATION: u64 = 0xBB47_85FF_35F1_69D8;
const H_GET_VEHICLE_RADIO_STATION_INDEX: u64 = 0x33D8_038E_C542_9B60;
const H_GET_LOCAL_PLAYER_RADIO_IS_ON: u64 = 0x5B3F_2FC4_B516_FABC;
const H_TURN_ENTITY_RADIO_ON: u64 = 0x31B0_1D2D_A84E_FE7B;
const H_TURN_ENTITY_RADIO_OFF: u64 = 0xE762_788D_9217_7600;
const H_TURN_PLAYER_RADIO_ON: u64 = 0x5F75_7FE3_CEA9_DC72;
const H_TURN_PLAYER_RADIO_OFF: u64 = 0xCCF4_C8D9_84F8_8D22;
const H_SKIP_RADIO_CURRENT_TRACK_TO_TIME: u64 = 0xB5F3_6A82_7459_0B89;
const H_SKIP_RADIO_STATION_FORWARD: u64 = 0x26B0_B995_9763_0CA0;
const H_FREEZE_RADIO_STATION: u64 = 0xEC7A_2C2F_7985_4901;
const H_UNFREEZE_RADIO_STATION: u64 = 0xC84D_C8F4_AF23_2CC2;
const H_GET_CURRENT_TRACK_SOUND_NAME: u64 = 0x82C1_2348_BE8E_F532;
const H_GET_CURRENT_TRACK_TIME: u64 = 0x9F04_FC8D_DB7D_C4CA;
const H_GET_CURRENT_TRACK_DURATION: u64 = 0xBD16_1DCE_A282_7A85;
const H_GET_ENTITY_RADIO_LOUDNESS: u64 = 0x93D7_D93C_9651_8E53;
const H_SET_ENTITY_RADIO_VOLUME: u64 = 0x3ABE_57D5_95F9_AD3F;
const H_FIND_ENTITY_RADIO_ARTIST_TEXT: u64 = 0x4561_E0BA_4D1C_E9CA;
const H_FIND_ENTITY_RADIO_SONG_TEXT: u64 = 0x2698_153D_BC2B_0B9A;

// Verified build 1.0.2.1 Weapon natives.
const H_GET_CURRENT_PED_WEAPON: u64 = 0x465F_E2AB_C578_1BB4;
const H_GET_BEST_PED_WEAPON: u64 = 0x7477_751D_7B7C_1671;
const H_GET_DEFAULT_UNARMED_WEAPON_HASH: u64 = 0x12D1_91DE_F700_EF66;
const H_IS_WEAPON_VALID: u64 = 0xA30C_CB4C_6C83_8EE9;
const H_IS_PED_CARRYING_WEAPON: u64 = 0x2BD7_4AAD_0D65_E791;
const H_SET_CURRENT_PED_WEAPON: u64 = 0xAB68_83F3_5209_6D4D;
const H_GET_PED_AMMO_TYPE_FROM_WEAPON: u64 = 0xCD94_608B_8015_2C74;
const H_GET_PED_AMMO_BY_TYPE: u64 = 0xAA86_B93E_C62D_DFCE;
// ABI verified 0x144a828e0 -> 0x145e8c0f0: (ped[2], out script GUID[16 bytes]) -> bool.
const H_GET_CURRENT_PED_WEAPON_GUID: u64 = 0xC498_B5E2_4B6D_E1D7;
// ABI verified 0x144a81cc0 -> 0x144ab5220: (ped[2], out u32*, script GUID*) -> bool.
const H_GET_AMMO_IN_CLIP_BY_INVENTORY_UID: u64 = 0x767F_0AE9_9870_FF7A;
const H_GET_MAX_AMMO_IN_CLIP: u64 = 0x1576_9D05_5C72_3003;
// ABI verified 0x1444c0360 / 0x1444f4230: WEAPON::_HAS_WEAPON_ASSETS_LOADED_FOR_PED(ped[0], ped[1], weapon_hash) -> bool.
const H_HAS_WEAPON_ASSETS_LOADED_FOR_PED: u64 = 0xB9F2_DF54_7214_DCD0;

// Verified build 1.0.2.1 HUD telemetry & inventory natives.
const H_GET_ENTITY_HEALTH: u64 = 0x158C_3F08_7DC9_7878;
const H_GET_PED_MAX_HEALTH: u64 = 0x17CD_B10C_B8FF_5BE9;
const H_GET_PED_TOTAL_ARMOUR: u64 = 0x6FC6_758E_4241_EB7C;
// ABI verified 0x144bd7a70: PED::SET_PED_ARMOUR(ped[0], ped[1], amount_u32) -> void.
const H_SET_PED_ARMOUR: u64 = 0x3447_39AA_F8F2_9535;
const H_GET_PED_STAMINA: u64 = 0x76C5_574A_88A5_E358;
const H_GET_PED_MAX_STAMINA: u64 = 0x49EC_11AA_34BD_501D;
const H_GET_PLAYER_SPECIAL_ABILITY_METER: u64 = 0xCB46_5154_10D6_6217;
const H_IS_SPECIAL_ABILITY_ACTIVE: u64 = 0x8256_9A0F_4E9D_DC34;

// Verified build 1.0.2.1 Wanted & Law natives (objdump verified).
const H_GET_PLAYER_WANTED_LEVEL: u64 = 0xF674_0262_543A_CD06;
const H_GET_MAX_WANTED_LEVEL: u64 = 0x1D48_67B5_2FB3_052E;
const H_LAW_HAS_LOST_TRACK_OF_PED: u64 = 0x67F5_50CE_A206_9617;
const H_LAW_ARE_WITNESSES_ACTIVE: u64 = 0xD779_0B74_961E_7E88;
const H_LAW_GET_NUM_PURSUERS: u64 = 0x6CD3_654A_4EA3_2D06;
const H_LAW_GET_WANTED_SCORE: u64 = 0xB7E0_9B74_22A0_29FE;

// Verified build 1.0.2.1 contextual gameplay / loading / fade / cutscene / sprint guards.
const H_GET_IS_INITIAL_LOADING_SCREEN_ACTIVE: u64 = 0x24BA_3073_F323_F757;
const H_GET_IS_LOADING_SCREEN_ACTIVE: u64 = 0x6F9A_64F3_8E2B_40A7;
const H_IS_SCREEN_FADED_OUT: u64 = 0x20D0_07B8_0AB8_D37F;
const H_IS_CUTSCENE_PLAYING: u64 = 0x5729_0336_25ED_A6F2;
const H_IS_GAMEPLAY_CAM_RENDERING: u64 = 0xB7CB_1BED_799F_158E;
const H_IS_PED_SPRINTING: u64 = 0xD3F0_3E97_A81B_A832;
const H_INVENTORY_GET_INVENTORY_ID_FROM_PED: u64 = 0x5C09_919C_EC2D_CB5D;
const H_INVENTORY_GET_INVENTORY_ID_FROM_VEHICLE: u64 = 0xE428_1958_371D_FEEC;
const H_INVENTORY_CAN_VEHICLE_HAVE_INVENTORY: u64 = 0x3BA6_786D_32DA_C86E;
const H_INVENTORY_GET_CHARACTER_ROOT_GUID: u64 = 0x3A4F_8A20_3A40_DC55;
const H_INVENTORY_TRANSFER_ITEM: u64 = 0x7145_869C_1D7E_F209;
const H_INVENTORY_FIND_GUID_FROM_ITEMID: u64 = 0xAAD8_4E6D_4364_7EEB;
const H_INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET: u64 = 0xF130_826A_5222_E183;
const H_INVENTORY_GET_ITEM_QUANTITY_WITH_ITEMID: u64 = 0x0368_8421_1878_0FA2;
// ABI verified 0x143e8a760: INVENTORY::_INVENTORY_GET_ITEM_QUANTITY_WITH_GUID(inv_id, &guid, check_disabled_bool) -> i32.
const H_INVENTORY_GET_ITEM_QUANTITY_WITH_GUID: u64 = 0xFDC7_DDEE_3681_F2DC;
// ABI verified 0x143e8f4a0 (villain-wear coll_new): () -> u32 (invalid when low16 == 0xFFFF).
const H_REQUEST_OUTFIT_COLLECTION: u64 = 0xF3C8_7E2F_9F2F_F6B1;
// ABI verified 0x143e83710: (ped[0], ped[1], coll_id) -> void.
const H_COPY_PED_OUTFIT_TO_COLLECTION: u64 = 0xB50C_7619_AE6B_8700;
// ABI verified 0x143e82810: (coll_id, (variant_u32 << 32) | item_hash_u32) -> bool.
const H_INSERT_OUTFIT_COLLECTION_ITEM: u64 = 0x7022_29C7_0178_11F7;
// ABI verified 0x143e8f0b0: (coll_id, item_hash_u32) -> bool.
const H_REMOVE_OUTFIT_COLLECTION_ITEM: u64 = 0x0154_5934_1C6A_1F83;
// ABI verified 0x143e84bb0: (coll_id) -> [key_lo_u64, key_hi_u32].
const H_GET_APPEARANCE_OF_OUTFIT_COLLECTION: u64 = 0xAFA0_9F8B_EEEE_7FB7;
// ABI verified 0x143e89020: (key_lo_u64, key_hi_u32) -> bool.
const H_HAS_OUTFIT_REQUEST_LOADED: u64 = 0xFCB8_DFE9_6657_55DB;
// ABI verified 0x143e82a30: (ped[0], ped[1], key_lo_u64, key_hi_u32, bool_flag) -> bool.
const H_APPLY_INVENTORY_ITEM_TO_PED: u64 = 0x33E8_0177_B03D_A5B6;
// ABI verified 0x143e84630 (villain-wear coll_dress): (coll_id, 0, ped[0], ped[1], 0) -> bool.
const H_FORCE_APPLY_OUTFIT_FROM_COLL: u64 = 0x445E_49C5_5E96_BD9E;
// ABI verified 0x143e8ee50: (coll_id) -> void.
const H_RELEASE_OUTFIT_COLLECTION: u64 = 0x8D7F_C247_5110_7432;
// ABI verified 0x1427993d0 (villain-wear S_OUTFIT_REQUEST): (coll_id, owner=6, done_ptr, failed_ptr) -> u8.
const RVA_OUTFIT_REQUEST: usize = 0x0279_93D0;
const OUTFIT_OWNER_SCRIPT: u64 = 6;
const DEFAULT_OUTFIT_PACK: u32 = 0x44E2_1C90;
// Verified 1.0.2.1 weapon inventory slot hashes: stowable longarm vs always-on-ped fixed slot.
const SLOT_WEAPON_LONGARM: u32 = 0xB0D7_7466;
const SLOT_WEAPON_PED_FIXED: u32 = 0x7A78_C04D;
const H_DOES_ENTITY_EXIST: u64 = 0xD1F0_E988_2BD4_2914;
const H_GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
const H_GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS: u64 = 0x4F1E_D7B7_E766_0CD7;
const H_GET_PLAYERS_LAST_VEHICLE: u64 = 0xF4F4_E615_D069_188D;
const H_GET_CLOSEST_VEHICLE: u64 = 0xC9BA_E7E4_AD0B_A2FC;

// Verified build 1.0.2.1 inventory collection & item equip/use natives.
const H_INVENTORY_CREATE_ITEM_COLLECTION_WITH_FILTER: u64 = 0xC1A5_C002_9BF0_76F3;
const H_INVENTORY_GET_ITEM_FROM_COLLECTION_INDEX: u64 = 0x2C03_2648_7D05_DB3C;
const H_INVENTORY_RELEASE_ITEM_COLLECTION: u64 = 0xE6BD_179A_BD5D_0CC5;
const H_INVENTORY_EQUIP_ITEM_WITH_GUID: u64 = 0x7AD8_9F2F_8CBC_EE1D;
const H_INVENTORY_GET_ITEM_DATA_WITH_GUID: u64 = 0x4FC0_409E_FDA5_E4E0;
const H_INVENTORY_UNEQUIP_ITEM: u64 = 0x14CF_9C31_6067_69B5;
const H_INVENTORY_USE_STACKABLE_ITEM: u64 = 0x5763_0A15_EAAA_0AC4;
const H_INVENTORY_GET_INVENTORY_ITEM: u64 = 0x3B54_6F76_68FF_1710;
const H_INVENTORY_GET_INVENTORY_ITEM_CHILD: u64 = 0xD4C7_C4BB_3265_B7A0;
const H_INVENTORY_GET_GUID_FROM_ITEMID: u64 = 0xE7A3_7576_7792_02C1;
const H_INVENTORY_IS_WEAPON_ITEM_EQUIPPED: u64 = 0xDF7F_8024_FCA5_58F1;
const H_SET_CURRENT_PED_WEAPON_BY_GUID: u64 = 0xC2A8_6DC7_ED04_6A01;
const H_TOGGLE_PED_WEAPON_BY_GUID: u64 = 0xD323_463F_4E17_9BC7;
const H_GET_PERSCHAR_INDEX_FROM_PED_INDEX: u64 = 0xC2AF_EF69_CD5E_1C47;
const H_GET_PERSCHAR_INFO_HASH: u64 = 0xE14D_40F7_F7B2_B95D;
const H_REFILL_AMMO_IN_CURRENT_PED_WEAPON: u64 = 0x543F_AA0B_F5D5_4848;

// Verified character & inventory tree root hashes.
const CHAR_LUCIA: u32 = 0xD058_819F;
const CHARACTER_ITEM: u32 = 0x4F31_C2D3;
const WARDROBE_ITEM: u32 = 0x350B_CC77;
const WARDROBE_SLOT: u32 = 0x3DAB_BFA7;
const BODY_MALE: u32 = 0x28B9_713F;
const BODY_FEMALE: u32 = 0xF318_83A7;

// Verified 1.0.2.1 weapon equip/stow reason hashes (called under RVA_INV_LOCK).
const REASON_EQUIP_WEAPON_TO_PED: u32 = 0x7F13_EB4A;
const REASON_STOW_WEAPON_FROM_PED: u32 = 0x8F86_DE4F;

// Verified build 1.0.2.1 `ITEMDATABASE` group (`info[2]`), category (`info[1]`), and slot hashes.
const GRP_CLOTHING: u32 = 0xC228_6F01;
const GRP_CONSUMABLE: u32 = 0x7C50_3D13;
const GRP_TOOL: u32 = 0xF5E1_198B;
const GRP_WEAPON: u32 = 0xE68A_4A98;
const GRP_WEAPON_MOD: u32 = 0xC38F_D3EF;
const GRP_AMMO: u32 = 0x125B_4637;
const GRP_VEHICLE: u32 = 0xDD24_5B9C;
const GRP_BAG: u32 = 0xA9BB_2DF5;

const CAT_FOOD: u32 = 0x64A6_B900;
const CAT_DRINK: u32 = 0x18E0_D161;
const CAT_SMOKE: u32 = 0x31DF_DFE5;
const CAT_TOBACCO: u32 = 0x53D3_512F;
const CAT_DRUG: u32 = 0xA430_9C8D;
const CAT_MEDICINE: u32 = 0x8B4E_8E05;
const CAT_CONSUMABLE: u32 = 0x79AE_5982;
const CAT_TOOL: u32 = 0x7778_FF43;
const CAT_HAT: u32 = 0x851E_BBD3;
const CAT_HELMET: u32 = 0x47D7_C9DA;
const CAT_MASK: u32 = 0x04D4_C7F4;
const CAT_GLASSES: u32 = 0xF648_5068;
const CAT_EYEWEAR: u32 = 0x3D13_303B;
const CAT_OUTFIT_LIVE: u32 = 0x857A_36BB;
const CAT_OUTFIT: u32 = 0xC46C_C879;
const CAT_FOOTWEAR: u32 = 0xCE9D_7306;
const CAT_PANTS: u32 = 0x5321_5604;
const CAT_SHIRT: u32 = 0x290B_0496;
const CAT_TOP: u32 = 0xE145_2659;
const CAT_WATCH: u32 = 0x4A82_D6BD;
const CAT_BAG: u32 = 0x5E67_61A0;
const CAT_BAG_ALT: u32 = 0x3BAE_09A5;
const CAT_ARMOR_HASHES: [u32; 9] = [
    0x6786_D564,
    0xB04D_0880,
    0x0D90_B9E5,
    0xA6B9_033F,
    0x29A4_9A30,
    0x5874_9EFF,
    0xFF5A_E50C,
    0x43B9_7973,
    0x98B8_CE7C,
];

const SLOT_HAT: u32 = 0xA037_E99F;
const SLOT_OUTFIT: u32 = 0x2D09_B655;
const SLOT_FOOD: u32 = 0xD140_C7B7;
const SLOT_MASKS: [u32; 3] = [0x7505_EF42, 0xAD29_236E, 0xD06B_D5B2];
const SLOT_GLASSES: [u32; 4] = [0xD49A_5421, 0xBE05_4C73, 0x1C1D_D8CE, 0x7A4C_DFC3];
const SLOT_ARMORS: [u32; 5] = [
    0xF8BB_65BE,
    0xD619_25EE,
    0x67C0_9EC8,
    0x2385_8DCE,
    0xDF42_DDF8,
];

// Verified build 1.0.2.1 direct actual-quantity currency RVAs (bypasses capacity-returning native).
const RVA_INV_LOCK: usize = 0x0AAD_44E0;
const RVA_LOCK_ACQUIRE: usize = 0x0000_4B40;
const RVA_LOCK_RELEASE: usize = 0x04D9_DAB0;
const RVA_INV_MGR_PTR: usize = 0x0A92_2BD8;
const RVA_INV_MGR_GET_INV: usize = 0x00B4_4D50;
const RVA_INV_GET_ACTUAL_QTY_IN_PATHSET: usize = 0x00B1_EF00;
const RVA_INV_FIND_ITEM_BY_GUID: usize = 0x0541_6470;
const RVA_INV_EQUIP_WEAPON_TO_PED: usize = 0x0179_4CB0;
const RVA_INV_STOW_WEAPON_FROM_PED: usize = 0x02EC_0D10;
// ABI verified 0x1444d5a2d / 0x141794d70 / 0x142ec0d42: global u32 sentinel for invalid inventory transaction ID.
const RVA_INVALID_TX_ID: usize = 0x0AB3_CD80;

const CURRENCY_CASH: u32 = 0x7C40_7083;
const PATHSET_PLAYER_CURRENCY: u32 = 0x96F2_DE61;
const PATHSET_PLAYER_CURRENCY_BANK_SET: [u32; 3] = [0x545A_A73A, 0x3CC9_BCDC, 0x0606_76CB];

// Verified build 1.0.2.1 ItemDatabase & Weapon classification natives for real weapon names.
const H_INVENTORY_GET_INVENTORY_ITEM_CATEGORY: u64 = 0x370F_26D5_ED02_CF31;
const H_ITEMDATABASE_FILLOUT_ITEM_INFO: u64 = 0x4023_EC4D_016F_5443;
const H_ITEMDB_LOC_NUM_TYPES: u64 = 0x76EF_B795_3139_5BE1;
const H_ITEMDB_LOC_GET_TYPE: u64 = 0x2FF8_C2B5_3540_A2BE;
const H_ITEMDB_LOC_GET_VALUE: u64 = 0x2312_9158_651A_9EF0;
const H_IS_WEAPON_FISHING_ROD: u64 = 0x1BBE_F7CF_5A53_6B85;
const H_IS_WEAPON_TOOL: u64 = 0xB83C_8C83_6360_98C5;
const H_IS_WEAPON_PISTOL: u64 = 0xCE11_2549_2239_B0A1;
const H_IS_WEAPON_REVOLVER: u64 = 0xA57D_CD44_3DED_0E2F;
const H_IS_WEAPON_SMG: u64 = 0xA3A1_9F61_8E10_F58D;
const H_IS_WEAPON_SHOTGUN: u64 = 0xB131_6A2A_38AC_79E8;
const H_IS_WEAPON_RIFLE: u64 = 0x8140_3BDF_F57D_CE84;
const H_IS_WEAPON_REPEATER: u64 = 0x4FF5_6462_2CF5_23FA;
const H_IS_WEAPON_SNIPER: u64 = 0x7BFB_8D1A_9529_9AB7;
const H_IS_WEAPON_LAUNCHER: u64 = 0xC6F4_7CEF_4B19_3234;
const H_IS_WEAPON_HEAVY: u64 = 0xC0BF_A362_BBC4_1735;
const H_IS_WEAPON_KNIFE: u64 = 0x936E_E6A6_86D1_C108;
const H_IS_WEAPON_MELEE: u64 = 0x2BDF_BF25_6A6C_7C23;
const H_IS_WEAPON_THROWABLE: u64 = 0xED25_7DEE_CF18_3E94;
const H_IS_WEAPON_TASER: u64 = 0xDC35_5DE1_3BB7_DFB8;
const H_IS_WEAPON_CAMERA: u64 = 0x23E4_6AC6_F4B2_895F;
const H_IS_WEAPON_BINOCULARS: u64 = 0x895E_AD20_37AC_DCF1;

// ABI verified 0x144c08f29: global radio station manager pointer.
const RVA_RADIO_MGR_PTR: usize = 0x0AB5_CDF8;
// ABI verified 0x04c08790 / 0x04c0e3f0: (&entity_handle) -> entity*.
const RVA_HANDLE_TO_ENTITY: usize = 0x0035_0170;
// ABI verified 0x04c0e3f0: (&key, priority=8, B=0) -> void.
const RVA_RADIO_INIT_FLAGS: usize = 0x0197_70A0;
// ABI verified 0x04c0e3f0: (entity*, &net_out) -> bool.
const RVA_RADIO_HAS_NET_EMITTER: usize = 0x0197_7810;
// ABI verified 0x04c0e481: (buf*, station*, key, priority=8) -> void.
const RVA_RADIO_BUILD_NET_CMD: usize = 0x0017_7370;
// ABI verified 0x04c0e481: (&net_out, buf*) -> void.
const RVA_RADIO_POST_NET_CMD: usize = 0x0246_FB50;
// ABI verified 0x04c03a10 / 0x04c0e4c9: (entity*) -> receiver*.
const RVA_RADIO_GET_RECEIVER: usize = 0x0183_B4C0;
// ABI verified 0x04c0e4c9: (buf*, station*, key, priority=8, force_on=1, B=0) -> void.
const RVA_RADIO_BUILD_LOCAL_CMD: usize = 0x0243_2760;
// ABI verified 0x04c0e4c9: (receiver*, buf*, 0) -> void.
const RVA_RADIO_POST_LOCAL_CMD: usize = 0x0173_BD90;

// Verified build 1.0.2.1 slow-motion natives for Custom Weapon Wheel.
const H_SET_TIME_SCALE: u64 = 0xAF7A_B7A9_697D_509F;
const H_RESET_TIME_SCALE_EFFECTS: u64 = 0xE682_DACD_6162_0579;
// ABI verified 0x143c0c570: (packed_vec3 [x,y], [z,0], out_sx: *mut f32, out_sy: *mut f32) -> bool.
const H_GET_SCREEN_COORD_FROM_WORLD_COORD: u64 = 0x3374_F139_34AF_2850;

pub const WEAPON_UNARMED: u32 = 0x5595_784F;
const WKTT_KEY: u32 = 0x8AA1_5692;
const SPOTIFY_KEY: u32 = 0x5350_4F54;

// Verified 1.0.2.1 weapon hashes (filtered once via IS_WEAPON_VALID).
const WEAPON_TABLE: &[u32] = &[
    0x7D031916, 0xD733B1A7, 0x92F5E3A1, 0x3CCE9A46, 0xFF62BC03, 0x88DF12FD, 0x48E84F9C, 0xECD5BD09,
    0x3053EF4E, 0x9CC2B16E, 0x2107ACB4, 0x01A40E9B, 0x6D5E5545, 0x2677C539, 0x3C4658E4, 0xA92F0EF8,
    0xC9112B30, 0x592042F5, 0x3E023216, 0x7B7A2465, 0xD20C3144, 0xD1882243, 0x78F78BAD, 0x534C170A,
    0xA856495A, 0x61C6EF2D, 0x2AC4081F, 0x9C7767FE, 0xCECD88AB, 0xA8E92E55, 0xA13BCF8E, 0xB935906B,
    0xE9203A47, 0xDBF16A2E, 0x886950EC, 0xB6617F6E, 0x5EA6E528, 0x185AE7B8, 0x29E48687, 0x665A20B5,
    0x304358ED, 0x433E022D, 0x9B1C613C, 0x848F20FB, 0x74C2BED3, 0x901E5FDC, 0xE9578D10, 0x318E1251,
    0xA50E7DA7, 0xCD64ED9F, 0xBB05E17E, 0x8D6185FC, 0xA6023444, 0xB4CEB6BD, 0x98E79C22, 0x3BB4EDF6,
    0x573FE73A, 0xF59F9D17, 0xD5B28DE0, 0x92B24A47, 0x0EF7F5B4, 0xF591E1D5, 0x4969611C, 0xB2051B12,
    0x0A1A9ED3, 0x5C8D3FBB, 0xF83634D3, 0xDE4AFAD0, 0x88996B66, 0xC92DC245, 0x23046C43, 0xC911BFE8,
    0x7351511C, 0x820C695B, 0xD39BACD9, 0xCC393D09, 0x3B209582, 0xF8633A63, 0x7115D13A, 0xEC26DA4A,
    0x9BADFC50, 0xB4465A0D, 0xD5CBE3C6, 0x6B44EFE1, 0x2F756162, 0x63701876, 0x79ED8F18, 0x298D4E30,
    0x54BE4720, 0x63900E61, 0x98FD64C0, 0xBB98E9A9, 0xB77A8708, 0x9A4E3D8B, 0xE41ED6A6, 0xF6850EB5,
    0xF6F083A9, 0x2F824957, 0x06A216BD, 0x29EB8AE0, 0x1F1A340C, 0xCCCA787D, 0x82ACE2D4, 0xE2256499,
    0xEBA4BBDE, 0x300AEA9F, 0x322939ED, 0x73C0E6BD, 0x13A8DC79, 0xF238661C, 0xC24E18BF, 0x900714B7,
    0xBC1A27DB, 0xA2FB1CAE, 0x3AA9EF96, 0x2E40179C, 0xDA8C5BF2, 0xB46F4EFE, 0xBA57F42A, 0x362C337E,
    0x7A06F871, 0xA4C51AAE, 0x90617EE6, 0x218CBD7D, 0x1E83BCDB, 0x0208AC5F, 0x1D1EABBB, 0x2B14D923,
    0x6D3C24F6, 0x74FBF8D2, 0x7C9988A1, 0x8A47693C, 0xF2FB85F4, 0x57B99612, 0x29A36C83, 0xFA94B2A7,
    0x57F8C9B6, 0x86F4CC1D, 0xC9B42369, 0x1FEF3CBD, 0xE62BE403, 0xC46868A4, 0xB0942FB7, 0xE685E32F,
    0x796A1F2A, 0xEF095C0C, 0x8FC7EF8A, 0x3058D715, 0x4CAA58EA, 0x3FE3E5E2, 0xBD56DB74, 0x9DCF0EA2,
    0x9A605B86, 0x1CDD313E, 0xACBF3E81, 0xCF339C0D, 0x6B992EEE, 0xD9B59571, 0xC85C8AB8, 0xA4C79BDE,
    0xE1697765, 0x83E01A9B, 0x247975D7, 0x5875B5DC, 0x58A6DAA2, 0xA3A53E1C, 0x857A5CD9, 0x6A3089E9,
    0xC856ABDF, 0x01B42DD9, 0xFE23E55B, 0x62315124, 0x5DD5E66D, 0x331E81BD, 0x55230E04, 0x9232EFAB,
    0xFE4F1686, 0x260E29A8, 0xA1A410AF, 0x731A673B, 0xAFA633BB, 0xED6E6008, 0xAA6E1BAB, 0x91565D94,
    0xEAF37D56, 0x72E7B75C, 0x49C9C264, 0x5CDDCF5F, 0x49B20F3C, 0x6EE185AC, 0xDD26FA33, 0xD17E2826,
    0x34AF1DB6, 0x72D1DA9D, 0xD993F28B, 0x9BFBEA47, 0x5B5C4885, 0x517AB3F0, 0x0CFB4649, 0xBD7738E4,
    0xE8200B5D, 0x2EDAFB4B, 0x2ADA4BA0, 0xDC972F17, 0x7F0243FE, 0xBA5C92A6, 0x25DCBACC, 0x015ED820,
    0xF802B279, 0x2874E26D, 0x0D8D730A, 0xFFE8A461, 0xBCE93FE3, 0x062A5E7F, 0xBCD8E602, 0x7B06C824,
    0xF0322204, 0x9FCAD864, 0x61608186, 0x42A2194A, 0x457BFA09, 0xE1FD32E0, 0xA96D4140, 0x0905EDB5,
    0xA0F6D6A7, 0xD8C4E146, 0x47DA1DB2, 0xD75ABF0B, 0xC79AFBE5, 0x5BCC9B46, 0x4ACFC529, 0xE33BF980,
    0xFB1F3128, 0xF8F8C23C, 0x3A7F4DE1, 0xCF54BB17, 0xF6A49C8C, 0x07CF1F5A, 0x3DB03763, 0xC4E9D4ED,
    0x862CAD44, 0x027DF103, 0x369B15FB, 0xF31CA13A, 0xC5377222, 0x44B3E022, 0xD25BA34B, 0x1EA1A5F8,
    0x3A06D479, 0x9FEF19BC, 0x40A09237, 0x25EAE03C, 0x632318EC, 0xA17B7528, 0x3DEF9F33, 0x3AE85D33,
    0x0E1E5FB9, 0x8B79A666, 0xD61F5F2D, 0x7B806ACE, 0xC64CC482, 0x7DA48F3F, 0xAC7C117B, 0x4BEF5D10,
    0x7074FFEF, 0x24784CF6, 0x8A545EC9, 0xC35C9BF1, 0xF52B6B10, 0xB371B958, 0x9B877501, 0xEDDA1BF8,
    0x243A8090, 0x7537DA1A, 0x2B9F448B, 0xF30B0622, 0x83B39584, 0x48281305, 0x2E304DF6, 0x241C85A2,
    0x77080F3E, 0x5694B416, 0x40C2BFB8, 0x4F9E6ACE, 0x535741A4, 0x6531E559, 0xE39FFE2C, 0x817F229B,
];

pub const DOOR_COUNT: usize = 6;
pub const DOOR_LABELS: [&str; DOOR_COUNT] = [
    "Front Left",  // 0
    "Rear Left",   // 1 (verified live in 1.0.2.1)
    "Front Right", // 2 (verified live in 1.0.2.1)
    "Rear Right",  // 3
    "Hood",        // 4
    "Trunk",       // 5
];

// ABI verified 0x144a86e10: two-cell vehicle reference -> localized name hash (u32).
const H_VEHICLE_NAME_HASH: u64 = 0x987C_B4E6_95EE_C1BF;

#[derive(Clone, Debug, Default)]
pub struct VehicleSnapshot {
    pub name: String,
    pub in_vehicle: bool,
    pub engine_running: bool,
    pub headlight_state: u32,
    pub left_blinker_on: bool,
    pub right_blinker_on: bool,
    pub hazards_on: bool,
    pub doors_locked: bool,
    pub door_open: [bool; DOOR_COUNT],
    pub is_convertible: bool,
    pub roof_state: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VehicleCommand {
    ToggleEngine,
    CycleHeadlights,
    ToggleLeftBlinker,
    ToggleRightBlinker,
    ToggleHazards,
    ToggleLocks,
    ToggleDoor(usize),
    CloseAllDoors,
    ToggleRoof,
    SetEngine(bool),
    SetHeadlights(u32),
    SetDoor { index: usize, open: bool },
    LowerRoof(bool),
    SetWindow { index: u32, down: bool },
    LowerWindows,
}

impl VehicleCommand {
    /// Shared by the console and Luau. Never infer a command from a carousel label or slot.
    pub fn parse(name: &str, arg: Option<u32>) -> Option<Self> {
        use VehicleCommand::*;
        Some(match (name, arg) {
            ("engine", None) => ToggleEngine,
            ("engine_on" | "engine_off", None) => SetEngine(name == "engine_on"),
            ("lights" | "headlights", None) => CycleHeadlights,
            ("lights" | "headlights", Some(mode @ 0..=3)) => SetHeadlights(mode),
            ("indicators_left", None) => ToggleLeftBlinker,
            ("indicators_right", None) => ToggleRightBlinker,
            ("hazards", None) => ToggleHazards,
            ("locks", None) => ToggleLocks,
            ("roof", None) => ToggleRoof,
            ("roof_lower" | "roof_raise", None) => LowerRoof(name == "roof_lower"),
            ("close_all" | "close_doors", None) => CloseAllDoors,
            ("fl", None) => ToggleDoor(0),
            ("rl", None) => ToggleDoor(1),
            ("fr", None) => ToggleDoor(2),
            ("rr", None) => ToggleDoor(3),
            ("hood", None) => ToggleDoor(4),
            ("trunk", None) => ToggleDoor(5),
            ("door_open" | "door_shut", Some(i)) if (i as usize) < DOOR_COUNT =>
                SetDoor { index: i as usize, open: name == "door_open" },
            ("windows_down", None) => LowerWindows,
            ("window_down" | "window_up", Some(index @ 0..=3)) =>
                SetWindow { index, down: name == "window_down" },
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RadioStationEntry {
    pub index: i32,
    pub hash: u32,
    pub name: String,
}

#[derive(Clone, Debug, Default)]
pub struct RadioSnapshot {
    pub spectrum: [f32; 20],
    pub has_radio: bool,
    pub radio_on: bool,
    pub paused: bool,
    pub active_index: i32,
    pub active_hash: u32,
    // These are vehicle receiver reads only. Zero is distinct from an unavailable query.
    pub playing_hash: Option<u32>,
    pub tuned_hash: Option<u32>,
    pub retuning: bool,
    pub retuning_native_available: bool,
    pub volume: f32,
    pub track_time_s: f32,
    pub track_clock_unavailable: bool,
    pub track_duration_s: f32,
    pub track_sound_hash: u32,
    pub current_track_title: String,
    pub current_track_artist: String,
    pub current_track_category_hash: u32,
    pub current_track_media_hash: u32,
    pub library: Arc<RadioLibrary>,
    pub playlist_id: Option<String>,
    pub playlist_position: Option<usize>,
    pub playback: Playback,
    pub last_replay_error: Option<&'static str>,
    pub now_playing: String,
    pub stations: Vec<RadioStationEntry>,
    pub last_tune_debug: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RadioCommand {
    Library(LibraryCommand),
    TuneStation { index: Option<i32>, hash: u32 },
    TurnOn,
    TurnOff,
    TogglePause,
    SetPaused(bool),
    PrevTrack,
    SkipTrack,
    RestartTrack,
    SeekTrack(f32),
    SetVolume(f32),
}

/// Decoupled semantic category for every weapon, tool, gear, and consumable item exposed to
/// both the default 8-slot `WEAPONS | ITEMS` wheel and future custom Luau packs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WheelCategory {
    #[default]
    Unarmed,
    Sidearm,
    Smg,
    Longarm,
    Heavy,
    Melee,
    Throwable,
    Tool,
    Mask,
    Hat,
    Glasses,
    BodyArmor,
    Outfit,
    Consumable,
    Medicine,
    Food,
    Accessory,
    Clothing,
}

/// Classifies an inventory item using verified 1.0.2.1 `ITEMDATABASE_FILLOUT_ITEM_INFO` hashes
/// (`info[1]` = category, `info[2]` = group) and `slot_id`. Returns `None` for non-wheel noise
/// (ammo stacks, vehicle entries, weapon attachments/dyes).
pub fn classify_inventory_item(
    info_cat: u32,
    info_grp: u32,
    slot_id: u32,
    name: &str,
) -> Option<WheelCategory> {
    if matches!(info_grp, GRP_AMMO | GRP_VEHICLE | GRP_WEAPON_MOD | GRP_WEAPON) {
        return None;
    }
    if info_grp == GRP_TOOL || info_cat == CAT_TOOL {
        return Some(WheelCategory::Tool);
    }
    let low = name.to_ascii_lowercase();
    if info_cat == CAT_MEDICINE
        || low.contains("zombix")
        || low.contains("adrenaline")
        || low.contains("painkiller")
        || low.contains("medkit")
    {
        return Some(WheelCategory::Medicine);
    }
    if matches!(info_cat, CAT_SMOKE | CAT_TOBACCO | CAT_DRUG)
        || low.contains("cigarette")
        || low.contains("cigar")
        || low.contains("coke")
        || low.contains("manifestick")
        || low.contains("weed")
        || low.contains("joint")
        || low.contains("blunt")
        || low.contains("vape")
    {
        return Some(WheelCategory::Consumable);
    }
    if info_grp == GRP_CONSUMABLE
        || slot_id == SLOT_FOOD
        || matches!(info_cat, CAT_FOOD | CAT_DRINK | CAT_CONSUMABLE)
    {
        return Some(WheelCategory::Food);
    }
    if SLOT_MASKS.contains(&slot_id) || info_cat == CAT_MASK {
        return Some(WheelCategory::Mask);
    }
    if SLOT_GLASSES.contains(&slot_id) || matches!(info_cat, CAT_GLASSES | CAT_EYEWEAR) {
        return Some(WheelCategory::Glasses);
    }
    if SLOT_ARMORS.contains(&slot_id) || CAT_ARMOR_HASHES.contains(&info_cat) {
        return Some(WheelCategory::BodyArmor);
    }
    if slot_id == SLOT_HAT || matches!(info_cat, CAT_HAT | CAT_HELMET) {
        return Some(WheelCategory::Hat);
    }
    if slot_id == SLOT_OUTFIT || matches!(info_cat, CAT_OUTFIT_LIVE | CAT_OUTFIT) {
        return Some(WheelCategory::Outfit);
    }
    if info_grp == GRP_BAG || matches!(info_cat, CAT_BAG | CAT_BAG_ALT | CAT_WATCH) {
        return Some(WheelCategory::Accessory);
    }
    if low.contains("armor") || low.contains("armour") || low.contains("kevlar") || low.contains("ballistic") {
        return Some(WheelCategory::BodyArmor);
    }
    if low.contains("mask") || low.contains("bandana") || low.contains("balaclava") {
        return Some(WheelCategory::Mask);
    }
    if low.contains("glass") || low.contains("shades") || low.contains("eyewear") || low.contains("goggle") {
        return Some(WheelCategory::Glasses);
    }
    if low.contains("snack") || low.contains("drink") || low.contains("soda") {
        return Some(WheelCategory::Food);
    }
    if info_grp == GRP_CLOTHING
        || matches!(info_cat, CAT_FOOTWEAR | CAT_PANTS | CAT_SHIRT | CAT_TOP)
    {
        return Some(WheelCategory::Clothing);
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeaponEntry {
    pub hash: u32,
    pub name: String,
    pub ammo: i32,
    pub clip_size: i32,
    pub is_unarmed: bool,
    pub is_tool: bool,
    pub category: WheelCategory,
    pub guid: Option<[u64; 2]>,
    pub slot_id: u32,
    pub in_trunk: bool,
    pub from_veh_trunk: bool,
}

/// Verified build 1.0.2.1 `InventoryFilter` (`0x48` bytes, 16-byte aligned).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug)]
struct InventoryFilter {
    words: [u32; 18],
}

impl Default for InventoryFilter {
    fn default() -> Self {
        let mut words = [0u32; 18];
        // [0x00..0x24] = u32::MAX (9 words)
        for w in &mut words[0..9] {
            *w = u32::MAX;
        }
        // [0x34..0x38] = u32::MAX (word 13)
        words[13] = u32::MAX;
        Self { words }
    }
}

/// Verified build 1.0.2.1 `InventoryCollectionItem` (`0x40` bytes, 8-byte aligned).
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, Default)]
struct InventoryCollectionItem {
    guid: [u64; 2],
    item_hash: u32,
    parent_guid_words: [u32; 4],
    slot_id: u32,
    is_equipped: u8,
    _pad29: [u8; 7],
    quantity: i64,
    flags: u32,
    is_hidden: u8,
    _pad3d: [u8; 3],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InventoryItemEntry {
    pub guid: [u64; 2],
    pub item_hash: u32,
    pub slot_id: u32,
    pub category: WheelCategory,
    pub name: String,
    pub quantity: i64,
    pub is_equipped: bool,
    pub is_stackable: bool,
    pub in_wardrobe: bool,
    pub available_on_foot: bool,
    pub child_items: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
struct CharacterInvRoots {
    ped: [u64; 2],
    inv_id: i32,
    char_hash: u32,
    is_male: bool,
    active_char_guid: Option<[u64; 2]>,
    other_char_guids: Vec<[u64; 2]>,
    active_wardrobe_guid: Option<[u64; 2]>,
    other_char_subtree: HashSet<[u64; 2]>,
    active_wardrobe_items: HashSet<[u64; 2]>,
    walked_parents: Vec<([u64; 2], [u64; 2])>,
    debug: String,
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default)]
struct AlignedGuidBuf([u64; 4]);

const INVENTORY_REC_SIZE: usize = 128;

#[repr(C, align(16))]
struct InventoryRecBuf([u8; INVENTORY_REC_SIZE]);

#[derive(Clone, Copy, Debug, Default)]
struct InventoryRec {
    guid: [u64; 2],
    item: u32,
    parent: [u64; 2],
    kids: u32,
}

impl InventoryRec {
    fn parse(b: &[u8; INVENTORY_REC_SIZE]) -> Self {
        let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let u64_at = |o: usize| {
            let mut a = [0u8; 8];
            a.copy_from_slice(&b[o..o + 8]);
            u64::from_le_bytes(a)
        };
        Self {
            guid: [u64_at(0), u64_at(8)],
            item: u32_at(0x10),
            parent: [u64_at(0x14), u64_at(0x1C)],
            kids: u32_at(0x38),
        }
    }
}

#[inline]
fn decode_parent_guid(words: [u32; 4]) -> [u64; 2] {
    [
        u64::from(words[0]) | (u64::from(words[1]) << 32),
        u64::from(words[2]) | (u64::from(words[3]) << 32),
    ]
}

pub(crate) fn guid_has_ancestor(
    guid: [u64; 2],
    target: [u64; 2],
    parents: &HashMap<[u64; 2], [u64; 2]>,
) -> bool {
    if target == [0, 0] {
        return false;
    }
    let mut cur = guid;
    for _ in 0..16 {
        if cur == target {
            return true;
        }
        let Some(&next) = parents.get(&cur) else {
            break;
        };
        if next == [0, 0] || next == cur {
            break;
        }
        cur = next;
    }
    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrunkItemEntry {
    pub guid: [u64; 2],
    pub item_hash: u32,
    pub slot_id: u32,
    pub name: String,
    pub quantity: i64,
    pub is_weapon: bool,
}

#[derive(Clone, Debug, Default)]
pub struct WeaponSnapshot {
    pub ready: bool,
    pub current_hash: u32,
    pub active_char_hash: u32,
    pub active_char_is_male: bool,
    pub weapons: Vec<WeaponEntry>,
    pub stashed_weapons: Vec<WeaponEntry>,
    pub trunk_weapons: Vec<WeaponEntry>,
    pub trunk_available: bool,
    pub trunk_inv_id: i32,
    pub trunk_door_open: bool,
    pub near_trunk: bool,
    pub trunk_prompt_active: bool,
    pub ped_armor: f32,
    pub trunk_items: Vec<TrunkItemEntry>,
    pub last_trunk_debug: String,
    pub inventory_items: Vec<InventoryItemEntry>,
}

#[derive(Clone, Copy)]
struct MeterSample {
    health: i32,
    max_health: i32,
    armor: f32,
    focus_meter: f32,
    focus_active: bool,
    sprinting: bool,
    // None means native alpha is suppressed or otherwise unavailable.
    native_visible: Option<bool>,
}

#[derive(Clone, Copy, Default)]
struct MeterVisibility {
    previous: Option<MeterSample>,
    health_reveal_until: Option<Instant>,
    armor_reveal_until: Option<Instant>,
    focus_reveal_until: Option<Instant>,
    stamina_reveal_until: Option<Instant>,
    last_reason: Option<&'static str>,
    show_health: bool,
    show_armor: bool,
    show_focus: bool,
    show_vitals: bool,
    show_stamina: bool,
}

impl MeterVisibility {
    fn next(mut self, now: Instant, gameplay_active: bool, sample: MeterSample) -> Self {
        self.show_health = false;
        self.show_armor = false;
        self.show_focus = false;
        self.show_vitals = false;
        self.show_stamina = false;
        if !gameplay_active {
            if let Some(prev) = &mut self.previous {
                prev.native_visible = None;
            }
            return self;
        }

        // The first active sample establishes a baseline without flashing vitals.
        if let Some(prev) = self.previous.replace(sample) {
            let native_edge = prev.native_visible == Some(false) && sample.native_visible == Some(true);
            let health_ratio = if sample.max_health > 0 {
                sample.health as f32 / sample.max_health as f32
            } else {
                1.0
            };

            // Health: reveal on delta (4s), stay on only when genuinely low (<50%), or on native reveal edge.
            if sample.health != prev.health {
                self.last_reason = Some("health_delta");
                self.health_reveal_until = Some(now + Duration::from_secs(4));
            } else if health_ratio < 0.50 {
                self.last_reason = Some("health_low");
                self.health_reveal_until = Some(now + Duration::from_secs(4));
            } else if native_edge {
                self.last_reason = Some("native_edge");
                self.health_reveal_until = Some(now + Duration::from_secs(4));
            }

            // Armor: reveal on armor delta (incl. break to 0), on HP loss while wearing armor,
            // or on native reveal edge ONLY when armor is actually equipped (> 0.5).
            if (sample.armor - prev.armor).abs() > 0.25 {
                self.last_reason = Some("armor_delta");
                self.armor_reveal_until = Some(now + Duration::from_secs(4));
            } else if (sample.health < prev.health || native_edge) && sample.armor > 0.5 {
                self.armor_reveal_until = Some(now + Duration::from_secs(4));
            }

            // Focus: reveal while active (+3s tail), on meter delta (>0.5), or on native edge when non-empty.
            if sample.focus_active {
                self.last_reason = Some("focus_active");
                self.focus_reveal_until = Some(now + Duration::from_secs(3));
            } else if (sample.focus_meter - prev.focus_meter).abs() > 0.5 {
                self.last_reason = Some("focus_delta");
                self.focus_reveal_until = Some(now + Duration::from_secs(3));
            } else if native_edge && sample.focus_meter > 0.5 {
                self.focus_reveal_until = Some(now + Duration::from_secs(4));
            }

            if prev.sprinting && !sample.sprinting {
                self.stamina_reveal_until = Some(now + Duration::from_secs(2));
            }
        }
        self.show_health = self.health_reveal_until.is_some_and(|until| now < until);
        self.show_armor = self.armor_reveal_until.is_some_and(|until| now < until);
        self.show_focus = sample.focus_active
            || self.focus_reveal_until.is_some_and(|until| now < until);
        self.show_vitals = self.show_health || self.show_armor || self.show_focus;
        self.show_stamina = sample.sprinting
            || self.stamina_reveal_until.is_some_and(|until| now < until);
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct HudTelemetrySnapshot {
    pub ready: bool,
    pub gameplay_active: bool,
    pub guard_initial_loading: bool,
    pub guard_loading: bool,
    pub guard_faded_out: bool,
    pub guard_cutscene: bool,
    pub guard_gameplay_cam: bool,
    pub is_sprinting: bool,
    pub show_health_dynamic: bool,
    pub show_armor_dynamic: bool,
    pub show_focus_dynamic: bool,
    pub show_vitals_dynamic: bool,
    pub vitals_reveal_reason: &'static str,
    pub show_stamina_bar: bool,
    pub show_money_dynamic: bool,
    pub show_weapon_dynamic: bool,
    pub health: i32,
    pub max_health: i32,
    pub armor: f32,
    pub stamina: f32,
    pub max_stamina: f32,
    pub focus_meter: f32,
    pub focus_active: bool,
    pub cash: i64,
    pub bank: i64,
    pub active_weapon_name: String,
    pub active_weapon_unarmed: bool,
    pub active_ammo_total: i32,
    pub active_max_clip: i32,
    pub active_loaded_rounds: Option<u32>,
    pub wanted_level: i32,
    pub max_wanted_level: i32,
    pub wanted_score: i32,
    pub wanted_evading: bool,
    pub wanted_witnesses: bool,
    pub wanted_pursuers: u32,
    pub player_on_screen: bool,
    pub player_screen_x: f32,
    pub player_screen_y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponCommand {
    Equip(u32),
    EquipFromStash {
        guid: [u64; 2],
        item_hash: u32,
        slot_id: u32,
        from_veh_trunk: bool,
    },
    ToggleInventoryItem {
        guid: [u64; 2],
        item_hash: u32,
        category: WheelCategory,
        is_equipped: bool,
        is_stackable: bool,
    },
    #[allow(dead_code)]
    TakeFromTrunk {
        guid: [u64; 2],
        item_hash: u32,
        slot_id: u32,
        is_weapon: bool,
    },
    #[allow(dead_code)]
    StowToTrunk {
        weapon_hash: u32,
    },
    StowLongarms,
    TakeAmmoPack,
    ToggleTrunkDoor,
}

// ABI verified 0x144bf3aef: global radio audio mutex (0x140004b40 acquire / 0x144d9dab0 release).
const RVA_RADIO_LOCK: usize = 0x0AAD_44E0;
// ABI verified 0x140004b40: (lock*) -> void.
const RVA_RADIO_LOCK_ACQUIRE: usize = 0x0000_4B40;
// ABI verified 0x144d9dab0: (lock*) -> void.
const RVA_RADIO_LOCK_RELEASE: usize = 0x04D9_DAB0;
// ABI verified 0x144c08f30: (radio_mgr*, station_hash:u32) -> station*.
const RVA_FIND_RADIO_STATION: usize = 0x009C_9040;
// ABI verified 0x144c08f3f: (station*) -> current_track* (sound_meta* at +0x2f8, sound_hash at +0x8).
const RVA_GET_CURRENT_TRACK: usize = 0x0510_3000;
// ABI verified 0x144ddb100: ECX=bank index -> bank*.
const RVA_RADIO_BANK: usize = 0x04DD_B100;
// ABI verified 0x144e7e0f0: RCX=bank*, EDX=hash, R8D=asset type -> asset*.
const RVA_RADIO_ASSET: usize = 0x04E7_E0F0;
// ABI verified 0x1424607a0: RCX=station*, EDX=category hash, R8=&media hash -> media*.
const RVA_RADIO_MEDIA: usize = 0x0246_07A0;
// ABI verified 0x141168860: RCX=station*, RDX=req80* -> AL valid (type 1 at 0x1411688a0).
const RVA_VALIDATE_TRACK_REQ: usize = 0x0116_8860;
// ABI verified 0x142460c9a: (station_id:u16) -> *const f64 station clock.
const RVA_RADIO_CLOCK_GET: usize = 0x051D_3C40;
// ABI verified 0x142460ccb: (req80*) -> req80* (sets type=1 at +0x8, zeroes +0x10..+0x4b).
const RVA_TRACK_REQ_CTOR: usize = 0x009B_2EC0;
// ABI verified 0x142460d38: (station*) -> void (stops active tracks under station+0x158 lock).
const RVA_STATION_STOP_TRACKS: usize = 0x0243_03A0;
// ABI verified 0x142460d65: (station*, req80*) -> track* (allocates via 0x1411741b0, inits via 0x1411b0bd0, enqueues).
const RVA_STATION_QUEUE_TRACK: usize = 0x0245_E150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SavedRadioTrack {
    // The station hash is the history map key. No engine pointers cross an unlock.
    category_hash: u32,
    media_hash: u32,
}

fn record_track_history(
    hist: &mut HashMap<u32, Vec<SavedRadioTrack>>,
    station_hash: u32,
    track: SavedRadioTrack,
) {
    let tracks = hist.entry(station_hash).or_default();
    if tracks.last() == Some(&track) {
        return;
    }
    if tracks.len() == 16 {
        tracks.remove(0);
    }
    tracks.push(track);
}

fn replay_previous_track(
    tracks: &mut Vec<SavedRadioTrack>,
    current: SavedRadioTrack,
    replay: impl FnOnce(SavedRadioTrack) -> Option<()>,
) -> Option<()> {
    let previous = tracks.iter().rposition(|&track| track != current)?;
    replay(tracks[previous])?;
    // Consume the replayed entry and any current entry only after construction.
    tracks.truncate(previous);
    Some(())
}

fn replace_validated_track(
    validation: u64,
    stop: impl FnOnce() -> Option<()>,
    queue: impl FnOnce() -> Option<u64>,
) -> Option<()> {
    if validation as u8 == 0 {
        return None;
    }
    stop()?;
    // Allocation or initialization may still fail after validation.
    is_canonical(queue()? as usize).then_some(())
}

fn is_canonical(ptr: usize) -> bool {
    (0x10000..=0x0000_7FFF_FFFF_FFFF).contains(&ptr)
}

struct RadioLockGuard<'a> {
    mem: Memory<'a>,
    base: usize,
}

impl<'a> RadioLockGuard<'a> {
    fn acquire(mem: Memory<'a>) -> Option<Self> {
        let base = crate::fwui_hooks::title_base_addr();
        if base == 0 {
            return None;
        }
        let lock = (base + RVA_RADIO_LOCK) as u64;
        // ABI verified 0x140004b40: (lock*) -> void.
        unsafe { mem.call_win64(base + RVA_RADIO_LOCK_ACQUIRE, &[lock]) }.ok()?;
        Some(Self { mem, base })
    }

    fn station(&self, hash: u32) -> Option<usize> {
        let mgr = unsafe { self.mem.read_val::<usize>(self.base + RVA_RADIO_MGR_PTR) }
            .filter(|&p| is_canonical(p))?;
        // ABI verified 0x144c08f30: (radio_mgr*, station_hash:u32) -> station*.
        let station = unsafe {
            self.mem.call_win64(self.base + RVA_FIND_RADIO_STATION, &[mgr as u64, hash.into()])
        }.ok()? as usize;
        // A fallback station returned by the manager must never enter this history.
        // ABI verified 0x142460193: station+0x360 -> configuration*, hash at +8.
        if !is_canonical(station) || self.linked_asset_hash(station + 0x360)? != hash {
            return None;
        }
        Some(station)
    }

    fn asset_hash(&self, asset: usize) -> Option<u32> {
        if !is_canonical(asset) {
            return None;
        }
        unsafe { self.mem.read_val::<u32>(asset + 8) }.filter(|&hash| hash != 0)
    }

    fn linked_asset_hash(&self, field: usize) -> Option<u32> {
        self.asset_hash(unsafe { self.mem.read_val::<usize>(field) }?)
    }

    fn current_track(&self, station: usize) -> Option<SavedRadioTrack> {
        // ABI verified 0x1424601c4: (station*) -> current_track*, category +0x2f0, media +0x2f8.
        let track = unsafe {
            self.mem.call_win64(self.base + RVA_GET_CURRENT_TRACK, &[station as u64])
        }.ok()? as usize;
        if !is_canonical(track) {
            return None;
        }
        Some(SavedRadioTrack {
            category_hash: self.linked_asset_hash(track + 0x2f0)?,
            media_hash: self.linked_asset_hash(track + 0x2f8)?,
        })
    }

    fn replay_radio_track(&self, station: usize, saved: SavedRadioTrack) -> Option<()> {
        let Self { mem, base } = *self;
        // ABI verified 0x1424605db: bank index 2 -> bank*.
        let bank = unsafe { mem.call_win64(base + RVA_RADIO_BANK, &[2]) }.ok()?;
        if !is_canonical(bank as usize) {
            return None;
        }
        // ABI verified 0x1424605f3: (bank*, category hash, 0x1c) -> category*.
        let category = unsafe {
            mem.call_win64(base + RVA_RADIO_ASSET, &[bank, saved.category_hash.into(), 0x1c])
        }.ok()?;
        if self.asset_hash(category as usize)? != saved.category_hash {
            return None;
        }
        let mut media_hash = saved.media_hash;
        // ABI verified 0x1424605b6: (station*, category hash, &media hash) -> primary media*.
        let media = unsafe {
            mem.call_win64(
                base + RVA_RADIO_MEDIA,
                &[station as u64, saved.category_hash.into(), (&raw mut media_hash) as u64],
            )
        }.ok()?;
        if self.asset_hash(media as usize)? != saved.media_hash {
            return None;
        }

        let clock_id = unsafe { mem.read_val::<u16>(station + 8) }?;
        // ABI verified 0x1451d3c40: (station_id:u16) -> *const f64.
        let clock = unsafe { mem.call_win64(base + RVA_RADIO_CLOCK_GET, &[clock_id.into()]) }
            .ok()? as usize;
        if !is_canonical(clock) {
            return None;
        }
        let now = unsafe { mem.read_val::<f64>(clock) }.filter(|t| t.is_finite() && *t >= 0.)?;
        let mut req = [0u64; 10];
        let descriptor = req.as_mut_ptr() as u64;
        // ABI verified 0x1409b2ec0: (req80*) -> req80*, initializes type 1 at +8.
        let initialized = unsafe { mem.call_win64(base + RVA_TRACK_REQ_CTOR, &[descriptor]) }.ok()?;
        if initialized != descriptor {
            return None;
        }
        req[0] = now.to_bits();
        req[2] = category;
        req[3] = media;

        let args = [station as u64, req.as_mut_ptr() as u64];
        // ABI verified 0x141168860: (station*, req80*) -> AL; type 1 validates +0, +0x10, +0x18.
        let validation = unsafe { mem.call_win64(base + RVA_VALIDATE_TRACK_REQ, &args) }.ok()?;
        replace_validated_track(
            validation,
            || {
                // ABI verified 0x1424303a0: (station*) -> void.
                unsafe { mem.call_win64(base + RVA_STATION_STOP_TRACKS, &[station as u64]) }.ok()?;
                Some(())
            },
            || {
                // ABI verified 0x14245e150: (station*, req80*) -> constructed track* or null.
                unsafe { mem.call_win64(base + RVA_STATION_QUEUE_TRACK, &args) }.ok()
            },
        )
    }
}

impl Drop for RadioLockGuard<'_> {
    fn drop(&mut self) {
        let lock = (self.base + RVA_RADIO_LOCK) as u64;
        // ABI verified 0x144d9dab0: (lock*) -> void.
        if let Err(signal) = unsafe { self.mem.call_win64(self.base + RVA_RADIO_LOCK_RELEASE, &[lock]) } {
            eprintln!("viui: radio lock release failed (signal {signal})");
        }
    }
}

fn snapshot_current_radio_track(mem: Memory, station_hash: u32) -> Option<SavedRadioTrack> {
    let guard = RadioLockGuard::acquire(mem)?;
    guard.current_track(guard.station(station_hash)?)
}

fn play_saved_radio_track(
    mem: Memory,
    station_hash: u32,
    saved: SavedRadioTrack,
) -> Result<(), &'static str> {
    let guard = RadioLockGuard::acquire(mem).ok_or("radio lock unavailable")?;
    let station = guard.station(station_hash).ok_or("station unavailable")?;
    guard
        .replay_radio_track(station, saved)
        .ok_or("track reconstruction failed")
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub enum Playback {
    #[default]
    Idle,
    Tuning,
    Reconstructing,
    Playing,
    Failed,
}

impl Playback {
    fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Tuning => "tuning",
            Self::Reconstructing => "reconstructing",
            Self::Playing => "playing",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, PartialEq)]
enum PlaybackRequest {
    Tune(u32),
    Replay(u32, SavedRadioTrack),
}

#[derive(Default)]
struct PlaylistController {
    state: Playback,
    id: Option<String>,
    cursor: Option<usize>,
    pending: Option<usize>,
    remaining: VecDeque<usize>,
    visited: HashSet<usize>,
    target: Track,
    origin: Option<u32>,
    elapsed: Duration,
    sampled_at: Option<Instant>,
    progress: Option<(f32, f32)>,
    last_error: Option<&'static str>,
    seek_until: Option<Instant>,
}

impl PlaylistController {
    fn cancel(&mut self) {
        *self = Self::default();
    }

    fn fail(&mut self, reason: &'static str) {
        self.cancel();
        self.state = Playback::Failed;
        self.last_error = Some(reason);
    }

    fn select(&mut self, track: Track, position: Option<usize>) {
        self.target = track;
        self.pending = position;
        self.origin = None;
        self.state = Playback::Tuning;
        self.elapsed = Duration::ZERO;
        self.sampled_at = None;
        self.progress = None;
    }

    // Remap positions, since two occurrences of the same song are independent.
    fn reindex(&mut self, map: impl Fn(usize) -> Option<usize>) {
        self.cursor = self.cursor.and_then(&map);
        self.pending = self.pending.and_then(&map);
        if (self.state == Playback::Playing && self.cursor.is_none())
            || (self.state != Playback::Playing && self.pending.is_none())
        {
            self.cancel();
            return;
        }
        self.visited = self.visited.drain().filter_map(&map).collect();
        self.remaining = self.remaining.drain(..).filter_map(map).collect();
    }

    fn try_next(&mut self, lib: &RadioLibrary, reason: &'static str) {
        if let Some(p) = self.id.as_deref().and_then(|id| lib.playlist(id)) {
            while let Some(i) = self.remaining.pop_front() {
                if let Some(t) = p.tracks.get(i).and_then(|id| lib.track(id)) {
                    self.select(t.clone(), Some(i));
                    return;
                }
            }
        }
        self.fail(reason);
    }

    // Build one finite pass, including duplicate songs as distinct positions.
    fn advance(&mut self, lib: &RadioLibrary, explicit: Option<usize>, back: bool, natural: bool) {
        let Some(p) = self.id.as_deref().and_then(|id| lib.playlist(id)) else {
            self.cancel();
            return;
        };
        let len = p.tracks.len();
        let at = self.pending.or(self.cursor).unwrap_or_default();
        let mut order: Vec<_> = (0..len).collect();
        if let Some(start) = explicit {
            order.rotate_left(start);
            if p.repeat != RepeatMode::All {
                order.truncate(len - start);
            }
        } else if natural && p.repeat == RepeatMode::One {
            order = vec![at];
        } else if p.shuffle {
            use std::hash::BuildHasher;
            self.visited.insert(at);
            if self.visited.len() == len && p.repeat == RepeatMode::All {
                self.visited.clear();
            }
            order.retain(|i| !self.visited.contains(i));
            let seed = std::collections::hash_map::RandomState::new();
            order.sort_unstable_by_key(|i| (*i == at, seed.hash_one(i)));
        } else if back {
            order.reverse();
            order.rotate_left(len - at);
            if p.repeat != RepeatMode::All {
                order.truncate(at);
            }
        } else {
            order.rotate_left(at + 1);
            if p.repeat != RepeatMode::All {
                order.truncate(len - at - 1);
            }
        }
        if order.is_empty() {
            self.cancel();
            return;
        }
        self.remaining = order.into();
        self.try_next(lib, "no available playlist track");
    }

    fn suspend(&mut self) {
        self.sampled_at = None;
        self.progress = None;
    }

    fn poll(&mut self, r: &RadioSnapshot, dt: Duration) -> Option<PlaybackRequest> {
        if matches!(self.state, Playback::Idle | Playback::Failed) {
            return None;
        }
        if !r.has_radio || (!r.radio_on && self.state != Playback::Tuning) {
            self.cancel();
            return None;
        }
        if r.paused || self.seek_until.is_some_and(|until| Instant::now() < until) {
            self.suspend();
            return None;
        }
        self.elapsed += dt;
        let station = self.target.station_hash;
        let committed = r.radio_on && r.playing_hash == Some(station);
        let retuning = r.retuning;
        if self.state != Playback::Playing && self.elapsed >= Duration::from_secs(5) {
            self.try_next(&r.library, "radio playback timeout");
            return None;
        }
        if self.state == Playback::Tuning {
            if !r.stations.iter().any(|s| s.hash == station) {
                self.try_next(&r.library, "station unavailable");
                return None;
            }
            if !committed {
                if self.origin.is_none() {
                    self.origin = Some(r.playing_hash.unwrap_or_default());
                    return Some(PlaybackRequest::Tune(station));
                }
                if r.playing_hash
                    .is_some_and(|h| h != 0 && Some(h) != self.origin)
                {
                    self.cancel();
                }
                return None;
            }
            if retuning {
                return None;
            }
            self.state = Playback::Reconstructing;
            self.elapsed = Duration::ZERO;
            return Some(PlaybackRequest::Replay(
                station,
                SavedRadioTrack {
                    category_hash: self.target.category_hash,
                    media_hash: self.target.track_sound_hash,
                },
            ));
        }
        if !committed || retuning {
            if r.playing_hash.is_some_and(|h| h != 0 && h != station) {
                self.cancel();
            } else {
                self.suspend();
            }
            return None;
        }
        let Some((_, category, media)) = r.identity() else {
            return None;
        };
        let matches =
            category == self.target.category_hash && media == self.target.track_sound_hash;
        let time = r.track_time_s;
        let duration = r.track_duration_s;
        if r.track_clock_unavailable || !time.is_finite() || time < 0. {
            return None;
        }
        if self.state == Playback::Reconstructing {
            if !matches {
                self.progress = None;
                return None;
            }
            if self.progress.is_some_and(|(prev, _)| time > prev) {
                self.state = Playback::Playing;
                self.cursor = self.pending.take();
                self.remaining.clear();
                self.last_error = None;
            }
        } else {
            let finished = self.progress.is_some_and(|(prev, len)| {
                len.is_finite()
                    && len > 0.
                    && prev > 0.
                    && prev <= len + 0.5
                    && prev >= len - (len * 0.1).min(1.5)
                    && (!matches || (time < prev && time <= (len * 0.1).min(1.5)))
            });
            if finished {
                self.advance(&r.library, None, false, true);
                return None;
            }
            if !matches {
                self.cancel();
                return None;
            }
        }
        self.progress = Some((time, duration));
        None
    }
}

impl RadioSnapshot {
    fn identity(&self) -> Option<(u32, u32, u32)> {
        let station = self.playing_hash?;
        (self.has_radio
            && self.radio_on
            && station != 0
            && station == self.active_hash
            && self.current_track_category_hash != 0
            && self.current_track_media_hash != 0
            && self.current_track_media_hash == self.track_sound_hash
            && !self.retuning)
        .then_some((
            station,
            self.current_track_category_hash,
            self.track_sound_hash,
        ))
    }

    pub fn current_song(&self) -> Option<Track> {
        let (station, category, media) = self.identity()?;
        Some(Track {
            id: Track::key(station, category, media),
            station_hash: station,
            category_hash: category,
            track_sound_hash: media,
            title: self.current_track_title.clone(),
            artist: self.current_track_artist.clone(),
            duration_s: self.track_duration_s,
        })
    }

    pub fn accepts(&self, cmd: &LibraryCommand) -> bool {
        self.library.valid(
            cmd,
            self.playlist_id.as_deref(),
            self.current_song().as_ref(),
        )
    }

    pub fn panel_status(&self, favorites_count: usize) -> serde_json::Value {
        serde_json::json!({
            "has_radio": self.has_radio,
            "retuning": self.retuning,
            "retuning_native_available": self.retuning_native_available,
            "radio_on": self.radio_on,
            "paused": self.paused,
            "active_index": self.active_index,
            "active_hash": format!("{:#010x}", self.active_hash),
            "playing_hash": self.playing_hash.map(|h| format!("{h:#010x}")),
            "tuned_hash": self.tuned_hash.map(|h| format!("{h:#010x}")),
            "volume": self.volume,
            "track_time_s": self.track_time_s,
            "track_duration_s": self.track_duration_s,
            "track_sound_hash": format!("{:#010x}", self.track_sound_hash),
            "now_playing": self.now_playing,
            "station_count": self.stations.len(),
            "station_names": self.stations.iter().take(12).map(|s| s.name.as_str()).collect::<Vec<_>>(),
            "last_tune_debug": self.last_tune_debug,
            "favorites_count": favorites_count,
        })
    }

    pub fn library_status(&self) -> serde_json::Value {
        serde_json::json!({
            "favorites_count": self.library.favorites.len(),
            "retuning": self.retuning,
            "retuning_native_available": self.retuning_native_available,
            "playlists_count": self.library.playlists.len(),
            "playback_state": self.playback_state(),
            "playlist_id": self.playlist_id,
            "playlist_position": self.playlist_position,
            "current_category_hash": self.current_track_category_hash,
            "current_media_hash": self.current_track_media_hash,
            "last_replay_error": self.last_replay_error
        })
    }

    pub fn playback_state(&self) -> &'static str {
        self.playback.name()
    }
}

fn replay_previous_radio_track(
    mem: Memory,
    station_hash: u32,
    history: &mut HashMap<u32, Vec<SavedRadioTrack>>,
) -> Option<()> {
    let tracks = history.get_mut(&station_hash)?;
    let guard = RadioLockGuard::acquire(mem)?;
    let station = guard.station(station_hash)?;
    let current = guard.current_track(station)?;
    replay_previous_track(tracks, current, |saved| guard.replay_radio_track(station, saved))
}

/// Manages live game-state polling and thread-safe command execution across Vehicle, Radio, and
/// Weapon domains.
pub struct GameStateProvider {
    pub vehicle: VehicleSnapshot,
    pub radio: RadioSnapshot,
    pub weapons: WeaponSnapshot,
    pub hud: HudTelemetrySnapshot,
    pub weapon_loc_debug: HashMap<u32, Vec<String>>,
    pending_vehicle_cmds: VecDeque<VehicleCommand>,
    playlist: PlaylistController,
    library_path: Option<std::path::PathBuf>,
    pending_radio_cmds: VecDeque<RadioCommand>,
    pending_weapon_cmds: VecDeque<WeaponCommand>,
    pending_draw_weapon: Option<(u32, [u64; 2], u8)>,
    pending_outfit_apply: Option<(u32, (u64, u64), Instant)>,
    last_veh_handle: [u64; 2],
    last_known_veh_handle: [u64; 2],
    ped_inv_id: i32,
    active_trunk_inv_id: i32,
    ped_weapon_guids: HashMap<u32, ([u64; 2], u32)>,
    valid_weapons: Option<Vec<u32>>,
    weapon_name_cache: HashMap<u32, (String, bool)>,
    weapon_cat_cache: HashMap<u32, WheelCategory>,
    last_radio_scan: Instant,
    last_weapon_scan: Instant,
    last_hud_scan: Instant,
    last_inv_refresh: Instant,
    last_inv_items_scan: Instant,
    user_radio_volume: Option<f32>,
    paused_station_hash: u32,
    radio_track_history: HashMap<u32, Vec<SavedRadioTrack>>,
    trunk_prompt_active: bool,
    cached_inv_items: Vec<InventoryItemEntry>,
    cached_stashed_weapons: Vec<WeaponEntry>,
    cached_trunk_items: Vec<TrunkItemEntry>,
    cached_char_roots: Option<CharacterInvRoots>,
    last_worn_by_cat: HashMap<(u32, WheelCategory), [u64; 2]>,
    pub wheel_probe_items: Vec<serde_json::Value>,
    pub wheel_probe_ped_inv_id: i32,
    pub wheel_probe_raw_count: i32,
    last_trunk_debug: String,
    slowmo_scale: Option<f32>,
    hud_prev_initialized: bool,
    meters: MeterVisibility,
    prev_cash: i64,
    prev_bank: i64,
    prev_weapon_hash: u32,
    prev_ammo_total: i32,
    money_reveal_until: Instant,
    weapon_reveal_until: Instant,
}

impl Default for GameStateProvider {
    fn default() -> Self {
        let past = Instant::now() - Duration::from_secs(10);
        Self {
            vehicle: VehicleSnapshot::default(),
            radio: RadioSnapshot::default(),
            weapons: WeaponSnapshot::default(),
            hud: HudTelemetrySnapshot::default(),
            weapon_loc_debug: HashMap::new(),
            pending_vehicle_cmds: VecDeque::new(),
            playlist: PlaylistController::default(),
            library_path: None,
            pending_radio_cmds: VecDeque::new(),
            pending_weapon_cmds: VecDeque::new(),
            pending_draw_weapon: None,
            pending_outfit_apply: None,
            last_veh_handle: [0, 0],
            last_known_veh_handle: [0, 0],
            ped_inv_id: -1,
            active_trunk_inv_id: -1,
            ped_weapon_guids: HashMap::new(),
            valid_weapons: None,
            weapon_name_cache: HashMap::new(),
            weapon_cat_cache: HashMap::new(),
            last_radio_scan: past,
            last_weapon_scan: past,
            last_hud_scan: past,
            last_inv_refresh: past,
            last_inv_items_scan: past,
            user_radio_volume: None,
            paused_station_hash: 0,
            radio_track_history: HashMap::new(),
            trunk_prompt_active: false,
            cached_inv_items: Vec::new(),
            cached_stashed_weapons: Vec::new(),
            cached_trunk_items: Vec::new(),
            cached_char_roots: None,
            last_worn_by_cat: HashMap::new(),
            wheel_probe_items: Vec::new(),
            wheel_probe_ped_inv_id: -1,
            wheel_probe_raw_count: 0,
            last_trunk_debug: String::new(),
            slowmo_scale: None,
            hud_prev_initialized: false,
            meters: MeterVisibility::default(),
            prev_cash: 0,
            prev_bank: 0,
            prev_weapon_hash: 0,
            prev_ammo_total: -1,
            money_reveal_until: past,
            weapon_reveal_until: past,
        }
    }
}

// ABI verified 0x4a8fb40: reads 5 cells [veh0, veh1, mode, 0, 1]
fn headlight_args(veh: [u64; 2], mode: u32) -> [u64; 5] {
    [veh[0], veh[1], u64::from(mode), 0, 1]
}

#[test]
fn headlight_cells_keep_both_handle_words_and_flags() {
    assert_eq!(headlight_args([u64::MAX, 42], 2), [u64::MAX, 42, 2, 0, 1]);
}

#[test]
fn vehicle_commands_reject_unverified_indices_and_extra_arguments() {
    use VehicleCommand::*;
    assert_eq!(VehicleCommand::parse("window_up", Some(3)), Some(SetWindow { index: 3, down: false }));
    assert_eq!(VehicleCommand::parse("door_open", Some(5)), Some(SetDoor { index: 5, open: true }));
    assert_eq!(VehicleCommand::parse("lights", Some(3)), Some(SetHeadlights(3)));
    for (name, arg) in [("lights", 4), ("window_down", 4), ("door_shut", 6), ("roof", 0), ("engine", u32::MAX)] {
        assert_eq!(VehicleCommand::parse(name, Some(arg)), None);
    }
}

impl GameStateProvider {
    pub fn queue_vehicle_cmd(&mut self, cmd: VehicleCommand) -> bool {
        if self.pending_vehicle_cmds.len() >= 16 {
            return false;
        }
        self.pending_vehicle_cmds.push_back(cmd);
        true
    }

    pub fn with_library(path: std::path::PathBuf) -> Self {
        let mut provider = Self::default();
        match RadioLibrary::load(&path) {
            Ok(lib) => {
                provider.radio.library = Arc::new(lib);
                provider.library_path = Some(path);
            }
            Err(e) => eprintln!(
                "VIUI radio library {} unreadable, preserving file: {e}",
                path.display()
            ),
        }
        provider
    }

    fn publish_playback(&mut self) {
        self.radio.playback = self.playlist.state;
        self.radio.playlist_id.clone_from(&self.playlist.id);
        self.radio.playlist_position = self.playlist.cursor.map(|i| i + 1);
        self.radio.last_replay_error = self.playlist.last_error;
    }

    fn library_action(&mut self, cmd: LibraryCommand) -> Result<(), String> {
        use LibraryCommand::*;
        let current = self.radio.current_song();
        let lib = &self.radio.library;
        let active = self.playlist.id.as_deref();
        if !lib.valid(&cmd, active, current.as_ref()) {
            return Err("invalid or stale library action".into());
        }
        match cmd {
            Stop => self.playlist.cancel(),
            Play(id, i) => {
                self.playlist.cancel();
                self.playlist.id = Some(id);
                self.playlist.advance(lib, Some(i), false, false);
            }
            Song(id) => {
                let t = lib
                    .track(&id)
                    .cloned()
                    .or(current)
                    .ok_or("song unavailable")?;
                self.playlist.cancel();
                self.playlist.select(t, None);
            }
            edit => {
                let mut next = (**lib).clone();
                next.edit(edit.clone(), active, current)?;
                next.save(self.library_path.as_deref().ok_or("library unavailable")?)?;
                match edit {
                    DeletePlaylist(id) if Some(id.as_str()) == active => self.playlist.cancel(),
                    Remove(id, i) if Some(id.as_str()) == active => {
                        self.playlist.reindex(|pos| match pos.cmp(&i) {
                            std::cmp::Ordering::Equal => None,
                            std::cmp::Ordering::Greater => Some(pos - 1),
                            std::cmp::Ordering::Less => Some(pos),
                        });
                    }
                    Move(id, from, to) if Some(id.as_str()) == active => {
                        self.playlist.reindex(|pos| Some(if pos == from {
                            to
                        } else if from < pos && pos <= to {
                            pos - 1
                        } else if to <= pos && pos < from {
                            pos + 1
                        } else {
                            pos
                        }));
                    }
                    Shuffle(_) => self.playlist.visited.clear(),
                    _ => {}
                }
                self.radio.library = Arc::new(next);
            }
        }
        Ok(())
    }

    fn drive_playlist(
        &mut self,
        natives: Natives,
        mem: Memory,
        ped: [u64; 2],
        veh: Option<[u64; 2]>,
    ) {
        let now = Instant::now();
        let dt = self.playlist.sampled_at.replace(now).map_or(Duration::ZERO, |last| now - last);
        match self.playlist.poll(&self.radio, dt) {
            Some(PlaybackRequest::Tune(hash)) => self.execute_radio_cmd(
                natives,
                mem,
                ped,
                veh,
                RadioCommand::TuneStation { index: None, hash },
            ),
            Some(PlaybackRequest::Replay(hash, saved)) => {
                if let Err(e) = play_saved_radio_track(mem, hash, saved) {
                    self.playlist.try_next(&self.radio.library, e);
                }
            }
            None => {}
        }
        self.publish_playback();
    }

    pub fn queue_radio_cmd(&mut self, cmd: RadioCommand) {
        if self.pending_radio_cmds.len() < 16 {
            self.pending_radio_cmds.push_back(cmd);
        }
    }

    pub fn queue_weapon_cmd(&mut self, cmd: WeaponCommand) {
        if self.pending_weapon_cmds.len() < 16 {
            self.pending_weapon_cmds.push_back(cmd);
        }
    }

    pub fn set_trunk_prompt_active(&mut self, active: bool) {
        self.trunk_prompt_active = active;
        self.weapons.trunk_prompt_active = active;
    }

    pub fn char_roots_debug(&self) -> String {
        self.cached_char_roots
            .as_ref()
            .map(|r| r.debug.clone())
            .unwrap_or_default()
    }

    /// Engages a custom time scale (`0.10..=0.99`) or releases (`None` / `>= 0.99` -> `1.0x`)
    /// via `MISC::SET_TIME_SCALE`.
    pub fn sync_slowmo(&mut self, natives: Natives, target_scale: Option<f32>) {
        if !natives.on_script_thread() {
            return;
        }
        let normalized = target_scale
            .filter(|s| s.is_finite() && *s < 0.99)
            .map(|s| s.clamp(0.10, 0.98));
        if self.slowmo_scale == normalized {
            return;
        }
        match normalized {
            Some(scale) => {
                if natives.exists(H_SET_TIME_SCALE) {
                    let _ = call_void(natives, H_SET_TIME_SCALE, &[u64::from(scale.to_bits())]);
                    self.slowmo_scale = Some(scale);
                }
            }
            None => self.reset_slowmo(natives),
        }
    }

    pub fn reset_slowmo(&mut self, natives: Natives) {
        if self.slowmo_scale.is_none() {
            return;
        }
        if natives.on_script_thread() {
            if natives.exists(H_SET_TIME_SCALE) {
                let _ = call_void(natives, H_SET_TIME_SCALE, &[u64::from(1.0_f32.to_bits())]);
            }
            if natives.exists(H_RESET_TIME_SCALE_EFFECTS) {
                let _ = call_void(natives, H_RESET_TIME_SCALE_EFFECTS, &[]);
            }
        }
        self.slowmo_scale = None;
    }

    pub fn unfreeze_radio_on_shutdown(&mut self, natives: Natives) {
        self.pending_radio_cmds.clear();
        self.playlist.cancel();
        self.publish_playback();
        if self.paused_station_hash != 0 && natives.on_script_thread() {
            self.unfreeze_if_paused(natives);
        }
    }

    fn unfreeze_if_paused(&mut self, natives: Natives) {
        if self.paused_station_hash != 0 {
            if natives.exists(H_UNFREEZE_RADIO_STATION) {
                let _ = call_void(
                    natives,
                    H_UNFREEZE_RADIO_STATION,
                    &[u64::from(self.paused_station_hash)],
                );
            }
            self.paused_station_hash = 0;
            self.radio.paused = false;
        }
    }

    fn playing_station(natives: Natives, veh: Option<[u64; 2]>) -> Option<u32> {
        if let Some(veh) = veh {
            // ABI verified 0x4bf40d0: vehicle [u64; 2] -> playing hash u32.
            return natives.exists(H_GET_ENTITY_RADIO_STATION)
                .then(|| call_u32(natives, H_GET_ENTITY_RADIO_STATION, &veh))
                .flatten();
        }
        // ABI verified 0x144bf48c0: () -> player station hash u32.
        natives.exists(H_GET_PLAYER_RADIO_STATION_HASH)
            .then(|| call_u32(natives, H_GET_PLAYER_RADIO_STATION_HASH, &[]))
            .flatten()
            .filter(|&hash| hash != 0)
    }

    fn resolve_active_station_hash(&self, natives: Natives, veh: Option<[u64; 2]>) -> u32 {
        Self::playing_station(natives, veh).unwrap_or(self.radio.active_hash)
    }

    /// Runs on the script tick thread: executes queued commands and refreshes live snapshots.
    pub fn tick(
        &mut self,
        natives: Natives,
        mem: Memory,
        player_ready: bool,
        native_vitals_vis: Option<bool>,
        native_top_right_vis: bool,
        fast_radio_poll: bool,
        game_paused: bool,
    ) {
        if !player_ready || !natives.on_script_thread() {
            self.vehicle = VehicleSnapshot::default();
            self.radio.has_radio = false;
            self.playlist.suspend();
            self.weapons.ready = false;
            self.hud.ready = false;
            self.pending_vehicle_cmds.clear();
            self.pending_radio_cmds.clear();
            self.pending_weapon_cmds.clear();
            self.pending_draw_weapon = None;
            if let Some((coll, _, _)) = self.pending_outfit_apply.take()
                && natives.on_script_thread()
                && natives.exists(H_RELEASE_OUTFIT_COLLECTION)
            {
                let _ = call_void(natives, H_RELEASE_OUTFIT_COLLECTION, &[u64::from(coll)]);
            }
            self.last_veh_handle = [0, 0];
            return;
        }

        let Some(ped) = player_ped(natives) else {
            self.playlist.suspend();
            self.vehicle = VehicleSnapshot::default();
            self.weapons.ready = false;
            self.hud.ready = false;
            return;
        };

        let veh = vehicle_of_ped(natives, ped);

        // 1. Vehicle commands & refresh.
        if veh.unwrap_or_default() != self.last_veh_handle {
            self.last_radio_scan = Instant::now() - Duration::from_secs(10);
            self.pending_vehicle_cmds.clear();
        }
        if let Some(veh) = veh {
            if veh != self.last_veh_handle {
                self.last_veh_handle = veh;
                self.last_known_veh_handle = veh;
                self.vehicle.name.clear();
                self.vehicle.left_blinker_on = false;
                self.vehicle.right_blinker_on = false;
                self.vehicle.hazards_on = false;
            }
            while let Some(cmd) = self.pending_vehicle_cmds.pop_front() {
                self.execute_vehicle_cmd(natives, veh, cmd);
            }
            if self.vehicle.name.is_empty() && natives.exists(H_VEHICLE_NAME_HASH) {
                self.vehicle.name = call_u32(natives, H_VEHICLE_NAME_HASH, &veh)
                    .filter(|&hash| hash != 0)
                    .and_then(|hash| resolve_localized_text(mem, hash))
                    .unwrap_or_default();
            }
            self.refresh_vehicle(natives, veh);
        } else {
            self.vehicle = VehicleSnapshot::default();
            self.pending_vehicle_cmds.clear();
            self.last_veh_handle = [0, 0];
        }

        // 2. Radio commands & throttled station enumeration (100ms while Radio/X-menu is open).
        if self.pending_radio_cmds.iter().any(|cmd| matches!(cmd, RadioCommand::Library(LibraryCommand::Favorite))) {
            let expected = self.radio.identity();
            self.refresh_radio(natives, mem, veh);
            if self.radio.identity() != expected {
                self.pending_radio_cmds.retain(|cmd| !matches!(cmd, RadioCommand::Library(LibraryCommand::Favorite)));
                eprintln!("VIUI radio library: song changed before favorite request");
            }
        }
        while let Some(cmd) = self.pending_radio_cmds.pop_front() {
            match cmd {
                RadioCommand::TurnOff | RadioCommand::TuneStation { .. } => self.playlist.cancel(),
                RadioCommand::SeekTrack(_) | RadioCommand::RestartTrack => {
                    self.playlist.suspend();
                    self.playlist.seek_until = Some(Instant::now() + Duration::from_secs(1));
                }
                _ => {}
            }
            self.execute_radio_cmd(natives, mem, ped, veh, cmd);
            self.last_radio_scan = Instant::now() - Duration::from_secs(10);
        }
        let radio_interval = if fast_radio_poll || self.playlist.id.is_some() {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(400)
        };
        let scan_elapsed = self.last_radio_scan.elapsed();
        if scan_elapsed >= radio_interval {
            self.last_radio_scan = Instant::now();
            self.refresh_radio(natives, mem, veh);
            if matches!(self.playlist.state, Playback::Idle | Playback::Failed) {
                self.publish_playback();
            } else if game_paused || Self::gameplay_guards(natives).into_iter().any(|v| v) {
                self.playlist.suspend();
                self.publish_playback();
            } else {
                self.drive_playlist(natives, mem, ped, veh);
            }
        }

        // 3. Weapon commands & throttled inventory refresh.
        while let Some(cmd) = self.pending_weapon_cmds.pop_front() {
            self.execute_weapon_cmd(natives, mem, ped, cmd);
            self.last_weapon_scan = Instant::now() - Duration::from_secs(10);
            self.last_hud_scan = Instant::now() - Duration::from_secs(10);
            self.last_inv_items_scan = Instant::now() - Duration::from_secs(10);
        }
        if let Some((hash, guid, ticks_left)) = self.pending_draw_weapon {
            let carried = is_weapon_guid_equipped(natives, ped, self.ped_inv_id, hash, guid)
                || (natives.exists(H_IS_PED_CARRYING_WEAPON)
                    && call_bool(natives, H_IS_PED_CARRYING_WEAPON, &[ped[0], ped[1], u64::from(hash)]));
            let assets_ready = !natives.exists(H_HAS_WEAPON_ASSETS_LOADED_FOR_PED)
                || call_bool(
                    natives,
                    H_HAS_WEAPON_ASSETS_LOADED_FOR_PED,
                    &[ped[0], ped[1], u64::from(hash)],
                );
            if carried && (assets_ready || ticks_left <= 3) {
                // Pass force_in_hand=0 so the ped plays the natural equip/draw animation once
                // the weapon's streaming assets are resident.
                if natives.exists(H_SET_CURRENT_PED_WEAPON_BY_GUID) && (guid[0] | guid[1]) != 0 {
                    let mut g = guid;
                    let _ = call_void(
                        natives,
                        H_SET_CURRENT_PED_WEAPON_BY_GUID,
                        &[ped[0], ped[1], g.as_mut_ptr() as u64, 0, 0, 0, 0, 4],
                    );
                } else if natives.exists(H_SET_CURRENT_PED_WEAPON) && hash != 0 {
                    let _ = call_void(
                        natives,
                        H_SET_CURRENT_PED_WEAPON,
                        &[ped[0], ped[1], u64::from(hash), 0, 0, 0, 0, 4],
                    );
                }
                self.pending_draw_weapon = None;
                let past = Instant::now() - Duration::from_secs(10);
                self.last_weapon_scan = past;
                self.last_hud_scan = past;
                self.last_inv_items_scan = past;
            } else if ticks_left <= 1 {
                self.pending_draw_weapon = None;
            } else {
                self.pending_draw_weapon = Some((hash, guid, ticks_left - 1));
            }
        }
        if let Some((coll, key, since)) = self.pending_outfit_apply {
            let loaded = natives.exists(H_HAS_OUTFIT_REQUEST_LOADED)
                && call_bool(natives, H_HAS_OUTFIT_REQUEST_LOADED, &[key.0, key.1]);
            if loaded {
                let applied = natives.exists(H_APPLY_INVENTORY_ITEM_TO_PED)
                    && call_bool(
                        natives,
                        H_APPLY_INVENTORY_ITEM_TO_PED,
                        &[ped[0], ped[1], key.0, key.1, 0],
                    );
                if natives.exists(H_RELEASE_OUTFIT_COLLECTION) {
                    let _ = call_void(natives, H_RELEASE_OUTFIT_COLLECTION, &[u64::from(coll)]);
                }
                self.pending_outfit_apply = None;
                self.last_inv_items_scan = Instant::now() - Duration::from_secs(10);
                self.last_trunk_debug = format!(
                    "wearable_applied ok={applied} ms={}",
                    since.elapsed().as_millis()
                );
            } else if since.elapsed() >= Duration::from_secs(10) {
                if natives.exists(H_RELEASE_OUTFIT_COLLECTION) {
                    let _ = call_void(natives, H_RELEASE_OUTFIT_COLLECTION, &[u64::from(coll)]);
                }
                self.pending_outfit_apply = None;
                self.last_trunk_debug = "wearable_timeout".to_owned();
            }
        }
        if self.last_weapon_scan.elapsed() >= Duration::from_millis(350) {
            self.last_weapon_scan = Instant::now();
            self.refresh_weapons(natives, mem, ped);
        }

        // 4. Independent Modular HUD telemetry refresh (~150 ms cadence).
        if self.last_hud_scan.elapsed() >= Duration::from_millis(150) {
            self.last_hud_scan = Instant::now();
            self.refresh_hud_telemetry(
                natives,
                mem,
                ped,
                native_vitals_vis,
                native_top_right_vis,
            );
        }
    }

    fn execute_vehicle_cmd(&mut self, natives: Natives, veh: [u64; 2], cmd: VehicleCommand) {
        match cmd {
            VehicleCommand::ToggleEngine | VehicleCommand::SetEngine(_) => {
                if natives.exists(H_SET_VEHICLE_ENGINE_ON) {
                    let target_on = match cmd {
                        VehicleCommand::SetEngine(on) => on,
                        _ => !self.vehicle.engine_running,
                    };
                    let disable_auto_start = !target_on;
                    let _ = call_void(
                        natives,
                        H_SET_VEHICLE_ENGINE_ON,
                        &[
                            veh[0],
                            veh[1],
                            u64::from(target_on),
                            1,
                            u64::from(disable_auto_start),
                        ],
                    );
                }
            }
            VehicleCommand::SetHeadlights(mode) => {
                if mode <= 3 && natives.exists(H_SET_HEADLIGHT_STATE_OF_VEHICLE) {
                    // ABI verified 0x4a8fb40: [veh0, veh1, mode, 0, 1].
                    let _ = call_void(natives, H_SET_HEADLIGHT_STATE_OF_VEHICLE, &headlight_args(veh, mode));
                }
            }
            VehicleCommand::CycleHeadlights => {
                if natives.exists(H_SET_HEADLIGHT_STATE_OF_VEHICLE) {
                    let cur = call_u32(natives, H_GET_HEADLIGHT_STATE, &[veh[0], veh[1]])
                        .unwrap_or(self.vehicle.headlight_state)
                        & 7;
                    let next: u32 = match cur {
                        0 => 1,
                        1 => 2,
                        _ => 0,
                    };
                    let _ = call_void(
                        natives,
                        H_SET_HEADLIGHT_STATE_OF_VEHICLE,
                        // ABI verified 0x4a8fb40: reads 5 cells [veh0, veh1, mode, 0, 1]
                        &headlight_args(veh, next),
                    );
                }
            }
            VehicleCommand::ToggleLeftBlinker => {
                if natives.exists(H_SET_VEHICLE_INDICATOR_LIGHTS) {
                    let next = !self.vehicle.left_blinker_on;
                    let _ = call_void(
                        natives,
                        H_SET_VEHICLE_INDICATOR_LIGHTS,
                        &[veh[0], veh[1], 1, u64::from(next)],
                    );
                    let _ = call_void(
                        natives,
                        H_SET_VEHICLE_INDICATOR_LIGHTS,
                        &[veh[0], veh[1], 0, 0],
                    );
                    self.vehicle.left_blinker_on = next;
                    self.vehicle.right_blinker_on = false;
                    self.vehicle.hazards_on = false;
                }
            }
            VehicleCommand::ToggleRightBlinker => {
                if natives.exists(H_SET_VEHICLE_INDICATOR_LIGHTS) {
                    let next = !self.vehicle.right_blinker_on;
                    let _ = call_void(
                        natives,
                        H_SET_VEHICLE_INDICATOR_LIGHTS,
                        &[veh[0], veh[1], 0, u64::from(next)],
                    );
                    let _ = call_void(
                        natives,
                        H_SET_VEHICLE_INDICATOR_LIGHTS,
                        &[veh[0], veh[1], 1, 0],
                    );
                    self.vehicle.right_blinker_on = next;
                    self.vehicle.left_blinker_on = false;
                    self.vehicle.hazards_on = false;
                }
            }
            VehicleCommand::ToggleHazards => {
                if natives.exists(H_SET_VEHICLE_INDICATOR_LIGHTS) {
                    let next = !self.vehicle.hazards_on;
                    let _ = call_void(
                        natives,
                        H_SET_VEHICLE_INDICATOR_LIGHTS,
                        &[veh[0], veh[1], 0, u64::from(next)],
                    );
                    let _ = call_void(
                        natives,
                        H_SET_VEHICLE_INDICATOR_LIGHTS,
                        &[veh[0], veh[1], 1, u64::from(next)],
                    );
                    self.vehicle.hazards_on = next;
                    self.vehicle.left_blinker_on = false;
                    self.vehicle.right_blinker_on = false;
                }
            }
            VehicleCommand::ToggleLocks => {
                if natives.exists(H_SET_VEHICLE_DOORS_LOCKED) {
                    let next_status: u64 = if self.vehicle.doors_locked { 1 } else { 2 };
                    let _ = call_void(
                        natives,
                        H_SET_VEHICLE_DOORS_LOCKED,
                        &[veh[0], veh[1], next_status],
                    );
                }
            }
            VehicleCommand::ToggleDoor(idx) | VehicleCommand::SetDoor { index: idx, .. } => {
                if idx < DOOR_COUNT {
                    let open = match cmd {
                        VehicleCommand::SetDoor { open, .. } => open,
                        _ => !self.vehicle.door_open[idx],
                    };
                    if !open {
                        if natives.exists(H_SET_VEHICLE_DOOR_SHUT) {
                            let _ = call_void(
                                natives,
                                H_SET_VEHICLE_DOOR_SHUT,
                                &[veh[0], veh[1], idx as u64, 0],
                            );
                        }
                    } else if natives.exists(H_SET_VEHICLE_DOOR_OPEN) {
                        let _ = call_void(
                            natives,
                            H_SET_VEHICLE_DOOR_OPEN,
                            &[veh[0], veh[1], idx as u64, 0, 0],
                        );
                    }
                }
            }
            VehicleCommand::CloseAllDoors => {
                if natives.exists(H_SET_VEHICLE_DOOR_SHUT) {
                    for idx in 0..DOOR_COUNT {
                        if self.vehicle.door_open[idx] {
                            let _ = call_void(
                                natives,
                                H_SET_VEHICLE_DOOR_SHUT,
                                &[veh[0], veh[1], idx as u64, 0],
                            );
                        }
                    }
                }
            }
            VehicleCommand::LowerWindows => {
                if natives.exists(H_ROLL_DOWN_WINDOWS) {
                    // ABI verified 0x4a8dad0: [veh0, veh1], engine enumerates present windows.
                    let _ = call_void(natives, H_ROLL_DOWN_WINDOWS, &veh);
                }
            }
            VehicleCommand::SetWindow { index, down } => {
                // 0x5aac7bf indexes 0x66cea70 without bounds checks. Only use the four
                // side-window entries (0x53..0x56) also mapped by 0x1549fa0 via 0x638cff8.
                let hash = if down { H_ROLL_DOWN_WINDOW } else { H_ROLL_UP_WINDOW };
                if index <= 3 && natives.exists(hash) {
                    // ABI verified 0x4a8da70 / 0x4a8db30: [veh0, veh1, index].
                    let _ = call_void(natives, hash, &[veh[0], veh[1], index.into()]);
                }
            }
            VehicleCommand::ToggleRoof | VehicleCommand::LowerRoof(_) => {
                if self.vehicle.is_convertible {
                    let lower = match cmd {
                        VehicleCommand::LowerRoof(lower) => lower,
                        _ => !matches!(self.vehicle.roof_state, 1 | 2),
                    };
                    if !lower {
                        if natives.exists(H_RAISE_CONVERTIBLE_ROOF) {
                            let _ = call_void(
                                natives,
                                H_RAISE_CONVERTIBLE_ROOF,
                                &[veh[0], veh[1], 0],
                            );
                        }
                    } else if natives.exists(H_LOWER_CONVERTIBLE_ROOF) {
                        let _ = call_void(
                            natives,
                            H_LOWER_CONVERTIBLE_ROOF,
                            &[veh[0], veh[1], 0],
                        );
                    }
                }
            }
        }
    }

    fn refresh_vehicle(&mut self, natives: Natives, veh: [u64; 2]) {
        let mut snap = VehicleSnapshot {
            name: std::mem::take(&mut self.vehicle.name),
            in_vehicle: true,
            left_blinker_on: self.vehicle.left_blinker_on,
            right_blinker_on: self.vehicle.right_blinker_on,
            hazards_on: self.vehicle.hazards_on,
            ..Default::default()
        };

        if natives.exists(H_GET_IS_VEHICLE_ENGINE_RUNNING) {
            snap.engine_running =
                call_bool(natives, H_GET_IS_VEHICLE_ENGINE_RUNNING, &[veh[0], veh[1]]);
        }
        if natives.exists(H_GET_HEADLIGHT_STATE) {
            snap.headlight_state =
                call_u32(natives, H_GET_HEADLIGHT_STATE, &[veh[0], veh[1]]).unwrap_or(0) & 7;
        }
        if natives.exists(H_GET_VEHICLE_DOOR_LOCK_STATUS) {
            let status =
                call_u32(natives, H_GET_VEHICLE_DOOR_LOCK_STATUS, &[veh[0], veh[1]]).unwrap_or(1);
            snap.doors_locked = status >= 2;
        }
        for idx in 0..DOOR_COUNT {
            if natives.exists(H_GET_VEHICLE_DOOR_ANGLE_RATIO) {
                let ratio = call_f32(
                    natives,
                    H_GET_VEHICLE_DOOR_ANGLE_RATIO,
                    &[veh[0], veh[1], idx as u64],
                )
                .unwrap_or(0.0);
                snap.door_open[idx] = ratio > 0.08;
            }
        }
        if natives.exists(H_IS_VEHICLE_A_CONVERTIBLE) {
            snap.is_convertible =
                call_bool(natives, H_IS_VEHICLE_A_CONVERTIBLE, &[veh[0], veh[1], 0]);
        }
        if snap.is_convertible && natives.exists(H_GET_CONVERTIBLE_ROOF_STATE) {
            snap.roof_state =
                call_u32(natives, H_GET_CONVERTIBLE_ROOF_STATE, &[veh[0], veh[1]]).unwrap_or(0);
        }

        self.vehicle = snap;
    }

    fn execute_radio_cmd(
        &mut self,
        natives: Natives,
        mem: Memory,
        ped: [u64; 2],
        veh: Option<[u64; 2]>,
        cmd: RadioCommand,
    ) {
        let target = veh.unwrap_or(ped);
        match cmd {
            RadioCommand::Library(action) => {
                if let Err(e) = self.library_action(action) {
                    eprintln!("VIUI radio library: {e}");
                }
            }
            RadioCommand::PrevTrack | RadioCommand::SkipTrack if self.playlist.id.is_some() => {
                self.playlist.advance(&self.radio.library, None, cmd == RadioCommand::PrevTrack, false);
            }
            RadioCommand::PrevTrack | RadioCommand::SkipTrack if self.playlist.state != Playback::Idle => {
                self.playlist.cancel();
                self.execute_radio_cmd(natives, mem, ped, veh, cmd);
            }
            RadioCommand::TuneStation { index, hash } => {
                if hash == 0
                    || !self.radio.stations.iter().any(|s| s.hash == hash && index.is_none_or(|i| i == s.index))
                {
                    self.radio.last_tune_debug = format!("idx={index:?} hash={hash:#010x} unavailable");
                    return;
                }
                let (ok, dbg) = tune_entity_radio(mem, target, index, hash);
                self.radio.last_tune_debug = dbg;
                if ok {
                    self.unfreeze_if_paused(natives);
                    if !self.radio.radio_on && natives.exists(H_TURN_ENTITY_RADIO_ON) {
                        // ABI verified 0x4bfa5c0: [entity0, entity1, true] -> bool.
                        let power = call_bool(natives, H_TURN_ENTITY_RADIO_ON, &[target[0], target[1], 1]);
                        self.radio.last_tune_debug.push_str(&format!(" power_on={power}"));
                    }
                    self.last_radio_scan = Instant::now() - Duration::from_secs(10);
                } else if natives.exists(H_CHANGE_ENTITY_RADIO_STATION) {
                    // Fallback to native wrapper if direct RadioManager lookup failed.
                    // ABI verified 0x4bf27c0: [entity0, entity1, station_hash, true, false] -> submitted.
                    let submitted = call_bool(
                        natives,
                        H_CHANGE_ENTITY_RADIO_STATION,
                        &[target[0], target[1], hash.into(), 1, 0],
                    );
                    self.radio.last_tune_debug.push_str(&format!(" native_fallback={submitted}"));
                    if submitted {
                        self.unfreeze_if_paused(natives);
                        self.last_radio_scan = Instant::now() - Duration::from_secs(10);
                    }
                }
            }
            RadioCommand::TurnOn => {
                self.unfreeze_if_paused(natives);
                let mut ok = false;
                if natives.exists(H_TURN_ENTITY_RADIO_ON) {
                    // ABI verified 0x4bfa5c0: [entity0, entity1, true] -> bool.
                    ok |= call_bool(natives, H_TURN_ENTITY_RADIO_ON, &[target[0], target[1], 1]);
                }
                if veh.is_none() && natives.exists(H_TURN_PLAYER_RADIO_ON) {
                    ok |= call_void(natives, H_TURN_PLAYER_RADIO_ON, &[1]);
                }
                if ok {
                    self.radio.radio_on = true;
                }
                self.last_radio_scan = Instant::now() - Duration::from_secs(10);
            }
            RadioCommand::TurnOff => {
                self.unfreeze_if_paused(natives);
                let mut ok = false;
                if natives.exists(H_TURN_ENTITY_RADIO_OFF) {
                    ok |= call_bool(natives, H_TURN_ENTITY_RADIO_OFF, &[target[0], target[1], 1]);
                }
                if veh.is_none() && natives.exists(H_TURN_PLAYER_RADIO_OFF) {
                    ok |= call_void(natives, H_TURN_PLAYER_RADIO_OFF, &[1]);
                }
                if ok {
                    self.radio.radio_on = false;
                }
                self.last_radio_scan = Instant::now() - Duration::from_secs(10);
            }
            RadioCommand::TogglePause => {
                let want = !self.radio.paused;
                self.execute_radio_cmd(natives, mem, ped, veh, RadioCommand::SetPaused(want));
            }
            RadioCommand::SetPaused(want_pause) => {
                if want_pause {
                    let st_hash = self.resolve_active_station_hash(natives, veh);
                    if st_hash != 0 && natives.exists(H_FREEZE_RADIO_STATION) {
                        if self.paused_station_hash != 0 && self.paused_station_hash != st_hash {
                            self.unfreeze_if_paused(natives);
                        }
                        let _ = call_void(natives, H_FREEZE_RADIO_STATION, &[u64::from(st_hash)]);
                        self.paused_station_hash = st_hash;
                        self.radio.paused = true;
                    }
                } else {
                    self.unfreeze_if_paused(natives);
                }
            }
            RadioCommand::PrevTrack => {
                let st_hash = self.resolve_active_station_hash(natives, veh);
                if st_hash != 0
                    && replay_previous_radio_track(mem, st_hash, &mut self.radio_track_history).is_some()
                {
                    self.unfreeze_if_paused(natives);
                    self.last_radio_scan = Instant::now() - Duration::from_secs(10);
                }
            }
            RadioCommand::SkipTrack => {
                self.unfreeze_if_paused(natives);
                let st_hash = self.resolve_active_station_hash(natives, veh);
                if st_hash != 0 && natives.exists(H_SKIP_RADIO_STATION_FORWARD) {
                    let cur_time = if natives.exists(H_GET_CURRENT_TRACK_TIME) {
                        call_f32(natives, H_GET_CURRENT_TRACK_TIME, &[u64::from(st_hash)])
                            .filter(|v| v.is_finite() && *v >= 0.0)
                    } else {
                        None
                    };
                    let cur_dur = if natives.exists(H_GET_CURRENT_TRACK_DURATION) {
                        call_f32(natives, H_GET_CURRENT_TRACK_DURATION, &[u64::from(st_hash)])
                            .filter(|v| v.is_finite() && *v > 1.0)
                    } else {
                        None
                    };
                    if let (Some(t), Some(d)) = (cur_time, cur_dur)
                        && t < d
                    {
                        if let Some(track) = snapshot_current_radio_track(mem, st_hash) {
                            record_track_history(&mut self.radio_track_history, st_hash, track);
                        }
                        let fwd = ((d - t) + 1.5).clamp(3.0, 600.0);
                        // ABI verified 0x144bf9850: (station_hash:u32, delta:f32) -> bool.
                        if call_bool(
                            natives,
                            H_SKIP_RADIO_STATION_FORWARD,
                            &[u64::from(st_hash), u64::from(fwd.to_bits())],
                        ) {
                            self.last_radio_scan = Instant::now() - Duration::from_secs(10);
                        }
                    }
                }
            }
            RadioCommand::RestartTrack => {
                self.unfreeze_if_paused(natives);
                if natives.exists(H_SKIP_RADIO_CURRENT_TRACK_TO_TIME) {
                    let st_hash = self.resolve_active_station_hash(natives, veh);
                    if st_hash != 0 {
                        let _ = call_void(
                            natives,
                            H_SKIP_RADIO_CURRENT_TRACK_TO_TIME,
                            &[u64::from(st_hash), u64::from(0.0_f32.to_bits())],
                        );
                    }
                }
            }
            RadioCommand::SeekTrack(sec) => {
                self.unfreeze_if_paused(natives);
                if natives.exists(H_SKIP_RADIO_CURRENT_TRACK_TO_TIME) {
                    let st_hash = self.resolve_active_station_hash(natives, veh);
                    if st_hash != 0 {
                        let max_sec = if natives.exists(H_GET_CURRENT_TRACK_DURATION) {
                            call_f32(natives, H_GET_CURRENT_TRACK_DURATION, &[u64::from(st_hash)])
                                .filter(|v| v.is_finite() && *v > 1.0)
                                .map(|d| (d - 0.5).max(0.0))
                                .unwrap_or(600.0)
                        } else {
                            600.0
                        };
                        let target_sec = if sec.is_finite() {
                            sec.clamp(0.0, max_sec)
                        } else {
                            0.0
                        };
                        let _ = call_void(
                            natives,
                            H_SKIP_RADIO_CURRENT_TRACK_TO_TIME,
                            &[u64::from(st_hash), u64::from(target_sec.to_bits())],
                        );
                    }
                }
            }
            RadioCommand::SetVolume(vol) => {
                let v = vol.clamp(0.0, 1.0);
                self.user_radio_volume = Some(v);
                crate::fwui_hooks::set_radio_volume_override(Some(v));
                if natives.exists(H_SET_ENTITY_RADIO_VOLUME) {
                    // Verified build 1.0.2.1 (`0x04BF8A10`): takes 4 cells `[ent[0], ent[1], vol_bits, 1]`.
                    let bits = u64::from(v.to_bits());
                    if let Some(veh) = veh {
                        let _ = call_void(
                            natives,
                            H_SET_ENTITY_RADIO_VOLUME,
                            &[veh[0], veh[1], bits, 1],
                        );
                    }
                    let _ = call_void(
                        natives,
                        H_SET_ENTITY_RADIO_VOLUME,
                        &[ped[0], ped[1], bits, 1],
                    );
                }
                self.radio.volume = v;
            }
        }
    }

    fn refresh_radio(&mut self, natives: Natives, mem: Memory, veh: Option<[u64; 2]>) {
        let has_radio = veh.is_some()
            && (!natives.exists(H_DOES_PLAYER_VEH_HAVE_RADIO)
                || call_bool(natives, H_DOES_PLAYER_VEH_HAVE_RADIO, &[]));
        let mut radio_on = natives.exists(H_GET_LOCAL_PLAYER_RADIO_IS_ON)
            && call_bool(natives, H_GET_LOCAL_PLAYER_RADIO_IS_ON, &[]);
        let mut active_index = if natives.exists(H_GET_PLAYER_RADIO_STATION_INDEX) {
            call_u32(natives, H_GET_PLAYER_RADIO_STATION_INDEX, &[]).unwrap_or(255) as i32
        } else {
            255
        };
        let playing = Self::playing_station(natives, veh);
        let playing_hash = veh.and(playing);
        let active_hash = playing.unwrap_or(0);
        let tuned_hash = veh.and_then(|veh| {
            // ABI verified 0x4bf4140: [veh0, veh1] -> tuned hash u32.
            natives.exists(H_GET_ENTITY_TUNED_RADIO_STATION)
                .then(|| call_u32(natives, H_GET_ENTITY_TUNED_RADIO_STATION, &veh))
                .flatten()
        });
        let retuning_native_available = natives.exists(H_IS_RADIO_RETUNING);
        let retuning = retuning_native_available && call_bool(natives, H_IS_RADIO_RETUNING, &[]);
        if let Some(veh) = veh {
            if natives.exists(H_GET_ENTITY_RADIO_IS_ON)
                // ABI verified 0x144bf3ff0: entity [u64; 2], bool raw_state -> bool (virtual +0x68 when false).
                && call_bool(natives, H_GET_ENTITY_RADIO_IS_ON, &[veh[0], veh[1], 0])
            {
                radio_on = true;
            }
            if natives.exists(H_GET_VEHICLE_RADIO_STATION_INDEX)
                && let Some(ei) = call_u32(natives, H_GET_VEHICLE_RADIO_STATION_INDEX, &[veh[0], veh[1]])
                && ei < 255
            {
                active_index = ei as i32;
            }
        }
        let volume = if let Some(user_vol) = self.user_radio_volume {
            user_vol
        } else if let Some(veh) = veh
            && natives.exists(H_GET_ENTITY_RADIO_LOUDNESS)
        {
            call_f32(natives, H_GET_ENTITY_RADIO_LOUDNESS, &[veh[0], veh[1]])
                .filter(|v| v.is_finite() && *v > 0.001)
                .unwrap_or(0.75)
                .clamp(0.0, 1.0)
        } else {
            if self.radio.volume <= 0.001 {
                0.75
            } else {
                self.radio.volume.clamp(0.0, 1.0)
            }
        };

        let mut stations = Vec::new();
        if natives.exists(H_GET_NUM_UNLOCKED_RADIO_STATIONS)
            && natives.exists(H_GET_RADIO_STATION_NAME)
        {
            let count = call_u32(natives, H_GET_NUM_UNLOCKED_RADIO_STATIONS, &[])
                .unwrap_or(0)
                .min(48) as i32;
            for idx in 0..count {
                let hash =
                    call_u32(natives, H_GET_RADIO_STATION_NAME, &[idx as u64]).unwrap_or(0);
                if hash == 0 {
                    continue;
                }
                let name = format_station_name(mem, idx, hash);
                stations.push(RadioStationEntry {
                    index: idx,
                    hash,
                    name,
                });
            }
        }
        // Keep `active_index` synchronized to `active_hash` so two stations can never highlight.
        if active_hash != 0
            && let Some(idx) = stations.iter().find(|s| s.hash == active_hash).map(|s| s.index)
        {
            active_index = idx;
        }

        let mut now_playing = String::new();
        let (mut current_track_title, mut current_track_artist) = (String::new(), String::new());
        let (mut current_track_category_hash, mut current_track_media_hash) = (0, 0);
        if radio_on
            && let Some(veh) = veh
        {
            let artist = if natives.exists(H_FIND_ENTITY_RADIO_ARTIST_TEXT) {
                call_u32(natives, H_FIND_ENTITY_RADIO_ARTIST_TEXT, &[veh[0], veh[1]])
                    .filter(|&h| h != 0)
                    .and_then(|h| resolve_localized_text(mem, h))
            } else {
                None
            };
            let song = if natives.exists(H_FIND_ENTITY_RADIO_SONG_TEXT) {
                call_u32(natives, H_FIND_ENTITY_RADIO_SONG_TEXT, &[veh[0], veh[1]])
                    .filter(|&h| h != 0)
                    .and_then(|h| resolve_localized_text(mem, h))
            } else {
                None
            };
            current_track_title = song.clone().unwrap_or_default();
            current_track_artist = artist.clone().unwrap_or_default();
            now_playing = match (artist, song) {
                (Some(a), Some(s)) => format!("{a} - {s}"),
                (None, Some(s)) => s,
                (Some(a), None) => a,
                (None, None) => String::new(),
            };
        }

        // Auto-unfreeze if the player turned off the radio, exited without headphones radio, or tuned away.
        if self.paused_station_hash != 0
            && (!radio_on
                || (!has_radio && veh.is_some())
                || (active_hash != 0 && active_hash != self.paused_station_hash))
        {
            self.unfreeze_if_paused(natives);
        }
        let paused = self.paused_station_hash != 0 && self.paused_station_hash == active_hash;

        let (mut track_time_s, mut track_duration_s, mut track_sound_hash) = (0.0_f32, 0.0_f32, 0u32);
        let mut track_clock_unavailable = true;
        if radio_on && active_hash != 0 {
            if let Some(track) = snapshot_current_radio_track(mem, active_hash) {
                current_track_category_hash = track.category_hash;
                current_track_media_hash = track.media_hash;
                record_track_history(&mut self.radio_track_history, active_hash, track);
            }
            if natives.exists(H_GET_CURRENT_TRACK_TIME) {
                let clock = call_f32(natives, H_GET_CURRENT_TRACK_TIME, &[u64::from(active_hash)])
                    .filter(|v| v.is_finite() && *v >= 0.0);
                track_clock_unavailable = clock.is_none();
                track_time_s = clock.unwrap_or_default();
            }
            if natives.exists(H_GET_CURRENT_TRACK_DURATION) {
                track_duration_s =
                    call_f32(natives, H_GET_CURRENT_TRACK_DURATION, &[u64::from(active_hash)])
                        .filter(|v| v.is_finite() && *v >= 0.0)
                        .unwrap_or(0.0);
            }
            if natives.exists(H_GET_CURRENT_TRACK_SOUND_NAME) {
                track_sound_hash =
                    call_u32(natives, H_GET_CURRENT_TRACK_SOUND_NAME, &[u64::from(active_hash)])
                        .unwrap_or(0);
            }
        }

        let prev_dbg = std::mem::take(&mut self.radio.last_tune_debug);
        self.radio = RadioSnapshot {
            spectrum: [0.; 20],
            has_radio,
            radio_on,
            paused,
            active_index,
            active_hash,
            playing_hash,
            tuned_hash,
            retuning,
            retuning_native_available,
            volume,
            track_time_s,
            track_clock_unavailable,
            track_duration_s,
            track_sound_hash,
            current_track_title,
            current_track_artist,
            current_track_category_hash,
            current_track_media_hash,
            library: Arc::clone(&self.radio.library),
            now_playing,
            stations,
            last_tune_debug: prev_dbg,
            ..Default::default()
        };
    }

    fn execute_weapon_cmd(
        &mut self,
        natives: Natives,
        mem: Memory,
        ped: [u64; 2],
        cmd: WeaponCommand,
    ) {
        match cmd {
            WeaponCommand::Equip(hash) => {
                self.pending_draw_weapon = None;
                if natives.exists(H_SET_CURRENT_PED_WEAPON) {
                    let target = if hash == WEAPON_UNARMED
                        && natives.exists(H_GET_DEFAULT_UNARMED_WEAPON_HASH)
                    {
                        call_u32(natives, H_GET_DEFAULT_UNARMED_WEAPON_HASH, &[ped[0], ped[1]])
                            .filter(|&h| h != 0)
                            .unwrap_or(WEAPON_UNARMED)
                    } else {
                        hash
                    };
                    let cur = current_weapon_of(natives, ped);
                    if cur != 0 && cur == target {
                        return;
                    }
                    // Verified 1.0.2.1 `SET_CURRENT_PED_WEAPON` signature (`vise_game.hpp`):
                    // `(ped, weapon_hash, force_in_hand=1, attach_point=0, p4=0, p5=0, p6=4)`.
                    let _ = call_void(
                        natives,
                        H_SET_CURRENT_PED_WEAPON,
                        &[ped[0], ped[1], u64::from(target), 1, 0, 0, 0, 4],
                    );
                }
            }
            WeaponCommand::EquipFromStash {
                guid,
                item_hash,
                slot_id: _,
                from_veh_trunk,
            } => {
                let ped_inv = self.ped_inv_id;
                let trunk_inv = self.active_trunk_inv_id;
                let mut target_guid = guid;
                let mut transferred = false;
                if from_veh_trunk && is_valid_inv_id(trunk_inv) && is_valid_inv_id(ped_inv) {
                    if let Some(new_guid) =
                        transfer_inventory_item(natives, trunk_inv, ped_inv, guid, 0)
                    {
                        target_guid = new_guid;
                        transferred = true;
                    }
                }
                let mut rc1 = 0u32;
                let mut assigned = false;
                let mut assign_tx = 0u32;
                let mut toggled = false;
                let mut eq = false;
                if is_valid_inv_id(ped_inv) {
                    let ped_inv_u = u64::from(ped_inv as u32);
                    let cat = self
                        .weapon_cat_cache
                        .get(&item_hash)
                        .copied()
                        .unwrap_or_else(|| {
                            let (_, c, _) = classify_weapon_category(natives, item_hash);
                            self.weapon_cat_cache.insert(item_hash, c);
                            c
                        });
                    if matches!(
                        cat,
                        WheelCategory::Longarm | WheelCategory::Heavy | WheelCategory::Smg
                    ) {
                        let carried_longarms: Vec<([u64; 2], u32)> = self
                            .weapons
                            .weapons
                            .iter()
                            .filter(|w| {
                                w.hash != item_hash
                                    && matches!(
                                        w.category,
                                        WheelCategory::Longarm
                                            | WheelCategory::Heavy
                                            | WheelCategory::Smg
                                    )
                            })
                            .filter_map(|w| {
                                w.guid
                                    .or_else(|| {
                                        self.ped_weapon_guids.get(&w.hash).map(|&(g, _)| g)
                                    })
                                    .map(|g| (g, w.hash))
                            })
                            .collect();
                        if carried_longarms.len() >= 2
                            && let Some(&(old_guid, _)) = carried_longarms.last()
                        {
                            let (stowed_ok, _) =
                                assign_weapon_to_ped_or_trunk(mem, ped_inv, old_guid, false);
                            if !stowed_ok {
                                let mut old_g = old_guid;
                                if natives.exists(H_INVENTORY_EQUIP_ITEM_WITH_GUID) {
                                    let _ = call_u32(
                                        natives,
                                        H_INVENTORY_EQUIP_ITEM_WITH_GUID,
                                        &[ped_inv_u, old_g.as_mut_ptr() as u64, 0, 0],
                                    );
                                }
                                if natives.exists(H_INVENTORY_IS_WEAPON_ITEM_EQUIPPED)
                                    && call_bool(
                                        natives,
                                        H_INVENTORY_IS_WEAPON_ITEM_EQUIPPED,
                                        &[ped_inv_u, old_g.as_mut_ptr() as u64],
                                    )
                                    && natives.exists(H_TOGGLE_PED_WEAPON_BY_GUID)
                                {
                                    let _ = call_void(
                                        natives,
                                        H_TOGGLE_PED_WEAPON_BY_GUID,
                                        &[ped[0], ped[1], old_g.as_mut_ptr() as u64],
                                    );
                                }
                            }
                        }
                    }

                    // Primary 1.0.2.1 path: direct engine trunk->ped weapon assignment under lock.
                    if (target_guid[0] | target_guid[1]) != 0 {
                        let (ok, tx) =
                            assign_weapon_to_ped_or_trunk(mem, ped_inv, target_guid, true);
                        assigned = ok;
                        assign_tx = tx;
                    }
                    if !assigned
                        && natives.exists(H_INVENTORY_EQUIP_ITEM_WITH_GUID)
                        && (target_guid[0] | target_guid[1]) != 0
                    {
                        let mut g = target_guid;
                        rc1 = call_u32(
                            natives,
                            H_INVENTORY_EQUIP_ITEM_WITH_GUID,
                            &[ped_inv_u, g.as_mut_ptr() as u64, 1, 0],
                        )
                        .unwrap_or(0);
                    }
                    eq = assigned
                        || is_weapon_guid_equipped(natives, ped, ped_inv, item_hash, target_guid);
                    if !eq
                        && natives.exists(H_TOGGLE_PED_WEAPON_BY_GUID)
                        && (target_guid[0] | target_guid[1]) != 0
                    {
                        let mut g = target_guid;
                        let _ = call_void(
                            natives,
                            H_TOGGLE_PED_WEAPON_BY_GUID,
                            &[ped[0], ped[1], g.as_mut_ptr() as u64],
                        );
                        toggled = true;
                        eq = is_weapon_guid_equipped(natives, ped, ped_inv, item_hash, target_guid);
                    }
                }
                self.last_trunk_debug = format!(
                    "stash_equip hash={item_hash:#010x} from_veh={from_veh_trunk} xfer={transferred} assigned={assigned} tx={assign_tx:#x} rc1={rc1} toggled={toggled} eq={eq}"
                );
                // `assign_weapon_to_ped_or_trunk` completes asynchronously on a later script tick,
                // so draw the weapon naturally as soon as the ped carries it.
                if item_hash != 0 {
                    self.pending_draw_weapon = Some((item_hash, target_guid, 60));
                }
                let past = Instant::now() - Duration::from_secs(10);
                self.last_weapon_scan = past;
                self.last_inv_items_scan = past;
            }
            WeaponCommand::ToggleInventoryItem {
                guid,
                item_hash,
                category,
                is_equipped,
                is_stackable,
            } => {
                let inv_id = self.ped_inv_id;
                if !is_valid_inv_id(inv_id) {
                    return;
                }
                let inv_u = u64::from(inv_id as u32);
                let mut guid_copy = guid;
                if category == WheelCategory::BodyArmor {
                    let want_on = !(is_equipped || self.weapons.ped_armor > 1.0);
                    // Optimistic UI update so ON/OFF flips on the very next frame.
                    for it in &mut self.cached_inv_items {
                        if it.guid == guid {
                            it.is_equipped = want_on;
                        }
                    }
                    for it in &mut self.weapons.inventory_items {
                        if it.guid == guid {
                            it.is_equipped = want_on;
                        }
                    }
                    self.weapons.ped_armor = if want_on { 100.0 } else { 0.0 };
                    if natives.exists(H_INVENTORY_EQUIP_ITEM_WITH_GUID) {
                        let _ = call_u32(
                            natives,
                            H_INVENTORY_EQUIP_ITEM_WITH_GUID,
                            &[inv_u, guid_copy.as_mut_ptr() as u64, u64::from(want_on), 0],
                        );
                    }
                    if natives.exists(H_SET_PED_ARMOUR) {
                        let amount: u64 = if want_on { 100 } else { 0 };
                        // ABI verified 0x144bd7a70: (ped[0], ped[1], amount_u32).
                        let _ = call_void(natives, H_SET_PED_ARMOUR, &[ped[0], ped[1], amount]);
                    }
                    if item_hash != 0 {
                        if let Some((old_coll, _, _)) = self.pending_outfit_apply.take()
                            && natives.exists(H_RELEASE_OUTFIT_COLLECTION)
                        {
                            let _ = call_void(
                                natives,
                                H_RELEASE_OUTFIT_COLLECTION,
                                &[u64::from(old_coll)],
                            );
                        }
                        match begin_wearable_apply_to_ped(natives, mem, ped, item_hash, want_on) {
                            WearableApplyState::Waiting { coll, key } => {
                                self.pending_outfit_apply = Some((coll, key, Instant::now()));
                                self.last_trunk_debug = format!(
                                    "armor_req hash={item_hash:#010x} want={want_on} coll={coll:#x}"
                                );
                            }
                            WearableApplyState::Done(applied) => {
                                self.last_trunk_debug = format!(
                                    "armor_toggle hash={item_hash:#010x} want={want_on} applied={applied}"
                                );
                            }
                        }
                    } else {
                        self.last_trunk_debug = format!("armor_toggle want={want_on}");
                    }
                } else if is_stackable && natives.exists(H_INVENTORY_USE_STACKABLE_ITEM) {
                    let item_handle = if natives.exists(H_INVENTORY_GET_ITEM_DATA_WITH_GUID) {
                        call_u64(
                            natives,
                            H_INVENTORY_GET_ITEM_DATA_WITH_GUID,
                            &[inv_u, guid_copy.as_mut_ptr() as u64],
                        )
                        .unwrap_or(0)
                    } else {
                        0
                    };
                    if item_handle != 0 {
                        let _ = call_u32(
                            natives,
                            H_INVENTORY_USE_STACKABLE_ITEM,
                            &[inv_u, item_handle],
                        );
                    } else if natives.exists(H_INVENTORY_EQUIP_ITEM_WITH_GUID) {
                        let _ = call_u32(
                            natives,
                            H_INVENTORY_EQUIP_ITEM_WITH_GUID,
                            &[inv_u, guid_copy.as_mut_ptr() as u64, 1, 0],
                        );
                    }
                } else if natives.exists(H_INVENTORY_EQUIP_ITEM_WITH_GUID) {
                    let want_equip = !is_equipped;
                    // Optimistic UI update so ON/OFF flips on the very next frame (0ms lag).
                    for it in &mut self.cached_inv_items {
                        if it.guid == guid {
                            it.is_equipped = want_equip;
                        }
                    }
                    for it in &mut self.weapons.inventory_items {
                        if it.guid == guid {
                            it.is_equipped = want_equip;
                        }
                    }
                    let rc = call_u32(
                        natives,
                        H_INVENTORY_EQUIP_ITEM_WITH_GUID,
                        &[
                            inv_u,
                            guid_copy.as_mut_ptr() as u64,
                            u64::from(want_equip),
                            0,
                        ],
                    )
                    .unwrap_or(0);
                    if is_equipped && rc == 0 && natives.exists(H_INVENTORY_UNEQUIP_ITEM) {
                        let item_handle = if natives.exists(H_INVENTORY_GET_ITEM_DATA_WITH_GUID) {
                            call_u64(
                                natives,
                                H_INVENTORY_GET_ITEM_DATA_WITH_GUID,
                                &[inv_u, guid_copy.as_mut_ptr() as u64],
                            )
                            .unwrap_or(0)
                        } else {
                            0
                        };
                        if item_handle != 0 {
                            let _ = call_u32(
                                natives,
                                H_INVENTORY_UNEQUIP_ITEM,
                                &[inv_u, item_handle],
                            );
                        }
                    }
                    if matches!(
                        category,
                        WheelCategory::Mask
                            | WheelCategory::Hat
                            | WheelCategory::Glasses
                            | WheelCategory::Outfit
                            | WheelCategory::Accessory
                    ) && item_hash != 0
                    {
                        let char_hash = self
                            .cached_char_roots
                            .as_ref()
                            .map(|r| r.char_hash)
                            .unwrap_or(0);
                        self.last_worn_by_cat.insert((char_hash, category), guid);
                        if let Some((old_coll, _, _)) = self.pending_outfit_apply.take()
                            && natives.exists(H_RELEASE_OUTFIT_COLLECTION)
                        {
                            let _ = call_void(
                                natives,
                                H_RELEASE_OUTFIT_COLLECTION,
                                &[u64::from(old_coll)],
                            );
                        }
                        match begin_wearable_apply_to_ped(natives, mem, ped, item_hash, want_equip) {
                            WearableApplyState::Waiting { coll, key } => {
                                self.pending_outfit_apply = Some((coll, key, Instant::now()));
                                self.last_trunk_debug = format!(
                                    "wearable_req hash={item_hash:#010x} equip={want_equip} coll={coll:#x}"
                                );
                            }
                            WearableApplyState::Done(applied) => {
                                self.last_trunk_debug = format!(
                                    "wearable_toggle hash={item_hash:#010x} equip={want_equip} applied={applied}"
                                );
                            }
                        }
                    }
                }
                self.last_inv_items_scan = Instant::now() - Duration::from_secs(10);
            }
            WeaponCommand::TakeFromTrunk {
                guid,
                item_hash,
                slot_id,
                is_weapon,
            } => {
                let ped_inv = self.ped_inv_id;
                let trunk_inv = self.active_trunk_inv_id;
                if !is_valid_inv_id(ped_inv) || !is_valid_inv_id(trunk_inv) {
                    self.last_trunk_debug = format!(
                        "take skipped: ped_inv={ped_inv} trunk_inv={trunk_inv}"
                    );
                    return;
                }
                let ok = transfer_inventory_item(
                    natives,
                    trunk_inv,
                    ped_inv,
                    guid,
                    slot_id,
                )
                .is_some();
                self.last_trunk_debug = format!(
                    "take hash={item_hash:#010x} src={trunk_inv} dst={ped_inv} slot={slot_id:#x} ok={ok}"
                );
                if ok && is_weapon && natives.exists(H_SET_CURRENT_PED_WEAPON) {
                    let _ = call_void(
                        natives,
                        H_SET_CURRENT_PED_WEAPON,
                        &[ped[0], ped[1], u64::from(item_hash), 1, 0, 0, 0, 4],
                    );
                }
            }
            WeaponCommand::StowToTrunk { weapon_hash } => {
                let ped_inv = self.ped_inv_id;
                let trunk_inv = self.active_trunk_inv_id;
                if !is_valid_inv_id(ped_inv)
                    || !is_valid_inv_id(trunk_inv)
                    || weapon_hash == 0
                    || weapon_hash == WEAPON_UNARMED
                {
                    self.last_trunk_debug = format!(
                        "stow skipped: ped_inv={ped_inv} trunk_inv={trunk_inv} hash={weapon_hash:#010x}"
                    );
                    return;
                }
                let found = self
                    .ped_weapon_guids
                    .get(&weapon_hash)
                    .copied()
                    .or_else(|| find_item_guid(natives, ped_inv, weapon_hash));
                let Some((guid, _slot_id)) = found else {
                    self.last_trunk_debug =
                        format!("stow failed: no guid for {weapon_hash:#010x}");
                    return;
                };
                let ok = transfer_inventory_item(natives, ped_inv, trunk_inv, guid, 0).is_some();
                self.last_trunk_debug = format!(
                    "stow hash={weapon_hash:#010x} src={ped_inv} dst={trunk_inv} ok={ok}"
                );
                if ok && natives.exists(H_SET_CURRENT_PED_WEAPON) {
                    let unarmed = if natives.exists(H_GET_DEFAULT_UNARMED_WEAPON_HASH) {
                        call_u32(natives, H_GET_DEFAULT_UNARMED_WEAPON_HASH, &[ped[0], ped[1]])
                            .filter(|&h| h != 0)
                            .unwrap_or(WEAPON_UNARMED)
                    } else {
                        WEAPON_UNARMED
                    };
                    let _ = call_void(
                        natives,
                        H_SET_CURRENT_PED_WEAPON,
                        &[ped[0], ped[1], u64::from(unarmed), 1, 0, 0, 0, 4],
                    );
                }
            }
            WeaponCommand::StowLongarms => {
                self.pending_draw_weapon = None;
                let ped_inv = self.ped_inv_id;
                let trunk_inv = self.active_trunk_inv_id;
                let targets: Vec<u32> = self
                    .weapons
                    .weapons
                    .iter()
                    .filter(|w| {
                        matches!(
                            w.category,
                            WheelCategory::Longarm | WheelCategory::Heavy | WheelCategory::Smg
                        )
                    })
                    .map(|w| w.hash)
                    .collect();
                let mut stowed = 0usize;
                let mut ok_count = 0usize;
                for h in targets {
                    let found = self
                        .ped_weapon_guids
                        .get(&h)
                        .copied()
                        .or_else(|| find_item_guid(natives, ped_inv, h));
                    if let Some((guid, _)) = found {
                        let mut stowed_ok = false;
                        if is_valid_inv_id(ped_inv) {
                            let (ok, _) =
                                assign_weapon_to_ped_or_trunk(mem, ped_inv, guid, false);
                            stowed_ok = ok;
                            if !stowed_ok {
                                let ped_inv_u = u64::from(ped_inv as u32);
                                let mut g = guid;
                                if natives.exists(H_INVENTORY_EQUIP_ITEM_WITH_GUID) {
                                    let _ = call_u32(
                                        natives,
                                        H_INVENTORY_EQUIP_ITEM_WITH_GUID,
                                        &[ped_inv_u, g.as_mut_ptr() as u64, 0, 0],
                                    );
                                }
                                if natives.exists(H_INVENTORY_IS_WEAPON_ITEM_EQUIPPED)
                                    && call_bool(
                                        natives,
                                        H_INVENTORY_IS_WEAPON_ITEM_EQUIPPED,
                                        &[ped_inv_u, g.as_mut_ptr() as u64],
                                    )
                                    && natives.exists(H_TOGGLE_PED_WEAPON_BY_GUID)
                                {
                                    let _ = call_void(
                                        natives,
                                        H_TOGGLE_PED_WEAPON_BY_GUID,
                                        &[ped[0], ped[1], g.as_mut_ptr() as u64],
                                    );
                                }
                            }
                        }
                        // Only fall back to cross-inventory transfer when in-place engine stow did
                        // not succeed, avoiding races that cancel the stow transaction.
                        if !stowed_ok && is_valid_inv_id(trunk_inv) && is_valid_inv_id(ped_inv) {
                            stowed_ok =
                                transfer_inventory_item(natives, ped_inv, trunk_inv, guid, 0)
                                    .is_some();
                        }
                        if stowed_ok {
                            ok_count += 1;
                        }
                        stowed += 1;
                    }
                }
                self.last_trunk_debug = format!("stow_longarms count={stowed} ok={ok_count}");
                if natives.exists(H_SET_CURRENT_PED_WEAPON) {
                    let unarmed = if natives.exists(H_GET_DEFAULT_UNARMED_WEAPON_HASH) {
                        call_u32(natives, H_GET_DEFAULT_UNARMED_WEAPON_HASH, &[ped[0], ped[1]])
                            .filter(|&h| h != 0)
                            .unwrap_or(WEAPON_UNARMED)
                    } else {
                        WEAPON_UNARMED
                    };
                    let _ = call_void(
                        natives,
                        H_SET_CURRENT_PED_WEAPON,
                        &[ped[0], ped[1], u64::from(unarmed), 1, 0, 0, 0, 4],
                    );
                }
                let past = Instant::now() - Duration::from_secs(10);
                self.last_weapon_scan = past;
                self.last_inv_items_scan = past;
            }
            WeaponCommand::TakeAmmoPack => {
                if natives.exists(H_REFILL_AMMO_IN_CURRENT_PED_WEAPON) {
                    let ok = call_bool(
                        natives,
                        H_REFILL_AMMO_IN_CURRENT_PED_WEAPON,
                        &[ped[0], ped[1]],
                    );
                    self.last_trunk_debug = format!("refill_ammo ok={ok}");
                }
            }
            WeaponCommand::ToggleTrunkDoor => {
                if !self.weapons.near_trunk && !self.weapons.trunk_prompt_active {
                    return;
                }
                let veh = self.last_known_veh_handle;
                if (veh[0] | veh[1]) != 0
                    && (!natives.exists(H_DOES_ENTITY_EXIST)
                        || call_bool(natives, H_DOES_ENTITY_EXIST, &[veh[0], veh[1]]))
                {
                    let is_open = natives.exists(H_GET_VEHICLE_DOOR_ANGLE_RATIO)
                        && call_f32(natives, H_GET_VEHICLE_DOOR_ANGLE_RATIO, &[veh[0], veh[1], 5])
                            .is_some_and(|r| r > 0.1);
                    if is_open {
                        if natives.exists(H_SET_VEHICLE_DOOR_SHUT) {
                            let _ = call_void(natives, H_SET_VEHICLE_DOOR_SHUT, &[veh[0], veh[1], 5, 0]);
                        }
                    } else if natives.exists(H_SET_VEHICLE_DOOR_OPEN) {
                        let _ = call_void(natives, H_SET_VEHICLE_DOOR_OPEN, &[veh[0], veh[1], 5, 0, 0]);
                    }
                }
            }
        }
    }

    fn refresh_weapons(&mut self, natives: Natives, mem: Memory, ped: [u64; 2]) {
        if !natives.exists(H_GET_CURRENT_PED_WEAPON) {
            self.weapons.ready = false;
            return;
        }

        let current_hash = current_weapon_of(natives, ped);
        let unarmed = if natives.exists(H_GET_DEFAULT_UNARMED_WEAPON_HASH) {
            call_u32(natives, H_GET_DEFAULT_UNARMED_WEAPON_HASH, &[ped[0], ped[1]])
                .filter(|&h| h != 0)
                .unwrap_or(WEAPON_UNARMED)
        } else {
            WEAPON_UNARMED
        };

        // Keep slot order 100% STABLE (Slot 0 = Unarmed, then carried weapons in fixed
        // `WEAPON_TABLE` order) so equipping a weapon NEVER shuffles wheel/hotbar indices!
        let mut hashes = vec![unarmed];
        let push_unique = |list: &mut Vec<u32>, w: u32| {
            if w != 0 && w != unarmed && w != WEAPON_UNARMED && !list.contains(&w) {
                list.push(w);
            }
        };

        if natives.exists(H_IS_WEAPON_VALID) && natives.exists(H_IS_PED_CARRYING_WEAPON) {
            let valid = self.valid_weapons.get_or_insert_with(|| {
                WEAPON_TABLE
                    .iter()
                    .copied()
                    .filter(|&w| call_bool(natives, H_IS_WEAPON_VALID, &[u64::from(w)]))
                    .collect()
            });
            for &w in valid.iter() {
                if hashes.len() >= 48 {
                    break;
                }
                if call_bool(natives, H_IS_PED_CARRYING_WEAPON, &[ped[0], ped[1], u64::from(w)]) {
                    push_unique(&mut hashes, w);
                }
            }
        }

        // Also ensure always-on-ped equipment weapons (e.g. Binoculars, Fishing Rod, Flashlight)
        // present in `ped_weapon_guids` under `SLOT_WEAPON_PED_FIXED` are never missed.
        for (&w_hash, &(_, slot)) in &self.ped_weapon_guids {
            if slot == SLOT_WEAPON_PED_FIXED
                && self.weapon_cat_cache.get(&w_hash) == Some(&WheelCategory::Tool)
            {
                push_unique(&mut hashes, w_hash);
            }
        }

        // Only append `current_hash` / `best` at the end if they weren't already in `WEAPON_TABLE`.
        push_unique(&mut hashes, current_hash);
        if natives.exists(H_GET_BEST_PED_WEAPON)
            && let Some(best) = call_u32(natives, H_GET_BEST_PED_WEAPON, &[ped[0], ped[1], 0, 1])
        {
            push_unique(&mut hashes, best);
        }

        let mut weapons = Vec::with_capacity(hashes.len());
        let mut class_counts: HashMap<&'static str, usize> = HashMap::new();
        for hash in hashes {
            let is_unarmed = hash == unarmed || hash == WEAPON_UNARMED;
            let ammo = if is_unarmed {
                -1
            } else {
                weapon_ammo(natives, ped, hash)
            };
            let (name, is_tool, category) = if is_unarmed {
                ("Unarmed".to_owned(), false, WheelCategory::Unarmed)
            } else if let Some(cached) = self.weapon_name_cache.get(&hash) {
                let cat = self
                    .weapon_cat_cache
                    .get(&hash)
                    .copied()
                    .unwrap_or_else(|| {
                        let (_, c, _) = classify_weapon_category(natives, hash);
                        self.weapon_cat_cache.insert(hash, c);
                        c
                    });
                (cached.0.clone(), cached.1, cat)
            } else {
                let (class, cat, tool_flag) = classify_weapon_category(natives, hash);
                self.weapon_cat_cache.insert(hash, cat);
                let (resolved, dbg) = resolve_weapon_name(natives, mem, hash);
                if !dbg.is_empty() {
                    self.weapon_loc_debug.insert(hash, dbg);
                }
                if let Some(real_name) = resolved {
                    self.weapon_name_cache
                        .insert(hash, (real_name.clone(), tool_flag));
                    (real_name, tool_flag, cat)
                } else {
                    let n = class_counts.entry(class).or_insert(0);
                    *n += 1;
                    let fallback = if *n == 1 {
                        class.to_owned()
                    } else {
                        format!("{class} {}", *n)
                    };
                    (fallback, tool_flag, cat)
                }
            };
            let clip_size = if !is_unarmed && !is_tool && natives.exists(H_GET_MAX_AMMO_IN_CLIP) {
                call_u32(natives, H_GET_MAX_AMMO_IN_CLIP, &[ped[0], ped[1], u64::from(hash)])
                    .map(|v| v as i32)
                    .unwrap_or(0)
            } else {
                0
            };
            let (guid, slot_id) = self
                .ped_weapon_guids
                .get(&hash)
                .map(|&(g, s)| (Some(g), s))
                .unwrap_or((None, 0));
            weapons.push(WeaponEntry {
                hash,
                name,
                ammo,
                clip_size,
                is_unarmed,
                is_tool,
                category,
                guid,
                slot_id,
                in_trunk: false,
                from_veh_trunk: false,
            });
        }

        // Resolve active or nearby vehicle trunk inventory for the custom Wheel's trunk context.
        let mut trunk_weapons = Vec::new();
        let mut trunk_available = false;
        let mut trunk_inv_id = -1i32;
        let mut trunk_door_open = false;
        let mut near_trunk = false;
        let current_veh = vehicle_of_ped(natives, ped);
        if let Some(v) = current_veh
            && (v[0] | v[1]) != 0
        {
            self.last_known_veh_handle = v;
        }
        let (trunk_hit, probe_dbg) = resolve_trunk_vehicle(
            natives,
            ped,
            current_veh,
            self.last_known_veh_handle,
            self.hud.gameplay_active && current_veh.is_none(),
        );
        if self.last_trunk_debug.is_empty() || self.last_trunk_debug.starts_with("probe ") {
            self.last_trunk_debug = probe_dbg;
        }
        if let Some((veh, inv_id, door_open, is_near)) = trunk_hit {
            self.last_known_veh_handle = veh;
            self.active_trunk_inv_id = if is_near { inv_id } else { -1 };
            trunk_available = is_near;
            trunk_inv_id = if is_near { inv_id } else { -1 };
            trunk_door_open = is_near && door_open;
            near_trunk = is_near;

            if is_near {
                if is_valid_inv_id(inv_id)
                    && self.last_inv_items_scan.elapsed() >= Duration::from_millis(1200)
                {
                    self.cached_trunk_items =
                        self.enumerate_trunk_items(natives, mem, inv_id);
                } else if !is_valid_inv_id(inv_id) {
                    self.cached_trunk_items.clear();
                }
                for it in &self.cached_trunk_items {
                    if it.is_weapon && trunk_weapons.len() < 12 {
                        let cat = self
                            .weapon_cat_cache
                            .get(&it.item_hash)
                            .copied()
                            .unwrap_or_else(|| {
                                let (_, c, _) = classify_weapon_category(natives, it.item_hash);
                                self.weapon_cat_cache.insert(it.item_hash, c);
                                c
                            });
                        trunk_weapons.push(WeaponEntry {
                            hash: it.item_hash,
                            name: it.name.clone(),
                            ammo: it.quantity as i32,
                            clip_size: 0,
                            is_unarmed: false,
                            is_tool: false,
                            category: cat,
                            guid: Some(it.guid),
                            slot_id: it.slot_id,
                            in_trunk: true,
                            from_veh_trunk: true,
                        });
                    }
                }
                if trunk_weapons.is_empty()
                    && is_valid_inv_id(inv_id)
                    && natives.exists(H_INVENTORY_GET_ITEM_QUANTITY_WITH_ITEMID)
                    && let Some(valid) = self.valid_weapons.as_ref()
                {
                    for &w in valid.iter() {
                        if trunk_weapons.len() >= 12 {
                            break;
                        }
                        let qty = call_i64(
                            natives,
                            H_INVENTORY_GET_ITEM_QUANTITY_WITH_ITEMID,
                            &[u64::from(inv_id as u32), u64::from(w), 0],
                        )
                        .unwrap_or(0);
                        if qty <= 0 {
                            continue;
                        }
                        let (name, is_tool, cat) = if let Some(cached) = self.weapon_name_cache.get(&w) {
                            let cat = self
                                .weapon_cat_cache
                                .get(&w)
                                .copied()
                                .unwrap_or(WheelCategory::Longarm);
                            (cached.0.clone(), cached.1, cat)
                        } else {
                            let (class, cat, tool_flag) = classify_weapon_category(natives, w);
                            self.weapon_cat_cache.insert(w, cat);
                            let (resolved, dbg) = resolve_weapon_name(natives, mem, w);
                            if !dbg.is_empty() {
                                self.weapon_loc_debug.insert(w, dbg);
                            }
                            if let Some(real_name) = resolved {
                                self.weapon_name_cache
                                    .insert(w, (real_name.clone(), tool_flag));
                                (real_name, tool_flag, cat)
                            } else {
                                (class.to_owned(), tool_flag, cat)
                            }
                        };
                        trunk_weapons.push(WeaponEntry {
                            hash: w,
                            name,
                            ammo: qty as i32,
                            clip_size: 0,
                            is_unarmed: false,
                            is_tool,
                            category: cat,
                            guid: None,
                            slot_id: 0,
                            in_trunk: true,
                            from_veh_trunk: true,
                        });
                    }
                }
            } else {
                self.cached_trunk_items.clear();
            }
        } else {
            self.active_trunk_inv_id = -1;
            self.cached_trunk_items.clear();
        }

        if self.last_inv_items_scan.elapsed() >= Duration::from_millis(1200) {
            self.last_inv_items_scan = Instant::now();
            let carried_hashes: Vec<u32> = weapons.iter().map(|w| w.hash).collect();
            self.refresh_inventory_items(natives, mem, ped, &carried_hashes);
        }

        let mut stashed_weapons = self.cached_stashed_weapons.clone();
        for tw in &trunk_weapons {
            if !stashed_weapons.iter().any(|s| s.hash == tw.hash) {
                stashed_weapons.push(tw.clone());
            }
        }
        let (active_char_hash, active_char_is_male) = self
            .cached_char_roots
            .as_ref()
            .map(|r| (r.char_hash, r.is_male))
            .unwrap_or((0, false));

        self.weapons = WeaponSnapshot {
            ready: true,
            current_hash: if current_hash == 0 {
                unarmed
            } else {
                current_hash
            },
            active_char_hash,
            active_char_is_male,
            weapons,
            stashed_weapons,
            trunk_weapons,
            trunk_available,
            trunk_inv_id,
            trunk_door_open,
            near_trunk,
            trunk_prompt_active: self.trunk_prompt_active,
            ped_armor: self.hud.armor,
            trunk_items: self.cached_trunk_items.clone(),
            last_trunk_debug: self.last_trunk_debug.clone(),
            inventory_items: self.cached_inv_items.clone(),
        };
    }

    fn enumerate_trunk_items(
        &mut self,
        natives: Natives,
        mem: Memory,
        veh_inv_id: i32,
    ) -> Vec<TrunkItemEntry> {
        if !is_valid_inv_id(veh_inv_id)
            || !natives.exists(H_INVENTORY_CREATE_ITEM_COLLECTION_WITH_FILTER)
            || !natives.exists(H_INVENTORY_GET_ITEM_FROM_COLLECTION_INDEX)
            || !natives.exists(H_INVENTORY_RELEASE_ITEM_COLLECTION)
        {
            return Vec::new();
        }
        let mut filter = InventoryFilter::default();
        let mut out_size: i32 = 0;
        let col_id = call_u32(
            natives,
            H_INVENTORY_CREATE_ITEM_COLLECTION_WITH_FILTER,
            &[
                u64::from(veh_inv_id as u32),
                std::ptr::addr_of_mut!(filter) as u64,
                std::ptr::addr_of_mut!(out_size) as u64,
            ],
        )
        .unwrap_or(u32::MAX) as i32;
        if col_id < 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let count = out_size.max(0).min(128) as usize;
        for idx in 0..count {
            let mut item = InventoryCollectionItem::default();
            let ok = call_bool(
                natives,
                H_INVENTORY_GET_ITEM_FROM_COLLECTION_INDEX,
                &[
                    u64::from(col_id as u32),
                    idx as u64,
                    std::ptr::addr_of_mut!(item) as u64,
                ],
            );
            if !ok || item.is_hidden != 0 || item.item_hash == 0 || item.item_hash == CURRENCY_CASH {
                continue;
            }
            if out.len() >= 24 {
                break;
            }
            let is_weapon = self
                .valid_weapons
                .as_ref()
                .is_some_and(|vw| vw.contains(&item.item_hash));
            let name = if let Some((cached, _)) = self.weapon_name_cache.get(&item.item_hash) {
                cached.clone()
            } else {
                let (resolved, _) = resolve_weapon_name(natives, mem, item.item_hash);
                let Some(label) = resolved else {
                    if !is_weapon {
                        continue;
                    }
                    let (class, tool_flag) = classify_weapon_type(natives, item.item_hash);
                    self.weapon_name_cache
                        .insert(item.item_hash, (class.to_owned(), tool_flag));
                    out.push(TrunkItemEntry {
                        guid: item.guid,
                        item_hash: item.item_hash,
                        slot_id: item.slot_id,
                        name: class.to_owned(),
                        quantity: item.quantity.max(1),
                        is_weapon: true,
                    });
                    continue;
                };
                self.weapon_name_cache
                    .insert(item.item_hash, (label.clone(), !is_weapon));
                label
            };
            out.push(TrunkItemEntry {
                guid: item.guid,
                item_hash: item.item_hash,
                slot_id: item.slot_id,
                name,
                quantity: item.quantity.max(1),
                is_weapon,
            });
        }
        let _ = call_bool(
            natives,
            H_INVENTORY_RELEASE_ITEM_COLLECTION,
            &[u64::from(col_id as u32)],
        );
        out
    }

    fn refresh_inventory_items(
        &mut self,
        natives: Natives,
        mem: Memory,
        ped: [u64; 2],
        carried_hashes: &[u32],
    ) {
        if (self.ped_inv_id == 0 || self.ped_inv_id == -1)
            && natives.exists(H_INVENTORY_GET_INVENTORY_ID_FROM_PED)
        {
            self.ped_inv_id = call_u32(
                natives,
                H_INVENTORY_GET_INVENTORY_ID_FROM_PED,
                &[ped[0], ped[1]],
            )
            .unwrap_or(0) as i32;
        }
        let inv_id = self.ped_inv_id;
        if inv_id == 0
            || inv_id == -1
            || !natives.exists(H_INVENTORY_CREATE_ITEM_COLLECTION_WITH_FILTER)
            || !natives.exists(H_INVENTORY_GET_ITEM_FROM_COLLECTION_INDEX)
            || !natives.exists(H_INVENTORY_RELEASE_ITEM_COLLECTION)
        {
            return;
        }

        // Resolve and cache the active character's subtree roots so Jason & Lucia never leak
        // items into each other's radial wheel.
        let cur_char_hash = get_ped_char_hash(natives, ped);
        let need_roots = match self.cached_char_roots.as_ref() {
            Some(r) => {
                r.ped != ped
                    || r.inv_id != inv_id
                    || (cur_char_hash != 0 && r.char_hash != cur_char_hash)
            }
            None => true,
        };
        if need_roots {
            self.cached_char_roots = Some(resolve_character_roots(natives, ped, inv_id));
        }
        let roots = self.cached_char_roots.clone().unwrap_or_default();

        let mut filter = InventoryFilter::default();
        let mut out_size: i32 = 0;
        let col_id = call_u32(
            natives,
            H_INVENTORY_CREATE_ITEM_COLLECTION_WITH_FILTER,
            &[
                u64::from(inv_id as u32),
                std::ptr::addr_of_mut!(filter) as u64,
                std::ptr::addr_of_mut!(out_size) as u64,
            ],
        )
        .unwrap_or(u32::MAX) as i32;
        if col_id < 0 {
            return;
        }

        // Pass 1: collect all raw items and build the parent GUID map for lineage filtering.
        let count = out_size.max(0).min(4096) as usize;
        let mut raw_items = Vec::with_capacity(count);
        let mut parent_map: HashMap<[u64; 2], [u64; 2]> = HashMap::with_capacity(count);
        self.wheel_probe_ped_inv_id = inv_id;
        self.wheel_probe_raw_count = out_size;
        for idx in 0..count {
            let mut item = InventoryCollectionItem::default();
            let ok = call_bool(
                natives,
                H_INVENTORY_GET_ITEM_FROM_COLLECTION_INDEX,
                &[
                    u64::from(col_id as u32),
                    idx as u64,
                    std::ptr::addr_of_mut!(item) as u64,
                ],
            );
            if !ok || item.item_hash == 0 {
                continue;
            }
            let parent = decode_parent_guid(item.parent_guid_words);
            if item.guid != [0, 0] && parent != [0, 0] {
                parent_map.insert(item.guid, parent);
            }
            raw_items.push(item);
        }

        // Always release the temporary collection handle promptly.
        let _ = call_bool(
            natives,
            H_INVENTORY_RELEASE_ITEM_COLLECTION,
            &[u64::from(col_id as u32)],
        );

        // Merge walked parent links from Method 1 and fall back to BODY_MALE/BODY_FEMALE
        // inference if Method 1 couldn't discover both character subtrees.
        for &(child, parent) in &roots.walked_parents {
            parent_map.entry(child).or_insert(parent);
        }
        let mut active_wardrobe_guid = roots.active_wardrobe_guid;
        let mut other_char_guids = roots.other_char_guids.clone();
        if other_char_guids.is_empty() {
            let (inferred_active, inferred_other) =
                infer_roots_from_raw_items(&raw_items, &parent_map, roots.is_male);
            if active_wardrobe_guid.is_none() {
                active_wardrobe_guid = inferred_active;
            }
            if !inferred_other.is_empty() {
                other_char_guids = inferred_other;
            }
        }

        // Pass 2: filter strictly to the active character subtree & classify wheel entries.
        let mut entries = Vec::new();
        let mut stashed_weapons = Vec::new();
        let mut probe_items = Vec::new();
        self.ped_weapon_guids.clear();

        for item in &raw_items {
            if matches!(
                item.item_hash,
                CHARACTER_ITEM | WARDROBE_ITEM | BODY_MALE | BODY_FEMALE | CURRENCY_CASH
            ) {
                continue;
            }
            if roots.other_char_subtree.contains(&item.guid)
                || (!other_char_guids.is_empty()
                    && other_char_guids
                        .iter()
                        .any(|&other| guid_has_ancestor(item.guid, other, &parent_map)))
            {
                continue;
            }
            let in_wardrobe = roots.active_wardrobe_items.contains(&item.guid)
                || active_wardrobe_guid
                    .is_some_and(|wg| guid_has_ancestor(item.guid, wg, &parent_map));
            let parent = decode_parent_guid(item.parent_guid_words);

            let mut info_buf = [0u32; 16];
            let info_ok = if natives.exists(H_ITEMDATABASE_FILLOUT_ITEM_INFO) {
                call_bool(
                    natives,
                    H_ITEMDATABASE_FILLOUT_ITEM_INFO,
                    &[u64::from(item.item_hash), info_buf.as_mut_ptr() as u64, 0],
                )
            } else {
                false
            };
            let info_cat = if info_ok { info_buf[1] } else { 0 };
            let info_grp = if info_ok { info_buf[2] } else { 0 };

            if probe_items.len() < 80 {
                let category = if natives.exists(H_INVENTORY_GET_INVENTORY_ITEM_CATEGORY) {
                    call_u32(
                        natives,
                        H_INVENTORY_GET_INVENTORY_ITEM_CATEGORY,
                        &[u64::from(inv_id as u32), u64::from(item.item_hash)],
                    )
                    .unwrap_or(0)
                } else {
                    0
                };
                let probe_name = self
                    .weapon_name_cache
                    .get(&item.item_hash)
                    .map(|(n, _)| n.clone())
                    .or_else(|| resolve_weapon_name(natives, mem, item.item_hash).0)
                    .unwrap_or_default();
                let info_hex: [String; 4] = if info_ok {
                    [
                        format!("{:#010x}", info_buf[0]),
                        format!("{:#010x}", info_buf[1]),
                        format!("{:#010x}", info_buf[2]),
                        format!("{:#010x}", info_buf[3]),
                    ]
                } else {
                    [
                        "0x0".to_owned(),
                        "0x0".to_owned(),
                        "0x0".to_owned(),
                        "0x0".to_owned(),
                    ]
                };
                probe_items.push(serde_json::json!({
                    "hash": format!("{:#010x}", item.item_hash),
                    "slot": format!("{:#010x}", item.slot_id),
                    "cat": format!("{category:#010x}"),
                    "info": info_hex,
                    "eq": item.is_equipped != 0,
                    "hid": item.is_hidden != 0,
                    "qty": item.quantity,
                    "in_wardrobe": in_wardrobe,
                    "parent": format!("{:#x}:{:#x}", parent[0], parent[1]),
                    "name": probe_name,
                }));
            }
            if item.is_hidden != 0 {
                continue;
            }
            let is_weapon = info_grp == GRP_WEAPON
                || self
                    .valid_weapons
                    .as_ref()
                    .is_some_and(|vw| vw.contains(&item.item_hash));
            if is_weapon {
                let replace_guid = match self.ped_weapon_guids.get(&item.item_hash) {
                    Some(&(_, existing_slot)) => prefer_weapon_slot(existing_slot, item.slot_id),
                    None => true,
                };
                if replace_guid {
                    self.ped_weapon_guids
                        .insert(item.item_hash, (item.guid, item.slot_id));
                }
                let (class, cat, tool_flag) = classify_weapon_category(natives, item.item_hash);
                self.weapon_cat_cache.insert(item.item_hash, cat);
                let weapon_eq = carried_hashes.contains(&item.item_hash)
                    || is_weapon_guid_equipped(natives, ped, inv_id, item.item_hash, item.guid);
                if !weapon_eq
                    && !stashed_weapons.iter().any(|w: &WeaponEntry| w.hash == item.item_hash)
                    && stashed_weapons.len() < 32
                {
                    let name = if let Some((cached, _)) = self.weapon_name_cache.get(&item.item_hash)
                    {
                        cached.clone()
                    } else if let Some(real_name) = resolve_weapon_name(natives, mem, item.item_hash).0
                    {
                        self.weapon_name_cache
                            .insert(item.item_hash, (real_name.clone(), tool_flag));
                        real_name
                    } else {
                        class.to_owned()
                    };
                    let ammo = weapon_ammo(natives, ped, item.item_hash);
                    stashed_weapons.push(WeaponEntry {
                        hash: item.item_hash,
                        name,
                        ammo,
                        clip_size: 0,
                        is_unarmed: false,
                        is_tool: tool_flag,
                        category: cat,
                        guid: Some(item.guid),
                        slot_id: item.slot_id,
                        in_trunk: true,
                        from_veh_trunk: false,
                    });
                }
                continue;
            }
            if entries.len() >= 128 {
                continue;
            }
            // Fast-skip obvious non-wheel groups before resolving localized text.
            if matches!(info_grp, GRP_AMMO | GRP_VEHICLE | GRP_WEAPON_MOD) {
                continue;
            }
            let name = if let Some((cached, _)) = self.weapon_name_cache.get(&item.item_hash) {
                cached.clone()
            } else {
                let (resolved, _) = resolve_weapon_name(natives, mem, item.item_hash);
                let Some(label) = resolved else {
                    continue;
                };
                self.weapon_name_cache
                    .insert(item.item_hash, (label.clone(), true));
                label
            };
            let Some(category) =
                classify_inventory_item(info_cat, info_grp, item.slot_id, &name)
            else {
                continue;
            };
            // Bulk wardrobe pieces (shirts/pants/shoes) and general food/drinks do not belong
            // on the radial wheel (vanilla ITEMS only exposes Smokes & Drugs + quick-use Medicine).
            if matches!(category, WheelCategory::Clothing | WheelCategory::Food) {
                continue;
            }
            // Strictly isolate outfits and wearables to the active character's wardrobe so
            // the other protagonist's outfits never leak into trunk OUTFITS.
            if !roots.active_wardrobe_items.is_empty()
                && !in_wardrobe
                && matches!(
                    category,
                    WheelCategory::Outfit
                        | WheelCategory::Hat
                        | WheelCategory::Mask
                        | WheelCategory::Glasses
                )
            {
                continue;
            }
            let mut qty = item.quantity;
            if matches!(category, WheelCategory::Consumable | WheelCategory::Medicine) {
                if qty <= 0 {
                    continue;
                }
                if natives.exists(H_INVENTORY_GET_ITEM_QUANTITY_WITH_GUID) {
                    let mut g = item.guid;
                    // ABI verified 0x143ea7960: (inv_id, &guid, check_disabled=1) -> i32.
                    let live_qty = call_u32(
                        natives,
                        H_INVENTORY_GET_ITEM_QUANTITY_WITH_GUID,
                        &[u64::from(inv_id as u32), g.as_mut_ptr() as u64, 1],
                    )
                    .map(|v| v as i32 as i64)
                    .unwrap_or(qty);
                    if live_qty <= 0 {
                        continue;
                    }
                    qty = live_qty;
                }
            } else {
                qty = qty.max(1);
            }
            if item.is_equipped != 0
                && matches!(
                    category,
                    WheelCategory::Mask
                        | WheelCategory::Hat
                        | WheelCategory::Glasses
                        | WheelCategory::Accessory
                )
            {
                self.last_worn_by_cat
                    .insert((roots.char_hash, category), item.guid);
            }
            let available_on_foot = match category {
                WheelCategory::Outfit => false,
                WheelCategory::Consumable
                | WheelCategory::Medicine
                | WheelCategory::BodyArmor
                | WheelCategory::Tool => true,
                WheelCategory::Mask
                | WheelCategory::Hat
                | WheelCategory::Glasses
                | WheelCategory::Accessory => {
                    item.is_equipped != 0
                        || self.last_worn_by_cat.get(&(roots.char_hash, category))
                            == Some(&item.guid)
                }
                _ => false,
            };
            let is_stackable =
                matches!(category, WheelCategory::Consumable | WheelCategory::Medicine);
            let mut child_items = Vec::new();
            if category == WheelCategory::Outfit
                && natives.exists(H_INVENTORY_GET_INVENTORY_ITEM)
                && natives.exists(H_INVENTORY_GET_INVENTORY_ITEM_CHILD)
            {
                let inv_u = u64::from(inv_id as u32);
                if let Some(rec) = get_inv_rec(natives, inv_u, item.guid) {
                    for ci in 0..rec.kids.min(64) {
                        if let Some(ch) = get_inv_child(natives, inv_u, item.guid, ci)
                            && ch.item != 0
                        {
                            child_items.push(ch.item);
                        }
                    }
                }
            }
            entries.push(InventoryItemEntry {
                guid: item.guid,
                item_hash: item.item_hash,
                slot_id: item.slot_id,
                category,
                name,
                quantity: qty,
                is_equipped: item.is_equipped != 0,
                is_stackable,
                in_wardrobe,
                available_on_foot,
                child_items,
            });
        }

        // Total-order key: stackables (Smokes & Drugs / Medicine) sort by descending quantity
        // so Cigarettes (x40) & Zombix (x5) come first; other items sort equipped -> on-foot -> name.
        entries.sort_by_key(|a| {
            let is_stack =
                matches!(a.category, WheelCategory::Consumable | WheelCategory::Medicine);
            (
                is_stack,
                if is_stack { false } else { !a.is_equipped },
                if is_stack { false } else { !a.available_on_foot },
                if is_stack {
                    std::cmp::Reverse(a.quantity)
                } else {
                    std::cmp::Reverse(0)
                },
                a.name.to_ascii_lowercase(),
            )
        });
        // Guarantee exactly one on-foot quick-toggle per owned wearable slot (Mask, Hat, Glasses,
        // BodyArmor) while keeping all owned variations accessible at a vehicle trunk.
        assign_on_foot_wearable_toggles(&mut entries, roots.char_hash, &self.last_worn_by_cat);

        self.wheel_probe_items = probe_items;
        self.cached_stashed_weapons = stashed_weapons;
        self.cached_inv_items = entries;
    }

    fn gameplay_guards(natives: Natives) -> [bool; 4] {
        let initial_loading = natives.exists(H_GET_IS_INITIAL_LOADING_SCREEN_ACTIVE)
            && call_bool(natives, H_GET_IS_INITIAL_LOADING_SCREEN_ACTIVE, &[]);
        let loading = natives.exists(H_GET_IS_LOADING_SCREEN_ACTIVE)
            && call_bool(natives, H_GET_IS_LOADING_SCREEN_ACTIVE, &[]);
        let faded_out = natives.exists(H_IS_SCREEN_FADED_OUT)
            && call_bool(natives, H_IS_SCREEN_FADED_OUT, &[]);
        let cutscene = natives.exists(H_IS_CUTSCENE_PLAYING)
            && call_bool(natives, H_IS_CUTSCENE_PLAYING, &[]);
        [initial_loading, loading, faded_out, cutscene]
    }

    fn refresh_hud_telemetry(
        &mut self,
        natives: Natives,
        mem: Memory,
        ped: [u64; 2],
        native_vitals_vis: Option<bool>,
        native_top_right_vis: bool,
    ) {
        let [initial_loading, loading, faded_out, cutscene] = Self::gameplay_guards(natives);
        let gameplay_cam = !natives.exists(H_IS_GAMEPLAY_CAM_RENDERING)
            || call_bool(natives, H_IS_GAMEPLAY_CAM_RENDERING, &[]);
        let gameplay_active =
            compute_gameplay_active(initial_loading, loading, faded_out, cutscene);
        let health = if natives.exists(H_GET_ENTITY_HEALTH) {
            call_u32(natives, H_GET_ENTITY_HEALTH, &[ped[0], ped[1]]).unwrap_or(0) as i32
        } else {
            0
        };
        let max_health = if natives.exists(H_GET_PED_MAX_HEALTH) {
            call_u32(natives, H_GET_PED_MAX_HEALTH, &[ped[0], ped[1]]).unwrap_or(200) as i32
        } else {
            200
        };
        let armor = if natives.exists(H_GET_PED_TOTAL_ARMOUR) {
            call_f32(natives, H_GET_PED_TOTAL_ARMOUR, &[ped[0], ped[1]])
                .filter(|v| v.is_finite())
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let stamina = if natives.exists(H_GET_PED_STAMINA) {
            call_f32(natives, H_GET_PED_STAMINA, &[ped[0], ped[1]])
                .filter(|v| v.is_finite())
                .unwrap_or(100.0)
        } else {
            100.0
        };
        let max_stamina = if natives.exists(H_GET_PED_MAX_STAMINA) {
            call_f32(natives, H_GET_PED_MAX_STAMINA, &[ped[0], ped[1]])
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(100.0)
        } else {
            100.0
        };
        let focus_meter = if natives.exists(H_GET_PLAYER_SPECIAL_ABILITY_METER) {
            call_f32(natives, H_GET_PLAYER_SPECIAL_ABILITY_METER, &[ped[0], ped[1], 0])
                .filter(|v| v.is_finite())
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let focus_active = natives.exists(H_IS_SPECIAL_ABILITY_ACTIVE)
            && call_bool(natives, H_IS_SPECIAL_ABILITY_ACTIVE, &[ped[0], ped[1], 0]);

        if (self.ped_inv_id == 0 || self.ped_inv_id == -1)
            || self.last_inv_refresh.elapsed() >= Duration::from_secs(2)
        {
            self.last_inv_refresh = Instant::now();
            if natives.exists(H_INVENTORY_GET_INVENTORY_ID_FROM_PED) {
                self.ped_inv_id = call_u32(
                    natives,
                    H_INVENTORY_GET_INVENTORY_ID_FROM_PED,
                    &[ped[0], ped[1]],
                )
                .unwrap_or(0) as i32;
            }
        }

        let (cash, bank) = if self.ped_inv_id != 0 && self.ped_inv_id != -1 {
            if let Some(actual) = read_actual_currency(mem, self.ped_inv_id) {
                actual
            } else if natives.exists(H_INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET) {
                let inv = u64::from(self.ped_inv_id as u32);
                let cash = call_i64(
                    natives,
                    H_INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET,
                    &[inv, u64::from(CURRENCY_CASH), u64::from(PATHSET_PLAYER_CURRENCY)],
                )
                .unwrap_or(0);
                let bank = call_i64(
                    natives,
                    H_INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET,
                    &[
                        inv,
                        u64::from(CURRENCY_CASH),
                        u64::from(PATHSET_PLAYER_CURRENCY_BANK_SET[0]),
                    ],
                )
                .unwrap_or(0);
                (cash, bank)
            } else {
                (self.hud.cash, self.hud.bank)
            }
        } else {
            (self.hud.cash, self.hud.bank)
        };

        let active_entry = self
            .weapons
            .weapons
            .iter()
            .find(|w| w.hash == self.weapons.current_hash);
        let (active_weapon_name, active_weapon_unarmed, active_ammo_total) = match active_entry {
            Some(w) => (w.name.clone(), w.is_unarmed, w.ammo),
            None => ("Unarmed".to_owned(), true, -1),
        };
        let active_max_clip = if !active_weapon_unarmed
            && self.weapons.current_hash != 0
            && natives.exists(H_GET_MAX_AMMO_IN_CLIP)
        {
            call_u32(
                natives,
                H_GET_MAX_AMMO_IN_CLIP,
                &[ped[0], ped[1], u64::from(self.weapons.current_hash)],
            )
            .map(|v| v as i32)
            .unwrap_or(0)
        } else {
            0
        };

        let is_sprinting_native = natives.exists(H_IS_PED_SPRINTING)
            && call_bool(natives, H_IS_PED_SPRINTING, &[ped[0], ped[1]]);
        // Do not trigger STM during casual jogging at full stamina.
        let is_sprinting =
            is_sprinting_native || (max_stamina > 0.0 && stamina + 1.5 < max_stamina);

        let now = Instant::now();
        if !self.hud_prev_initialized && gameplay_active {
            // Initialize money and weapon baselines silently on load.
            self.hud_prev_initialized = true;
            self.prev_cash = cash;
            self.prev_bank = bank;
            self.prev_weapon_hash = self.weapons.current_hash;
            self.prev_ammo_total = active_ammo_total;
        } else if self.hud_prev_initialized && gameplay_active {
            if cash != self.prev_cash || bank != self.prev_bank || native_top_right_vis {
                self.money_reveal_until = now + Duration::from_millis(4500);
            }
            if !active_weapon_unarmed
                || self.weapons.current_hash != self.prev_weapon_hash
                || active_ammo_total != self.prev_ammo_total
            {
                self.weapon_reveal_until = now + Duration::from_secs(4);
            }
            self.prev_cash = cash;
            self.prev_bank = bank;
            self.prev_weapon_hash = self.weapons.current_hash;
            self.prev_ammo_total = active_ammo_total;
        }

        self.meters = self.meters.next(
            now,
            gameplay_active,
            MeterSample {
                health,
                max_health,
                armor,
                focus_meter,
                focus_active,
                sprinting: is_sprinting,
                native_visible: native_vitals_vis,
            },
        );
        let show_money_dynamic = gameplay_active && now <= self.money_reveal_until;
        let show_weapon_dynamic =
            gameplay_active && (!active_weapon_unarmed || now <= self.weapon_reveal_until);

        let wanted_level = if natives.exists(H_GET_PLAYER_WANTED_LEVEL) {
            call_u32(natives, H_GET_PLAYER_WANTED_LEVEL, &[ped[0], ped[1]]).unwrap_or(0) as i32
        } else {
            0
        };
        let max_wanted_level = if natives.exists(H_GET_MAX_WANTED_LEVEL) {
            (call_u32(natives, H_GET_MAX_WANTED_LEVEL, &[]).unwrap_or(5) as i32).clamp(1, 6)
        } else {
            5
        };
        let wanted_score = if wanted_level > 0 && natives.exists(H_LAW_GET_WANTED_SCORE) {
            call_u32(natives, H_LAW_GET_WANTED_SCORE, &[ped[0], ped[1]]).unwrap_or(0) as i32
        } else {
            0
        };
        let lost_track = wanted_level > 0
            && natives.exists(H_LAW_HAS_LOST_TRACK_OF_PED)
            && call_bool(natives, H_LAW_HAS_LOST_TRACK_OF_PED, &[ped[0], ped[1]]);
        let wanted_evading = wanted_level > 0 && lost_track;
        let wanted_witnesses = natives.exists(H_LAW_ARE_WITNESSES_ACTIVE)
            && call_bool(natives, H_LAW_ARE_WITNESSES_ACTIVE, &[ped[0], ped[1]]);
        let wanted_pursuers = if wanted_level > 0 && natives.exists(H_LAW_GET_NUM_PURSUERS) {
            call_u32(natives, H_LAW_GET_NUM_PURSUERS, &[ped[0], ped[1]]).unwrap_or(0)
        } else {
            0
        };

        let (player_on_screen, player_screen_x, player_screen_y) = if gameplay_active
            && natives.exists(H_GET_SCREEN_COORD_FROM_WORLD_COORD)
            && let Some([px, py, pz]) = entity_coords(natives, ped)
        {
            let [xy, zw] = pack_vec3_args(px, py, pz + 0.35);
            let mut sx: f32 = 0.5;
            let mut sy: f32 = 0.5;
            let mut out = [0u64; 4];
            // ABI verified 0x143c0c570: (packed_vec3 [x,y], [z,0], out_sx: *mut f32, out_sy: *mut f32) -> bool.
            let ok = unsafe {
                natives.invoke(
                    H_GET_SCREEN_COORD_FROM_WORLD_COORD,
                    &[
                        xy,
                        zw,
                        std::ptr::addr_of_mut!(sx) as u64,
                        std::ptr::addr_of_mut!(sy) as u64,
                    ],
                    &mut out,
                )
            } && (out[0] & 0xFF) != 0;
            if ok && sx.is_finite() && sy.is_finite() {
                (true, sx.clamp(0.0, 1.0), sy.clamp(0.0, 1.0))
            } else {
                (false, 0.5, 0.5)
            }
        } else {
            (false, 0.5, 0.5)
        };

        self.hud = HudTelemetrySnapshot {
            ready: true,
            gameplay_active,
            guard_initial_loading: initial_loading,
            guard_loading: loading,
            guard_faded_out: faded_out,
            guard_cutscene: cutscene,
            guard_gameplay_cam: gameplay_cam,
            is_sprinting,
            show_health_dynamic: self.meters.show_health,
            show_armor_dynamic: self.meters.show_armor,
            show_focus_dynamic: self.meters.show_focus,
            show_vitals_dynamic: self.meters.show_vitals,
            vitals_reveal_reason: self.meters.last_reason.unwrap_or("none"),
            show_stamina_bar: self.meters.show_stamina,
            show_money_dynamic,
            show_weapon_dynamic,
            health,
            max_health,
            armor,
            stamina,
            max_stamina,
            focus_meter,
            focus_active,
            cash,
            bank,
            active_weapon_name,
            active_weapon_unarmed,
            active_ammo_total,
            active_max_clip,
            active_loaded_rounds: if gameplay_active && active_max_clip > 0 {
                loaded_rounds(natives, ped, self.weapons.current_hash)
            } else {
                None
            },
            wanted_level,
            max_wanted_level,
            wanted_score,
            wanted_evading,
            wanted_witnesses,
            wanted_pursuers,
            player_on_screen,
            player_screen_x,
            player_screen_y,
        };
    }
}

/// Returns `true` when `new_slot` should replace `existing_slot` in `ped_weapon_guids`.
/// Prefers the stowable longarm slot (`0xb0d77466`) and refuses to overwrite any non-fixed slot
/// with the always-on-ped fixed slot (`0x7a78c04d`).
pub(crate) fn prefer_weapon_slot(existing_slot: u32, new_slot: u32) -> bool {
    if existing_slot == SLOT_WEAPON_LONGARM && new_slot != SLOT_WEAPON_LONGARM {
        return false;
    }
    if existing_slot != SLOT_WEAPON_PED_FIXED && new_slot == SLOT_WEAPON_PED_FIXED {
        return false;
    }
    true
}

/// Ensures each owned quick-toggle wearable slot (`Mask`, `Hat`, `Glasses`, `BodyArmor`) exposes
/// exactly one on-foot toggle item (preferring currently equipped, then `last_worn_by_cat`, then
/// the first owned item), while leaving all owned variations available at a vehicle trunk.
pub(crate) fn assign_on_foot_wearable_toggles(
    entries: &mut [InventoryItemEntry],
    char_hash: u32,
    last_worn: &HashMap<(u32, WheelCategory), [u64; 2]>,
) {
    const QUICK_SLOTS: [WheelCategory; 4] = [
        WheelCategory::Mask,
        WheelCategory::Hat,
        WheelCategory::Glasses,
        WheelCategory::BodyArmor,
    ];
    for cat in QUICK_SLOTS {
        let mut chosen: Option<usize> = None;
        let last_guid = last_worn.get(&(char_hash, cat)).copied();
        for (idx, it) in entries.iter_mut().enumerate() {
            if it.category != cat {
                continue;
            }
            it.available_on_foot = false;
            if it.is_equipped {
                chosen = Some(idx);
            } else if chosen.is_none() && last_guid == Some(it.guid) {
                chosen = Some(idx);
            }
        }
        if chosen.is_none() {
            chosen = entries.iter().position(|it| it.category == cat);
        }
        if let Some(idx) = chosen {
            entries[idx].available_on_foot = true;
        }
    }
}

enum WearableApplyState {
    Waiting { coll: u32, key: (u64, u64) },
    Done(bool),
}

/// Applies or removes a wearable (`Mask`, `Hat`, `Glasses`, `Outfit`, `Accessory`) on the live
/// player ped via the verified 1.0.2.1 async outfit-request pipeline (`RVA_OUTFIT_REQUEST` ->
/// `GET_APPEARANCE_OF_OUTFIT_COLLECTION` -> poll `HAS_OUTFIT_REQUEST_LOADED` ->
/// `APPLY_INVENTORY_ITEM_TO_PED`), falling back to `FORCE_APPLY_OUTFIT_FROM_COLL` if unavailable.
fn begin_wearable_apply_to_ped(
    natives: Natives,
    mem: Memory,
    ped: [u64; 2],
    item_hash: u32,
    equip: bool,
) -> WearableApplyState {
    if item_hash == 0
        || !natives.exists(H_REQUEST_OUTFIT_COLLECTION)
        || !natives.exists(H_COPY_PED_OUTFIT_TO_COLLECTION)
        || !natives.exists(H_RELEASE_OUTFIT_COLLECTION)
    {
        return WearableApplyState::Done(false);
    }
    // ABI verified 0x143e8f4a0 (villain-wear coll_new): () -> u32 (invalid when low16 == 0xFFFF).
    let Some(coll) = call_u32(natives, H_REQUEST_OUTFIT_COLLECTION, &[]) else {
        return WearableApplyState::Done(false);
    };
    if coll & 0xFFFF == 0xFFFF {
        return WearableApplyState::Done(false);
    }
    // ABI verified 0x143e83710: (ped[0], ped[1], coll_id) -> void.
    let _ = call_void(
        natives,
        H_COPY_PED_OUTFIT_TO_COLLECTION,
        &[ped[0], ped[1], u64::from(coll)],
    );
    let mutated = if equip {
        if natives.exists(H_INSERT_OUTFIT_COLLECTION_ITEM) {
            let pair = (u64::from(DEFAULT_OUTFIT_PACK) << 32) | u64::from(item_hash);
            // ABI verified 0x143e82810: (coll_id, (variant_u32 << 32) | item_hash_u32) -> bool.
            call_bool(natives, H_INSERT_OUTFIT_COLLECTION_ITEM, &[u64::from(coll), pair])
        } else {
            false
        }
    } else if natives.exists(H_REMOVE_OUTFIT_COLLECTION_ITEM) {
        // ABI verified 0x143e8f0b0: (coll_id, item_hash_u32) -> bool.
        call_bool(
            natives,
            H_REMOVE_OUTFIT_COLLECTION_ITEM,
            &[u64::from(coll), u64::from(item_hash)],
        )
    } else {
        false
    };
    if !mutated {
        // ABI verified 0x143e8ee50: (coll_id) -> void.
        let _ = call_void(natives, H_RELEASE_OUTFIT_COLLECTION, &[u64::from(coll)]);
        return WearableApplyState::Done(false);
    }

    let base = crate::fwui_hooks::title_base_addr();
    if base != 0
        && natives.exists(H_GET_APPEARANCE_OF_OUTFIT_COLLECTION)
        && natives.exists(H_HAS_OUTFIT_REQUEST_LOADED)
        && natives.exists(H_APPLY_INVENTORY_ITEM_TO_PED)
    {
        let done = [0u64; 4];
        let failed = [0u64; 4];
        // ABI verified 0x1427993d0 (villain-wear S_OUTFIT_REQUEST): (coll_id, owner=6, done_ptr, failed_ptr) -> u8.
        let req_ok = unsafe {
            mem.call_win64(
                base + RVA_OUTFIT_REQUEST,
                &[
                    u64::from(coll),
                    OUTFIT_OWNER_SCRIPT,
                    done.as_ptr() as u64,
                    failed.as_ptr() as u64,
                ],
            )
        }
        .is_ok();
        if req_ok {
            let mut out = [0u64; 2];
            // ABI verified 0x143e84bb0: (coll_id) -> [key_lo_u64, key_hi_u32].
            let key_ok = unsafe {
                natives.invoke(
                    H_GET_APPEARANCE_OF_OUTFIT_COLLECTION,
                    &[u64::from(coll)],
                    &mut out,
                )
            };
            let key = (out[0], out[1] & 0xFFFF_FFFF);
            if key_ok && key != (0, 0) {
                return WearableApplyState::Waiting { coll, key };
            }
        }
    }

    let applied = if natives.exists(H_FORCE_APPLY_OUTFIT_FROM_COLL) {
        // ABI verified 0x143e84630 (villain-wear coll_dress): (coll_id, 0, ped[0], ped[1], 0) -> bool.
        call_bool(
            natives,
            H_FORCE_APPLY_OUTFIT_FROM_COLL,
            &[u64::from(coll), 0, ped[0], ped[1], 0],
        )
    } else {
        false
    };
    // ABI verified 0x143e8ee50: (coll_id) -> void.
    let _ = call_void(natives, H_RELEASE_OUTFIT_COLLECTION, &[u64::from(coll)]);
    WearableApplyState::Done(applied)
}

/// Swaps 32-bit halves per qword to convert a script GUID (`[lo_hi, lo_hi]`) into the raw
/// `CInventoryItem` GUID layout expected by engine lookup helpers (`0x1410ff7b0` -> `0x1405f0ff0`).
#[inline]
pub(crate) fn script_guid_to_raw(g: [u64; 2]) -> [u64; 2] {
    [
        (g[0] << 32) | (g[0] >> 32),
        (g[1] << 32) | (g[1] >> 32),
    ]
}

/// Directly equips a stashed/trunk weapon to the ped (`equip_to_ped = true`) or stows it back
/// (`equip_to_ped = false`) using the verified 1.0.2.1 engine helpers under `RVA_INV_LOCK`.
fn assign_weapon_to_ped_or_trunk(
    mem: Memory,
    ped_inv_id: i32,
    guid: [u64; 2],
    equip_to_ped: bool,
) -> (bool, u32) {
    let base = crate::fwui_hooks::title_base_addr();
    if base == 0 || !is_valid_inv_id(ped_inv_id) || (guid[0] | guid[1]) == 0 {
        return (false, 0);
    }
    let Some(mgr) = (unsafe { mem.read_val::<usize>(base + RVA_INV_MGR_PTR) })
        .filter(|&p| p >= 0x10000)
    else {
        return (false, 0);
    };
    let lock_addr = (base + RVA_INV_LOCK) as u64;
    if unsafe { mem.call_win64(base + RVA_LOCK_ACQUIRE, &[lock_addr]) }.is_err() {
        return (false, 0);
    }

    let result = (|| -> (bool, u32) {
        let Some(inv) = unsafe {
            mem.call_win64(
                base + RVA_INV_MGR_GET_INV,
                &[mgr as u64, u64::from(ped_inv_id as u32)],
            )
        }
        .ok()
        .map(|v| v as usize)
        .filter(|&p| p >= 0x10000) else {
            return (false, 0);
        };
        let Some(item_map) = (unsafe { mem.read_val::<usize>(inv + 0x10) })
            .filter(|&p| p >= 0x10000)
        else {
            return (false, 0);
        };
        let raw_guid = script_guid_to_raw(guid);
        let Some(item_ptr) = unsafe {
            mem.call_win64(
                base + RVA_INV_FIND_ITEM_BY_GUID,
                &[item_map as u64, raw_guid.as_ptr() as u64],
            )
        }
        .ok()
        .map(|v| v as usize)
        .filter(|&p| p >= 0x10000) else {
            return (false, 0);
        };
        let invalid_tx =
            unsafe { mem.read_val::<u32>(base + RVA_INVALID_TX_ID) }.unwrap_or(0);
        let mut out_tx: u32 = invalid_tx;
        let call_ok = if equip_to_ped {
            // ABI verified 0x141794cb0 / callers 0x140533b61 & 0x142ec7e83:
            // (inv+0x190, &mut out_tx, item_ptr, r9=0 [Option<u32> None; passing 1 forces 0!], reason_hash).
            unsafe {
                mem.call_win64(
                    base + RVA_INV_EQUIP_WEAPON_TO_PED,
                    &[
                        (inv + 0x190) as u64,
                        std::ptr::addr_of_mut!(out_tx) as u64,
                        item_ptr as u64,
                        0,
                        u64::from(REASON_EQUIP_WEAPON_TO_PED),
                    ],
                )
            }
            .is_ok()
        } else {
            // ABI verified 0x142ec0d10: (inv+0x190, &mut out_tx, item_ptr, reason_hash).
            unsafe {
                mem.call_win64(
                    base + RVA_INV_STOW_WEAPON_FROM_PED,
                    &[
                        (inv + 0x190) as u64,
                        std::ptr::addr_of_mut!(out_tx) as u64,
                        item_ptr as u64,
                        u64::from(REASON_STOW_WEAPON_FROM_PED),
                    ],
                )
            }
            .is_ok()
        };
        (call_ok && out_tx != invalid_tx, out_tx)
    })();

    let _ = unsafe { mem.call_win64(base + RVA_LOCK_RELEASE, &[lock_addr]) };
    result
}

/// Reads the player's **actual** wallet cash and BuckMe bank balance directly via
/// `RVA_INV_GET_ACTUAL_QTY_IN_PATHSET` (`0x00B1_EF00`) under `RVA_INV_LOCK`, bypassing the
/// capacity-returning `INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET` native.
fn read_actual_currency(mem: Memory, ped_inv_id: i32) -> Option<(i64, i64)> {
    let base = crate::fwui_hooks::title_base_addr();
    if base == 0 || ped_inv_id == 0 || ped_inv_id == -1 {
        return None;
    }
    let mgr = unsafe { mem.read_val::<usize>(base + RVA_INV_MGR_PTR) }
        .filter(|&p| p >= 0x10000)?;
    let lock_addr = (base + RVA_INV_LOCK) as u64;
    if unsafe { mem.call_win64(base + RVA_LOCK_ACQUIRE, &[lock_addr]) }.is_err() {
        return None;
    }

    let result = (|| -> Option<(i64, i64)> {
        let inv = unsafe {
            mem.call_win64(
                base + RVA_INV_MGR_GET_INV,
                &[mgr as u64, u64::from(ped_inv_id as u32)],
            )
        }
        .ok()
        .map(|v| v as usize)
        .filter(|&p| p >= 0x10000)?;

        let cash = unsafe {
            mem.call_win64(
                base + RVA_INV_GET_ACTUAL_QTY_IN_PATHSET,
                &[
                    inv as u64,
                    u64::from(CURRENCY_CASH),
                    u64::from(PATHSET_PLAYER_CURRENCY),
                ],
            )
        }
        .ok()
        .map(|v| v as i64)
        .unwrap_or(0);

        let mut bank = 0i64;
        for ps in PATHSET_PLAYER_CURRENCY_BANK_SET {
            let qty = unsafe {
                mem.call_win64(
                    base + RVA_INV_GET_ACTUAL_QTY_IN_PATHSET,
                    &[inv as u64, u64::from(CURRENCY_CASH), u64::from(ps)],
                )
            }
            .ok()
            .map(|v| v as i64)
            .unwrap_or(0);
            bank = bank.saturating_add(qty.max(0));
        }
        Some((cash.max(0), bank))
    })();

    let _ = unsafe { mem.call_win64(base + RVA_LOCK_RELEASE, &[lock_addr]) };
    result
}

fn format_station_name(mem: Memory, index: i32, hash: u32) -> String {
    if let Some(label) = resolve_localized_text(mem, hash) {
        return label;
    }
    match hash {
        WKTT_KEY => "WKTT Radio".to_owned(),
        SPOTIFY_KEY => "Spotify".to_owned(),
        _ => format!("Station {:02} ({:04X})", index + 1, hash & 0xFFFF),
    }
}

const fn joaat(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i].to_ascii_lowercase();
        h = h.wrapping_add(c as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

const LBL_ITEM_NAME: u32 = joaat("LBL_ITEM_NAME");
const LBL_DISPLAY_NAME: u32 = joaat("LBL_DISPLAY_NAME");
// Verified 1.0.2.1 ITEMDATABASE model-name label type hashes (e.g. "Girardi ES9", "Fishing Rod").
const LBL_WEAPON_MODEL_A: u32 = 0x7318_6832;
const LBL_WEAPON_MODEL_B: u32 = 0x1E32_A1BB;

fn is_ammo_caliber_label(s: &str) -> bool {
    let low = s.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "9mm"
            | ".45"
            | ".45 acp"
            | ".38"
            | ".38 special"
            | ".357"
            | ".357 magnum"
            | "5.56"
            | "5.56mm"
            | "7.62"
            | "7.62mm"
            | "12g"
            | "12 gauge"
            | "ammo"
            | "shells"
            | "rounds"
            | "buckshot"
            | "slug"
            | "cartridge"
            | "magnum"
            | "acp"
    ) || low.ends_with(" ammo")
        || low.ends_with(" rounds")
        || low.ends_with(" shells")
        || low.ends_with(" gauge")
}

fn is_generic_weapon_class(s: &str) -> bool {
    let low = s.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "pistol"
            | "revolver"
            | "shotgun"
            | "smg"
            | "rifle"
            | "handgun"
            | "carbine"
            | "sniper"
            | "sniper rifle"
            | "assault rifle"
            | "melee"
            | "throwable"
            | "sidearm"
            | "longarm"
            | "firearm"
            | "weapon"
            | "tool"
            | "heavy"
            | "heavy weapon"
            | "launcher"
    )
}

/// Selects the best localized weapon/tool model name from `(label_type_hash, label)` candidates.
/// Rejects long sentences, deprioritizes ammo calibers and bare generic class names, and within
/// the same priority tier prefers the more informative model name (e.g., `"Girardi ES9"` over
/// `"Revolver"` or `"9mm"`).
pub(crate) fn pick_best_weapon_label(candidates: &[(u32, String)]) -> Option<String> {
    let mut best: Option<(u8, usize, String)> = None;
    for (ty, raw) in candidates {
        let label = raw.trim();
        let len = label.len();
        if len == 0 || len > 40 || label.contains(". ") || label.ends_with('.') {
            continue;
        }
        let tier = if is_ammo_caliber_label(label) {
            3
        } else if is_generic_weapon_class(label) {
            2
        } else if *ty == LBL_WEAPON_MODEL_A
            || *ty == LBL_WEAPON_MODEL_B
            || *ty == LBL_ITEM_NAME
            || *ty == LBL_DISPLAY_NAME
        {
            0
        } else {
            1
        };
        let replace = match &best {
            None => true,
            Some((bt, blen, _)) => tier < *bt || (tier == *bt && len > *blen && len <= 32),
        };
        if replace {
            best = Some((tier, len, label.to_owned()));
        }
    }
    best.map(|(_, _, name)| name)
}

fn resolve_weapon_name(natives: Natives, mem: Memory, weapon_hash: u32) -> (Option<String>, Vec<String>) {
    let mut candidates: Vec<(u32, String)> = Vec::new();
    let mut dbg: Vec<String> = Vec::new();

    if let Some(hit) = lookup_cached_label(weapon_hash) {
        dbg.push(format!("cache={hit:?}"));
        candidates.push((0, hit));
    }
    // Try `ITEMDATABASE::_ITEMDATABASE_LOCALIZATION_GET_NUM_LABEL_TYPES / GET_TYPE / GET_VALUE`
    // with exact 1.0.2.1 argument counts (2, 3, and 4 args respectively).
    if natives.exists(H_ITEMDB_LOC_NUM_TYPES)
        && natives.exists(H_ITEMDB_LOC_GET_TYPE)
        && natives.exists(H_ITEMDB_LOC_GET_VALUE)
    {
        let n = call_u32(natives, H_ITEMDB_LOC_NUM_TYPES, &[u64::from(weapon_hash), 0])
            .unwrap_or(0)
            .min(12);
        for i in 0..n {
            let Some(ty) = call_u32(
                natives,
                H_ITEMDB_LOC_GET_TYPE,
                &[u64::from(weapon_hash), u64::from(i), 0],
            ) else {
                continue;
            };
            if ty == 0 {
                continue;
            }
            if let Some(val_hash) = call_u32(
                natives,
                H_ITEMDB_LOC_GET_VALUE,
                &[u64::from(weapon_hash), u64::from(ty), 0, 0],
            ) && val_hash != 0
                && let Some(label) = resolve_localized_text(mem, val_hash)
            {
                dbg.push(format!("ty={ty:#010x} val={val_hash:#010x} -> {label:?}"));
                candidates.push((ty, label));
            }
        }
    }
    // Direct localized text key lookup on the weapon hash itself.
    if let Some(direct) = resolve_localized_text(mem, weapon_hash) {
        dbg.push(format!("direct={weapon_hash:#010x} -> {direct:?}"));
        candidates.push((0, direct));
    }

    (pick_best_weapon_label(&candidates), dbg)
}

fn classify_weapon_type(natives: Natives, hash: u32) -> (&'static str, bool) {
    let h = u64::from(hash);
    let check = |native: u64| natives.exists(native) && call_bool(natives, native, &[h]);
    if check(H_IS_WEAPON_FISHING_ROD) {
        ("Fishing Rod", true)
    } else if check(H_IS_WEAPON_CAMERA) {
        ("Camera", true)
    } else if check(H_IS_WEAPON_BINOCULARS) {
        ("Binoculars", true)
    } else if check(H_IS_WEAPON_TASER) {
        ("Stun Gun", false)
    } else if check(H_IS_WEAPON_REVOLVER) {
        ("Revolver", false)
    } else if check(H_IS_WEAPON_PISTOL) {
        ("Pistol", false)
    } else if check(H_IS_WEAPON_SMG) {
        ("SMG", false)
    } else if check(H_IS_WEAPON_SHOTGUN) {
        ("Shotgun", false)
    } else if check(H_IS_WEAPON_SNIPER) {
        ("Sniper Rifle", false)
    } else if check(H_IS_WEAPON_REPEATER) {
        ("Carbine", false)
    } else if check(H_IS_WEAPON_RIFLE) {
        ("Assault Rifle", false)
    } else if check(H_IS_WEAPON_LAUNCHER) {
        ("Launcher", false)
    } else if check(H_IS_WEAPON_HEAVY) {
        ("Heavy Weapon", false)
    } else if check(H_IS_WEAPON_KNIFE) {
        ("Knife", true)
    } else if check(H_IS_WEAPON_THROWABLE) {
        ("Throwable", true)
    } else if check(H_IS_WEAPON_MELEE) {
        ("Melee", true)
    } else if check(H_IS_WEAPON_TOOL) {
        ("Tool", true)
    } else {
        ("Firearm", false)
    }
}

fn classify_weapon_category(natives: Natives, hash: u32) -> (&'static str, WheelCategory, bool) {
    let check = |h: u64| natives.exists(h) && call_bool(natives, h, &[u64::from(hash)]);
    if check(H_IS_WEAPON_FISHING_ROD) {
        ("Fishing Rod", WheelCategory::Tool, true)
    } else if check(H_IS_WEAPON_CAMERA) {
        ("Camera", WheelCategory::Tool, true)
    } else if check(H_IS_WEAPON_BINOCULARS) {
        ("Binoculars", WheelCategory::Tool, true)
    } else if check(H_IS_WEAPON_TASER) {
        ("Taser", WheelCategory::Sidearm, false)
    } else if check(H_IS_WEAPON_PISTOL) {
        ("Pistol", WheelCategory::Sidearm, false)
    } else if check(H_IS_WEAPON_REVOLVER) {
        ("Revolver", WheelCategory::Sidearm, false)
    } else if check(H_IS_WEAPON_SMG) {
        ("SMG", WheelCategory::Smg, false)
    } else if check(H_IS_WEAPON_SHOTGUN) {
        ("Shotgun", WheelCategory::Longarm, false)
    } else if check(H_IS_WEAPON_SNIPER) {
        ("Sniper Rifle", WheelCategory::Longarm, false)
    } else if check(H_IS_WEAPON_REPEATER) {
        ("Carbine", WheelCategory::Longarm, false)
    } else if check(H_IS_WEAPON_RIFLE) {
        ("Assault Rifle", WheelCategory::Longarm, false)
    } else if check(H_IS_WEAPON_LAUNCHER) {
        ("Launcher", WheelCategory::Heavy, false)
    } else if check(H_IS_WEAPON_HEAVY) {
        ("Heavy Weapon", WheelCategory::Heavy, false)
    } else if check(H_IS_WEAPON_KNIFE) {
        ("Knife", WheelCategory::Melee, true)
    } else if check(H_IS_WEAPON_THROWABLE) {
        ("Throwable", WheelCategory::Throwable, true)
    } else if check(H_IS_WEAPON_MELEE) {
        ("Melee", WheelCategory::Melee, true)
    } else if check(H_IS_WEAPON_TOOL) {
        ("Tool", WheelCategory::Tool, true)
    } else {
        ("Firearm", WheelCategory::Longarm, false)
    }
}

fn current_weapon_of(natives: Natives, ped: [u64; 2]) -> u32 {
    #[repr(align(16))]
    struct Out([u64; 2]);
    let mut out = Out([0, 0]);
    let ok = call_bool(
        natives,
        H_GET_CURRENT_PED_WEAPON,
        &[ped[0], ped[1], std::ptr::addr_of_mut!(out.0) as u64, 0, 0],
    );
    if ok { out.0[0] as u32 } else { 0 }
}

// Read the equipped instance, since two weapons of the same type can have different clips.
fn loaded_rounds(natives: Natives, [a, b]: [u64; 2], expected_weapon: u32) -> Option<u32> {
    if expected_weapon == 0
        || current_weapon_of(natives, [a, b]) != expected_weapon
        || !natives.exists(H_GET_CURRENT_PED_WEAPON_GUID)
        || !natives.exists(H_GET_AMMO_IN_CLIP_BY_INVENTORY_UID)
    {
        return None;
    }
    let mut guid = [0_u64; 2];
    let ptr = guid.as_mut_ptr() as u64;
    if !call_bool(natives, H_GET_CURRENT_PED_WEAPON_GUID, &[a, b, ptr]) || guid.contains(&0) {
        return None;
    }
    let mut rounds = 0_u32;
    call_bool(
        natives,
        H_GET_AMMO_IN_CLIP_BY_INVENTORY_UID,
        &[a, b, (&raw mut rounds) as u64, ptr],
    )
    .then_some(rounds)
}

fn weapon_ammo(natives: Natives, ped: [u64; 2], weapon_hash: u32) -> i32 {
    if !natives.exists(H_GET_PED_AMMO_TYPE_FROM_WEAPON)
        || !natives.exists(H_GET_PED_AMMO_BY_TYPE)
    {
        return -1;
    }
    let ammo_type = call_u32(
        natives,
        H_GET_PED_AMMO_TYPE_FROM_WEAPON,
        &[ped[0], ped[1], u64::from(weapon_hash)],
    )
    .unwrap_or(0);
    if ammo_type == 0 {
        return -1;
    }
    call_u32(
        natives,
        H_GET_PED_AMMO_BY_TYPE,
        &[ped[0], ped[1], u64::from(ammo_type)],
    )
    .map(|v| v as i32)
    .unwrap_or(-1)
}

fn player_ped(natives: Natives) -> Option<[u64; 2]> {
    let mut ped = [0u64; 2];
    if !unsafe { natives.invoke(H_PLAYER_PED_ID, &[], &mut ped) } || (ped[0] | ped[1]) == 0 {
        return None;
    }
    Some(ped)
}

fn vehicle_of_ped(natives: Natives, ped: [u64; 2]) -> Option<[u64; 2]> {
    let mut veh = [0u64; 2];
    if !unsafe { natives.invoke(H_GET_VEHICLE_PED_IS_USING, &[ped[0], ped[1], 0], &mut veh) }
        || (veh[0] | veh[1]) == 0
    {
        return None;
    }
    Some(veh)
}

fn call_void(natives: Natives, hash: u64, args: &[u64]) -> bool {
    let mut out = [0u64; 1];
    unsafe { natives.invoke(hash, args, &mut out) }
}

fn call_bool(natives: Natives, hash: u64, args: &[u64]) -> bool {
    let mut out = [0u64; 1];
    (unsafe { natives.invoke(hash, args, &mut out) }) && (out[0] & 1) != 0
}

fn call_u32(natives: Natives, hash: u64, args: &[u64]) -> Option<u32> {
    let mut out = [0u64; 1];
    unsafe { natives.invoke(hash, args, &mut out) }.then_some(out[0] as u32)
}

fn call_u64(natives: Natives, hash: u64, args: &[u64]) -> Option<u64> {
    let mut out = [0u64; 1];
    unsafe { natives.invoke(hash, args, &mut out) }.then_some(out[0])
}

fn call_i64(natives: Natives, hash: u64, args: &[u64]) -> Option<i64> {
    let mut out = [0u64; 1];
    unsafe { natives.invoke(hash, args, &mut out) }.then_some(out[0] as i64)
}

fn call_f32(natives: Natives, hash: u64, args: &[u64]) -> Option<f32> {
    let mut out = [0u64; 1];
    unsafe { natives.invoke(hash, args, &mut out) }.then(|| f32::from_bits(out[0] as u32))
}

/// Directly tunes `entity_handle` (vehicle or player headphones) to the exact `RadioStation*`
/// matching `(preferred_index, target_hash)` in `RadioManager` (`0xAB5CDF8`), bypassing
/// `FindStationBySettings` so conditional stations never fall back to station 0.
fn tune_entity_radio(
    mem: Memory,
    entity_handle: [u64; 2],
    preferred_index: Option<i32>,
    target_hash: u32,
) -> (bool, String) {
    let base = crate::fwui_hooks::title_base_addr();
    if base == 0 || target_hash == 0 || (entity_handle[0] | entity_handle[1]) == 0 {
        return (false, format!("idx={preferred_index:?} hash={target_hash:#010x} bad_args"));
    }
    let Some(manager) = (unsafe { mem.read_val::<usize>(base + RVA_RADIO_MGR_PTR) })
        .filter(|&p| p >= 0x10000)
    else {
        return (false, format!("idx={preferred_index:?} hash={target_hash:#010x} no_mgr"));
    };
    // ABI verified 0x09c9040 / 0x55abf30: stations array at +0x40, total count +0x840, unlocked +0x964.
    let unlocked = unsafe { mem.read_val::<u32>(manager + 0x964) }
        .unwrap_or(0)
        .min(64) as usize;
    let total = unsafe { mem.read_val::<u32>(manager + 0x840) }
        .unwrap_or(0)
        .min(200) as usize;

    let read_station_at = |idx: usize| -> Option<(usize, u32)> {
        let st = unsafe { mem.read_val::<usize>(manager + 0x40 + idx * 8) }
            .filter(|&p| p >= 0x10000)?;
        let cfg = unsafe { mem.read_val::<usize>(st + 0x360) }.filter(|&p| p >= 0x10000)?;
        let h = unsafe { mem.read_val::<u32>(cfg + 0x8) }?;
        Some((st, h))
    };

    let mut found: Option<usize> = None;
    let mut matched_idx: Option<usize> = None;
    if let Some(pidx) = preferred_index
        && pidx >= 0
        && (pidx as usize) < unlocked
        && let Some((st, h)) = read_station_at(pidx as usize)
        && h == target_hash
    {
        found = Some(st);
        matched_idx = Some(pidx as usize);
    }
    if found.is_none() {
        for i in 0..unlocked {
            if let Some((st, h)) = read_station_at(i)
                && h == target_hash
            {
                found = Some(st);
                matched_idx = Some(i);
                break;
            }
        }
    }
    if found.is_none() {
        for i in unlocked..total {
            if let Some((st, h)) = read_station_at(i)
                && h == target_hash
            {
                found = Some(st);
                matched_idx = Some(i);
                break;
            }
        }
    }
    let Some(station) = found else {
        return (
            false,
            format!("idx={preferred_index:?} hash={target_hash:#010x} unlocked={unlocked} not_found"),
        );
    };

    let mut handle_copy = entity_handle;
    // ABI verified 0x04c08790 / 0x04c0e3f0: (&entity_handle) -> entity*.
    let Ok(entity) = (unsafe {
        mem.call_win64(
            base + RVA_HANDLE_TO_ENTITY,
            &[handle_copy.as_mut_ptr() as u64],
        )
    }) else {
        return (false, format!("idx={matched_idx:?} hash={target_hash:#010x} no_entity"));
    };
    if (entity as usize) < 0x10000 {
        return (false, format!("idx={matched_idx:?} hash={target_hash:#010x} null_entity"));
    }

    let mut flags: u32 = 0;
    // ABI verified 0x04c0e3f0: (&key, priority=8, B=0) -> void.
    let _ = unsafe {
        mem.call_win64(
            base + RVA_RADIO_INIT_FLAGS,
            &[std::ptr::addr_of_mut!(flags) as u64, 8, 0],
        )
    };

    #[repr(align(16))]
    struct NetOut([u64; 2]);
    let mut net_out = NetOut([0, 0]);
    // ABI verified 0x04c0e3f0: (entity*, &net_out) -> bool.
    let has_net = unsafe {
        mem.call_win64(
            base + RVA_RADIO_HAS_NET_EMITTER,
            &[entity, std::ptr::addr_of_mut!(net_out.0) as u64],
        )
    }
    .ok()
    .is_some_and(|v| (v & 0xFF) != 0);

    let mut cmd_buf = [0u64; 8];
    if has_net {
        // ABI verified 0x04c0e481: (buf*, station*, key, priority=8) -> void.
        let _ = unsafe {
            mem.call_win64(
                base + RVA_RADIO_BUILD_NET_CMD,
                &[
                    cmd_buf.as_mut_ptr() as u64,
                    station as u64,
                    u64::from(flags),
                    8,
                ],
            )
        };
        // ABI verified 0x04c0e481: (&net_out, buf*) -> void.
        let ok = unsafe {
            mem.call_win64(
                base + RVA_RADIO_POST_NET_CMD,
                &[
                    std::ptr::addr_of_mut!(net_out.0) as u64,
                    cmd_buf.as_ptr() as u64,
                ],
            )
        }
        .is_ok();
        return (
            ok,
            format!("idx={matched_idx:?} hash={target_hash:#010x} unlocked={unlocked} net tuned={ok}"),
        );
    }

    // ABI verified 0x04c03a10 / 0x04c0e4c9: (entity*) -> receiver*.
    let Ok(receiver) = (unsafe { mem.call_win64(base + RVA_RADIO_GET_RECEIVER, &[entity]) }) else {
        return (false, format!("idx={matched_idx:?} hash={target_hash:#010x} no_receiver"));
    };
    if (receiver as usize) < 0x10000 {
        return (false, format!("idx={matched_idx:?} hash={target_hash:#010x} null_receiver"));
    }

    // ABI verified 0x04c0e4c9: (buf*, station*, key, priority=8, force_on=1, B=0) -> void.
    let _ = unsafe {
        mem.call_win64(
            base + RVA_RADIO_BUILD_LOCAL_CMD,
            &[
                cmd_buf.as_mut_ptr() as u64,
                station as u64,
                u64::from(flags),
                8,
                1,
                0,
            ],
        )
    };
    // ABI verified 0x04c0e4c9: (receiver*, buf*, 0) -> void.
    let ok = unsafe {
        mem.call_win64(
            base + RVA_RADIO_POST_LOCAL_CMD,
            &[receiver, cmd_buf.as_ptr() as u64, 0],
        )
    }
    .is_ok();
    (
        ok,
        format!("idx={matched_idx:?} hash={target_hash:#010x} unlocked={unlocked} local tuned={ok}"),
    )
}

#[inline]
fn is_valid_inv_id(id: i32) -> bool {
    id != 0 && id != -1
}

#[inline]
fn compute_gameplay_active(
    initial_loading: bool,
    loading: bool,
    faded_out: bool,
    cutscene: bool,
) -> bool {
    !initial_loading && !loading && !faded_out && !cutscene
}

fn resolve_trunk_vehicle(
    natives: Natives,
    ped: [u64; 2],
    current_veh: Option<[u64; 2]>,
    last_known_veh: [u64; 2],
    allow_closest_scan: bool,
) -> (Option<([u64; 2], i32, bool, bool)>, String) {
    let ped_coords = entity_coords(natives, ped);
    let mut candidates: Vec<([u64; 2], bool)> = Vec::with_capacity(4);
    let mut push_cand = |v: [u64; 2], is_player_veh: bool| {
        if (v[0] | v[1]) == 0 {
            return;
        }
        if let Some(existing) = candidates.iter_mut().find(|(h, _)| *h == v) {
            existing.1 |= is_player_veh;
        } else {
            candidates.push((v, is_player_veh));
        }
    };
    if let Some(v) = current_veh {
        push_cand(v, true);
    }
    if natives.exists(H_GET_PLAYERS_LAST_VEHICLE)
        && let Some(v) = call_handle(natives, H_GET_PLAYERS_LAST_VEHICLE, &[])
    {
        push_cand(v, true);
    }
    if (last_known_veh[0] | last_known_veh[1]) != 0 {
        push_cand(last_known_veh, true);
    }
    if allow_closest_scan
        && let Some([x, y, z]) = ped_coords
        && natives.exists(H_GET_CLOSEST_VEHICLE)
    {
        let xy = u64::from(x.to_bits()) | (u64::from(y.to_bits()) << 32);
        let z0 = u64::from(z.to_bits());
        let rad = u64::from(8.0_f32.to_bits());
        // ABI verified 0x144a824c0 / 0x144aad42e: (vec3, f32 radius, u64 model_hash, u32 flags) -> handle; single flag 71 avoids multi-fault quarantine.
        if let Some(v) = call_handle(natives, H_GET_CLOSEST_VEHICLE, &[xy, z0, rad, 0, 71]) {
            push_cand(v, false);
        }
    }

    let cands_len = candidates.len();
    let mut best_dbg = format!("probe cands={cands_len} coords={ped_coords:?}");

    for (v, is_player_veh) in candidates {
        if natives.exists(H_DOES_ENTITY_EXIST)
            && !call_bool(natives, H_DOES_ENTITY_EXIST, &[v[0], v[1]])
        {
            best_dbg = format!("probe cands={cands_len} veh={:#x} missing", v[0]);
            continue;
        }
        let door_open = natives.exists(H_GET_VEHICLE_DOOR_ANGLE_RATIO)
            && call_f32(natives, H_GET_VEHICLE_DOOR_ANGLE_RATIO, &[v[0], v[1], 5])
                .is_some_and(|ratio| ratio > 0.1);
        let can_inv = natives.exists(H_INVENTORY_CAN_VEHICLE_HAVE_INVENTORY)
            && call_bool(natives, H_INVENTORY_CAN_VEHICLE_HAVE_INVENTORY, &[v[0], v[1]]);
        let inv_id = if natives.exists(H_INVENTORY_GET_INVENTORY_ID_FROM_VEHICLE) {
            call_u32(natives, H_INVENTORY_GET_INVENTORY_ID_FROM_VEHICLE, &[v[0], v[1]])
                .unwrap_or(0) as i32
        } else {
            -1
        };
        // Allow player's vehicle, open trunks, or trunk-capable/owned vehicles; skip closed NPC cars.
        if !is_player_veh && !door_open && !can_inv && !is_valid_inv_id(inv_id) {
            continue;
        }
        let dist3 = |a: [f32; 3], b: [f32; 3]| -> f32 {
            let dx = a[0] - b[0];
            let dy = a[1] - b[1];
            let dz = a[2] - b[2];
            (dx * dx + dy * dy + dz * dz).sqrt()
        };
        let center_pos = entity_coords(natives, v);
        let center_dist = match (ped_coords, center_pos) {
            (Some(a), Some(b)) => dist3(a, b),
            _ => f32::INFINITY,
        };
        let rear_a = entity_offset_coords(natives, v, 0.0, -2.2, 0.0);
        let rear_b = entity_offset_coords(natives, v, 0.0, -2.8, 0.0);
        let trunk_dist = match ped_coords {
            Some(a) => {
                let da = rear_a.map(|b| dist3(a, b)).unwrap_or(f32::INFINITY);
                let db = rear_b.map(|b| dist3(a, b)).unwrap_or(f32::INFINITY);
                let best = da.min(db);
                if best.is_finite() { best } else { center_dist }
            }
            None => f32::INFINITY,
        };
        best_dbg = format!(
            "probe cands={cands_len} veh={:#x} player_veh={is_player_veh} can_inv={can_inv} inv_id={inv_id} center_dist={center_dist:.1} trunk_dist={trunk_dist:.1} door_open={door_open}",
            v[0]
        );
        let is_near = current_veh.is_none()
            && center_dist <= 5.5
            && (trunk_dist <= 2.6 || (door_open && trunk_dist <= 3.2));
        if is_near {
            return (Some((v, inv_id, door_open, true)), best_dbg);
        }
    }
    (None, best_dbg)
}

fn get_ped_char_hash(natives: Natives, ped: [u64; 2]) -> u32 {
    if !natives.exists(H_GET_PERSCHAR_INDEX_FROM_PED_INDEX)
        || !natives.exists(H_GET_PERSCHAR_INFO_HASH)
    {
        return 0;
    }
    let Some(pc) = call_handle(natives, H_GET_PERSCHAR_INDEX_FROM_PED_INDEX, &[ped[0], ped[1]])
    else {
        return 0;
    };
    call_u32(natives, H_GET_PERSCHAR_INFO_HASH, &[pc[0], pc[1]]).unwrap_or(0)
}

fn get_inv_rec(natives: Natives, inv_u: u64, guid: [u64; 2]) -> Option<InventoryRec> {
    if !natives.exists(H_INVENTORY_GET_INVENTORY_ITEM) || guid == [0, 0] {
        return None;
    }
    let gb = AlignedGuidBuf([guid[0], guid[1], 0, 0]);
    let mut buf = InventoryRecBuf([0u8; INVENTORY_REC_SIZE]);
    // ABI verified 0x143e8a4b0: 3 args (inv_id, &guid, &out_rec).
    call_bool(
        natives,
        H_INVENTORY_GET_INVENTORY_ITEM,
        &[inv_u, gb.0.as_ptr() as u64, buf.0.as_mut_ptr() as u64],
    )
    .then(|| InventoryRec::parse(&buf.0))
}

fn get_inv_child(natives: Natives, inv_u: u64, guid: [u64; 2], idx: u32) -> Option<InventoryRec> {
    if !natives.exists(H_INVENTORY_GET_INVENTORY_ITEM_CHILD) || guid == [0, 0] {
        return None;
    }
    let gb = AlignedGuidBuf([guid[0], guid[1], 0, 0]);
    let mut buf = InventoryRecBuf([0u8; INVENTORY_REC_SIZE]);
    // ABI verified 0x143e8a3f0: 4 args (inv_id, &parent_guid, child_idx, &out_rec).
    call_bool(
        natives,
        H_INVENTORY_GET_INVENTORY_ITEM_CHILD,
        &[
            inv_u,
            gb.0.as_ptr() as u64,
            u64::from(idx),
            buf.0.as_mut_ptr() as u64,
        ],
    )
    .then(|| InventoryRec::parse(&buf.0))
}

fn collect_inv_subtree(
    natives: Natives,
    inv_u: u64,
    start_guid: [u64; 2],
    max_depth: u8,
    max_nodes: usize,
    out_set: &mut HashSet<[u64; 2]>,
    walked_parents: &mut Vec<([u64; 2], [u64; 2])>,
) {
    if start_guid == [0, 0] {
        return;
    }
    let mut queue: VecDeque<([u64; 2], u8)> = VecDeque::new();
    if out_set.insert(start_guid) {
        queue.push_back((start_guid, 0));
    }
    while let Some((cur, depth)) = queue.pop_front() {
        if depth >= max_depth || out_set.len() >= max_nodes {
            continue;
        }
        let Some(rec) = get_inv_rec(natives, inv_u, cur) else {
            continue;
        };
        let kids = rec.kids.min(4096);
        for i in 0..kids {
            if out_set.len() >= max_nodes {
                break;
            }
            let Some(ch) = get_inv_child(natives, inv_u, cur, i) else {
                continue;
            };
            if ch.guid == [0, 0] {
                continue;
            }
            walked_parents.push((ch.guid, cur));
            if out_set.insert(ch.guid) && ch.kids > 0 && depth + 1 < max_depth {
                queue.push_back((ch.guid, depth + 1));
            }
        }
    }
}

/// Fallback character-tree inference from raw collection items using `BODY_MALE`/`BODY_FEMALE`
/// entries when direct `GET_GUID_FROM_ITEMID` tree traversal didn't yield `other_char_guids`.
fn infer_roots_from_raw_items(
    raw_items: &[InventoryCollectionItem],
    parent_map: &HashMap<[u64; 2], [u64; 2]>,
    is_male: bool,
) -> (Option<[u64; 2]>, Vec<[u64; 2]>) {
    let mut active_wardrobe: Option<[u64; 2]> = None;
    let mut other_roots: Vec<[u64; 2]> = Vec::new();
    for it in raw_items {
        let entry_male = match it.item_hash {
            BODY_MALE => true,
            BODY_FEMALE => false,
            _ => continue,
        };
        let Some(&wardrobe_guid) = parent_map.get(&it.guid) else {
            continue;
        };
        let root_guid = parent_map
            .get(&wardrobe_guid)
            .copied()
            .unwrap_or(wardrobe_guid);
        if entry_male == is_male {
            if active_wardrobe.is_none() {
                active_wardrobe = Some(wardrobe_guid);
            }
        } else if !other_roots.contains(&root_guid) {
            other_roots.push(root_guid);
        }
    }
    (active_wardrobe, other_roots)
}

fn resolve_character_roots(natives: Natives, ped: [u64; 2], inv_id: i32) -> CharacterInvRoots {
    let char_hash = get_ped_char_hash(natives, ped);
    let is_male = char_hash != CHAR_LUCIA;
    let mut roots = CharacterInvRoots {
        ped,
        inv_id,
        char_hash,
        is_male,
        active_char_guid: None,
        other_char_guids: Vec::new(),
        active_wardrobe_guid: None,
        other_char_subtree: HashSet::new(),
        active_wardrobe_items: HashSet::new(),
        walked_parents: Vec::new(),
        debug: String::new(),
    };
    if char_hash == 0
        || !is_valid_inv_id(inv_id)
        || !natives.exists(H_INVENTORY_GET_INVENTORY_ITEM)
        || !natives.exists(H_INVENTORY_GET_INVENTORY_ITEM_CHILD)
    {
        roots.debug = format!("skip char={char_hash:#010x} inv={inv_id}");
        return roots;
    }
    let inv_u = u64::from(inv_id as u32);
    let mut start_guid = [0u64; 2];
    let mut start_from_wardrobe = false;
    if natives.exists(H_INVENTORY_GET_GUID_FROM_ITEMID) {
        let zero = AlignedGuidBuf([0; 4]);
        let mut out = AlignedGuidBuf([0; 4]);
        // ABI verified 0x143e8a200 (and villain-wear player_wear.rs:424):
        // 5 args (inv_id, &zero_parent_guid, item_id, slot_id, &out_guid).
        let ok = call_bool(
            natives,
            H_INVENTORY_GET_GUID_FROM_ITEMID,
            &[
                inv_u,
                zero.0.as_ptr() as u64,
                u64::from(WARDROBE_ITEM),
                u64::from(WARDROBE_SLOT),
                out.0.as_mut_ptr() as u64,
            ],
        );
        if ok && (out.0[0] | out.0[1]) != 0 {
            start_guid = [out.0[0], out.0[1]];
            start_from_wardrobe = true;
        }
    }
    if start_guid == [0, 0] && natives.exists(H_INVENTORY_GET_CHARACTER_ROOT_GUID) {
        let mut out = AlignedGuidBuf([0; 4]);
        let _ = call_void(
            natives,
            H_INVENTORY_GET_CHARACTER_ROOT_GUID,
            &[inv_u, out.0.as_mut_ptr() as u64],
        );
        start_guid = [out.0[0], out.0[1]];
    }
    let Some(mut root_rec) = get_inv_rec(natives, inv_u, start_guid) else {
        roots.debug = format!(
            "char={char_hash:#010x} male={is_male} start_ok={start_from_wardrobe} root_unreadable"
        );
        return roots;
    };
    let mut root_guid = start_guid;
    for _ in 0..8 {
        let parent = root_rec.parent;
        if parent == [0, 0] || parent == root_guid {
            break;
        }
        let Some(parent_rec) = get_inv_rec(natives, inv_u, parent) else {
            break;
        };
        roots.walked_parents.push((root_guid, parent));
        root_guid = parent;
        root_rec = parent_rec;
    }

    let mut chars: Vec<([u64; 2], Option<[u64; 2]>, Option<bool>)> = Vec::new();
    for i in 0..root_rec.kids.min(64) {
        let Some(c) = get_inv_child(natives, inv_u, root_guid, i) else {
            continue;
        };
        if c.item != CHARACTER_ITEM {
            continue;
        }
        let mut wardrobe_guid = None;
        let mut detected_male = None;
        for j in 0..c.kids.min(128) {
            let Some(w) = get_inv_child(natives, inv_u, c.guid, j) else {
                continue;
            };
            if w.item != WARDROBE_ITEM {
                continue;
            }
            wardrobe_guid = Some(w.guid);
            for k in 0..w.kids.min(8192) {
                let Some(e) = get_inv_child(natives, inv_u, w.guid, k) else {
                    continue;
                };
                if e.item == BODY_MALE {
                    detected_male = Some(true);
                    break;
                } else if e.item == BODY_FEMALE {
                    detected_male = Some(false);
                    break;
                }
            }
            break;
        }
        chars.push((c.guid, wardrobe_guid, detected_male));
    }

    if let Some(match_idx) = chars.iter().position(|c| c.2 == Some(is_male)) {
        roots.active_char_guid = Some(chars[match_idx].0);
        roots.active_wardrobe_guid = chars[match_idx].1;
        if let Some(wg) = roots.active_wardrobe_guid {
            collect_inv_subtree(
                natives,
                inv_u,
                wg,
                3,
                4096,
                &mut roots.active_wardrobe_items,
                &mut roots.walked_parents,
            );
        }
        for (idx, c) in chars.iter().enumerate() {
            if idx != match_idx {
                roots.other_char_guids.push(c.0);
                collect_inv_subtree(
                    natives,
                    inv_u,
                    c.0,
                    4,
                    8192,
                    &mut roots.other_char_subtree,
                    &mut roots.walked_parents,
                );
            }
        }
    }
    roots.debug = format!(
        "char={char_hash:#010x} male={is_male} chars={} active_w={} other_sub={} start_ok={start_from_wardrobe}",
        chars.len(),
        roots.active_wardrobe_items.len(),
        roots.other_char_subtree.len()
    );
    roots
}

fn is_weapon_guid_equipped(
    natives: Natives,
    ped: [u64; 2],
    ped_inv_id: i32,
    item_hash: u32,
    guid: [u64; 2],
) -> bool {
    if is_valid_inv_id(ped_inv_id)
        && (guid[0] | guid[1]) != 0
        && natives.exists(H_INVENTORY_IS_WEAPON_ITEM_EQUIPPED)
    {
        let mut g = guid;
        if call_bool(
            natives,
            H_INVENTORY_IS_WEAPON_ITEM_EQUIPPED,
            &[u64::from(ped_inv_id as u32), g.as_mut_ptr() as u64],
        ) {
            return true;
        }
    }
    item_hash != 0
        && natives.exists(H_IS_PED_CARRYING_WEAPON)
        && call_bool(natives, H_IS_PED_CARRYING_WEAPON, &[ped[0], ped[1], u64::from(item_hash)])
}

fn entity_coords(natives: Natives, entity: [u64; 2]) -> Option<[f32; 3]> {
    if !natives.exists(H_GET_ENTITY_COORDS) {
        return None;
    }
    let mut out = [0u64; 2];
    if !unsafe { natives.invoke(H_GET_ENTITY_COORDS, &[entity[0], entity[1], 1], &mut out) } {
        return None;
    }
    let x = f32::from_bits(out[0] as u32);
    let y = f32::from_bits((out[0] >> 32) as u32);
    let z = f32::from_bits(out[1] as u32);
    (x.is_finite() && y.is_finite() && z.is_finite()).then_some([x, y, z])
}

#[inline]
fn pack_vec3_args(ox: f32, oy: f32, oz: f32) -> [u64; 2] {
    [
        u64::from(ox.to_bits()) | (u64::from(oy.to_bits()) << 32),
        u64::from(oz.to_bits()),
    ]
}

fn entity_offset_coords(
    natives: Natives,
    entity: [u64; 2],
    ox: f32,
    oy: f32,
    oz: f32,
) -> Option<[f32; 3]> {
    if !natives.exists(H_GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS) {
        return None;
    }
    let [xy, z0] = pack_vec3_args(ox, oy, oz);
    let mut out = [0u64; 2];
    // ABI verified 0x143c0bd10 (and villain-wear model_swap.rs:432):
    // 4 qwords [entity[0], entity[1], ox_bits | (oy_bits << 32), oz_bits].
    if !unsafe {
        natives.invoke(
            H_GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS,
            &[entity[0], entity[1], xy, z0],
            &mut out,
        )
    } {
        return None;
    }
    let x = f32::from_bits(out[0] as u32);
    let y = f32::from_bits((out[0] >> 32) as u32);
    let z = f32::from_bits(out[1] as u32);
    (x.is_finite() && y.is_finite() && z.is_finite()).then_some([x, y, z])
}

fn call_handle(natives: Natives, hash: u64, args: &[u64]) -> Option<[u64; 2]> {
    let mut out = [0u64; 2];
    let ok = unsafe { natives.invoke(hash, args, &mut out) };
    (ok && (out[0] | out[1]) != 0).then_some(out)
}

fn find_item_guid(natives: Natives, inv_id: i32, item_hash: u32) -> Option<([u64; 2], u32)> {
    if !is_valid_inv_id(inv_id) || !natives.exists(H_INVENTORY_FIND_GUID_FROM_ITEMID) {
        return None;
    }
    // ABI verified 0x143e89e90: 2 args (inv_id, item_id) returning 16-byte [u64; 2] GUID.
    call_handle(
        natives,
        H_INVENTORY_FIND_GUID_FROM_ITEMID,
        &[u64::from(inv_id as u32), u64::from(item_hash)],
    )
    .map(|g| (g, 0))
}

fn transfer_inventory_item(
    natives: Natives,
    src_inv_id: i32,
    dst_inv_id: i32,
    src_guid: [u64; 2],
    dst_slot_id: u32,
) -> Option<[u64; 2]> {
    if !natives.exists(H_INVENTORY_TRANSFER_ITEM)
        || !natives.exists(H_INVENTORY_GET_CHARACTER_ROOT_GUID)
    {
        return None;
    }
    let mut root_guid = [0u64; 2];
    let _ = call_void(
        natives,
        H_INVENTORY_GET_CHARACTER_ROOT_GUID,
        &[u64::from(dst_inv_id as u32), root_guid.as_mut_ptr() as u64],
    );
    let mut src_copy = src_guid;
    let mut out_guid = [0u64; 2];
    let ok = call_bool(
        natives,
        H_INVENTORY_TRANSFER_ITEM,
        &[
            u64::from(src_inv_id as u32),
            u64::from(dst_inv_id as u32),
            src_copy.as_mut_ptr() as u64,
            1,
            root_guid.as_mut_ptr() as u64,
            u64::from(dst_slot_id),
            out_guid.as_mut_ptr() as u64,
        ],
    );
    if ok {
        return Some(if (out_guid[0] | out_guid[1]) != 0 {
            out_guid
        } else {
            src_guid
        });
    }
    if dst_slot_id == 0 {
        return None;
    }
    let mut out_guid_fb = [0u64; 2];
    let ok_fb = call_bool(
        natives,
        H_INVENTORY_TRANSFER_ITEM,
        &[
            u64::from(src_inv_id as u32),
            u64::from(dst_inv_id as u32),
            src_copy.as_mut_ptr() as u64,
            1,
            root_guid.as_mut_ptr() as u64,
            0,
            out_guid_fb.as_mut_ptr() as u64,
        ],
    );
    ok_fb.then_some(if (out_guid_fb[0] | out_guid_fb[1]) != 0 {
        out_guid_fb
    } else {
        src_guid
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist_fixture(
        mode: RepeatMode,
        shuffle: bool,
        start: usize,
    ) -> (PlaylistController, RadioSnapshot) {
        let mut r = RadioSnapshot {
            has_radio: true,
            radio_on: true,
            playing_hash: Some(1),
            active_hash: 1,
            current_track_category_hash: 9,
            current_track_media_hash: 11,
            track_sound_hash: 11,
            track_duration_s: 60.,
            ..Default::default()
        };
        let lib = Arc::make_mut(&mut r.library);
        for station in 1..=2 {
            r.stations.push(RadioStationEntry {
                index: station as i32,
                hash: station,
                name: station.to_string(),
            });
            lib.remember(Track {
                id: Track::key(station, 9, station + 10),
                station_hash: station,
                category_hash: 9,
                track_sound_hash: station + 10,
                ..Default::default()
            });
        }
        lib.playlists.push(crate::radio_library::PlaylistEntry {
            id: "p1".into(),
            name: "Mix".into(),
            tracks: vec![
                Track::key(1, 9, 11),
                Track::key(2, 9, 12),
                Track::key(1, 9, 11),
            ],
            repeat: mode,
            shuffle,
        });
        let mut c = PlaylistController {
            id: Some("p1".into()),
            ..Default::default()
        };
        c.advance(lib, Some(start), false, false);
        (c, r)
    }

    fn confirm_song(c: &mut PlaylistController, r: &mut RadioSnapshot) {
        let position = c.pending;
        let station = c.target.station_hash;
        r.active_hash = station;
        r.playing_hash = Some(station);
        r.track_sound_hash = c.target.track_sound_hash;
        r.current_track_media_hash = r.track_sound_hash;
        assert_eq!(
            c.poll(r, Duration::ZERO),
            Some(PlaybackRequest::Replay(
                station,
                saved_track(r.track_sound_hash)
            ))
        );
        r.track_time_s = 0.;
        for _ in 0..2 {
            assert_eq!(c.poll(r, Duration::ZERO), None);
            assert_eq!(c.state, Playback::Reconstructing);
        }
        r.track_time_s = 59.5;
        assert_eq!(c.poll(r, Duration::ZERO), None);
        assert_eq!(c.state, Playback::Playing);
        assert_eq!(c.cursor, position);
    }

    #[test]
    fn playlist_same_station_rollover_advances_once_then_waits_for_commit() {
        let (mut c, mut r) = playlist_fixture(RepeatMode::Off, false, 0);
        confirm_song(&mut c, &mut r);
        r.track_time_s = 0.;
        assert_eq!(c.poll(&r, Duration::ZERO), None);
        assert_eq!(c.pending, Some(1));
        assert_eq!(c.poll(&r, Duration::ZERO), Some(PlaybackRequest::Tune(2)));
        r.retuning = true;
        r.tuned_hash = Some(2);
        assert_eq!(c.poll(&r, Duration::ZERO), None);
        assert_eq!(c.cursor, Some(0));
        r.retuning = false;
        confirm_song(&mut c, &mut r);
        assert_eq!(c.cursor, Some(1));
        c.advance(&r.library, None, true, false);
        assert_eq!(c.pending, Some(0));
    }

    #[test]
    fn radio_status_distinguishes_idle_from_unavailable_retuning() {
        for (available, retuning) in [(false, false), (true, false), (true, true)] {
            let radio = RadioSnapshot {
                retuning, retuning_native_available: available, ..Default::default()
            };
            for status in [radio.panel_status(0), radio.library_status()] {
                assert_eq!(status["retuning"], retuning);
                assert_eq!(status["retuning_native_available"], available);
            }
        }
    }

    #[test]
    fn current_song_ignores_stale_tuned_hash_and_gates_on_retuning() {
        let mut r = RadioSnapshot {
            has_radio: true,
            radio_on: true,
            active_hash: 0xe3d4_f136,
            playing_hash: Some(0xe3d4_f136),
            tuned_hash: Some(0xa9a6_5866),
            retuning: false,
            current_track_category_hash: 736373377,
            current_track_media_hash: 0xe487_e941,
            track_sound_hash: 0xe487_e941,
            ..Default::default()
        };
        assert!(r.current_song().is_some());
        r.retuning = true;
        assert!(r.current_song().is_none());
    }

    #[test]
    fn favorite_song_tunes_and_powers_on_when_radio_starts_off() {
        let (mut c, mut r) = playlist_fixture(RepeatMode::Off, false, 0);
        r.radio_on = false;
        r.playing_hash = Some(0);
        r.tuned_hash = Some(99);
        assert_eq!(c.poll(&r, Duration::ZERO), Some(PlaybackRequest::Tune(1)));
        assert_eq!(c.state, Playback::Tuning);
        r.radio_on = true;
        r.retuning = false;
        confirm_song(&mut c, &mut r);
        assert_eq!(c.state, Playback::Playing);
        r.radio_on = false;
        assert_eq!(c.poll(&r, Duration::ZERO), None);
        assert_eq!(c.state, Playback::Idle);
    }

    #[test]
    fn playlist_repeat_modes_on_media_change() {
        for (mode, next) in [
            (RepeatMode::Off, None),
            (RepeatMode::One, Some(2)),
            (RepeatMode::All, Some(0)),
        ] {
            let (mut c, mut r) = playlist_fixture(mode, false, 2);
            confirm_song(&mut c, &mut r);
            r.track_sound_hash = 33;
            assert!(r.current_song().is_none());
            c.poll(&r, Duration::ZERO);
            assert_eq!(c.state, Playback::Playing);
            r.current_track_media_hash = 33;
            c.poll(&r, Duration::ZERO);
            assert_eq!(c.pending, next);
            assert_eq!(
                c.state,
                if next.is_some() {
                    Playback::Tuning
                } else {
                    Playback::Idle
                }
            );
        }
    }

    #[test]
    fn playlist_shuffle_off_visits_each_position_once() {
        let (mut c, mut r) = playlist_fixture(RepeatMode::Off, true, 0);
        let mut seen = HashSet::new();
        for _ in 0..3 {
            confirm_song(&mut c, &mut r);
            assert!(seen.insert(c.cursor.unwrap()));
            r.track_time_s = 0.;
            c.poll(&r, Duration::ZERO);
        }
        assert_eq!(c.state, Playback::Idle);
    }

    #[test]
    fn playlist_unavailable_and_timeout_stop_after_one_pass() {
        let (mut c, mut r) = playlist_fixture(RepeatMode::All, false, 1);
        r.paused = true;
        c.poll(&r, Duration::from_secs(8));
        assert_eq!(c.pending, Some(1));
        r.paused = false;
        assert_eq!(c.poll(&r, Duration::ZERO), Some(PlaybackRequest::Tune(2)));
        c.poll(&r, Duration::from_secs(5));
        assert_eq!(c.pending, Some(2));
        r.stations.clear();
        for _ in 0..2 {
            c.poll(&r, Duration::ZERO);
        }
        assert_eq!(c.state, Playback::Failed);
        assert!(c.last_error.is_some());
        assert_eq!(c.id, None);
        Arc::make_mut(&mut r.library).tracks.clear();
        c.id = Some("p1".into());
        c.advance(&r.library, Some(0), false, false);
        assert_eq!(c.state, Playback::Failed);
    }

    #[test]
    fn playlist_suspend_seek_and_cancellation() {
        for cause in 0..4 {
            let (mut c, mut r) = playlist_fixture(RepeatMode::All, false, 0);
            confirm_song(&mut c, &mut r);
            c.seek_until = Some(Instant::now() + Duration::from_secs(1));
            r.track_time_s = 0.;
            c.poll(&r, Duration::ZERO);
            c.seek_until = None;
            c.poll(&r, Duration::ZERO);
            assert_eq!(c.state, Playback::Playing);
            match cause {
                0 => r.has_radio = false,
                1 => r.radio_on = false,
                2 => r.playing_hash = Some(2),
                _ => c.cancel(),
            }
            c.poll(&r, Duration::ZERO);
            assert_eq!(c.state, Playback::Idle);
            assert_eq!((c.id, c.cursor), (None, None));
        }
    }

    #[test]
    fn deleting_active_playlist_cancels_only_after_save() {
        use LibraryCommand::*;
        let (playlist, radio) = playlist_fixture(RepeatMode::All, false, 0);
        let mut provider = GameStateProvider { radio, playlist, ..Default::default() };
        let delete = DeletePlaylist("p1".into());
        assert!(provider.library_action(delete.clone()).is_err());
        assert_eq!(provider.playlist.id.as_deref(), Some("p1"));
        let temp = crate::test_support::TempDir::new("viui-delete");
        let path = temp.path().join("library.toml");
        provider.library_path = Some(path.clone());
        provider.library_action(Create("Other".into())).unwrap();
        provider.library_action(DeletePlaylist("p2".into())).unwrap();
        assert_eq!(provider.playlist.id.as_deref(), Some("p1"));
        provider.library_action(delete).unwrap();
        assert!(provider.playlist.id.is_none());
        assert_eq!(provider.playlist.state, Playback::Idle);
        assert!(RadioLibrary::load(&path).unwrap().playlists.is_empty());
    }

    #[test]
    fn playlist_edits_preserve_duplicate_positions_and_rollback_on_save_failure() {
        use LibraryCommand::*;
        let (mut c, mut radio) = playlist_fixture(RepeatMode::All, false, 2);
        confirm_song(&mut c, &mut radio);
        let mut provider = GameStateProvider { radio, playlist: c, ..Default::default() };
        let temp = crate::test_support::TempDir::new("viui-edit");
        let path = temp.path().join("library.toml");
        let move_song = Move("p1".into(), 2, 0);
        let before = provider.radio.library.clone();
        assert!(provider.library_action(move_song.clone()).is_err());
        assert_eq!(provider.radio.library, before);
        assert_eq!(provider.playlist.cursor, Some(2));
        provider.library_path = Some(path.clone());
        provider.library_action(move_song).unwrap();
        assert_eq!(provider.playlist.cursor, Some(0));
        provider.library_action(Remove("p1".into(), 1)).unwrap();
        assert_eq!(provider.playlist.cursor, Some(0));
        provider.library_action(Repeat(RepeatMode::One)).unwrap();
        provider.library_action(Shuffle(true)).unwrap();
        provider.library_action(Rename("p1".into(), "Edited".into())).unwrap();
        provider.library_action(Create("New".into())).unwrap();
        provider.library_action(Add("p2".into(), Track::key(1, 9, 11))).unwrap();
        let lib = RadioLibrary::load(&path).unwrap();
        assert_eq!(lib, *provider.radio.library);
        assert_eq!(lib.playlists[0].repeat, RepeatMode::One);
        assert!(lib.playlists[0].shuffle);
        assert_eq!(lib.playlists[1].tracks.len(), 1);
        provider.library_action(Remove("p1".into(), 0)).unwrap();
        assert_eq!(provider.playlist.state, Playback::Idle);
    }

    #[test]
    fn playlist_requires_valid_duration_and_clock_for_completion() {
        let (mut c, mut r) = playlist_fixture(RepeatMode::All, false, 0);
        confirm_song(&mut c, &mut r);
        r.track_clock_unavailable = true;
        r.track_time_s = 0.;
        c.poll(&r, Duration::ZERO);
        assert_eq!(c.state, Playback::Playing);
        r.track_clock_unavailable = false;
        r.track_duration_s = f32::NAN;
        r.track_time_s = 59.9;
        c.poll(&r, Duration::ZERO);
        r.track_time_s = 0.;
        c.poll(&r, Duration::ZERO);
        assert_eq!(c.state, Playback::Playing);
    }

    fn saved_track(media_hash: u32) -> SavedRadioTrack {
        SavedRadioTrack { category_hash: 9, media_hash }
    }

    #[test]
    fn radio_history_uses_only_category_and_media_hashes_per_station() {
        assert_eq!(std::mem::size_of::<SavedRadioTrack>(), 2 * std::mem::size_of::<u32>());
        let mut hist = HashMap::new();
        let other_category = SavedRadioTrack { category_hash: 3, media_hash: 1 };
        record_track_history(&mut hist, 1, saved_track(1));
        record_track_history(&mut hist, 1, other_category);
        assert_eq!(hist[&1], [saved_track(1), other_category]);
    }

    #[test]
    fn radio_history_deduplicates_and_caps_each_station() {
        let mut hist = HashMap::new();
        record_track_history(&mut hist, 2, saved_track(1));
        for hash in 1..=17 {
            record_track_history(&mut hist, 1, saved_track(hash));
            record_track_history(&mut hist, 1, saved_track(hash));
        }
        assert_eq!(hist[&1], (2..=17).map(saved_track).collect::<Vec<_>>());
        assert_eq!(hist[&2], [saved_track(1)]);
    }

    #[test]
    fn radio_history_steps_back_with_or_without_current_snapshot() {
        let mut hist = HashMap::new();
        for hash in 1..=4 {
            record_track_history(&mut hist, 1, saved_track(hash));
        }
        for current in [4, 3, 2] {
            if current == 2 {
                record_track_history(&mut hist, 1, saved_track(2));
            }
            let tracks = hist.get_mut(&1).unwrap();
            let replayed = replay_previous_track(tracks, saved_track(current), |previous| {
                assert_eq!(previous, saved_track(current - 1));
                Some(())
            });
            assert_eq!(replayed, Some(()));
        }
        assert!(hist[&1].is_empty());
        record_track_history(&mut hist, 1, saved_track(1));
        let tracks = hist.get_mut(&1).unwrap();
        assert_eq!(replay_previous_track(tracks, saved_track(1), |_| unreachable!()), None);
        assert_eq!(tracks.as_slice(), &[saved_track(1)]);
    }

    #[test]
    fn radio_replay_checks_al_before_stopping_and_commits_only_after_construction() {
        use std::cell::RefCell;
        let mut tracks = vec![saved_track(1), saved_track(2)];
        for (validation, stop_ok, queued, calls) in [
            (0xff00, true, Some(0x10000), 0),
            (1, false, Some(0x10000), 1),
            (1, true, None, 2),
            (1, true, Some(0), 2),
            (0xff01, true, Some(0x10000), 2),
        ] {
            let events = RefCell::new(Vec::new());
            let result = replay_previous_track(&mut tracks, saved_track(2), |previous| {
                assert_eq!(previous, saved_track(1));
                replace_validated_track(
                    validation,
                    || {
                        events.borrow_mut().push("stop");
                        stop_ok.then_some(())
                    },
                    || {
                        events.borrow_mut().push("queue");
                        queued
                    },
                )
            });
            assert_eq!(events.into_inner(), &["stop", "queue"][..calls]);
            if validation == 0xff01 {
                assert_eq!(result, Some(()));
                assert!(tracks.is_empty());
            } else {
                assert_eq!(result, None);
                assert_eq!(tracks, [saved_track(1), saved_track(2)]);
            }
        }
    }

    mod meters {
        use super::*;
        const IDLE: MeterSample = MeterSample {
            health: 100,
            max_health: 100,
            armor: 0.0,
            focus_meter: 0.0,
            focus_active: false,
            sprinting: false,
            native_visible: Some(false),
        };
        const HURT: MeterSample = MeterSample { health: 40, ..IDLE };
        const SCRATCHED: MeterSample = MeterSample { health: 99, ..IDLE };
        const SPRINT: MeterSample = MeterSample {
            sprinting: true,
            ..IDLE
        };

        fn baseline(now: Instant) -> MeterVisibility {
            MeterVisibility::default().next(now, true, IDLE)
        }

        #[test]
        fn silent_baseline() {
            let state = baseline(Instant::now());
            assert!(!state.show_health && !state.show_armor && !state.show_focus);
            assert!(!state.show_vitals && !state.show_stamina);
            assert_eq!(state.last_reason, None);
        }

        #[test]
        fn damage_reveals_only_health_and_low_stays_visible() {
            let now = Instant::now();
            let hurt = baseline(now).next(now, true, HURT);
            assert!(hurt.show_health && !hurt.show_armor && !hurt.show_focus);
            assert!(hurt.show_vitals && !hurt.show_stamina);
            assert_eq!(hurt.last_reason, Some("health_delta"));
            let low = hurt.next(now + Duration::from_secs(5), true, HURT);
            assert!(low.show_health && !low.show_armor && !low.show_focus);
            assert_eq!(low.last_reason, Some("health_low"));
        }

        #[test]
        fn minor_missing_health_hides_after_four_seconds() {
            let now = Instant::now();
            let scratched = baseline(now).next(now, true, SCRATCHED);
            assert!(scratched.show_health && !scratched.show_armor && !scratched.show_focus);
            let later = scratched.next(now + Duration::from_secs(5), true, SCRATCHED);
            assert!(!later.show_health && !later.show_vitals);
        }

        #[test]
        fn recovery_expires_after_four_seconds() {
            let now = Instant::now();
            let full =
                baseline(now)
                    .next(now, true, HURT)
                    .next(now + Duration::from_secs(1), true, IDLE);
            assert!(
                full.next(now + Duration::from_millis(4999), true, IDLE)
                    .show_health
            );
            assert!(
                !full
                    .next(now + Duration::from_secs(5), true, IDLE)
                    .show_vitals
            );
        }

        #[test]
        fn native_visibility_requires_unsuppressed_edge_and_hides_empty_armor_and_focus() {
            let now = Instant::now();
            let visible = MeterSample {
                native_visible: Some(true),
                ..IDLE
            };
            let suppressed = MeterSample {
                native_visible: None,
                ..IDLE
            };
            let idle = baseline(now);
            assert!(
                !idle
                    .next(now, true, suppressed)
                    .next(now, true, visible)
                    .show_vitals
            );
            let mut state = idle.next(now, true, visible);
            assert!(state.show_health && !state.show_armor && !state.show_focus);
            assert_eq!(state.last_reason, Some("native_edge"));
            for i in 1..=60 {
                state = state.next(now + Duration::from_millis(i * 100), true, visible);
                assert_eq!(state.show_health, i < 40);
                assert!(!state.show_armor && !state.show_focus);
            }
        }

        #[test]
        fn sprint_reveals_only_stamina() {
            let now = Instant::now();
            let state = baseline(now).next(now, true, SPRINT);
            assert!(!state.show_vitals && state.show_stamina);
        }

        #[test]
        fn stamina_expires_two_seconds_after_recovery() {
            let now = Instant::now();
            let state =
                baseline(now)
                    .next(now, true, SPRINT)
                    .next(now + Duration::from_secs(1), true, IDLE);
            assert!(
                state
                    .next(now + Duration::from_millis(2999), true, IDLE)
                    .show_stamina
            );
            assert!(
                !state
                    .next(now + Duration::from_secs(3), true, IDLE)
                    .show_stamina
            );
        }

        #[test]
        fn suspension_hides_all() {
            let now = Instant::now();
            let sample = MeterSample {
                sprinting: true,
                ..HURT
            };
            let active = baseline(now).next(now, true, sample);
            assert!(active.show_health && active.show_stamina);
            let paused = active.next(now, false, sample);
            assert!(!paused.show_vitals && !paused.show_stamina);
        }

        #[test]
        fn polling_does_not_renew_deadlines_and_meters_stay_independent() {
            let now = Instant::now();
            let armor_tiny = MeterSample {
                armor: 0.25,
                ..IDLE
            };
            let small = baseline(now).next(now, true, armor_tiny);
            assert!(!small.show_vitals);
            let armor = MeterSample { armor: 50.0, ..IDLE };
            let changed = small.next(now, true, armor);
            assert!(changed.show_armor && !changed.show_health && !changed.show_focus);
            assert_eq!(changed.last_reason, Some("armor_delta"));
            let mut state = changed.next(
                now,
                true,
                MeterSample {
                    focus_active: true,
                    focus_meter: 80.0,
                    ..armor
                },
            );
            assert!(state.show_focus && state.show_armor && !state.show_health);
            assert_eq!(state.last_reason, Some("focus_active"));
            let arm_deadline = state.armor_reveal_until;
            for i in 1..=60 {
                state = state.next(now + Duration::from_millis(i * 150), true, MeterSample { focus_meter: 80.0, ..armor });
                assert_eq!(state.armor_reveal_until, arm_deadline);
                assert!(!state.show_stamina);
            }
            assert!(!state.show_vitals);
        }
    }

    #[test]
    fn door_labels_match_verified_order() {
        assert_eq!(DOOR_LABELS[0], "Front Left");
        assert_eq!(DOOR_LABELS[1], "Rear Left");
        assert_eq!(DOOR_LABELS[2], "Front Right");
        assert_eq!(DOOR_LABELS[3], "Rear Right");
        assert_eq!(DOOR_LABELS[4], "Hood");
        assert_eq!(DOOR_LABELS[5], "Trunk");
    }

    #[test]
    fn weapon_label_picker_prefers_model_name_over_caliber_and_class() {
        let cands = vec![
            (0x15e1ef00, "9mm".to_owned()),
            (0x52024954, "Pistol".to_owned()),
            (0x00dca6e6, "Girardi ES9 Pistol".to_owned()),
            (0x73186832, "Girardi ES9".to_owned()),
            (0x6bb4c3bc, "A compact sidearm designed for concealed carry. Reliable.".to_owned()),
        ];
        assert_eq!(pick_best_weapon_label(&cands).as_deref(), Some("Girardi ES9"));

        let tool_cands = vec![
            (0x1111, "Tool".to_owned()),
            (0x2222, "Fishing Rod".to_owned()),
        ];
        assert_eq!(pick_best_weapon_label(&tool_cands).as_deref(), Some("Fishing Rod"));
    }

    #[test]
    fn inventory_abi_structs_match_title_layout() {
        assert!(std::mem::size_of::<InventoryFilter>() >= 0x48);
        assert_eq!(std::mem::align_of::<InventoryFilter>(), 16);
        assert_eq!(std::mem::size_of::<InventoryCollectionItem>(), 0x40);
        assert_eq!(std::mem::align_of::<InventoryCollectionItem>(), 8);
    }

    #[test]
    fn classify_inventory_item_maps_verified_categories() {
        // Exact hashes captured in wheel_probe_v2.json
        assert_eq!(
            classify_inventory_item(0x851ebbd3, 0xc2286f01, 0xa037e99f, "Didier Sachs Cap"),
            Some(WheelCategory::Hat)
        );
        assert_eq!(
            classify_inventory_item(0x857a36bb, 0xc2286f01, 0x2d09b655, "Workout Wear"),
            Some(WheelCategory::Outfit)
        );
        assert_eq!(
            classify_inventory_item(0xce9d7306, 0xc2286f01, 0x85fc2386, "Canvas Slip-Ons"),
            Some(WheelCategory::Clothing)
        );
        assert_eq!(
            classify_inventory_item(0x64a6b900, 0x7c503d13, 0xd140c7b7, "Meteorite Bar"),
            Some(WheelCategory::Food)
        );
        assert_eq!(
            classify_inventory_item(0x31dfdfe5, 0x7c503d13, 0xd140c7b7, "Cigarettes"),
            Some(WheelCategory::Consumable)
        );
        assert_eq!(
            classify_inventory_item(0x8b4e8e05, 0x7c503d13, 0xd140c7b7, "Zombix"),
            Some(WheelCategory::Medicine)
        );
        assert_eq!(
            classify_inventory_item(0x7778ff43, 0xf5e1198b, 0xc4de1c03, "Screwdriver"),
            Some(WheelCategory::Tool)
        );
        assert_eq!(
            classify_inventory_item(0x4a82d6bd, 0xc2286f01, 0x01add2ee, "Takio Digital Sports Watch"),
            Some(WheelCategory::Accessory)
        );
        assert_eq!(
            classify_inventory_item(0x5e6761a0, 0xa9bb2df5, 0x4161789e, "Stash Bag"),
            Some(WheelCategory::Accessory)
        );
        // Non-wheel noise filtered out
        assert_eq!(
            classify_inventory_item(0x83e3c493, 0x125b4637, 0xb0117842, "Shotgun Ammo"),
            None
        );
        assert_eq!(
            classify_inventory_item(0x45dad690, 0xdd245b9c, 0x2255fa35, "'72 Tulip"),
            None
        );
        assert_eq!(
            classify_inventory_item(0x8fccb5e2, 0xc38fd3ef, 0xcf468d2a, "Polymer Dye"),
            None
        );
    }

    #[test]
    fn guid_has_ancestor_isolates_character_subtrees_and_guards_cycles() {
        let lucia_root = [10, 1];
        let jason_root = [20, 1];
        let lucia_wardrobe = [11, 1];
        let jason_wardrobe = [21, 1];
        let lucia_hat = [12, 1];
        let jason_hat = [22, 1];
        let cycle_a = [30, 1];
        let cycle_b = [31, 1];

        let mut parents = HashMap::new();
        parents.insert(lucia_wardrobe, lucia_root);
        parents.insert(lucia_hat, lucia_wardrobe);
        parents.insert(jason_wardrobe, jason_root);
        parents.insert(jason_hat, jason_wardrobe);
        parents.insert(cycle_a, cycle_b);
        parents.insert(cycle_b, cycle_a);

        assert!(guid_has_ancestor(lucia_hat, lucia_root, &parents));
        assert!(guid_has_ancestor(lucia_hat, lucia_wardrobe, &parents));
        assert!(!guid_has_ancestor(lucia_hat, jason_root, &parents));
        assert!(guid_has_ancestor(jason_hat, jason_root, &parents));
        assert!(!guid_has_ancestor(jason_hat, lucia_wardrobe, &parents));
        assert!(!guid_has_ancestor(cycle_a, lucia_root, &parents));
        assert!(!guid_has_ancestor(lucia_hat, [0, 0], &parents));
    }

    #[test]
    fn script_guid_to_raw_swaps_32bit_halves_per_qword() {
        let script_guid = [0x1111_2222_3333_4444, 0xAAAA_BBBB_CCCC_DDDD];
        assert_eq!(
            script_guid_to_raw(script_guid),
            [0x3333_4444_1111_2222, 0xCCCC_DDDD_AAAA_BBBB]
        );
    }

    #[test]
    fn infer_roots_from_raw_items_separates_jason_and_lucia_trees() {
        let jason_root = [100, 1];
        let jason_wardrobe = [101, 1];
        let jason_body = [102, 1];
        let lucia_root = [200, 1];
        let lucia_wardrobe = [201, 1];
        let lucia_body = [202, 1];

        let mut parents = HashMap::new();
        parents.insert(jason_wardrobe, jason_root);
        parents.insert(jason_body, jason_wardrobe);
        parents.insert(lucia_wardrobe, lucia_root);
        parents.insert(lucia_body, lucia_wardrobe);

        let raw_items = vec![
            InventoryCollectionItem {
                guid: jason_body,
                item_hash: BODY_MALE,
                ..Default::default()
            },
            InventoryCollectionItem {
                guid: lucia_body,
                item_hash: BODY_FEMALE,
                ..Default::default()
            },
        ];

        let (active_m, others_m) = infer_roots_from_raw_items(&raw_items, &parents, true);
        assert_eq!(active_m, Some(jason_wardrobe));
        assert_eq!(others_m, vec![lucia_root]);

        let (active_f, others_f) = infer_roots_from_raw_items(&raw_items, &parents, false);
        assert_eq!(active_f, Some(lucia_wardrobe));
        assert_eq!(others_f, vec![jason_root]);
    }

    #[test]
    fn pack_vec3_args_packs_xy_into_first_qword_and_z_into_second() {
        let [xy, z0] = pack_vec3_args(1.5, -2.2, 0.75);
        assert_eq!(f32::from_bits(xy as u32), 1.5);
        assert_eq!(f32::from_bits((xy >> 32) as u32), -2.2);
        assert_eq!(f32::from_bits(z0 as u32), 0.75);
        assert_eq!((z0 >> 32) as u32, 0);
    }

    #[test]
    fn prefer_weapon_slot_keeps_stowable_longarm_over_fixed_ped_slot() {
        assert!(!prefer_weapon_slot(SLOT_WEAPON_LONGARM, SLOT_WEAPON_PED_FIXED));
        assert!(prefer_weapon_slot(SLOT_WEAPON_PED_FIXED, SLOT_WEAPON_LONGARM));
        assert!(prefer_weapon_slot(SLOT_WEAPON_LONGARM, SLOT_WEAPON_LONGARM));
    }

    #[test]
    fn assign_on_foot_wearable_toggles_exposes_one_quick_toggle_per_owned_slot() {
        let mk = |id: u64, cat: WheelCategory, eq: bool| InventoryItemEntry {
            guid: [id, 1],
            item_hash: id as u32,
            slot_id: 0,
            category: cat,
            name: format!("Item {id}"),
            quantity: 1,
            is_equipped: eq,
            is_stackable: false,
            in_wardrobe: true,
            available_on_foot: false,
            child_items: Vec::new(),
        };
        let mut entries = vec![
            mk(1, WheelCategory::Hat, false),
            mk(2, WheelCategory::Hat, false),
            mk(3, WheelCategory::Mask, false),
            mk(4, WheelCategory::Mask, true),
            mk(5, WheelCategory::BodyArmor, false),
        ];
        let mut last_worn = HashMap::new();
        last_worn.insert((CHAR_LUCIA, WheelCategory::Hat), [2, 1]);

        assign_on_foot_wearable_toggles(&mut entries, CHAR_LUCIA, &last_worn);

        assert!(!entries[0].available_on_foot);
        assert!(entries[1].available_on_foot); // last-worn Hat selected
        assert!(!entries[2].available_on_foot);
        assert!(entries[3].available_on_foot); // currently equipped Mask selected
        assert!(entries[4].available_on_foot); // first owned BodyArmor selected
    }

    #[test]
    fn compute_gameplay_active_ignores_camera_director_and_guards_loads() {
        assert!(compute_gameplay_active(false, false, false, false));
        assert!(!compute_gameplay_active(true, false, false, false));
        assert!(!compute_gameplay_active(false, true, false, false));
        assert!(!compute_gameplay_active(false, false, true, false));
        assert!(!compute_gameplay_active(false, false, false, true));
    }
}

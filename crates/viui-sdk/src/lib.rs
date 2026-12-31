//! Cross-mod plugin SDK and event-bus bridge for the `VIUI` host mod (`libviui.so`).
//!
//! Uses PengVIn's `host.events()` bus so native `.so`
//! plugins can register panels, declarative pack directories, theme tokens, and action handlers
//! regardless of mod load order (declaring `requires = ["viui"]` in `mod.toml`).

use std::sync::{Arc, Mutex};

use pengvin_mod::events::{EVENT_EXCLUDE_SELF, Events};
use pengvin_mod::{Host, Utf8};
use serde::{Deserialize, Serialize};

/// Emitted by the VIUI host once ready (and whenever packs reload) so plugins can re-register
/// idempotently or refresh theme snapshots.
pub const TOPIC_READY: &str = "viui:ready";
/// Plugin -> Host: register a native plugin descriptor (`PluginRegistration` JSON).
pub const TOPIC_REGISTER_PLUGIN: &str = "viui:register_plugin";
/// Plugin -> Host: register an additional folder pack search path (`PackDirRegistration` JSON).
pub const TOPIC_REGISTER_PACK_DIR: &str = "viui:register_pack_dir";
/// Plugin -> Host: register or update a custom interactive panel (`PanelSpec` JSON).
pub const TOPIC_REGISTER_PANEL: &str = "viui:register_panel";
/// Host -> Plugin: dispatched when a user clicks a button or changes a toggle on a plugin panel.
pub const TOPIC_PANEL_ACTION: &str = "viui:panel_action";
/// Host -> All: emitted whenever the active theme or HUD layout pack changes.
pub const TOPIC_THEME_CHANGED: &str = "viui:theme_changed";

/// Current SDK protocol version for compatibility negotiation.
pub const VIUI_PROTOCOL_VERSION: u32 = 1;

/// How an interactive panel arbitrates cursor, camera, and gameplay inputs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
    /// Passive HUD overlay: no cursor unlock, no camera or gameplay blocking.
    #[default]
    HudPassive,
    /// Full modal cursor panel: unlocks cursor and blocks camera/fire/keyboard while open.
    ModalCursor,
    /// Hold-or-toggle quick menu: unlocks cursor while preserving driving/movement and slow-mo.
    HoldWheel,
}

/// Registration payload sent by a native plugin mod attaching to `VIUI`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginRegistration {
    pub protocol: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub packs_dir: Option<String>,
}

impl PluginRegistration {
    pub fn is_valid(&self) -> bool {
        self.protocol == VIUI_PROTOCOL_VERSION && valid_identifier(&self.id)
    }
}

/// Optional standalone pack directory registration payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackDirRegistration {
    pub plugin_id: String,
    pub dir: String,
}

impl PackDirRegistration {
    pub fn is_valid(&self) -> bool {
        valid_identifier(&self.plugin_id) && !self.dir.trim().is_empty()
    }
}

/// Declarative widget item inside a plugin-provided quick panel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelButtonSpec {
    pub id: String,
    pub label: String,
    pub active: bool,
    pub enabled: bool,
}

/// Declarative panel descriptor pushed over `viui:register_panel`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelSpec {
    pub plugin_id: String,
    pub panel_id: String,
    pub title: String,
    pub input_mode: InputMode,
    pub visible: bool,
    pub buttons: Vec<PanelButtonSpec>,
}

impl PanelSpec {
    pub fn is_valid(&self) -> bool {
        valid_identifier(&self.plugin_id) && valid_identifier(&self.panel_id)
    }
}

/// Payload emitted by VIUI on `viui:panel_action` when the player activates a plugin button.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelActionEvent {
    pub plugin_id: String,
    pub panel_id: String,
    pub button_id: String,
}

/// Theme snapshot broadcast on `viui:theme_changed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemeSnapshot {
    pub pack_id: String,
    pub pack_name: String,
    pub accent_hex: String,
    pub bg_hex: String,
    pub text_hex: String,
    pub corner_radius: f32,
}

pub const STATE_SCHEMA_VERSION: u32 = 1;
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 32_768;
pub const TOPIC_STATE_QUERY: &str = "viui:state_query";
pub const TOPIC_STATE_REPLY: &str = "viui:state_reply";
pub const TOPIC_STATE_CHANGED: &str = "viui:state_changed";
/// Broadcast at startup, on focus transitions and alongside state replies.
pub const TOPIC_FOCUS_CHANGED: &str = "viui:focus_changed";
pub const TOPIC_UNREGISTER_PANEL: &str = "viui:unregister_panel";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusChangedEvent {
    pub schema: u32,
    /// Exclusive mouse capture. A passive surface may show the cursor without capturing it.
    pub cursor_captured: bool,
    pub focus_owner: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateQueryRequest {
    pub schema: u32,
    pub client_id: String,
    pub request_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateReplyEvent {
    pub schema: u32,
    pub client_id: String,
    pub request_id: String,
    pub revision: u64,
    pub state: ViuiStateSnapshot,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateChangedEvent {
    pub schema: u32,
    pub revision: u64,
    pub changed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViuiStateSnapshot {
    pub enabled: bool,
    pub theme: ThemeSnapshot,
    pub hud: HudStateSnapshot,
    pub layout: Vec<LayoutElementSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HudStateSnapshot {
    pub mode: String,
    pub show_health: bool,
    pub show_armor: bool,
    pub show_focus: bool,
    pub show_stamina: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutElementSnapshot {
    pub id: String,
    pub visible: bool,
    pub anchor: String,
    pub offset_x: f32,
    pub offset_y: f32,
    pub scale: f32,
    pub editor_box: [f32; 4],
    pub show_background: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnregisterPanelRequest {
    pub plugin_id: String,
    pub panel_id: String,
}

/// Identifiers are at most 128 UTF-8 bytes and must contain non-whitespace text.
pub fn valid_identifier(id: &str) -> bool {
    id.len() <= 128 && !id.trim().is_empty() && !id.chars().any(char::is_control)
}

pub fn event_payload<T: Serialize>(value: &T) -> Option<String> {
    serde_json::to_string(value)
        .ok()
        .filter(|s| s.len() <= MAX_EVENT_PAYLOAD_BYTES)
}

impl StateQueryRequest {
    pub fn is_valid(&self) -> bool {
        self.schema == STATE_SCHEMA_VERSION
            && valid_identifier(&self.client_id)
            && valid_identifier(&self.request_id)
    }

    pub fn parse(payload: &str) -> Option<Self> {
        if payload.len() > MAX_EVENT_PAYLOAD_BYTES {
            return None;
        }
        serde_json::from_str::<Self>(payload)
            .ok()
            .filter(Self::is_valid)
    }
}

impl UnregisterPanelRequest {
    pub fn is_valid(&self) -> bool {
        valid_identifier(&self.plugin_id) && valid_identifier(&self.panel_id)
    }

    pub fn parse(payload: &str) -> Option<Self> {
        if payload.len() > MAX_EVENT_PAYLOAD_BYTES {
            return None;
        }
        serde_json::from_str::<Self>(payload)
            .ok()
            .filter(Self::is_valid)
    }
}

struct ClientInner {
    events: Events,
    reg: PluginRegistration,
}

impl ClientInner {
    fn emit_registration(&self) {
        if self.reg.is_valid()
            && let Some(payload) = event_payload(&self.reg)
        {
            let _ = self
                .events
                .emit(TOPIC_REGISTER_PLUGIN, &payload, EVENT_EXCLUDE_SELF);
        }
        if let Some(dir) = &self.reg.packs_dir {
            let pack_reg = PackDirRegistration {
                plugin_id: self.reg.id.clone(),
                dir: dir.clone(),
            };
            if pack_reg.is_valid()
                && let Some(payload) = event_payload(&pack_reg)
            {
                let _ = self
                    .events
                    .emit(TOPIC_REGISTER_PACK_DIR, &payload, EVENT_EXCLUDE_SELF);
            }
        }
    }
}

/// Active subscription handle kept alive until [`ViuiClient::detach`] or [`Drop`].
pub struct ViuiClient {
    inner: Arc<ClientInner>,
    ready_sub: Mutex<Option<u64>>,
}

impl ViuiClient {
    pub fn new(host: Host, reg: PluginRegistration) -> Self {
        Self::from_events(host.events(), reg)
    }

    pub fn from_events(events: Events, mut reg: PluginRegistration) -> Self {
        reg.protocol = VIUI_PROTOCOL_VERSION;
        Self {
            inner: Arc::new(ClientInner { events, reg }),
            ready_sub: Mutex::new(None),
        }
    }

    pub fn registration(&self) -> &PluginRegistration {
        &self.inner.reg
    }

    /// Registers with `libviui.so` immediately and subscribes (once) to re-emit whenever
    /// `viui:ready` fires.
    pub fn attach(&self) {
        {
            let mut slot = self.ready_sub.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                let user = Arc::as_ptr(&self.inner) as usize;
                if let Some(handle) = self
                    .inner
                    .events
                    .subscribe(TOPIC_READY, on_viui_ready, user)
                {
                    *slot = Some(handle);
                }
            }
        }
        self.inner.emit_registration();
    }

    /// Pushes or updates a declarative panel owned by this plugin.
    pub fn upsert_panel(&self, panel: &PanelSpec) -> bool {
        let Some(payload) = event_payload(panel).filter(|_| panel.is_valid()) else {
            return false;
        };
        self.inner
            .events
            .emit(TOPIC_REGISTER_PANEL, &payload, EVENT_EXCLUDE_SELF)
    }

    /// Match replies by both this client's registration ID and the request ID.
    pub fn query_state(&self, request_id: &str) -> bool {
        let request = StateQueryRequest {
            schema: STATE_SCHEMA_VERSION,
            client_id: self.inner.reg.id.clone(),
            request_id: request_id.into(),
        };
        request.is_valid()
            && event_payload(&request).is_some_and(|payload| {
                self.inner
                    .events
                    .emit(TOPIC_STATE_QUERY, &payload, EVENT_EXCLUDE_SELF)
            })
    }

    pub fn unregister_panel(&self, panel_id: &str) -> bool {
        let request = UnregisterPanelRequest {
            plugin_id: self.inner.reg.id.clone(),
            panel_id: panel_id.into(),
        };
        request.is_valid()
            && event_payload(&request).is_some_and(|payload| {
                self.inner
                    .events
                    .emit(TOPIC_UNREGISTER_PANEL, &payload, EVENT_EXCLUDE_SELF)
            })
    }

    pub fn detach(&self) {
        let handle = self
            .ready_sub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = self.inner.events.unsubscribe(handle);
        }
    }
}

impl Drop for ViuiClient {
    fn drop(&mut self) {
        self.detach();
    }
}

unsafe extern "C" fn on_viui_ready(user: usize, _name: Utf8, _payload: Utf8) {
    if user == 0 {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `user` is `Arc::as_ptr(&self.inner)` for a live `ViuiClient`; `Drop` calls
        // `detach()` to unsubscribe before the allocation is freed.
        let inner = unsafe { &*(user as *const ClientInner) };
        inner.emit_registration();
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_round_trips_with_and_without_owner() {
        for owner in [Some("settings"), None] {
            let event = FocusChangedEvent {
                schema: STATE_SCHEMA_VERSION,
                cursor_captured: owner.is_some(),
                focus_owner: owner.map(String::from),
            };
            let raw = event_payload(&event).unwrap();
            assert_eq!(
                serde_json::from_str::<FocusChangedEvent>(&raw).unwrap(),
                event
            );
        }
    }

    #[test]
    fn registrations_validate_protocol_identifiers_and_directory() {
        let mut plugin = PluginRegistration {
            protocol: VIUI_PROTOCOL_VERSION,
            id: "sample".into(),
            name: "Sample".into(),
            version: "1".into(),
            packs_dir: None,
        };
        assert!(plugin.is_valid());
        plugin.protocol += 1;
        assert!(!plugin.is_valid());
        plugin.protocol = VIUI_PROTOCOL_VERSION;
        plugin.id.clear();
        assert!(!plugin.is_valid());
        let mut pack = PackDirRegistration {
            plugin_id: "sample".into(),
            dir: "packs".into(),
        };
        assert!(pack.is_valid());
        pack.dir = "  ".into();
        assert!(!pack.is_valid());
        pack.dir = "packs".into();
        pack.plugin_id = "x".repeat(129);
        assert!(!pack.is_valid());
    }

    #[test]
    fn event_limit_includes_json_quotes_and_utf8_bytes() {
        let mut value = "é".repeat((MAX_EVENT_PAYLOAD_BYTES - 2) / 2);
        assert_eq!(
            event_payload(&value).unwrap().len(),
            MAX_EVENT_PAYLOAD_BYTES
        );
        value.push('x');
        assert!(event_payload(&value).is_none());
    }

    #[test]
    fn request_validation_checks_wire_size_before_decoding() {
        let q = StateQueryRequest {
            schema: STATE_SCHEMA_VERSION,
            client_id: "client".into(),
            request_id: "42".into(),
        };
        let mut raw = event_payload(&q).unwrap();
        raw.push_str(&" ".repeat(MAX_EVENT_PAYLOAD_BYTES - raw.len()));
        assert_eq!(StateQueryRequest::parse(&raw), Some(q.clone()));
        raw.push(' ');
        assert_eq!(StateQueryRequest::parse(&raw), None);
        assert!(event_payload(&raw).is_none());
        assert_eq!(StateQueryRequest::parse("{"), None);
        let wrong = StateQueryRequest { schema: 2, ..q };
        assert_eq!(
            StateQueryRequest::parse(&event_payload(&wrong).unwrap()),
            None
        );
        let mut request = UnregisterPanelRequest {
            plugin_id: "plugin".into(),
            panel_id: "panel".into(),
        };
        let raw = event_payload(&request).unwrap();
        assert_eq!(UnregisterPanelRequest::parse(&raw), Some(request.clone()));
        for invalid in ["", "  ", "control\n", &"x".repeat(129)] {
            request.panel_id = invalid.into();
            assert!(UnregisterPanelRequest::parse(&event_payload(&request).unwrap()).is_none());
            assert!(!valid_identifier(invalid));
        }
    }

    #[test]
    fn panel_spec_round_trips_json() {
        let spec = PanelSpec {
            plugin_id: "sample".into(),
            panel_id: "quick".into(),
            title: "Quick Actions".into(),
            input_mode: InputMode::HoldWheel,
            visible: true,
            buttons: vec![PanelButtonSpec {
                id: "doors".into(),
                label: "Open Doors".into(),
                active: true,
                enabled: true,
            }],
        };
        let raw = serde_json::to_string(&spec).expect("serialize");
        let back: PanelSpec = serde_json::from_str(&raw).expect("deserialize");
        assert_eq!(back, spec);
        assert!(spec.is_valid());
        assert!(
            !PanelSpec {
                plugin_id: " ".into(),
                ..spec.clone()
            }
            .is_valid()
        );
        assert!(
            !PanelSpec {
                panel_id: "bad\n".into(),
                ..spec
            }
            .is_valid()
        );
    }
}

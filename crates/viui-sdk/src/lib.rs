//! Cross-mod plugin SDK and event-bus bridge for the `VIUI` host mod (`libviui.so`).
//!
//! Mirrors `vise-bridge`'s event-bus pattern over PengVIn's `host.events()` bus so native `.so`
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

/// Optional standalone pack directory registration payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackDirRegistration {
    pub plugin_id: String,
    pub dir: String,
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

struct ClientInner {
    events: Events,
    reg: PluginRegistration,
}

impl ClientInner {
    fn emit_registration(&self) {
        if let Ok(payload) = serde_json::to_string(&self.reg) {
            let _ = self
                .events
                .emit(TOPIC_REGISTER_PLUGIN, &payload, EVENT_EXCLUDE_SELF);
        }
        if let Some(dir) = &self.reg.packs_dir {
            let pack_reg = PackDirRegistration {
                plugin_id: self.reg.id.clone(),
                dir: dir.clone(),
            };
            if let Ok(payload) = serde_json::to_string(&pack_reg) {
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
        let Ok(payload) = serde_json::to_string(panel) else {
            return false;
        };
        self.inner
            .events
            .emit(TOPIC_REGISTER_PANEL, &payload, EVENT_EXCLUDE_SELF)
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
    }
}

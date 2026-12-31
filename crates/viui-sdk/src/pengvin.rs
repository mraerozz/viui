use super::*;
use std::sync::{Arc, Mutex};

use pengvin_mod::events::{EVENT_EXCLUDE_SELF, Events};
use pengvin_mod::{Host, Utf8};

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

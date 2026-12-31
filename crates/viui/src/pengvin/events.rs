use super::backend::Backend;
use pengvin_mod::Utf8;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use viui_core::host::events::*;

// Opaque tokens keep late deliveries from dereferencing freed subscription state.
struct Listener {
    token: usize,
    callback: EventFn,
    user: usize,
    handle: Option<u64>,
}
static LISTENERS: Mutex<Vec<Listener>> = Mutex::new(Vec::new());
static NEXT: AtomicUsize = AtomicUsize::new(1);

unsafe extern "C" fn receive(token: usize, name: Utf8, payload: Utf8) {
    let listener = LISTENERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|l| l.token == token)
        .map(|l| (l.callback, l.user));
    if let Some((callback, user)) = listener
        && let Some(name) = unsafe { name.text(128) }
        && let Some(payload) = unsafe { payload.text(viui_core::MAX_EVENT_PAYLOAD_BYTES) }
    {
        callback(user, name, payload)
    }
}
impl EventBackend for Backend {
    fn subscribe(&self, topic: &str, callback: EventFn, user: usize) -> Option<Subscription> {
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        LISTENERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Listener {
                token,
                callback,
                user,
                handle: None,
            });
        let handle = self.host.events().subscribe(topic, receive, token);
        let mut listeners = LISTENERS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = handle {
            listeners.iter_mut().find(|l| l.token == token)?.handle = Some(id);
            Some(Subscription(token as u64))
        } else {
            listeners.retain(|l| l.token != token);
            None
        }
    }
    fn unsubscribe(&self, handle: Subscription) -> bool {
        let id = {
            let mut listeners = LISTENERS.lock().unwrap_or_else(|e| e.into_inner());
            let Some(index) = listeners.iter().position(|l| l.token == handle.0 as usize) else {
                return false;
            };
            listeners.swap_remove(index).handle
        };
        id.is_some_and(|id| self.host.events().unsubscribe(id))
    }
    fn emit(&self, topic: &str, payload: &str, flags: u32) -> bool {
        self.host.events().emit(topic, payload, flags)
    }
}

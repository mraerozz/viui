use crate::{
    abi::{Ctx, Handle, OK, View},
    backend::ViseBackend,
    lifecycle::with_current_session,
    lock,
};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use viui_core::host::events::*;
use viui_sdk::MAX_EVENT_PAYLOAD_BYTES;

const MAX_TOPIC: usize = 128;

// Never reuse a host callback cookie across unsubscribe or session restart.
static NEXT_COOKIE: AtomicUsize = AtomicUsize::new(1);

#[derive(Clone, Copy)]
struct Handler {
    cookie: usize,
    id: Subscription,
    cb: EventFn,
    context: usize,
}

#[derive(Default)]
pub(crate) struct Bus {
    handlers: Mutex<HashMap<String, Handler>>,
    failed: AtomicBool,
}
impl Bus {
    pub fn ready(&self) -> bool {
        lock(&self.handlers).len() == 5 && !self.failed.load(Ordering::Acquire)
    }
}
fn valid_topic(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_TOPIC && !s.contains('\0')
}
fn valid_payload(s: &str) -> bool {
    s.len() <= MAX_EVENT_PAYLOAD_BYTES
        && !s.contains('\0')
        && serde_json::from_str::<serde_json::Value>(s).is_ok()
}
unsafe extern "C" fn receive(user: Ctx, name: View, payload: View) {
    with_current_session(|s| {
        let (Some(topic), Some(json)) = (unsafe { name.text(MAX_TOPIC) }, unsafe {
            payload.text(MAX_EVENT_PAYLOAD_BYTES)
        }) else {
            return;
        };
        if !valid_topic(topic) || !valid_payload(json) {
            return;
        }
        let handler = lock(&s.host.bus.handlers).iter().find_map(|(name, h)| {
            (h.cookie == user as usize && (name == "*" || name == topic)).then_some(*h)
        });
        if let Some(h) = handler {
            (h.cb)(h.context, topic, json)
        }
    });
}
impl EventBackend for ViseBackend {
    fn subscribe(&self, topic: &str, cb: EventFn, user: usize) -> Option<Subscription> {
        if !valid_topic(topic) || lock(&self.bus.handlers).contains_key(topic) {
            return None;
        }
        let cookie = NEXT_COOKIE.fetch_add(1, Ordering::Relaxed);
        let mut h = Handle::default();
        if unsafe {
            self.api.subscribe_event?(
                self.api.ctx,
                View::from_str_ref(topic),
                Some(receive),
                cookie as Ctx,
                &mut h,
            )
        } != OK
        {
            return None;
        }
        let id = Subscription(h.packed());
        lock(&self.bus.handlers).insert(
            topic.into(),
            Handler {
                cookie,
                id,
                cb,
                context: user,
            },
        );
        Some(id)
    }
    fn unsubscribe(&self, id: Subscription) -> bool {
        let Some(f) = self.api.unsubscribe_event else {
            return false;
        };
        if !lock(&self.bus.handlers).values().any(|h| h.id == id) {
            return false;
        }
        if unsafe { f(self.api.ctx, Handle::unpack(id.0)) } != OK {
            return false;
        }
        lock(&self.bus.handlers).retain(|_, h| h.id != id);
        true
    }
    fn emit(&self, topic: &str, payload: &str, flags: u32) -> bool {
        if !valid_topic(topic) || topic == "*" || !valid_payload(payload) || flags & !3 != 0 {
            return false;
        }
        let Some(f) = self.api.emit_event else {
            return false;
        };
        let ok = unsafe {
            f(
                self.api.ctx,
                View::from_str_ref(topic),
                View::from_str_ref(payload),
                flags,
            )
        } == OK;
        if !ok {
            self.bus.failed.store(true, Ordering::Release)
        }
        ok
    }
}

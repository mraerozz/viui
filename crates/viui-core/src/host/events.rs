pub const EVENT_EXCLUDE_SELF: u32 = 1 << 1;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subscription(pub u64);
pub type EventFn = fn(usize, &str, &str);
pub type Events<'a> = &'a dyn EventBackend;
pub trait EventBackend {
    fn subscribe(&self, topic: &str, callback: EventFn, user: usize) -> Option<Subscription>;
    fn unsubscribe(&self, handle: Subscription) -> bool;
    fn emit(&self, topic: &str, payload: &str, flags: u32) -> bool;
}

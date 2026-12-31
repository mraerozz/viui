pub type PcmTapFn = unsafe extern "C" fn(usize, u32, u16, *mut f32, usize);
pub type CardGrabFrame = (u32, u32, u32, Option<[u32; 4]>, Vec<u8>);
/// Audio producers must be stopped and outstanding callbacks drained before
/// the port calls ViuiMod::shutdown. Individual taps can race unregistration.
pub trait AudioBackend {
    fn register_apu_tap(&self, callback: PcmTapFn, user: usize) -> Option<u64>;
    fn unregister_apu_tap(&self, handle: u64) -> bool;
}
pub trait CaptureBackend {
    fn card_grab_request_cropped(&self, seq: u32, rect: Option<[u32; 4]>);
    fn card_grab_last_extent(&self) -> Option<(u32, u32)>;
    fn card_grab_has_ready(&self) -> bool;
    fn card_grab_take_cropped(&self) -> Option<CardGrabFrame>;
}

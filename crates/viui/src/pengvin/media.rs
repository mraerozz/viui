use super::backend::Backend;
use viui_core::host::media::*;
impl AudioBackend for Backend {
    fn register_apu_tap(&self, callback: PcmTapFn, user: usize) -> Option<u64> {
        self.host.audio().register_apu_tap(callback, user)
    }
    fn unregister_apu_tap(&self, handle: u64) -> bool {
        self.host.audio().unregister_apu_tap(handle)
    }
}
impl CaptureBackend for Backend {
    fn card_grab_request_cropped(&self, seq: u32, rect: Option<[u32; 4]>) {
        self.host.gpu_ext().card_grab_request_cropped(seq, rect)
    }
    fn card_grab_last_extent(&self) -> Option<(u32, u32)> {
        self.host.gpu_ext().card_grab_last_extent()
    }
    fn card_grab_has_ready(&self) -> bool {
        self.host.gpu_ext().card_grab_has_ready()
    }
    fn card_grab_take_cropped(&self) -> Option<CardGrabFrame> {
        self.host.gpu_ext().card_grab_take_cropped()
    }
}

use super::backend::Backend;
use pengvin_mod::{
    LogLevel,
    detours::{DetourDesc, HOOK_BYTES_DIFFER},
    hooks,
};
use std::sync::atomic::AtomicUsize;
use viui_core::host::title::*;

impl MemoryBackend for Backend {
    fn read(&self, addr: usize, out: &mut [u8]) -> bool {
        self.host.memory().read(addr, out)
    }
    unsafe fn write(&self, addr: usize, data: &[u8]) -> bool {
        unsafe { self.host.memory().write(addr, data) }
    }
    unsafe fn call_win64(&self, func: usize, args: &[u64]) -> Result<u64, u32> {
        // The core owns each verified signature. Forward the original cells unchanged.
        unsafe { hooks::Memory::call_win64(&self.host.memory(), func, args) }
    }
    fn title_tls_block(&self) -> usize {
        self.host.memory().title_tls_block()
    }
    fn run_guarded(&self, callback: &mut dyn FnMut()) -> Result<(), (u32, usize)> {
        self.host.memory_ext().run_guarded(callback)
    }
}
impl NativeBackend for Backend {
    fn exists(&self, hash: u64) -> bool {
        self.host.natives().exists(hash)
    }
    fn on_script_thread(&self) -> bool {
        self.host.natives().on_script_thread()
    }
    unsafe fn invoke(&self, hash: u64, args: &[u64], results: &mut [u64]) -> bool {
        unsafe { self.host.natives().invoke(hash, args, results) }
    }
}

unsafe extern "C" fn before_entry(user: usize, regs: *mut hooks::Regs) {
    // The staged user value is a process-lifetime function, never an instance pointer.
    let callback: BeforeEntry = unsafe { std::mem::transmute(user) };
    let regs = unsafe { &mut *regs };
    let mut frame = Regs {
        ret: regs.ret,
        xmm: regs.xmm,
    };
    callback(&mut frame);
    regs.xmm = frame.xmm;
}

impl HookBackend for Backend {
    unsafe fn stage_entry(&self, target: usize, expected: &[u8], before: BeforeEntry) -> bool {
        unsafe {
            self.host.hooks().stage_entry(
                target,
                expected,
                Some(before_entry),
                None,
                before as usize,
                None,
            )
        }
    }
    fn original_bytes(&self, target: usize, out: &mut [u8]) -> bool {
        let dm = self.host.raw().detours_more;
        unsafe { (dm.original_bytes)(dm.ctx, target, out.as_mut_ptr(), out.len()) }
    }
    fn remove(&self, handle: u64) -> u32 {
        let api = self.host.raw().detours;
        unsafe { (api.remove)(api.ctx, handle) }
    }
    unsafe fn install_checked(
        &self,
        name: &str,
        target: usize,
        expected: &[u8],
        detour: usize,
        orig_slot: &AtomicUsize,
    ) -> Result<u64, u32> {
        let detours = self.host.raw().detours;
        let install = |bytes: &[u8]| {
            let mut handle = 0;
            let desc = DetourDesc {
                size: DetourDesc::SIZE_V1_6,
                flags: 0,
                target,
                expected: bytes.as_ptr(),
                expected_len: bytes.len(),
                detour,
                out_original: orig_slot.as_ptr(),
            };
            let rc = unsafe { (detours.install)(detours.ctx, &desc, &raw mut handle) };
            if rc == HOOK_OK { Ok(handle) } else { Err(rc) }
        };
        let first = install(expected);
        if first != Err(HOOK_BYTES_DIFFER) || !(5..=32).contains(&expected.len()) {
            return first;
        }
        // Host built-ins can patch an entry before registration. Verify both the
        // relocated original and the exact live jump before requesting a chain.
        let mut orig = [0; 32];
        let mut live = [0; 5];
        let original = &mut orig[..expected.len()];
        if self.original_bytes(target, original)
            && self.host.memory().read(target, &mut live)
            && let Some(jump) = inline_jump_overlay_expected(expected, original, &live)
        {
            let result = install(&jump);
            if result.is_ok() {
                self.host.log(
                    LogLevel::Info,
                    &format!("viui: chained {name} over host inline hook"),
                );
            }
            return result;
        }
        first
    }
}
fn inline_jump_overlay_expected(
    expected: &[u8],
    original: &[u8],
    live: &[u8; 5],
) -> Option<[u8; 5]> {
    if !expected.is_empty() && original == expected && live[0] == 0xE9 {
        Some(*live)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const UPDATE_COLOR_PROLOGUE: &[u8] = &[
        0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8d, 0x7c, 0x24, 0x24, 0x48, 0x89, 0xd6,
    ];
    const PAGE_ON_ATTACH_PROLOGUE: &[u8] = &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xce];
    #[test]
    fn inline_jump_overlay_requires_matching_original_and_e9_jump() {
        let expected = UPDATE_COLOR_PROLOGUE;
        let jump = [0xE9, 0x11, 0x22, 0x33, 0x44];
        assert_eq!(
            inline_jump_overlay_expected(expected, expected, &jump),
            Some(jump)
        );
        assert_eq!(
            inline_jump_overlay_expected(expected, PAGE_ON_ATTACH_PROLOGUE, &jump),
            None
        );
        assert_eq!(
            inline_jump_overlay_expected(expected, expected, &[0x90; 5]),
            None
        );
        assert_eq!(inline_jump_overlay_expected(&[], &[], &jump), None);
    }
}

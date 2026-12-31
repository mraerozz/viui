use crate::{abi::*, backend::ViseBackend, lock};
use std::{
    cell::Cell,
    collections::HashMap,
    sync::atomic::{AtomicUsize, Ordering},
};
use viui_core::host::title::*;

pub(crate) unsafe fn validate(image: *const TargetImage) -> Option<TitleImage> {
    if image.is_null() || unsafe { image.cast::<u32>().read() } < size_of::<TargetImage>() as u32 {
        return None;
    }
    let t = unsafe { &*image };
    if t.coff_timestamp != 1_794_606_036 || unsafe { t.build.text(64) }? != "1.0.2.1" {
        return None;
    }
    let base = usize::try_from(t.base_address).ok()?;
    let size = u32::try_from(t.image_size).ok()?;
    // The core also forms base + RVA before calling install_checked.
    base.checked_add(u32::MAX as usize)?;
    let image = TitleImage {
        base,
        size,
        timestamp: t.coff_timestamp,
    };
    image.address(0, size as usize)?;
    Some(image)
}
pub(crate) fn target(api: &HostApi) -> Option<TitleImage> {
    let mut image = TargetImage {
        size: size_of::<TargetImage>() as u32,
        ..Default::default()
    };
    if unsafe { api.target_image?(api.ctx, &mut image) } != OK {
        return None;
    }
    unsafe { validate(&image) }
}

thread_local! {static SCRIPT:Cell<usize>=const{Cell::new(0)};}
pub(crate) fn scoped<T>(token: usize, f: impl FnOnce() -> T) -> T {
    struct Reset(usize);
    impl Drop for Reset {
        fn drop(&mut self) {
            SCRIPT.set(self.0)
        }
    }
    let _reset = Reset(SCRIPT.replace(token));
    f()
}
impl NativeBackend for ViseBackend {
    fn exists(&self, _: u64) -> bool {
        false
    } // name lookup cannot establish arbitrary hash availability
    fn on_script_thread(&self) -> bool {
        SCRIPT.get() == self.token
    }
    unsafe fn invoke(&self, hash: u64, args: &[u64], results: &mut [u64]) -> bool {
        let Some(f) = self.api.invoke_native else {
            return false;
        };
        if !self.on_script_thread() || args.len() > 32 || results.len() > 4 {
            return false;
        }
        let mut c = NativeCtx {
            size: size_of::<NativeCtx>() as u32,
            arg_count: args.len() as u32,
            ..Default::default()
        };
        c.args[..args.len()].copy_from_slice(args);
        if unsafe { f(self.api.ctx, hash, &mut c) } != OK
            || !(results.len()..=4).contains(&(c.return_count as usize))
        {
            return false;
        }
        results.copy_from_slice(&c.returns[..results.len()]);
        true
    }
}
impl MemoryBackend for ViseBackend {
    fn read(&self, addr: usize, out: &mut [u8]) -> bool {
        if addr == 0 || addr.checked_add(out.len()).is_none() {
            return false;
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            crate::win32::read(addr, out)
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            // Linux mock images only. Never dereference a caller-provided address.
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::fs::FileExt;
                self.image
                    .address(addr.wrapping_sub(self.image.base), out.len())
                    == Some(addr)
                    && std::fs::File::open("/proc/self/mem")
                        .and_then(|f| f.read_exact_at(out, addr as u64))
                        .is_ok()
            }
            #[cfg(not(target_os = "linux"))]
            {
                false
            }
        }
    }
    unsafe fn write(&self, addr: usize, data: &[u8]) -> bool {
        if addr == 0 || addr.checked_add(data.len()).is_none() {
            return false;
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            unsafe { crate::win32::write(addr, data) }
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            false
        }
    }
    unsafe fn call_win64(&self, _: usize, _: &[u64]) -> Result<u64, u32> {
        Err(UNSUPPORTED as u32)
    }
    fn title_tls_block(&self) -> usize {
        0
    }
    fn run_guarded(&self, _: &mut dyn FnMut()) -> Result<(), (u32, usize)> {
        Err((UNSUPPORTED as u32, 0))
    }
}

pub(crate) type Hooks = HashMap<u64, usize>;
impl HookBackend for ViseBackend {
    unsafe fn stage_entry(&self, _: usize, _: &[u8], _: BeforeEntry) -> bool {
        false
    }
    fn original_bytes(&self, _: usize, _: &mut [u8]) -> bool {
        false
    }
    unsafe fn install_checked(
        &self,
        name: &str,
        target: usize,
        expected: &[u8],
        detour: usize,
        original: &AtomicUsize,
    ) -> Result<u64, u32> {
        let api = &self.api;
        let f = api.register_hook.ok_or(UNSUPPORTED as u32)?;
        let rva = target.checked_sub(self.image.base).ok_or(INVALID as u32)?;
        if detour == 0
            || expected.is_empty()
            || expected.len() > 32
            || self.image.address(rva, expected.len()) != Some(target)
        {
            return Err(INVALID as u32);
        }
        // Suppression requires verified guarded calls, input and rendering. Leave
        // the stock color path untouched on the 1.11 contract.
        if name == "UpdateColor" {
            return Err(UNSUPPORTED as u32);
        }
        let mut hooks = lock(&self.hooks);
        if hooks.values().any(|&a| a == target) {
            return Err(DUPLICATE as u32);
        }
        let mut actual = [0; 32];
        if !self.read(target, &mut actual[..expected.len()])
            || expected != &actual[..expected.len()]
        {
            return Err(NOT_FOUND as u32);
        }
        // VISE writes the caller's static slot before enabling the detour and
        // keeps the trampoline callable even after removal. Never clear it here.
        let desc = HookDesc {
            size: size_of::<HookDesc>() as u32,
            target_rva: rva as u64,
            detour: detour as Ctx,
            original: original.as_ptr().cast(),
            expected: expected.as_ptr(),
            expected_len: expected.len() as u32,
            ..Default::default()
        };
        let mut h = Handle::default();
        let rc = unsafe { f(api.ctx, &desc, &mut h) };
        if rc != OK {
            return Err(rc as u32);
        }
        hooks.insert(h.packed(), target);
        drop(hooks);
        if original.load(Ordering::Acquire) == 0 || h.packed() == 0 {
            self.remove(h.packed());
            return Err(INTERNAL as u32);
        }
        Ok(h.packed())
    }
    fn remove(&self, id: u64) -> u32 {
        let mut hooks = lock(&self.hooks);
        if !hooks.contains_key(&id) {
            return NOT_FOUND as u32;
        }
        let Some(f) = self.api.unregister_hook else {
            return UNSUPPORTED as u32;
        };
        let rc = unsafe { f(self.api.ctx, Handle::unpack(id)) };
        if matches!(rc, OK | NOT_FOUND) {
            hooks.remove(&id);
        }
        rc as u32
    }
}

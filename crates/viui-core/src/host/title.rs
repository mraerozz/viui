//! Title services. Typed reads and guarded results stay outside the object-safe tables.
use std::sync::atomic::AtomicUsize;

#[derive(Clone, Copy, Debug)]
pub struct TitleImage {
    pub base: usize,
    pub size: u32,
    pub timestamp: u32,
}
impl TitleImage {
    pub fn address(self, rva: usize, len: usize) -> Option<usize> {
        if self.base == 0 || rva >= self.size as usize || rva.checked_add(len)? > self.size as usize
        {
            return None;
        }
        let start = self.base.checked_add(rva)?;
        start.checked_add(len)?;
        Some(start)
    }
}

pub trait MemoryBackend {
    fn read(&self, addr: usize, out: &mut [u8]) -> bool;
    /// # Safety
    /// The write must preserve the title's invariants.
    unsafe fn write(&self, addr: usize, data: &[u8]) -> bool;
    /// # Safety
    /// The caller must verify the function, signature and thread context.
    unsafe fn call_win64(&self, func: usize, args: &[u64]) -> Result<u64, u32>;
    fn title_tls_block(&self) -> usize;
    /// Invoke exactly once synchronously on success.
    fn run_guarded(&self, callback: &mut dyn FnMut()) -> Result<(), (u32, usize)>;
}
#[derive(Clone, Copy)]
pub struct Memory<'a>(pub &'a dyn MemoryBackend);
impl<'a> std::ops::Deref for Memory<'a> {
    type Target = dyn MemoryBackend + 'a;
    fn deref(&self) -> &Self::Target {
        self.0
    }
}
impl Memory<'_> {
    /// # Safety
    /// Every bit pattern supplied by the title must be a valid T.
    pub unsafe fn read_val<T: Copy>(&self, addr: usize) -> Option<T> {
        let mut slot = std::mem::MaybeUninit::<T>::uninit();
        // Initialize every byte, including padding, before lending a safe byte slice.
        let bytes = unsafe {
            let ptr = slot.as_mut_ptr().cast::<u8>();
            ptr.write_bytes(0, size_of::<T>());
            std::slice::from_raw_parts_mut(ptr, size_of::<T>())
        };
        self.read(addr, bytes)
            .then(|| unsafe { slot.assume_init() })
    }
    pub fn run_guarded<R>(&self, f: impl FnOnce() -> R) -> Result<R, (u32, usize)> {
        let mut f = Some(f);
        let mut result = None;
        self.0.run_guarded(&mut || {
            result = Some(f.take().expect("duplicate guarded invocation")())
        })?;
        Ok(result.expect("missing guarded invocation"))
    }
}
pub type Natives<'a> = &'a dyn NativeBackend;
pub trait NativeBackend {
    fn exists(&self, hash: u64) -> bool;
    fn on_script_thread(&self) -> bool;
    /// # Safety
    /// The caller must verify the native cells, pointers and script thread.
    unsafe fn invoke(&self, hash: u64, args: &[u64], results: &mut [u64]) -> bool;
}

pub const HOOK_OK: u32 = 0;
#[derive(Clone, Copy)]
pub struct Regs {
    pub ret: u64,
    pub xmm: [[u64; 2]; 16],
}
impl Regs {
    pub fn xmm_f32(&self, i: usize) -> f32 {
        f32::from_bits(self.xmm[i][0] as u32)
    }
    pub fn set_xmm_f32(&mut self, i: usize, value: f32) {
        self.xmm[i][0] = (self.xmm[i][0] & !0xffff_ffff) | u64::from(value.to_bits());
    }
}
pub type BeforeEntry = fn(&mut Regs);
pub trait HookBackend {
    /// # Safety
    /// Stage only a verified function entry before boot.
    unsafe fn stage_entry(&self, target: usize, expected: &[u8], before: BeforeEntry) -> bool;
    /// # Safety
    /// The detour must match the verified target ABI and outlive the installed link.
    unsafe fn install_checked(
        &self,
        name: &str,
        target: usize,
        expected: &[u8],
        detour: usize,
        original: &AtomicUsize,
    ) -> Result<u64, u32>;
    fn original_bytes(&self, target: usize, out: &mut [u8]) -> bool;
    fn remove(&self, handle: u64) -> u32;
}

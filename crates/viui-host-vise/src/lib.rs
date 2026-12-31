//! VISE ABI 1.11 adapter.
pub mod abi;
mod backend;
pub mod draw;
mod events;
mod input;
mod lifecycle;
#[cfg(test)]
mod mock;
mod raster;
mod title;
mod win32;
pub use lifecycle::{vise_plugin_init, vise_plugin_shutdown, vise_plugin_start_early};
use std::sync::{Mutex, MutexGuard};
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

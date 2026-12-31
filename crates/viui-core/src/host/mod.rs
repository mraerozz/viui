//! Runtime services supplied by a port. Drawing is borrowed separately per frame.
pub mod config;
pub mod draw;
pub mod events;
pub mod input;
pub mod media;
pub mod title;

use config::*;
use events::EventBackend;
use input::InputBackend;
use media::*;
use std::{path::PathBuf, sync::Arc};
use title::*;

#[derive(Clone, Copy, Debug, Default)]
pub struct Capabilities {
    pub pengvin_settings: bool,
}
#[derive(Clone, Debug)]
pub struct HostPaths {
    pub mod_dir: PathBuf,
    pub data_dir: PathBuf,
    pub packs_dir: PathBuf,
}
#[derive(Clone, Copy, Debug)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
}

pub trait HostBackend: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    fn paths(&self) -> &HostPaths;
    fn title(&self) -> Option<TitleImage>;
    fn log(&self, level: LogLevel, message: &str);
    fn toast(&self, message: &str, duration_ms: u32);
    fn config(&self) -> &dyn ConfigBackend;
    fn commands(&self) -> &dyn CommandBackend;
    fn actions(&self) -> &dyn ActionBackend;
    fn input(&self) -> &dyn InputBackend;
    fn memory(&self) -> &dyn MemoryBackend;
    fn hooks(&self) -> &dyn HookBackend;
    fn natives(&self) -> &dyn NativeBackend;
    fn events(&self) -> &dyn EventBackend;
    fn audio(&self) -> Option<&dyn AudioBackend> {
        None
    }
    fn capture(&self) -> Option<&dyn CaptureBackend> {
        None
    }
}

#[derive(Clone)]
pub(crate) struct Host(pub Arc<dyn HostBackend>);
impl std::ops::Deref for Host {
    type Target = dyn HostBackend;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}
impl Host {
    pub fn memory(&self) -> Memory<'_> {
        Memory(self.0.memory())
    }
    pub fn title_base(&self) -> usize {
        self.title().map_or(0, |t| t.base)
    }
    pub fn title_image_size(&self) -> u32 {
        self.title().map_or(0, |t| t.size)
    }
    pub fn title_timestamp(&self) -> u32 {
        self.title().map_or(0, |t| t.timestamp)
    }
    pub fn register_command(
        &self,
        name: &str,
        help: &str,
        arguments: &str,
        handler: impl Fn(&[&str]) -> Result<String, String> + Send + Sync + 'static,
    ) -> bool {
        self.commands()
            .register_command(name, help, arguments, Box::new(handler))
    }
}

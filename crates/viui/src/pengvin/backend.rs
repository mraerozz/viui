use pengvin_mod::{Host, LogLevel as Level};
use std::path::PathBuf;
use viui_core::host::{
    config::*, events::EventBackend, input::InputBackend, media::*, title::*, *,
};

pub struct Backend {
    pub host: Host,
    paths: HostPaths,
}
impl Backend {
    pub fn new(host: Host) -> Self {
        let mod_dir = PathBuf::from(host.mod_dir());
        let data_dir = if host.data_dir().is_empty() {
            mod_dir.join("data")
        } else {
            host.data_dir().into()
        };
        let packs_dir = mod_dir.join("packs");
        Self {
            host,
            paths: HostPaths {
                mod_dir,
                data_dir,
                packs_dir,
            },
        }
    }
}
impl HostBackend for Backend {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            pengvin_settings: true,
        }
    }
    fn paths(&self) -> &HostPaths {
        &self.paths
    }
    fn title(&self) -> Option<TitleImage> {
        let image = TitleImage {
            base: self.host.title_base(),
            size: self.host.title_image_size(),
            timestamp: self.host.title_timestamp(),
        };
        (image.base != 0).then_some(image)
    }
    fn log(&self, level: LogLevel, message: &str) {
        self.host.log(
            match level {
                LogLevel::Error => Level::Error,
                LogLevel::Warn => Level::Warn,
                LogLevel::Info => Level::Info,
                LogLevel::Debug => Level::Debug,
            },
            message,
        )
    }
    fn toast(&self, message: &str, duration_ms: u32) {
        self.host.toast(message, duration_ms)
    }
    fn config(&self) -> &dyn ConfigBackend {
        self
    }
    fn commands(&self) -> &dyn CommandBackend {
        self
    }
    fn actions(&self) -> &dyn ActionBackend {
        self
    }
    fn input(&self) -> &dyn InputBackend {
        self
    }
    fn memory(&self) -> &dyn MemoryBackend {
        self
    }
    fn hooks(&self) -> &dyn HookBackend {
        self
    }
    fn natives(&self) -> &dyn NativeBackend {
        self
    }
    fn events(&self) -> &dyn EventBackend {
        self
    }
    fn audio(&self) -> Option<&dyn AudioBackend> {
        Some(self)
    }
    fn capture(&self) -> Option<&dyn CaptureBackend> {
        Some(self)
    }
}
impl ConfigBackend for Backend {
    fn register_bool(
        &self,
        key: &str,
        label: &str,
        description: &str,
        default: bool,
        callback: Option<BoolFn>,
        user: usize,
    ) -> Option<ConfigId> {
        self.host
            .config()
            .register_bool(key, label, description, default, callback, user)
    }
    fn register_button(
        &self,
        key: &str,
        label: &str,
        description: &str,
        callback: ButtonFn,
        user: usize,
    ) -> Option<ConfigId> {
        self.host
            .config()
            .register_button(key, label, description, callback, user)
    }
    fn get_bool(&self, id: ConfigId) -> bool {
        self.host.config().get_bool(id)
    }
    fn set_bool(&self, id: ConfigId, value: bool) -> bool {
        self.host.config().set_bool(id, value)
    }
}
impl CommandBackend for Backend {
    fn register_command(&self, name: &str, help: &str, arguments: &str, handler: Command) -> bool {
        self.host.register_command(name, help, arguments, handler)
    }
}
impl ActionBackend for Backend {
    fn register_action(
        &self,
        key: &str,
        label: &str,
        description: &str,
        chord: Option<KeyChord>,
        consume: bool,
        callback: ActionFn,
        user: usize,
    ) -> Option<ActionId> {
        let mut action = self
            .host
            .actions()
            .action(key, label)
            .description(description)
            .consume(consume);
        if let Some(c) = chord {
            action = action.default_key(pengvin_mod::actions::KeyChord::new(c.vk, c.modifiers));
        }
        action.on_trigger(callback, user)
    }
}

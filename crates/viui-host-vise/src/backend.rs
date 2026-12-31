use crate::{abi::*, events::Bus, input::InputState, lock, title::Hooks};
use std::{collections::HashMap, sync::Mutex};
use viui_core::host::{config::*, events::EventBackend, input::InputBackend, title::*, *};

pub(crate) struct ViseBackend {
    pub api: HostApi,
    pub token: usize,
    pub image: TitleImage,
    pub paths: HostPaths,
    pub hooks: Mutex<Hooks>,
    pub bus: Bus,
    pub input: InputState,
    pub services: Mutex<Services>,
}
// The copied table is immutable. ctx is an opaque host cookie. The lifecycle
// gate drains users before shutdown, and script-only calls check their scope.
unsafe impl Send for ViseBackend {}
unsafe impl Sync for ViseBackend {}

#[derive(Default)]
pub(crate) struct Services {
    bools: Vec<(bool, Option<BoolFn>, usize)>,
    buttons: Vec<(ButtonFn, usize)>,
    actions: Vec<(Option<KeyChord>, ActionFn, usize)>,
    pub commands: HashMap<String, Command>,
}
impl ViseBackend {
    pub fn action(&self, vk: u8, mods: u8) -> bool {
        let action = lock(&self.services)
            .actions
            .iter()
            .copied()
            .enumerate()
            .find(|(_, (c, _, _))| c.is_some_and(|c| c.vk == vk && c.modifiers == mods));
        if let Some((id, (_, callback, user))) = action {
            unsafe { callback(user, id as u32) }
            return true;
        }
        false
    }
    pub fn menu_open(&self) -> bool {
        let mut open = 0;
        self.api
            .is_menu_open
            .is_none_or(|f| unsafe { f(self.api.ctx, &mut open) } != OK || open != 0)
    }
}
impl HostBackend for ViseBackend {
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn paths(&self) -> &HostPaths {
        &self.paths
    }
    fn title(&self) -> Option<TitleImage> {
        Some(self.image)
    }
    fn log(&self, level: LogLevel, msg: &str) {
        let n = match level {
            LogLevel::Debug => 1,
            LogLevel::Info => 2,
            LogLevel::Warn => 3,
            LogLevel::Error => 4,
        };
        if let Some(f) = self.api.log {
            unsafe { f(self.api.ctx, n, View::from_str_ref(msg)) }
        }
    }
    fn toast(&self, msg: &str, _: u32) {
        self.log(LogLevel::Info, msg)
    }
    fn config(&self) -> &dyn ConfigBackend {
        self
    }
    fn actions(&self) -> &dyn ActionBackend {
        self
    }
    fn commands(&self) -> &dyn CommandBackend {
        self
    }
    fn events(&self) -> &dyn EventBackend {
        self
    }
    fn input(&self) -> &dyn InputBackend {
        &self.input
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
}
impl ConfigBackend for ViseBackend {
    fn register_bool(
        &self,
        key: &str,
        _: &str,
        _: &str,
        default: bool,
        cb: Option<BoolFn>,
        user: usize,
    ) -> Option<ConfigId> {
        // Keep stock pages until guarded execution and input suppression are available.
        let enabled = default
            && !matches!(
                key,
                "pause_dashboard"
                    | "replace_esc_menu"
                    | "replace_weapon_wheel"
                    | "left_settings_sidebar"
                    | "custom_settings"
                    | "custom_saveload"
                    | "custom_photo"
                    | "modular_hud"
                    | "custom_prompts_bar"
            );
        let mut s = lock(&self.services);
        let id = s.bools.len() as u32;
        s.bools.push((enabled, cb, user));
        Some(id)
    }
    fn get_bool(&self, id: u32) -> bool {
        lock(&self.services)
            .bools
            .get(id as usize)
            .is_some_and(|b| b.0)
    }
    fn set_bool(&self, id: u32, value: bool) -> bool {
        let (callback, user) = {
            let mut s = lock(&self.services);
            let Some(b) = s.bools.get_mut(id as usize) else {
                return false;
            };
            if b.0 == value {
                return true;
            }
            b.0 = value;
            (b.1, b.2)
        };
        if let Some(f) = callback {
            unsafe { f(user, id, value) }
        }
        true
    }
    fn register_button(&self, _: &str, _: &str, _: &str, f: ButtonFn, user: usize) -> Option<u32> {
        let mut s = lock(&self.services);
        s.buttons.push((f, user));
        Some((s.buttons.len() - 1) as u32)
    }
}
impl ActionBackend for ViseBackend {
    fn register_action(
        &self,
        _: &str,
        _: &str,
        _: &str,
        c: Option<KeyChord>,
        _: bool,
        f: ActionFn,
        user: usize,
    ) -> Option<u32> {
        let mut s = lock(&self.services);
        s.actions.push((c, f, user));
        Some((s.actions.len() - 1) as u32)
    }
}
impl CommandBackend for ViseBackend {
    fn register_command(&self, name: &str, _: &str, _: &str, f: Command) -> bool {
        lock(&self.services)
            .commands
            .insert(name.into(), f)
            .is_none()
    }
}

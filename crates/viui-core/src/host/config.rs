pub type ConfigId = u32;
pub type ActionId = u32;
pub type BoolFn = unsafe extern "C" fn(usize, ConfigId, bool);
pub type ButtonFn = unsafe extern "C" fn(usize, ConfigId);
pub type ActionFn = unsafe extern "C" fn(usize, ActionId);
pub type Command = Box<dyn Fn(&[&str]) -> Result<String, String> + Send + Sync>;

#[derive(Clone, Copy, Debug)]
pub struct KeyChord {
    pub vk: u8,
    pub modifiers: u8,
}

pub trait ConfigBackend {
    fn register_bool(
        &self,
        key: &str,
        label: &str,
        description: &str,
        default: bool,
        callback: Option<BoolFn>,
        user: usize,
    ) -> Option<ConfigId>;
    fn register_button(
        &self,
        key: &str,
        label: &str,
        description: &str,
        callback: ButtonFn,
        user: usize,
    ) -> Option<ConfigId>;
    fn get_bool(&self, id: ConfigId) -> bool;
    fn set_bool(&self, id: ConfigId, value: bool) -> bool;
}
pub trait ActionBackend {
    fn register_action(
        &self,
        key: &str,
        label: &str,
        description: &str,
        chord: Option<KeyChord>,
        consume: bool,
        callback: ActionFn,
        user: usize,
    ) -> Option<ActionId>;
}
pub trait CommandBackend {
    fn register_command(&self, name: &str, help: &str, arguments: &str, handler: Command) -> bool;
}

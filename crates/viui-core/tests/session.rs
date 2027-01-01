//! Exercise the public lifecycle in its own process without a title image.
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};
use viui_core::{
    ViuiMod,
    host::{config::*, events::*, input::*, title::*, *},
};
use viui_sdk::TOPIC_REGISTER_PACK_DIR;

#[derive(Default)]
struct Registrations {
    config: Vec<(String, bool)>,
    buttons: Vec<String>,
    actions: Vec<(String, Option<KeyChord>)>,
    commands: HashMap<String, Command>,
    subscriptions: Vec<(String, EventFn, usize)>,
    removed: Vec<Subscription>,
    emitted: Vec<String>,
}
struct Port {
    paths: HostPaths,
    record: Mutex<Registrations>,
}
impl HostBackend for Port {
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn paths(&self) -> &HostPaths {
        &self.paths
    }
    fn title(&self) -> Option<TitleImage> {
        None
    }
    fn log(&self, _: LogLevel, _: &str) {}
    fn toast(&self, _: &str, _: u32) {}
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
    fn memory(&self) -> &dyn MemoryBackend {
        self
    }
    fn hooks(&self) -> &dyn HookBackend {
        self
    }
    fn natives(&self) -> &dyn NativeBackend {
        self
    }
    fn input(&self) -> &dyn InputBackend {
        self
    }
}
impl ConfigBackend for Port {
    fn register_bool(
        &self,
        key: &str,
        _: &str,
        _: &str,
        value: bool,
        _: Option<BoolFn>,
        _: usize,
    ) -> Option<ConfigId> {
        let mut r = self.record.lock().unwrap();
        r.config.push((key.into(), value));
        Some(r.config.len() as u32)
    }
    fn get_bool(&self, id: ConfigId) -> bool {
        self.record.lock().unwrap().config[id as usize - 1].1
    }
    fn set_bool(&self, id: ConfigId, value: bool) -> bool {
        self.record.lock().unwrap().config[id as usize - 1].1 = value;
        true
    }
    fn register_button(
        &self,
        key: &str,
        _: &str,
        _: &str,
        _: ButtonFn,
        _: usize,
    ) -> Option<ConfigId> {
        let mut r = self.record.lock().unwrap();
        r.buttons.push(key.into());
        Some((r.config.len() + r.buttons.len()) as u32)
    }
}
impl CommandBackend for Port {
    fn register_command(&self, name: &str, _: &str, _: &str, handler: Command) -> bool {
        self.record
            .lock()
            .unwrap()
            .commands
            .insert(name.into(), handler)
            .is_none()
    }
}
impl ActionBackend for Port {
    fn register_action(
        &self,
        key: &str,
        _: &str,
        description: &str,
        chord: Option<KeyChord>,
        consume: bool,
        _: ActionFn,
        _: usize,
    ) -> Option<ActionId> {
        assert!(consume && !description.is_empty());
        let mut r = self.record.lock().unwrap();
        r.actions.push((key.into(), chord));
        Some(r.actions.len() as u32)
    }
}
impl EventBackend for Port {
    fn subscribe(&self, topic: &str, callback: EventFn, user: usize) -> Option<Subscription> {
        let mut r = self.record.lock().unwrap();
        r.subscriptions.push((topic.into(), callback, user));
        Some(Subscription(r.subscriptions.len() as u64))
    }
    fn unsubscribe(&self, id: Subscription) -> bool {
        self.record.lock().unwrap().removed.push(id);
        true
    }
    fn emit(&self, topic: &str, _: &str, flags: u32) -> bool {
        let mut r = self.record.lock().unwrap();
        assert_eq!(r.subscriptions.len(), 5);
        assert_eq!(flags, EVENT_EXCLUDE_SELF);
        r.emitted.push(topic.into());
        true
    }
}

impl InputBackend for Port {
    fn window_focused(&self) -> bool {
        true
    }
    fn mouse_buttons(&self) -> u32 {
        0
    }
    fn pointer_pos(&self) -> Option<(f32, f32)> {
        None
    }
    fn is_key_down(&self, _: u8) -> bool {
        false
    }
    fn pad_state(&self, _: u32) -> Option<Pad> {
        None
    }
    fn focus(&self, active: bool) -> bool {
        active
    }
    fn focus_held(&self) -> bool {
        false
    }
    fn block_title(&self, _: u32) {}
    fn block_key(&self, _: u8) {}
    fn set_cursor_visible(&self, _: bool) {}
    fn set_want_text(&self, _: bool) {}
    fn drain_typed(&self, _: &mut String) {}
}
impl MemoryBackend for Port {
    fn read(&self, _: usize, _: &mut [u8]) -> bool {
        false
    }
    unsafe fn write(&self, _: usize, _: &[u8]) -> bool {
        panic!("write without a title")
    }
    unsafe fn call_win64(&self, _: usize, _: &[u64]) -> Result<u64, u32> {
        panic!("call without a title")
    }
    fn title_tls_block(&self) -> usize {
        0
    }
    fn run_guarded(&self, _: &mut dyn FnMut()) -> Result<(), (u32, usize)> {
        panic!("guard without a title")
    }
}
impl HookBackend for Port {
    unsafe fn stage_entry(&self, _: usize, _: &[u8], _: BeforeEntry) -> bool {
        panic!("stage without a title")
    }
    unsafe fn install_checked(
        &self,
        _: &str,
        _: usize,
        _: &[u8],
        _: usize,
        _: &AtomicUsize,
    ) -> Result<u64, u32> {
        panic!("install without a title")
    }
    fn original_bytes(&self, _: usize, _: &mut [u8]) -> bool {
        false
    }
    fn remove(&self, _: u64) -> u32 {
        panic!("remove without a title")
    }
}
impl NativeBackend for Port {
    fn exists(&self, _: u64) -> bool {
        false
    }
    fn on_script_thread(&self) -> bool {
        false
    }
    unsafe fn invoke(&self, _: u64, _: &[u64], _: &mut [u64]) -> bool {
        panic!("invoke without a title")
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("viui_session_{}_{seq}", std::process::id()));
        if let Err(err) = fs::remove_dir_all(&path) {
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "cleaning {path:?}: {err}");
        }
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn registrations_and_callbacks_are_session_bound() {
    let temp = TempDirGuard::new();
    let root = &temp.path;
    let start = |dir: &str| {
        let port = Arc::new(Port {
            paths: HostPaths {
                mod_dir: root.clone(),
                data_dir: root.join(dir),
                packs_dir: root.join("packs"),
            },
            record: Mutex::default(),
        });
        let runtime = ViuiMod::init(port.clone()).unwrap();
        runtime.register().unwrap();
        let mut r = port.record.lock().unwrap();
        assert_eq!(r.config.len(), 14);
        assert_eq!(r.config.iter().filter(|(_, value)| *value).count(), 9);
        assert_eq!(r.buttons.len(), 5);
        assert_eq!(
            r.actions
                .iter()
                .map(|(_, chord)| chord.map(|c| (c.vk, c.modifiers)))
                .collect::<Vec<_>>(),
            [
                Some((VK_F8, MOD_SHIFT)),
                Some((VK_F9, MOD_SHIFT)),
                Some((VK_F10, 0)),
                None,
                Some((VK_F10, MOD_SHIFT))
            ]
        );
        assert_eq!(r.commands.len(), 33);
        assert_eq!(
            r.emitted,
            [viui_sdk::TOPIC_READY, viui_sdk::TOPIC_FOCUS_CHANGED]
        );
        let (_, callback, user) = r
            .subscriptions
            .iter()
            .find(|(t, _, _)| t == TOPIC_REGISTER_PACK_DIR)
            .unwrap()
            .clone();
        let pack = r.commands.remove("pack").unwrap();
        drop(r);
        (runtime, port, pack, move |payload: &str| {
            callback(user, TOPIC_REGISTER_PACK_DIR, payload)
        })
    };
    let (first, old, old_pack, old_event) = start("first");
    assert_eq!(old_pack(&["stock"]).unwrap(), "active_pack=stock");
    first.shutdown();
    assert!(old_pack(&["editorial"]).is_err());
    assert_eq!(old.record.lock().unwrap().removed.len(), 5);
    drop(first);
    assert_eq!(Arc::strong_count(&old), 1);

    let (second, current, pack, event) = start("second");
    let payload=serde_json::json!({"plugin_id":"template","dir":std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons/viui-pack-template/packs")}).to_string();
    old_event(&payload);
    assert!(old_pack(&["stock"]).is_err());
    assert!(pack(&["my-pack"]).is_err());
    event(&payload);
    assert_eq!(pack(&["my-pack"]).unwrap(), "active_pack=my-pack");
    let mut pad = Pad { buttons: PAD_B };
    assert_eq!(second.on_gamepad(0, true, &mut pad), 0);
    assert_eq!(pad.buttons, PAD_B);
    second.shutdown();
    assert_eq!(current.record.lock().unwrap().removed.len(), 5);
}

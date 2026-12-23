//! One key that works while another program is in front. During a call that is the browser, not Echo.

/// What to press, in the words of this system.
pub const NAME: &str = if cfg!(target_os = "macos") { "Ctrl+Option+H" } else { "Ctrl+Alt+H" };

#[cfg(any(windows, target_os = "macos"))]
mod system {
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

    pub struct Hotkey {
        manager: GlobalHotKeyManager,
        key: HotKey,
    }

    impl Hotkey {
        /// Has to be called on the interface thread. `None` if another program has taken the key.
        pub fn register() -> Option<Self> {
            let key = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyH);
            let manager = GlobalHotKeyManager::new().ok()?;
            match manager.register(key) {
                Ok(()) => Some(Self { manager, key }),
                Err(error) => {
                    log::warn!("no key for hints: {error}");
                    None
                }
            }
        }

        pub fn was_pressed(&self) -> bool {
            let events = GlobalHotKeyEvent::receiver().try_iter();
            events.filter(|event| event.id() == self.key.id() && event.state() == HotKeyState::Pressed).count() > 0
        }
    }

    impl Drop for Hotkey {
        fn drop(&mut self) {
            let _ = self.manager.unregister(self.key);
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    /// There is no common way to do this on Linux.
    pub struct Hotkey;

    impl Hotkey {
        pub fn register() -> Option<Self> {
            None
        }

        pub fn was_pressed(&self) -> bool {
            false
        }
    }
}

pub use system::Hotkey;

//! Keys that work while another program is in front. During a call that is the browser, not Echo.
//!
//! All of them are taken in one place, [`Keys`]. The library that listens to the system hands every press to one
//! listener, and whoever empties its queue takes the presses of everybody else with it. So a part of Echo that
//! needs another combination adds a [`Key`] here, and is handed its presses by [`Keys::take_pressed`].

/// What a key of the whole computer does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A hint, during a call that somebody helps with.
    Hint,
    /// Begins a recording with the form as it stands, or stops the one that runs.
    Record,
    /// The microphone for all programs, off and on, during a call.
    Microphone,
    /// Takes the control bar off the screen and puts it back, during a call.
    Bar,
    /// Begins a dictation, or ends the one that listens. The gesture on a modifier key needs a permission of the
    /// system, and this needs none.
    Dictation,
}

/// Held together with the letter of a key, in the words of this system.
const HELD: &str = if cfg!(target_os = "macos") { "Ctrl+Option" } else { "Ctrl+Alt" };

impl Key {
    pub const ALL: [Self; 5] = [Self::Hint, Self::Record, Self::Microphone, Self::Bar, Self::Dictation];

    /// Not E and not M: on Windows Ctrl+Alt is AltGr, which makes the euro sign and the mu of those two. And not S,
    /// which it turns into a letter of its own on a Polish keyboard.
    pub fn letter(self) -> char {
        match self {
            Self::Hint => 'H',
            Self::Record => 'R',
            Self::Microphone => 'D',
            Self::Bar => 'B',
            Self::Dictation => 'T',
        }
    }

    /// What to press, in the words of this system.
    pub fn name(self) -> String {
        format!("{HELD}+{}", self.letter())
    }
}

/// The keys as the window sees them: whether they work, which of them another program holds, and which were pressed.
#[derive(Default)]
pub struct Keys {
    /// The keys of the system, once they have been asked for. Never in tests: a key belongs to the whole computer,
    /// and another program may be using it.
    system: Option<system::Taken>,
    is_on: bool,
    /// Another program holds these, so pressing them does nothing in Echo.
    pub taken: Vec<Key>,
    /// Pressed, and not acted on yet.
    pressed: Vec<Key>,
}

impl Keys {
    /// Takes the keys from the system, or gives them back. Has to be called on the interface thread. `wake` draws
    /// the window again when a key is pressed: with another program in front, nothing else would.
    pub fn set(&mut self, on: bool, wake: impl Fn() + Send + Sync + 'static) {
        if on == self.is_on {
            return;
        }
        self.is_on = on;
        self.taken.clear();
        match (&mut self.system, on) {
            (Some(system), true) => self.taken = system.take(),
            (Some(system), false) => system.give_back(),
            (None, true) => match system::Taken::new(wake) {
                Some(mut system) => {
                    self.taken = system.take();
                    self.system = Some(system);
                }
                // The system has no keys to give: none of them works.
                None => self.taken = Key::ALL.to_vec(),
            },
            (None, false) => {}
        }
    }

    /// The same without the system: the keys count as working, and only [`Keys::press`] presses them. For tests.
    pub fn pretend(&mut self, on: bool) {
        if on != self.is_on {
            self.is_on = on;
            self.taken.clear();
        }
    }

    /// The user wants the keys.
    pub fn is_on(&self) -> bool {
        self.is_on
    }

    /// Whether pressing this key reaches Echo: the user wants the keys, and no other program holds this one.
    pub fn works(&self, key: Key) -> bool {
        self.is_on && !self.taken.contains(&key)
    }

    /// As if the key were pressed while another program is in front.
    #[doc(hidden)]
    pub fn press(&mut self, key: Key) {
        self.pressed.push(key);
    }

    /// What was pressed since the last look, in the order of the presses.
    pub fn take_pressed(&mut self) -> Vec<Key> {
        let mut pressed = std::mem::take(&mut self.pressed);
        if let Some(system) = &self.system {
            pressed.extend(system.pressed());
        }
        pressed.retain(|key| self.works(*key));
        pressed
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod system {
    use std::sync::mpsc::{self, Receiver};

    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

    use super::Key;

    /// The keys of the system. Made once and kept: the library hands its presses to one listener for the life of
    /// the program.
    pub struct Taken {
        manager: GlobalHotKeyManager,
        /// The keys that Echo holds right now.
        held: Vec<HotKey>,
        pressed: Receiver<u32>,
    }

    fn combination(key: Key) -> HotKey {
        let code = match key {
            Key::Hint => Code::KeyH,
            Key::Record => Code::KeyR,
            Key::Microphone => Code::KeyD,
            Key::Bar => Code::KeyB,
            Key::Dictation => Code::KeyT,
        };
        HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), code)
    }

    impl Taken {
        /// Has to be called on the interface thread. `None` if the system has no keys to give.
        pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
            let manager = GlobalHotKeyManager::new().inspect_err(|error| log::warn!("no keys: {error}")).ok()?;
            let (press, pressed) = mpsc::channel();
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                if event.state() == HotKeyState::Pressed {
                    let _ = press.send(event.id());
                    wake();
                }
            }));
            Some(Self { manager, held: Vec::new(), pressed })
        }

        /// Asks for every key. Returns the ones that another program holds.
        pub fn take(&mut self) -> Vec<Key> {
            let mut refused = Vec::new();
            for key in Key::ALL {
                let combination = combination(key);
                match self.manager.register(combination) {
                    Ok(()) => self.held.push(combination),
                    Err(error) => {
                        log::warn!("no {}: {error}", key.name());
                        refused.push(key);
                    }
                }
            }
            refused
        }

        pub fn give_back(&mut self) {
            for combination in self.held.drain(..) {
                let _ = self.manager.unregister(combination);
            }
        }

        pub fn pressed(&self) -> Vec<Key> {
            let key = |id: u32| Key::ALL.into_iter().find(|key| combination(*key).id() == id);
            self.pressed.try_iter().filter_map(key).collect()
        }
    }

    impl Drop for Taken {
        fn drop(&mut self) {
            self.give_back();
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use super::Key;

    /// There is no common way to do this on Linux.
    pub struct Taken;

    impl Taken {
        pub fn new(_: impl Fn() + Send + Sync + 'static) -> Option<Self> {
            None
        }

        pub fn take(&mut self) -> Vec<Key> {
            Key::ALL.to_vec()
        }

        pub fn give_back(&mut self) {}

        pub fn pressed(&self) -> Vec<Key> {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_a_letter_of_its_own_and_none_that_altgr_turns_into_a_sign() {
        let letters: Vec<char> = Key::ALL.iter().map(|key| key.letter()).collect();
        assert_eq!(letters, ['H', 'R', 'D', 'B', 'T']);
        assert!(!letters.contains(&'E') && !letters.contains(&'M'), "the euro sign and the mu");
        assert!(!letters.contains(&'S'), "a letter of its own on some keyboards");
        let mut different = letters.clone();
        different.sort_unstable();
        different.dedup();
        assert_eq!(different.len(), Key::ALL.len(), "no two keys share a letter");
        let held = if cfg!(target_os = "macos") { "Ctrl+Option" } else { "Ctrl+Alt" };
        assert_eq!(Key::Record.name(), format!("{held}+R"));
    }

    #[test]
    fn a_key_reaches_echo_only_while_the_keys_are_wanted_and_no_other_program_holds_it() {
        let mut keys = Keys::default();
        // Nobody has asked for the keys yet.
        keys.press(Key::Record);
        assert!(keys.take_pressed().is_empty() && !keys.works(Key::Record));
        keys.pretend(true);
        keys.press(Key::Record);
        keys.press(Key::Bar);
        assert_eq!(keys.take_pressed(), [Key::Record, Key::Bar], "in the order of the presses");
        assert!(keys.take_pressed().is_empty(), "each press counts once");
        // Another program holds one of them.
        keys.taken = vec![Key::Bar];
        keys.press(Key::Bar);
        keys.press(Key::Hint);
        assert_eq!(keys.take_pressed(), [Key::Hint]);
        assert!(!keys.works(Key::Bar) && keys.works(Key::Hint));
        // Switched off, none of them does anything, and nothing is remembered about who held what.
        keys.pretend(false);
        keys.press(Key::Hint);
        assert!(keys.take_pressed().is_empty() && keys.taken.is_empty());
    }
}

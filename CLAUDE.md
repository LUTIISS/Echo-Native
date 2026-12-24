# Working on Echo

Read `README.md` first: it has the layout, the commands and the decisions.

- **Interface.** Colors, sizes and icons come from `theme.rs`, controls from `widgets.rs`. Screens draw and push an `Action`. Only `EchoApp::apply` changes data.
- **Texts.** Every visible text is a key in all four files of `assets/i18n` and a field in `i18n.rs`. A test fails when one is missing.
- **Never block the window.** Devices, programs and files are opened on other threads. The library in particular goes through `store.rs`: macOS holds back the first look into Documents until the user has answered. `watchdog.rs` writes every freeze into the log.
- **Hidden windows.** During a call the browser covers Echo, and then nothing is drawn: only `EchoApp::work` runs. Nothing that a call needs may live in a screen.
- **Never repaint without a limit.** Moving signs use `widgets::keep_moving`. A bare `request_repaint()` in every frame takes a whole core once the window is hidden.
- **Real-time threads** (`Sink::push`, `Shared::fill`) never lock, allocate or log. The live text gets its sound from the thread that writes the files, after it has been written.
- **The recording comes first.** Live text, hints and models may fail in any way they like: the recording goes on, and its files stay whole.
- **Models only talk.** Every connection in `echo-ai` is opened without tools. Keys go into the system's password store, never into settings, logs or a command line.
- **Tests never use anybody's subscription, model or device.** `crates/echo-stand-in` stands in for every program Echo starts, and `Recorder::start_made_up` for the devices. The few tests that need the real thing are ignored by default and say so.
- **Every test runs on Windows too.** No shell scripts and no `cfg(unix)` in tests: teach the stand-in what the test needs. Wait for a condition instead of sleeping, the runner on GitHub has two slow cores.
- **A change comes with its test.** Its name is a sentence about what the user gets. Break the code once to see the test fail: one that cannot fail protects nothing. In `apps/echo/tests` the desk in `common/mod.rs` clicks through the real window.
- **Whatever warns or asks can be read aloud.** A painted text is silent for a screen reader and invisible to a test. `widgets::read_aloud` gives it a place.
- **Any path.** Folders have Russian names and Windows has its own code page. `cargo test -p echo-core --test paths -- --ignored` starts the real programs in such a folder.
- **`unsafe`** only in `macos.rs` and `windows.rs` of `echo-capture` and `echo-keys`, each block with a `SAFETY` comment.
- **Never touch the real library in tests.** Use a temporary folder or `ECHO_SANDBOX`.
- **Never record whatever is playing to test the capture.** It may be someone's conversation. Point `--check-sound` at a sound of your own.
- **Never switch off, switch on or choose the real microphone.** The owner may be on a call on this very computer. Agents and tests only look at it.
- **Nothing that makes a sound may be Echo's child on Windows.** A recording of the whole computer leaves out Echo with everything it has started. Browsers and terminals go through `ai::open_apart`.
- **Both systems.** After a change check Windows too: `cargo check --workspace --tests --target x86_64-pc-windows-msvc`.
- **After a change to a screen** run the `screens` test with `ECHO_SCREENS` and look at the pictures, in both themes.

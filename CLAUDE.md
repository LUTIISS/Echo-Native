# Working on Echo

Read `README.md` first: it has the layout, the commands and the decisions.

- **Interface.** Colors, sizes and icons come from `theme.rs`, controls from `widgets.rs`. Screens draw and push an `Action`. Only `EchoApp::apply` changes data.
- **Texts.** Every visible text is a key in all four files of `assets/i18n` and a field in `i18n.rs`. A test fails when one is missing.
- **Never block the window.** Devices, programs and large files are opened on other threads. `player.rs` and `EchoApp::start_call` show how.
- **Real-time threads** (`Sink::push`, `Shared::fill`) never lock, allocate or log.
- **`unsafe`** only in `echo-capture/src/macos.rs` and `windows.rs`, each block with a `SAFETY` comment.
- **Never touch the real library in tests.** Use a temporary folder or `ECHO_SANDBOX`.
- **Never record whatever is playing to test the capture.** It may be someone's conversation. Point `--check-sound` at a sound of your own.
- **Both systems.** After a change check Windows too: `cargo check -p echo --target x86_64-pc-windows-msvc`.
- **After a change to a screen** run the `screens` test with `ECHO_SCREENS` and look at the pictures, in both themes.

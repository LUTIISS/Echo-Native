# Echo

Records calls and turns sound into text, on your own computer. A native rewrite of the Electron app in Rust: one codebase for macOS and Windows, with the same interface.

## Install

Take the latest build from [Releases](https://github.com/LUTIISS/Echo-Native/releases).

**macOS** (Apple silicon, 14.4 or newer). Unpack `Echo-macOS.zip` and move Echo to Applications. The app is not notarized, so macOS blocks a downloaded copy until you run this once in Terminal:

```bash
xattr -cr /Applications/Echo.app
```

**Windows** (10 version 2004 or newer, 64-bit). Unpack `Echo-Windows.zip` and start `Echo.exe`. Windows warns about an unknown publisher: choose "More info", then "Run anyway".

ffmpeg and whisper-cli are inside. Echo downloads the speech model (1.6 GB) once, or uses the one the Electron app already has.

## Develop

```bash
. "$HOME/.cargo/env"          # once per terminal, if cargo is not found
cargo run -p echo             # the app, with your real library
./packaging/tools.sh macos assets/bin   # whisper-cli and ffmpeg for development
./packaging/macos/bundle.sh   # dist/Echo.app and dist/Echo-macOS.zip
```

macOS remembers permissions by signature. `bundle.sh` signs with a certificate of our own from `~/.config/echo-signing`, so updates keep them. Without that folder it signs ad hoc, and macOS asks again after every build.

Recording other apps needs a permission, and macOS gives permissions to bundles. So test recording with `dist/Echo.app`, not with `cargo run`.

`ECHO_SANDBOX=/some/folder` keeps the library, the settings and the log in one folder, away from the real ones.

Echo looks for `ffmpeg` and `whisper-cli` in the app itself, in `PATH` and in Homebrew, and for a Whisper model in its own data folder and in the one of the Electron app. Settings, System shows what was found.

To release, raise the version in `Cargo.toml`, run `bundle.sh` and attach the Mac build: `gh release create v0.2.0 dist/Echo-macOS.zip`. The tag starts the Windows build on GitHub, which adds itself to the release.

## Layout

| Path | What it is |
| --- | --- |
| `crates/echo-core` | The library on disk, transcription, the job queue, export. Knows nothing about the interface. |
| `crates/echo-capture` | Two-track recording: the microphone and the sound of an app or the whole system. `macos.rs` and `windows.rs` do the same job in different ways. |
| `helpers/whisper-live` | Builds whisper-cli with what it needs on Windows, and whisper-live, which will write a call down while it goes on. |
| `apps/echo` | The window. `theme.rs` has the design tokens, `widgets.rs` the UI kit, one file per screen. |
| `assets/i18n` | Texts in four languages, with the keys of the Electron app. |
| `fixtures` | A made-up library for tests and pictures. |

## Tests

```bash
cargo test                                   # fast, no devices or models
cargo test -- --include-ignored              # also plays, decodes video and runs Whisper
cargo test -p echo-core --test paths -- --ignored    # the programs from tools.sh, in a folder with Russian letters
ECHO_SCREENS=out cargo test -p echo --test screens   # saves every screen as a picture
dist/Echo.app/Contents/MacOS/echo --check-sound      # does the sound of the system arrive? records nothing for good
```

## Decisions

- **egui, from crates.io.** It draws every pixel itself, so the app looks the same everywhere. The ArtCraft libraries are not used: they build on their own forks of egui and winit, and we would have to follow every step of those forks.
- **The core has no interface.** Widgets and iPhone apps can only be written in Swift. They can sit on `echo-core` later without a rewrite.
- **The library format has not changed.** Both apps can open the same folder. Unknown fields survive an edit, files are replaced atomically, and a damaged file is skipped, never overwritten.
- **Programs instead of linked libraries** for ffmpeg and whisper.cpp. A crash in a decoder or a model does not take a recording down.
- **Both sides of a call are separate tracks.** "Me" and "Others" are known without a model. Words that reach the microphone through the speakers are removed from "Me".
- **Tracks are plain WAV while recording,** with a header that is brought up to date every two seconds. After a crash the call is found and finished at the next start.
- **Silence is cut out generously.** Whisper invents text for silence, but cutting close to the words changed "Мне важно" into "Не важно". See `transcribe.rs`.

## Not there yet

- Video of a call. Only its sound is recorded.
- Summaries, projects with documents and connections to AI services.
- Backup and restore, the log viewer, onboarding and updates from the Electron app.
- Linux: the app should build, but it records only the microphone.
- Recording a call on Windows. The code is there and passes its tests, but nobody has recorded a real call with it yet.

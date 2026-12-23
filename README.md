# Echo

Records calls, writes them down while they go on, and lets a language model of your choice give hints and sum them up. Also turns any audio or video file into text. A recording can be saved as text, subtitles, Markdown, Word or PDF. The sound never leaves your computer. A native rewrite of the Electron app in Rust: one codebase for macOS and Windows, with the same interface.

## Install

Take the latest build from [Releases](https://github.com/LUTIISS/Echo-Native/releases).

**macOS** (Apple silicon, 14.4 or newer). Unpack `Echo-macOS.zip` and move Echo to Applications. The app is not notarized, so macOS blocks a downloaded copy until you run this once in Terminal:

```bash
xattr -cr /Applications/Echo.app
```

**Windows** (10 version 2004 or newer, 64-bit). Unpack `Echo-Windows.zip` and start `Echo.exe`. Windows warns about an unknown publisher: choose "More info", then "Run anyway".

ffmpeg and Whisper are inside. The first start shows three steps, each of which can wait: the speech model (1.6 GB, downloaded once, unless the Electron app already has it), a look at whether the microphone and the sound of the computer can be recorded, and a language model for those who want one. Settings, About brings the steps back.

## Language models

Optional. Without one Echo records, writes down and exports. Settings, AI connects one of these:

| | What it needs |
| --- | --- |
| Claude, ChatGPT or Gemini with your subscription | The official program, signed in: `claude auth login`, `codex login` or `agy` |
| Anthropic, OpenAI, Google, DeepSeek, OpenRouter, polza.ai, AITUNNEL, ProxyAPI, VseGPT | A key. It is kept in the keychain of the Mac or the Credential Manager of Windows |
| Ollama or LM Studio | A model on this computer. Then the text stays here too |
| Any server that speaks the OpenAI API | Its address |

During a call the model sees the text of both sides, the documents of the project and what is remembered there: the summaries of the earlier recordings, the newest first. It answers when the others ask something (this can be switched off), when you press "Hint" (Ctrl+Option+H on a Mac, Ctrl+Alt+H on Windows, also while the browser is in front), or when you type a question. After the call it writes a summary with decisions, tasks and open questions.

A folder becomes a project through its menu: a few words about it, and files or whole folders with documents (PDF, Word, PowerPoint, Excel, plain text). They are read on this computer. The folders inside it belong to it, unless they are projects themselves.

Every recording that lies in a folder has a switch at the right end of its title, "In project memory". The memory belongs to the project of the folder, with everything in it, or, outside every project, to the folder alone. Taken out, the summary of a recording is not shown to a model again, in any later call there. The list on the left says which recordings are remembered. Until a recording has a summary there is nothing of it to remember, and a recording in no folder is in nobody's memory.

## Develop

```bash
. "$HOME/.cargo/env"          # once per terminal, if cargo is not found
cargo run -p echo             # the app, with your real library
./packaging/tools.sh macos assets/bin   # ffmpeg, whisper-cli and whisper-live for development
./packaging/macos/bundle.sh   # dist/Echo.app and dist/Echo-macOS.zip
```

macOS remembers permissions by signature. `bundle.sh` signs with a certificate of our own from `~/.config/echo-signing`, so updates keep them. Without that folder it signs ad hoc, and macOS asks again after every build.

Recording other apps needs a permission, and macOS gives permissions to bundles. So test recording with `dist/Echo.app`, not with `cargo run`.

`ECHO_SANDBOX=/some/folder` keeps the library, the settings and the log in one folder, away from the real ones.

Echo looks for `ffmpeg`, `whisper-cli` and `whisper-live` in the app itself, in `PATH` and in Homebrew, and for a Whisper model in its own data folder and in the one of the Electron app. Settings, System shows what was found.

To release, raise the version in `Cargo.toml`, run `bundle.sh` and attach the Mac build: `gh release create v0.2.0 dist/Echo-macOS.zip`. The tag starts the Windows build on GitHub, which adds itself to the release.

## Layout

| Path | What it is |
| --- | --- |
| `crates/echo-core` | The library on disk, transcription, text during a call (`live`), documents of a project (`documents`), the job queue, export. Knows nothing about the interface. |
| `crates/echo-ai` | Conversations with language models: one file per way to connect, `prompts.rs` with everything they are told, `assistant.rs` for a conversation that goes on during a call. |
| `crates/echo-capture` | Two-track recording: the microphone and the sound of an app or the whole system. `macos.rs` and `windows.rs` do the same job in different ways. `system_wide.rs` reaches beyond Echo: which microphone every program gets, and whether it is switched on. |
| `helpers/whisper-live` | A small program that writes a call down while it goes on. Its build also makes whisper-cli, with what that needs on Windows. |
| `apps/echo` | The window. `theme.rs` has the design tokens, `widgets.rs` the UI kit, one file per screen. `talk.rs` holds a running call together, `export.rs` knows the kinds of file a recording is saved as. |
| `assets/i18n` | Texts in four languages, with the keys of the Electron app. |
| `fixtures` | A made-up library for tests and pictures. |

## Tests

```bash
cargo test                                   # fast: no devices, models, accounts or network
cargo test -- --include-ignored              # also plays, runs Whisper and asks the real Claude Code
cargo run -p echo-capture --example system_wide      # the microphones of the system, and whether the default one is off. Changes nothing
cargo test -p echo-core --test paths -- --ignored    # the programs from tools.sh, in a folder with Russian letters
ECHO_SCREENS=out cargo test -p echo --test screens   # saves every screen as a picture
ECHO_EXPORTS=out cargo test -p echo-core --test export   # saves a made-up call as Markdown, Word and PDF
dist/Echo.app/Contents/MacOS/echo --check-sound      # does the sound of the system arrive? records nothing for good
```

The fast tests run the same way on a Mac and on Windows, and they keep to their own folders: no real library, settings, model or password. Whatever Echo would start is replaced by `crates/echo-stand-in`: one small program that behaves like ffmpeg, whisper-cli, whisper-live, Claude Code, Codex or Antigravity, depending on the name it is given. A test steers it with files next to it. `Recorder::start_made_up` gives a call of tones in the place of devices.

| Where | What is tested there |
| --- | --- |
| `apps/echo/tests/journeys.rs` | A whole call and a whole file, from the first click to the library, with every part in its place |
| `apps/echo/tests/screens.rs` | Every screen in both themes and four languages, as pictures |
| `apps/echo/tests/first_run.rs` | A new computer: the three first steps, the download of the model and what a failed one says |
| `apps/echo/tests/{files,call,list,reading,settings}.rs` | One area each, by clicking: what is taken and refused, questions before anything is lost, the small window, picking and moving, restarts, every kind of file that a recording is saved as, the memory of a project |
| `crates/echo-core/tests` | The library on disk, the queue, interrupted calls, any path, and the documents for export, read back by Echo's own reader |
| `crates/echo-ai/tests` | Every service and every program of a subscription, against local stand-ins |
| `crates/echo-capture` | Tracks, clocks and devices that disappear, with made-up sound. The microphone of the whole system, with made-up sound settings |

`.github/workflows/tests.yml` runs the fast tests on Windows after every push to main and keeps the pictures. `build.yml` builds the release and also starts the finished programs.

## Decisions

- **egui, from crates.io.** It draws every pixel itself, so the app looks the same everywhere. The ArtCraft libraries are not used: they build on their own forks of egui and winit, and we would have to follow every step of those forks.
- **The core has no interface.** Widgets and iPhone apps can only be written in Swift. They can sit on `echo-core` later without a rewrite.
- **The library format has not changed.** Both apps can open the same folder. Unknown fields survive an edit, files are replaced atomically, and a damaged file is skipped, never overwritten. What this app adds is written only where it says something: a recording that was taken out of the memory of its project or folder has `inProjectMemory: false` in its file, and one that is in has nothing.
- **Programs instead of linked libraries** for ffmpeg and whisper.cpp. A crash in a decoder or a model does not take a recording down.
- **Both sides of a call are separate tracks.** "Me" and "Others" are known without a model. Words that reach the microphone through the speakers are removed from "Me".
- **Tracks are plain WAV while recording,** with a header that is brought up to date every two seconds. After a crash the call is found and finished at the next start. A lock in its folder shows that a call is still being recorded or worked on, also to a second Echo.
- **Silence is cut out generously.** Whisper invents text for silence, but cutting close to the words changed "Мне важно" into "Не важно". See `transcribe.rs`.
- **Text comes twice.** During a call whisper-live gives every phrase about a second after it was said. When the call is over, whisper-cli makes the exact transcript from the recording, and nobody has to wait for it.
- **whisper-live instead of whisper-server.** It ends with Echo, opens no port, and tells speech from silence itself. Its two models run in two processes, so the text never waits for the search for speech.
- **Subscriptions through their own programs.** Echo starts the official program as it is, only without tools, and never touches its sign-in. One process carries the whole conversation, so nothing has to start before a hint.
- **Hints use the best model with little effort.** Its first word comes after two thirds of a second, so there is little to gain from a smaller one.
- **A model gets no hands.** A transcript holds the words of other people, so nothing they say may turn into an action.
- **Exported documents are written by hand.** Markdown, Word and PDF leave `echo-core` as text or bytes, so any interface can offer them. The words around the recording come with the request: the window passes the names of the speakers, the headings, the date and the length in its own language. A PDF is put together with `pdf-writer` and `subsetter` and holds only the letters it uses. They come from static cuts of Inter, because a PDF cannot hold a variable font. Every sign has a number of its own in the file, so what is copied or searched there is what was said. The times stand close to their text, and so do the signs of a list: further apart, Preview and Safari read them as a separate column.
- **In Word and PDF the summary stands before the conversation.** The first page says what was decided, and the lines below it say how. Markdown has the lines first, then the summary and the questions. In Word a point of a list is a plain paragraph with its sign written out, and no tab follows that sign: the previews of macOS and iOS make every tab half an inch wide, which suits a time and would tear a point from its sign.
- **The menu of "Export" only asks where the file shall go.** The file is made and written on a thread of its own, and the window says when it is there, or why it is not. Tests answer in the place of the save dialog (`EchoApp::save_dialog`), so none of them opens one.
- **A project remembers what the user lets it.** The model of a call gets the summary of every recording that is in the memory of the project, the newest first, as far as its room allows: the oldest are the ones that do not fit. A folder that is no project and lies in none remembers its own recordings in the same way, as it did before there was a switch. A recording takes its answer along when it is moved, so it is in the memory of its new place if it was in before. `talk::known` counts the documents and the earlier calls that a model is really told, after that limit, and a number on a screen comes from there, so it is never a guess.
- **Documents go in whole up to 200 KB.** Longer ones are searched, and only the passages that fit the question are sent. A second Echo without a window reads them (`--read-document`), because a broken PDF can end the program that opens it.
- **The window does not have to be seen.** During a call the browser covers Echo, and then nothing is drawn. Everything that a call needs happens in `EchoApp::work`, not in the screens.
- **Echo is visible to everybody.** The small window during a call can be seen when the screen is shared. That is on purpose.

## Not there yet

- Video of a call. Only its sound is recorded.
- Backup and restore, the log viewer and updates from the Electron app.
- Questions and their answers in Word and PDF. So far only Markdown has them.
- All five filters by day in one row: the last one is reached by pushing the row sideways.
- Texts of the interface for a screen reader: buttons, lists, questions and warnings are read aloud, most other painted text is not.
- Linux: the app should build, but it records only the microphone.
- A real call on Windows. The recorder is tested there with a virtual sound card (`.github/workflows/sound.yml`), but nobody has recorded people with it yet.
- ChatGPT and Gemini with a subscription are tested against programs that speak like the real ones, not yet with an account. Antigravity keeps the conversations in its own history, and there is no way to tell it not to.
- The small window cannot appear above a program that fills the whole screen of a Mac.

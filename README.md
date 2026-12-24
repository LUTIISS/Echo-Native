# Echo

Records calls, writes them down while they go on, and lets a language model of your choice give hints and sum them up. Also turns any audio or video file into text. A recording can be saved as text, subtitles, Markdown, Word or PDF. The sound never leaves your computer. A native rewrite of the Electron app in Rust: one codebase for macOS and Windows, with the same interface.

## Install

Take the latest build from [Releases](https://github.com/LUTIISS/Echo-Native/releases).

**macOS** (Apple silicon, 14.4 or newer). Unpack `Echo-macOS.zip` and move Echo to Applications. The app is not notarized, so macOS blocks a downloaded copy until you run this once in Terminal:

```bash
xattr -cr /Applications/Echo.app
```

**Windows** (10 version 2004 or newer, 64-bit). Unpack `Echo-Windows.zip` and start `Echo.exe`. Windows warns about an unknown publisher: choose "More info", then "Run anyway".

ffmpeg and Whisper are inside. The first start shows three steps, each of which can wait: the speech model (1.6 GB, downloaded once, unless the Electron app already has it), a look at whether the microphone and the sound of the computer can be recorded, and a language model for those who want one. Until they are put aside the window shows nothing else. Settings, About brings the steps back.

## The window

The window has four modes. Cmd+1, 2, 3 and 4 open them on a Mac, Ctrl+1, 2, 3 and 4 on Windows, and each keeps what was open in it.

| Mode | What it shows |
| --- | --- |
| Записи (Records) | The recording that is open: its text, its summary, questions about it, and the player. With nothing open, a word about choosing one. |
| Эфир (Live) | The form that begins a call: where the sound of the others comes from, the microphone, the project, and whether the text is written down meanwhile. During a call, the call: its text on the left and the hints on the right. |
| Медиа (Media) | The place for files. One is dropped or chosen there, and those that are being turned into text are listed with how far they are, a way to cancel and, after a failure, another try. |
| Обзор (Overview) | What the recordings add up to, and what is still to do after them: the numbers of the last 7 or 30 days or of all time, a bar for every day, the time by project, and the open tasks from every summary. |

Where the modes are chosen is a setting, Settings, General, "Navigation". On the left, which is how Echo comes, they stand in a rail of 68 points with the folder of the library, the theme, the settings and the initials of the user at its foot. At the top they are tabs in a bar of 48 points, and the same icons stand at its right end. Everything else is the same.

Next to every mode is the list of recordings, with a search, filters by day and by tag, and what is in work at the moment. Cmd+\ puts the list away, and so does the button above the icons of the rail, or at the left end of the bar.

The list shows the recordings of one folder, chosen in the project chooser: a button at the head of the list, or in the bar when the navigation is at the top. It names the folder and says what lies in it, such as "12 documents · 8 recordings". Open, it lists every folder with a search of its own. A project says how many of its documents could be read and how many of its recordings it remembers. A folder is made at its foot, and the right button of the mouse on a folder, or the three dots that appear under the pointer, lead to the rest: a new name, a folder inside it, its documents, its place on disk, and deleting it. A recording goes into a folder from its own menu, or by being dragged onto the chooser, which opens for it. The form of a call begins with the folder that is chosen.

A file that is dropped anywhere on the window is taken in every mode, and the window goes to Media to show its progress.

The overview is about the folder that is chosen in the project chooser, with everything inside it, or about all recordings. A switch at its head sets the period: 7 days, 30 days, which is how it opens, or all time. Four tiles say how many recordings the period has, how many of them are calls and how that compares with the days before, how long they are together, how much of the talking in the calls was mine, and how many tasks are open. Under them every day has a bar, or every month for all time: as high as the time that was recorded then, and from the bottom my part, the part of the others, and what has no two sides. A bar tells a pointer that rests on it its day and its numbers. For all recordings rows by project follow, the one that took the most time first, and a click on a row shows the recordings of that project. The open tasks are the tasks of every summary that are not ticked, whenever their call was: by recording, the newest first, next to the numbers in a wide window and under them in a narrow one. A tick there is a tick in the summary. The ticked task stays in its place with a line through it until the mode is left or another period or folder is chosen, so that a slip can be taken back. The moment after a task opens the recording at that line without playing it, and the name above the tasks opens the summary.

While a call is recorded and another mode is open, a strip above the screen says so: the time, the project, a button for a hint, the control bar and the stop. Its left part leads back to the call. The mode of the call shows a red dot and the time where the modes are chosen.

During a call the browser is in front and covers Echo. The control bar stays above everything: the window of Echo as a strip of 324 by 48 points, without the frame of the system. It shows that the recording runs, with the time and one wave for both sides, asks for a hint and stops the call. Everything left of its buttons is a handle: dragged, it moves the bar, and a click brings the usual window back. The button with the arrow opens the bar. Under the head are the hints, the newest first, with a field for a question, and the switch that asks the system to keep the bar out of a shared screen. An open bar is as high as what it shows, up to 520 points, and its hints are scrolled beyond 300. Asking for a hint opens the bar: with its button, with the key for hints or with Cmd+Enter. A hint that comes by itself only lights a dot on the button with the arrow. A side of the call that is not recorded any more is the one thing that opens the bar unasked. The next bar is where the last one was left, open or closed, also after a restart. It comes up whole and in sight: where the display has become smaller it moves in from the edge, and where the display it was left on is gone it stands in the corner of the usual window. An open bar ends above the Dock or the taskbar of its display, and goes back down when it is closed. A call that nobody helps with has no button for hints and no hints in its bar.

Not tried yet with a real window, on either system. Everything about the bar is tested without a screen, so the first run has to walk through this:

- Entering the bar: the frame of the system is gone, the strip stands in the upper right corner of where the window was, above the browser. A click on the handle gives the window back with its title bar, its buttons, its size and its place.
- Dragging the handle, also when another program was in front before the press. Afterwards the buttons have to react at once: if a system keeps the release of the button to itself, the bar believes that it is still dragged until the next click. And dragging it while a long answer is being written: the bar has to stay under the pointer, and where it is let go.
- Opening the bar: the head must not jump. A long answer makes the bar grow line by line.
- The keys after a click on the bar: Tab, Escape, a typed question, Cmd+Enter.
- Near the lower edge of a display the bar opens upward and comes back when it is closed. It has to end above the Dock or the taskbar, on a second display as well. A Dock that hides itself leaves no room in what the system tells, so there the bar ends at the edge of the display.
- The place after a restart. After a second display was unplugged: the corner of the usual window. A bar that was left at the right edge of a wide display, on the laptop alone: whole, at the nearest edge. A display that is unplugged during a call, with the bar on it or with the usual window before the call: both are expected on the display that is left.
- The key for hints from another program: the bar appears, open, with the answer.
- The shared screen: the whole screen, one window, one tab. On macOS 15 and later the switch is off until somebody turns it on, and the bar is expected in a share of the whole screen and in nothing else. With the switch on, look whether the bar is still drawn at all: one report, not confirmed, says that on macOS 26 a window that asks to be left out may not be.
- A program that fills the screen of a Mac: the bar is not expected above it.
- On Windows also: the look of a window without a frame, Alt+F4, two displays with different scale, and a display that is unplugged while the bar is remembered there.

## Language models

Optional. Without one Echo records, writes down and exports. Settings, AI connects one of these:

| | What it needs |
| --- | --- |
| Claude, ChatGPT or Gemini with your subscription | The official program, signed in: `claude auth login`, `codex login` or `agy` |
| Anthropic, OpenAI, Google, DeepSeek, OpenRouter, polza.ai, AITUNNEL, ProxyAPI, VseGPT | A key. It is kept in the keychain of the Mac or the Credential Manager of Windows |
| Ollama or LM Studio | A model on this computer. Then the text stays here too |
| Any server that speaks the OpenAI API | Its address |

During a call the model sees the text of both sides, the documents of the project and what is remembered there: the summaries of the earlier recordings, the newest first. It answers when the others ask something (this can be switched off), when you press "Hint" (Ctrl+Option+H on a Mac, Ctrl+Alt+H on Windows, also while the browser is in front: then the answer comes in the control bar), or when you type a question. After the call it writes a summary with decisions, tasks and open questions.

Under the head of the hints a row says who writes them and what that model knows besides the call, such as "Claude Opus" and "knows 12 documents and 6 calls". The name opens the models of the connection. The one that is chosen there writes the next hint of the running call, and stays the model for hints of that service. A connection with a single model shows its name and has no menu. The words about what the model knows lead to the window of the project, where its documents are. A call that goes into no folder knows only itself, and the row says so.

A project is a folder of Echo with a few words about it and with documents: files or whole folders (PDF, Word, PowerPoint, Excel, Markdown and plain text) that stay where they are and are read on this computer. The quickest way to one is "Connect a folder with documents" at the foot of the project chooser. It asks for a folder on the disk at once, a folder of notes for one. With a folder of Echo chosen the documents go to that folder. With all recordings chosen a project is made for them, with the name of the folder on the disk, unless a project has that folder already. Either way the project is chosen, its documents are written down at once, and its window opens to show what was found and to take the words about it. "Project and documents" among the commands of a folder opens the same window. The folders inside a project belong to it, unless they are projects themselves.

A folder that is made in the chooser, with "New folder" at its foot or "New subfolder" among the commands of a folder, is chosen at once, and the open list moves to it. Enter takes its name, and so does the sign at the end of the field or a click anywhere else. Escape gives the name up.

Every recording that lies in a folder has a switch at the right end of its title, "In project memory". The memory belongs to the project of the folder, with everything in it, or, outside every project, to the folder alone. Taken out, the summary of a recording is not shown to a model again, in any later call there. The list on the left says which recordings are remembered. Until a recording has a summary there is nothing of it to remember, and a recording in no folder is in nobody's memory.

## Keys for dictation

Dictation is not in the window yet. What it needs from the system is there, in `crates/echo-keys`: a modifier key that is tapped twice or held alone while any program is in front, a text typed into that program or pasted into it, the place above the Dock or the taskbar for a small sign that Echo listens, and a look at the memory before a speech model is loaded. By default the key is Option, tapped twice. Option+E, Alt+Tab and Shift with letters are typing and start nothing.

| | What it needs from the user |
| --- | --- |
| A Mac, to type and to hear the keys | Echo switched on in Privacy & Security, Accessibility. Up to macOS 27.2 that one switch covers both. "Input Monitoring" is another way to let Echo hear the keys |
| A Mac, to give the clipboard back after a paste | Nothing on most systems. Where macOS asks before a program reads the clipboard, "Paste from Other Apps" set to "Allow" for Echo |
| A Mac, for the globe key | "Press globe key to" set to "Do Nothing" in the keyboard settings, or the system acts on the key as well |
| Windows | Nothing. A program that runs as administrator takes no keys from Echo |

The keys are heard by listening only, with an event tap that is told to listen on a Mac and with Raw Input on Windows, so Echo is never in the way of a key that the user types. A password field of a Mac hides the keys from every program, and no gesture is seen while one has the keyboard.

`cargo run -p echo-keys --example keys` prints what the system allows, where the displays are and whether the speech model fits, and changes nothing. With `-- --watch` it prints the gestures of ten seconds, with `-- --type "text"` or `-- --paste "text"` it puts a text into the program in front after three seconds, and with `-- --ask` it asks the system for what is missing.

Not tried yet, by anybody: hearing a real key, typing and pasting into a real program, asking for the permissions and opening their page in the settings, on either system. Nothing of it has run on Windows at all: it is built and checked for Windows on a Mac. macOS 27.3 moves the permission to "System & App Protection Override", and nobody has seen Echo there. The files of the crate say what is expected in each case.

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
| `crates/echo-core` | The library on disk, transcription, text during a call (`live`), documents of a project (`documents`), the job queue, export, and the numbers of the overview (`overview.rs`). Knows nothing about the interface. |
| `crates/echo-ai` | Conversations with language models: one file per way to connect, `prompts.rs` with everything they are told, `assistant.rs` for a conversation that goes on during a call. |
| `crates/echo-capture` | Two-track recording: the microphone and the sound of an app or the whole system. `macos.rs` and `windows.rs` do the same job in different ways. `system_wide.rs` reaches beyond Echo: which microphone every program gets, and whether it is switched on. |
| `crates/echo-keys` | What dictation needs from the system, each in a file of its own: gestures on modifier keys in any program (`watch`), a text typed or pasted into the program in front (`insert`), the place above the Dock for a small window (`screen`), what the system allows (`permission`), and whether a speech model fits into the memory (`memory`). `macos.rs` and `windows.rs` ask the systems, and everything that decides is tested without them. |
| `helpers/whisper-live` | A small program that writes a call down while it goes on. Its build also makes whisper-cli, with what that needs on Windows. |
| `apps/echo` | The window. `theme.rs` has the design tokens, `widgets.rs` the UI kit, one file per screen. `frame.rs` draws what stands around every screen: the modes in a rail or a bar, and the strip of a running call. `sidebar.rs` is the list of recordings, `chooser.rs` the project chooser at its head, `media.rs` the mode for files, `overview.rs` the mode with the numbers and the open tasks. `talk.rs` holds a running call together, `bar.rs` knows the size of its control bar, its place on the displays that `echo-keys` names, and what a system does for a shared screen, `export.rs` knows the kinds of file a recording is saved as. |
| `assets/i18n` | Texts in four languages, with the keys of the Electron app. |
| `fixtures` | A made-up library for tests and pictures. |

## Tests

```bash
cargo test                                   # fast: no devices, models, accounts or network
cargo test -- --include-ignored              # also plays, runs Whisper and asks the real Claude Code
cargo run -p echo-capture --example system_wide      # the microphones of the system, and whether the default one is off. Changes nothing
cargo run -p echo-keys --example keys                # what dictation may do here, the displays and the memory. Changes nothing
cargo test -p echo-core --test paths -- --ignored    # the programs from tools.sh, in a folder with Russian letters
ECHO_SCREENS=out cargo test -p echo --test screens   # saves every screen as a picture
ECHO_EXPORTS=out cargo test -p echo-core --test export   # saves a made-up call as Markdown, Word and PDF
dist/Echo.app/Contents/MacOS/echo --check-sound      # does the sound of the system arrive? records nothing for good
```

The fast tests run the same way on a Mac and on Windows, and they keep to their own folders: no real library, settings, model or password. Whatever Echo would start is replaced by `crates/echo-stand-in`: one small program that behaves like ffmpeg, whisper-cli, whisper-live, Claude Code, Codex or Antigravity, depending on the name it is given. A test steers it with files next to it. `Recorder::start_made_up` gives a call of tones in the place of devices.

| Where | What is tested there |
| --- | --- |
| `apps/echo/tests/journeys.rs` | A whole call, the same held through its control bar, and a whole file, from the first click to the library, with every part in its place |
| `apps/echo/tests/screens.rs` | Every screen in both themes and four languages, and the frame with the navigation in both places, as pictures |
| `apps/echo/tests/frame.rs` | The modes by click and by key, the strip of a call in another mode, the project chooser, where the navigation is, the list put away, and the smallest window without anything lying on anything else |
| `apps/echo/tests/overview.rs` | The overview by clicking: its place among the modes, the numbers of each period, the bars and what they say, the chosen folder, the rows by project, ticking a task and taking the tick back, a restart, the moment that opens a recording, every state with nothing to count, 2000 recordings, and the smallest window in four languages. The counting itself, with days and time zones of its own, is tested in `crates/echo-core/src/overview.rs` |
| `apps/echo/tests/first_run.rs` | A new computer: the three first steps, the download of the model and what a failed one says |
| `apps/echo/tests/{files,call,bar,chooser,hints,list,reading,settings}.rs` | One area each, by clicking: what is taken and refused, questions before anything is lost, the control bar of a call and everything its window is told, a folder made and a folder with documents connected in the project chooser, the model of the hints and what it knows, picking and moving, restarts, every kind of file that a recording is saved as, the memory of a project |
| `crates/echo-core/tests` | The library on disk, the queue, interrupted calls, any path, and the documents for export, read back by Echo's own reader |
| `crates/echo-ai/tests` | Every service and every program of a subscription, against local stand-ins |
| `crates/echo-capture` | Tracks, clocks and devices that disappear, with made-up sound. The microphone of the whole system, with made-up sound settings |
| `crates/echo-keys` | Gestures from made-up keys, texts cut into what one key carries, the place of a bubble on made-up displays, a model in made-up memory. The real computer is only looked at: its displays, its memory, what it allows. On a Mac a clipboard of the test's own is filled and given back |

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
- **The hints say who writes them, and what that model knows.** The numbers are those of `talk::known`, so they appear once the model has really been told: a project that takes a moment to open shows none until then, and after another model is chosen they are gone until that one has been told. The names of the models come from the list of the service. Nobody asks for that list when Echo starts, so the hints of a call ask for it when they first appear, once and in the background, and show the name that the service uses until it is there. A list that could not be had is asked for again when somebody opens its menu, and the menu says in the words of the settings why it has nothing to offer. More than eight models are searched, as in the settings.
- **Documents go in whole up to 200 KB.** Longer ones are searched, and only the passages that fit the question are sent. A second Echo without a window reads them (`--read-document`), because a broken PDF can end the program that opens it.
- **The window does not have to be seen.** During a call the browser covers Echo, and then nothing is drawn. Everything that a call needs happens in `EchoApp::work`, not in the screens.
- **A new folder is shown before it is written.** `Library::new_folder` makes it, the window takes it into what it knows and chooses it, and the library writes it afterwards with `Library::add_folder`, which looks at the name once more. So the answer to "has it worked" is on the screen at once, and in a list of many folders the new one is in sight. The same serves a project that is made from a folder on the disk.
- **Four modes, and each keeps its own.** `EchoApp` knows the open mode, the recording that is open among the recordings, the file whose progress is watched, and the period of the overview. `EchoApp::view` puts them together, and `Action::Show` and `Action::Switch` are the only ways to change them. A recording that stays open behind another mode falls silent, because no button there could stop it, and keeps its place: the line that was read, the search and the moment of the sound. What a call or a file does by itself is said in modes too: a dropped file opens Media, a call that is stopped from its own screen is followed into Media and then, as a recording, into Records, and a call that is stopped from the strip pulls nobody away.
- **The overview counts without a model, and never while a picture is drawn.** `echo_core::overview::count` takes the recordings, the folders, the day and the time zone, and gives numbers back. The window asks for them on a thread of its own when the library, the chosen folder or the period has changed, and shows the last numbers until the new ones are there. Whether the library has changed is seen from the recordings that the store hands out, not from what they say: it hands out new ones after every change.
- **A call is what Echo has recorded, and two sides are what its text shows.** The first tile counts the recordings of the kind "meeting" as calls. Who talks how much is measured only where both "Me" and "Others" have lines, by the rule of the header of a recording, which lives in one place now: `overview::my_share`. A call with the microphone off has one side, and is counted like a file there.
- **A bar is the time of its day, shared out by who talked.** A call of an hour in which a quarter of the talking was mine adds 15 minutes to my part and 45 to that of the others, however long the silences were. Files and calls with one side are a third part. Several calls are weighed by their length, so the tile, the bars and the rows by project add up to the same number. The three parts are three tones of one color, always in the same order, with a gap of the ground between them. A legend names them and every bar says its numbers in words, so the tone is never the only thing that tells.
- **The days of the overview are days of this computer.** A recording belongs to the day on which it was made in the time zone that the computer has now, and what claims to be from tomorrow counts as today's. A period ends with today: 7 days are today and the six days before it. All time is shown by months, the last 24 at most, and the chart says when it leaves older ones out. The numbers above it still count them.
- **The tasks of the overview are the points with a box in a summary, of all time.** A model writes the headings of a summary in the language of the call, so no heading is looked for. The period does not reach the tasks: what is still to do stays to do, and their head says "of all time". A tick is saved like a tick in the recording, through the store, after a look at the line as it is now. What was ticked there is kept only in the window, so it stays in the list until the mode is left. The list draws 30 recordings and offers the rest behind a button.
- **A row by project is the nearest project around a folder.** Outside every project a folder is counted with the folder at the top that it lies in, and recordings in no folder have a row that leads nowhere. Choosing a project shows its folder with everything in it, also a project inside it, which has a row of its own: so the numbers of a chosen project can be larger than those of its row.
- **A project is its folder with the folders inside it.** Choosing a folder lists its recordings and those of every folder in it, so the number under a name in the chooser is the number of rows in the list. The documents of a project are counted by opening it, which reads files, so that happens on a thread of its own and the number appears when it is known: `chooser::Documents`. It is the number of `talk::known`, and "in memory" counts what `talk::earlier` would tell a call.
- **The first steps and a call never meet.** The steps take the whole window, so they cannot be opened from the settings while a call is recorded.
- **No window narrower than 1083 points.** That is the rail, the list at its narrowest, and an open recording with as much room as it had before there was a rail. In the list a second line still has room for the length, the date and the sign of the memory, which is why the list is 244 points wide and not less.
- **A word that does not fit under its sign is another word.** The rail is as narrow as the mockup has it, and its words are not set smaller for a language: German says "Archiv" and French "Archives" where "Aufnahmen" and "Enregistrements" would stick out. A test measures every language.
- **The control bar is the window of Echo itself.** egui does not draw a second window while the first one is covered, and during a call it is. So the window gives up its frame, becomes the bar and goes above the others, and gets everything back afterwards: frame, size, place, level. The window follows what the bar shows, and is told only when the height has changed. After every such change it is also told its place: Windows keeps the upper left corner of a window that is told another size, and which corner a Mac keeps is not written down, so the head of the bar would not surely stay under the pointer that has opened it. The settings, the window of a project and a question do not fit into the bar: they bring the usual window back first.
- **Where the bar stands is decided with what the system tells about its displays,** in `bar.rs`. `echo_keys::screen::desktop()` names every display with its frame and with the room that the Dock, the menu bar or the taskbar leave free. The window asks behind `EchoApp::displays`, on its own thread, which is the only one where a Mac answers, and tests make the displays up. The bar is on the display that shows most of its head. A place of which no display shows anything is given up for the corner of the usual window, on both systems: the display was unplugged, or the settings have come from another desk. A place that is partly out of sight, because the display has become smaller or a Dock has come, is moved as little as it takes to show the whole closed bar: one whose buttons hang over the edge cannot stop a call. An open bar stands as much higher as its body needs to end above the Dock or the taskbar, and goes back when it is closed. Once the bar stands, Echo never moves it sideways: there it is where the user has put it. The usual window comes back from the bar exactly where it was, unless a display was unplugged during the call and none shows any of that place any more: then it comes up where the bar stands, as far in sight as it fits. While the user has the bar by its handle, it is where the system says it is: a long answer tells the window its place with every line, and would pull it back from under the pointer otherwise. A system that cannot be asked about its displays, which is every system but macOS and Windows, is left with what egui tells: the size of the display that the window is on. There the bar keeps above the lower edge of the main display, and a place that was left is taken as it is. The place that is kept, on disk and while the window is the bar, is counted the way the system counts its screens: in points on a Mac, in pixels on Windows, where a point of egui is as many pixels as the display of the window says. Kept in points of egui, a place would be another place once the window is on a display with another scale.
- **Echo asks to be left out of a shared screen where that does something, and says what the system makes of it.** Windows keeps such a window out of every capture, from Windows 10 2004 on. A Mac did so up to macOS 14. From macOS 15 on, every program that captures through ScreenCaptureKit shows the window anyway when the whole screen is shared, and there is no public way around it. A shared window or tab never contains the bar. So until somebody has touched the switch, the control bar asks where the system does it, and does not ask on macOS 15 and later or on a Mac whose version cannot be read: there the request buys nothing against the programs that people share their screen with, and one report, not confirmed, says that on macOS 26 a window that asks may stop being drawn at all. A switch that the user has touched is kept as it was set, on any system. The window of Echo asks only if the settings say so (Settings, General, "Screen sharing"), and only where the system does it: elsewhere that switch is not shown and counts as off. The switch says what Echo asks for, "Hide from screen sharing", and nothing in the interface claims that nobody sees the bar. Where the system shows the bar anyway, a note under the switch and in the settings says what the others see. Nobody has measured this on macOS 26 and later: what Echo says there is what is known about macOS 15. In the file of the settings the choice is `bar.hidden`, which is `null` until somebody has made it. The version before wrote `bar.hide: true` into every file, chosen or not, so that name is not read any more.

## Not there yet

- Video of a call. Only its sound is recorded.
- Backup and restore, the log viewer and updates from the Electron app.
- Questions and their answers in Word and PDF. So far only Markdown has them.
- All five filters by day in one row: the last ones are reached by pushing the row sideways.
- A mode for dictation. What it needs from the system is in `crates/echo-keys`, and has not met a real key yet: see "Keys for dictation".
- With the navigation at the top, a recording that is dragged to a folder has to cross the window: the chooser is in the bar. Its own menu is the short way.
- Texts of the interface for a screen reader: buttons, lists, questions and warnings are read aloud, most other painted text is not.
- Linux: the app should build, but it records only the microphone.
- A real call on Windows. The recorder is tested there with a virtual sound card (`.github/workflows/sound.yml`), but nobody has recorded people with it yet.
- ChatGPT and Gemini with a subscription are tested against programs that speak like the real ones, not yet with an account. Antigravity keeps the conversations in its own history, and there is no way to tell it not to.
- The control bar cannot appear above a program that fills the whole screen of a Mac: the window library sets the level of the window, and nothing that would let it join such a screen.

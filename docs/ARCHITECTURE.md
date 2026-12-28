# Architecture

One native process, no service and no elevated rights.

| Crate | Responsibility | Depends on |
|---|---|---|
| `voxrilo-core` | Session state machine, text cleanup, settings | nothing platform-specific |
| `voxrilo-audio` | Microphone to 16 kHz mono, level, speech detection | cpal, rtrb |
| `voxrilo-asr` | whisper.cpp wrapper, model manifest and downloads | whisper.cpp, ureq, sha2 |
| `voxrilo-win`, `voxrilo-linux` | Shortcut, focused field, typing, tray, windows, sounds | the system |
| `voxrilo` (`app/`) | Connects them; decides whether typing is safe | all of the above |

The system crates offer the same interface; one for macOS is in testing. `app/src/main.rs` picks the right one and
calls it `platform`, so the rest of the app has almost no system-specific code. The words that
differ between systems are in each crate's `words.rs`.

## Threads

| Thread | Lives | Does |
|---|---|---|
| Main | always | Message loop, session controller, drawing, typing |
| Audio | one session | Owns the microphone stream; resamples and measures |
| Speech | always, blocked when idle | Owns the model; loads, recognizes, unloads |
| Focus | always, blocked when idle | Asks the system's accessibility service about the focused field |
| Download | one download | Fetches and verifies a model |

Threads send messages to the main thread and wake its message loop.
Nothing polls while idle. During a session, two short timers run: one watches for the
release of the shortcut, the other for the right moment to type.

## Session

`Idle → Starting → Listening → Finalizing → Inserting → Idle`

`voxrilo_core::session::Controller` is the only authority. It gets events and returns
actions, without doing any I/O, so tests can drive every order of events. Results carry
their session id; those from a finished session are ignored.

System callbacks only queue events, which the app handles between messages. It is
therefore never re-entered from inside a system call.

## Decisions

- [ADR 1: Native Rust instead of a webview](adr/0001-native-rust.md)
- [ADR 2: whisper.cpp through a C shim](adr/0002-whisper-cpp-shim.md)
- [ADR 3: Typing with Unicode input after checking the field](adr/0003-text-insertion.md)

## Settings and setup

On Windows, `panel.rs` is one window with real Win32 buttons and text boxes, drawn by the
same software canvas as the indicator. `app/pages.rs` describes what is on each page as plain
data, and `app/choices.rs` lists the values offered by menus. Both are tested without a window.

## Menus and sounds

On Windows, `menu.rs` draws the tray menu and the lists in the settings window. It does not
block the message loop, so the shortcut works while it is open. While a screen reader runs, a
normal Windows menu opens instead, because drawn text cannot be read out.

`sound.rs` computes the start and stop sounds. The first 450 ms of a recording
do not count as speech while sounds are on, because the microphone may hear them.

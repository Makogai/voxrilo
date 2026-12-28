# Voxrilo

Your voice. Anywhere.

Press a shortcut, speak, and the text appears at the cursor of the app you are
using. Speech is recognized on your own computer; nothing is sent anywhere.

**Status: early version, Windows 11 only.** See
[platform support](docs/PLATFORM-SUPPORT.md) for what has been tested.

## Use

1. Start `voxrilo.exe`. The first time, a short setup checks the microphone, downloads a
   speech model (264 MB, or 875 MB for computers with a graphics card) and lets you try it.
2. Click into any text field.
3. Tap the shortcut and speak. When you stop talking, the text appears. Or hold the
   shortcut while you speak.

The shortcut is `Ctrl+Alt+D` if that is free and types no character on your
keyboard layouts; otherwise Voxrilo picks another. The tray icon shows which one,
and turns orange while the microphone is on. `Esc` cancels.

If you switch windows before the text is ready, nothing is typed. Voxrilo shows the
text instead, to insert or copy. It never types into password fields.

Click the tray icon for the most common options and for **Settings**. There you choose the
shortcut, microphone, language (100, or automatic), speech model, when to stop listening,
punctuation, sounds and your own word replacements. "Type my words: As I speak" shows words while
you talk; the default waits for the whole sentence, which is more precise.

**Settings, General, Install** copies Voxrilo to your account and adds it to the Start menu.
Remove it under Windows Settings, Apps. Settings are stored in
`%LOCALAPPDATA%\Voxrilo\config.toml`.

## Build

Needs Rust, Visual Studio 2022 Build Tools with the C++ workload and its CMake
component, the [Vulkan SDK](https://vulkan.lunarg.com/sdk/home), and a POSIX shell such as
Git Bash for the fetch script. Without the SDK, add `--no-default-features` to build a
version that uses the processor only.

```sh
sh scripts/fetch-whisper.sh
cargo build --release        # target/release/voxrilo.exe
cargo test --workspace
```

To try it without a microphone, play a 16-bit WAV file instead:

```sh
target/release/voxrilo.exe --fixture third_party/whisper.cpp/samples/jfk.wav
```

The end-to-end test takes over the keyboard focus for about two minutes:

```sh
cargo test --release -p voxrilo --test end_to_end -- --ignored --nocapture --test-threads 1
```

## Privacy

- The microphone is open only during a session, and the indicator is visible for all of it.
- Audio and text stay in memory. Neither is written to disk or to any log.
- The only network access is the model download, after you agree to it.
- Voxrilo is told about its own shortcut only. It cannot see other keystrokes.

More in [docs/SECURITY.md](docs/SECURITY.md). A license for Voxrilo itself has not been chosen yet.

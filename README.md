<p align="center">
  <a href="https://makogai.github.io/voxrilo/"><img src="docs/assets/social.png" alt="Voxrilo. Your voice. Anywhere." width="820"></a>
</p>

<p align="center">
  <b>Press a shortcut, speak, and the text appears at your cursor. In any app.</b><br>
  Speech is recognized on your own computer. Nothing is sent anywhere.
</p>

<p align="center">
  <a href="https://makogai.github.io/voxrilo/">Website</a> ·
  <a href="#download">Download</a> ·
  <a href="#build">Build</a> ·
  <a href="docs/PLATFORM-SUPPORT.md">What is tested</a>
</p>

<p align="center">
  <a href="https://github.com/Makogai/voxrilo/actions/workflows/ci.yml"><img src="https://github.com/Makogai/voxrilo/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/Makogai/voxrilo/releases/latest"><img src="https://img.shields.io/github/v/release/Makogai/voxrilo?color=ff5b2e&label=release" alt="Latest release"></a>
</p>

## Download

| System | File |
|---|---|
| Windows 11, 64-bit | [Voxrilo-windows-x64.zip](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-windows-x64.zip) |
| Linux, 64-bit | [AppImage](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-linux-x86_64.AppImage), [.deb](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-linux-x86_64.deb) or [.tar.gz](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-linux-x86_64.tar.gz) |
| macOS | Coming soon |

- **Windows:** unpack it and start Voxrilo. The program is not signed yet, so Windows may
  warn about an unknown publisher: choose More info, then Run anyway.
- **Linux:** Ubuntu 22.04, Debian 12 or newer. Allow the AppImage to run (`chmod +x`) and
  start it. Best on X11; support for Wayland is new and
  [not tested on a real desktop yet](docs/PLATFORM-SUPPORT.md).

The first start checks your microphone, downloads a speech model (60 to 875 MB, your
choice) and lets you try it.

## Use

1. Click into any text field.
2. Tap the shortcut and speak. Or hold it while you speak.
3. Stop talking. The text appears.

`Esc` cancels. The icon in the tray shows the shortcut, turns
orange while the microphone is on, and opens the settings.

<picture>
  <source srcset="docs/assets/recognition-dark.png" media="(prefers-color-scheme: dark)">
  <img src="docs/assets/recognition-light.png" alt="Settings, Recognition page" width="820">
</picture>

- **100 languages**, or automatic detection
- **When you finish** for precision, or **as you speak** to see the words come
- **Three speech models**, from quick to accurate, on the processor or the graphics card
- **Replacements**, such as `get hub = GitHub`
- **Light and dark**, soft sounds, full keyboard use

Speed and accuracy, with how they were measured: [docs/PERFORMANCE.md](docs/PERFORMANCE.md).

## Privacy

- The microphone is open only during a session, and the indicator is visible for all of it.
- Audio and text stay in memory. Neither is written to disk or to a log.
- The only network access is the model download, after you agree to it.
- The system tells Voxrilo about its own shortcut only, not about other keystrokes.
- It never types into password fields. If you switch windows before the text is ready, it
  offers the text on a card instead.

More in [docs/SECURITY.md](docs/SECURITY.md).

## Build

Needs [Rust](https://rustup.rs), CMake and a C++ compiler.

| System | Also needed |
|---|---|
| Windows | Visual Studio 2022 Build Tools (C++), [Vulkan SDK](https://vulkan.lunarg.com/sdk/home), Git Bash for the script |
| Linux | `libasound2-dev`, and `glslc` with the Vulkan headers from the [Vulkan SDK](https://vulkan.lunarg.com/sdk/home) in `VULKAN_SDK` |

```sh
sh scripts/fetch-whisper.sh
cargo build --release
cargo test --workspace
```

`--no-default-features` builds a version that uses the processor only and needs no Vulkan SDK.

The code is one small program in Rust, with [whisper.cpp](https://github.com/ggml-org/whisper.cpp)
for recognition and the system's own windows and controls. No browser inside.
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains the parts.

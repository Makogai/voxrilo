<p align="center">
  <a href="https://makogai.github.io/voxrilo/"><img src="docs/assets/social.png" alt="Voxrilo. Your voice. Anywhere." width="820"></a>
</p>

<p align="center">
  <b>Press a shortcut, speak, and the text appears at your cursor. In any app.</b><br>
  Fast, free dictation that runs on your own computer. No cloud, no account.
</p>

<p align="center">
  <a href="https://github.com/Makogai/voxrilo/releases/latest"><img src="https://img.shields.io/github/v/release/Makogai/voxrilo?color=ff5b2e&label=version" alt="Latest version"></a>
  <a href="https://github.com/Makogai/voxrilo/releases"><img src="https://img.shields.io/github/downloads/Makogai/voxrilo/total?color=ff5b2e&label=downloads" alt="Downloads"></a>
  <a href="https://github.com/Makogai/voxrilo/actions/workflows/ci.yml"><img src="https://github.com/Makogai/voxrilo/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/Makogai/voxrilo/actions/workflows/linux.yml"><img src="https://github.com/Makogai/voxrilo/actions/workflows/linux.yml/badge.svg?branch=main" alt="Linux"></a>
</p>

<p align="center">
  <a href="https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-Setup.exe"><img src="docs/assets/get-windows.svg" alt="Download for Windows" height="64"></a>&nbsp;
  <a href="https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-linux-x86_64.AppImage"><img src="docs/assets/get-linux.svg" alt="Download for Linux" height="64"></a>&nbsp;
  <a href="https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-macos-arm64.zip"><img src="docs/assets/get-macos.svg" alt="Download for macOS" height="64"></a>
</p>

<p align="center">
  <a href="https://makogai.github.io/voxrilo/">Website</a> ·
  <a href="https://github.com/Makogai/voxrilo/releases">All versions</a> ·
  <a href="docs/PLATFORM-SUPPORT.md">What is tested</a> ·
  <a href="https://github.com/Makogai/voxrilo/issues">Report a problem</a>
</p>

<br>

<p align="center">
  <picture>
    <source srcset="docs/assets/recognition-dark.png" media="(prefers-color-scheme: dark)">
    <img src="docs/assets/recognition-light.png" alt="Voxrilo settings, Recognition page" width="820">
  </picture>
</p>

## Features

| Feature | What you get |
|---|---|
| **Works in any app** | Types where your cursor is: mail, chat, documents, code |
| **Private** | Speech is recognized on your computer. Audio and text are never saved |
| **Fast** | A sentence takes about 0.1 s on a graphics card and under a second on the processor |
| **100 languages** | Pick yours, or let Voxrilo detect it |
| **Your way** | Tap or hold the shortcut. Get the text when you finish, or as you speak |
| **Your words** | Replacements, such as `get hub = GitHub` |
| **Small** | A 5.5 MB installer. Rests at about 20 MB of memory |

## Download

| System | File | Size |
|---|---|---|
| **Windows 11**, 64-bit | [Installer (.exe)](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-Setup.exe) | 5.5 MB |
| | [Without installing (.zip)](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-windows-x64.zip) | 14 MB |
| **Linux**, 64-bit | [AppImage](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-linux-x86_64.AppImage) | 14 MB |
| | [Debian, Ubuntu (.deb)](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-linux-x86_64.deb) | 8 MB |
| | [Archive (.tar.gz)](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-linux-x86_64.tar.gz) | 16 MB |
| **macOS 13** or newer, Apple silicon | [App (.zip)](https://github.com/Makogai/voxrilo/releases/latest/download/Voxrilo-macos-arm64.zip) | 2.6 MB |

The first start checks your microphone, downloads a speech model (60 to 875 MB, your
choice) and lets you try it.

<details>
<summary><b>Windows says the publisher is unknown</b></summary>

Voxrilo is not signed yet. Choose **More info**, then **Run anyway**. `SHA256SUMS` on the
[release page](https://github.com/Makogai/voxrilo/releases/latest) lets you check the file.
</details>

<details>
<summary><b>Starting it on macOS</b></summary>

Open the zip and move Voxrilo to Applications. It is not signed by a registered developer
yet, so macOS stops the first start. Then open **System Settings**, **Privacy & Security**,
and choose **Open Anyway**. Voxrilo asks for the microphone, and for Accessibility so that it
can type into other apps.
</details>

<details>
<summary><b>Starting it on Linux</b></summary>

Needs Ubuntu 22.04, Debian 12 or newer. Allow the AppImage to run (`chmod +x`) and start it.
Best on X11. Support for Wayland is new and
[not tested on a real desktop yet](docs/PLATFORM-SUPPORT.md#linux).
</details>

## Use

1. Click into any text field.
2. Tap <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>D</kbd> and speak. Or hold it while you speak.
3. Stop talking. The text appears.

<kbd>Esc</kbd> cancels. The icon in the tray shows the shortcut, turns orange while the
microphone is on, and opens the settings.

## Speech models

| Model | Download | Words wrong, English | Graphics card | Processor |
|---|---|---|---|---|
| **Fast** | 60 MB | 14% | | 0.3 s |
| **Balanced** | 265 MB | 9% | 0.1 s | 0.8 s |
| **Accurate** | 875 MB | 4% | 0.1 s | several seconds |

Typical times for 12 sentences of 4 to 17 seconds on one computer with a Ryzen 5 8400F and an
RTX 4080. Other languages differ. [All measurements](docs/PERFORMANCE.md)

## Privacy

- The microphone is open only while the indicator is visible, or while you test it in the settings.
- Audio and text stay in memory. Neither is written to disk or to a log.
- The only network access is the model download, after you agree to it.
- The system tells Voxrilo about its own shortcut only, not about other keystrokes.
- It never types into password fields. If you switch windows before the text is ready, or no
  text field is selected, it offers the text on a card instead.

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

One small program in Rust, with [whisper.cpp](https://github.com/ggml-org/whisper.cpp) for
recognition and the system's own windows and controls. No browser inside.
[How it is built](docs/ARCHITECTURE.md) · [What comes next](docs/ROADMAP.md)

# Platform support

| Platform | State |
|---|---|
| Windows 11, x64 | Works. Tested on one computer. |
| Windows 10, x64 | Not tested |
| Linux on X11, x86-64 | Works. Tested automatically on a small Xfce desktop, not yet with GNOME or KDE. |
| Linux on Wayland, x86-64 | Written, but tested only against a stand-in for the desktop's permission service. Expect rough edges. |
| macOS 13 or newer, Apple silicon | New. Tested automatically on virtual Macs with macOS 15 and 26. On a real one with macOS 27, only the start and recognition are tested. |
| macOS on Intel | Not supported |

| Hardware | State |
|---|---|
| Processor, x64 | Needs AVX2, which nearly every PC since 2015 has |
| Dedicated graphics card, over Vulkan | Works on an NVIDIA RTX 4080 with Windows. AMD, Intel and Linux not tested. |
| Apple graphics chip, over Metal | Works. The Fast model took about 0.15 s for 11 s of speech on an Apple M2 Pro. |
| Integrated graphics, or no card | Uses the processor |

## On every system

- Apps that do not describe their text field are refused unless "When a field can't be
  checked" is changed, because a password field could not be recognized. The text is
  offered on a card.
- Without a text field in focus, the words are offered on a card. Typing along starts as
  soon as a text field in the same window gets the focus. Apps that draw everything
  themselves, such as games, may not reveal that they take no text. What was said is then
  still under "Show last text" in the menu.
- While typing along, words are never corrected afterwards.

## Windows

- Apps that run as administrator cannot be typed into. The text is offered for copying.
- Typed so far: a standard Windows text field, by the end-to-end tests.
- The buttons on the message card work with the mouse only.

## Linux

- Needs glibc 2.35 or newer, as in Ubuntu 22.04 or Debian 12.
- Typed so far: GTK 3, GTK 4 and Qt 5 fields, by the end-to-end tests.
- On Wayland the desktop asks whether Voxrilo may use a shortcut and type. Without the
  portals for that, bind a key to `voxrilo --toggle` in your desktop settings; the text is
  then offered for copying.
- The tray icon needs a desktop that shows such icons. GNOME needs an extension for it.
  Starting Voxrilo again opens the settings.
- Screen readers cannot read the settings window yet.
- Not tested: a real microphone, audible sounds, sleep, dead keys, Flatpak and Snap apps.

## macOS

- macOS asks for two permissions: the microphone, and Accessibility for typing into other
  apps. Without the second one, the text is offered on a card.
- Voxrilo is not signed by a registered developer yet. macOS therefore has to be told once
  to open it, and may ask for the typing permission again after an update.
- Typed so far: macOS text fields and TextEdit, by the end-to-end tests.
- The very first dictation takes long, 18 to 34 s on the virtual Macs, while macOS prepares
  the graphics code. Choosing a model in setup does this ahead of time.
- After a dictation it used 46 MB of memory on macOS 15 and 99 MB on macOS 26. The target
  is 50 MB.
- Not tested: a real microphone and its permission, more than one screen, sleep, start at
  login.

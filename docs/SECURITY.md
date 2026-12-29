# Security and privacy

| Risk | Measure |
|---|---|
| Typing into the wrong place | Window and field are checked again right before typing |
| Dictating into a password field | The accessibility service says which fields are for passwords, at the start and again right before typing; the session ends and the audio is discarded |
| Dictated text running commands | Enter, Tab and other control characters are never typed |
| Seeing unrelated keystrokes | The system reports only our shortcut (`RegisterHotKey` on Windows, `XGrabKey` or the shortcuts portal on Linux, `RegisterEventHotKey` on macOS). Key state is read only while it is held, and just before typing |
| Hidden recording | One thread owns the stream and ends with the session. The tray icon and overlay show it. Sleep cancels it |
| Tampered model | HTTPS, fixed revision, exact size and SHA-256. A file gets its final name only after all checks pass |
| Oversized download | Reading stops one byte past the expected size |
| Text in logs | The optional trace holds fixed step names and times only |

Model files are parsed by whisper.cpp, which is C++. The checksum is what protects
that parser from hostile input. It is checked at download, not on each start, so
another program running as the same user could replace the file afterwards.

Not done yet: code signing, signed updates, dependency scanning in CI.

## Installing

On Windows, the installer and the Install button copy the program to `%LOCALAPPDATA%\Programs\Voxrilo`, adds a Start menu shortcut
and an entry under `HKCU\...\Uninstall\Voxrilo`. It needs no administrator rights.
Uninstalling removes these and asks before deleting settings and models. The program is not
signed yet, so Windows may warn about an unknown publisher.

On macOS you move the app to the Applications folder yourself.

On Linux it copies the program to `~/.local`. `voxrilo --uninstall` removes only those files.

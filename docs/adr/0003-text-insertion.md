# ADR 3: Typing with Unicode input after checking the field

Status: accepted

Text is sent with one `SendInput` call of Unicode key events. This works at the caret,
replaces a selection as typing would, and leaves the clipboard alone.

Before typing, all of these must hold:

1. The same window and control have the focus as at the start of the session.
2. The app is not running with higher rights than Voxrilo. Windows would drop the input silently.
3. UI Automation reports the same element, and it is not a password field.
4. Ctrl, Alt, Shift and Win are up, or the letters would act as commands.

If any check fails, or the app does not answer within 1.2 seconds, nothing is typed and the text
is offered in a card. `type_into_unverified_fields = true` relaxes only the unanswered case.

Line breaks become spaces and control characters are dropped. A typed Enter could send
a message or run a command.

Known limits:

- If the focus is on something that takes no text, such as the desktop, the input is
  lost. The text can still be shown again from the tray menu.
- There is a gap of well under a millisecond between the last check and the typing.
- `SendInput` confirms that Windows accepted the input, not that the app used it.

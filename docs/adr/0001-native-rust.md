# ADR 1: Native Rust instead of a webview

Status: accepted

Voxrilo is idle almost all of the time, so its idle memory and wake-ups matter more than
the convenience of web UI. The resident process is Rust with Win32. The overlay is drawn in
software into a layered window: it is a few rounded shapes and one line of text, and
this avoids keeping Direct2D and a GPU device loaded.

Consequences:

- Each system needs its own UI code.
- Drawn content is invisible to screen readers. The overlay's window title carries
  the same text, but the buttons of the result card cannot be reached by keyboard or
  screen reader yet. The tray menu offers copying the last text as an alternative.

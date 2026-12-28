"""Uses the real program like a person, with recorded speech.

Usage: session.sh python3 end_to_end.py PROGRAM MODEL_FILE RECORDING [NAME...]
Runs the tests with these names, or all. See session.sh for the desktop.
"""
import json
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROGRAM, MODEL, SPEECH = (Path(p).resolve() for p in sys.argv[1:4])
WORK = Path(os.environ["HOME"])
SHORTCUT = "ctrl+shift+F11"
# What is spoken contains "fellow Americans"; this stands in for other languages.
SPECIAL = "čšćžđ ČŠĆŽĐ 😀🇷🇸 €„“"
CONFIG = f"""model = "fast"
shortcut = "Ctrl+Shift+F11"
language = "en"
trailing_space = false
sounds = false
[[replacements]]
say = "fellow Americans"
write = "{SPECIAL}"
"""


def run(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def wait(what, condition, limit=20.0):
    until = time.monotonic() + limit
    while True:
        value = condition()
        if value:
            return value
        assert time.monotonic() < until, f"waited in vain: {what}"
        time.sleep(0.01)


def press(keys):
    run("xdotool", "key", "--clearmodifiers", keys)


def window_of(process, name):
    """The visible window of a process, or None."""
    search = ["xdotool", "search", "--onlyvisible", "--name", name]
    for window in subprocess.run(search, capture_output=True, text=True).stdout.split():
        owner = ["xdotool", "getwindowpid", window]
        if subprocess.run(owner, capture_output=True, text=True).stdout.strip() == str(process.pid):
            return window
    return None


class Field:
    """An app with a text field and a password field."""

    def __init__(self, toolkit):
        self.output = WORK / f"field-{toolkit}-{time.monotonic_ns()}.json"
        variables = dict(os.environ, QT_ACCESSIBILITY="1", QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1")
        command = [sys.executable, HERE / "field.py", toolkit, self.output]
        self.process = subprocess.Popen(command, env=variables, stderr=subprocess.DEVNULL)
        wait("a window", self.output.exists)
        self.window = wait("the window", lambda: window_of(self.process, f"^Field {toolkit}$"))
        self.focus()

    def focus(self, field="text"):
        run("xdotool", "windowactivate", "--sync", self.window)
        press("alt+t" if field == "text" else "alt+p")
        time.sleep(0.2)

    def text(self, field="text"):
        return json.loads(self.output.read_text(encoding="utf-8"))[field]

    def clear(self):
        press("ctrl+a")
        press("BackSpace")
        wait("an empty field", lambda: not self.text())

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.kill()
        self.process.wait()


class Voxrilo:
    def __init__(self, config=CONFIG, recording=SPEECH, folder=None):
        self.folder = folder or WORK / f"voxrilo-{time.monotonic_ns()}"
        (self.folder / "models").mkdir(parents=True, exist_ok=True)
        link = self.folder / "models" / MODEL.name
        if not link.exists():
            link.symlink_to(MODEL)
        if config:
            (self.folder / "config.toml").write_text(config, encoding="utf-8")
        self.trace = self.folder / "trace.txt"
        command = [PROGRAM, "--fixture", recording, "--trace", self.trace]
        if folder is None:
            command += ["--data-dir", self.folder]
        self.process = subprocess.Popen(command)
        self.wait_for("ready")
        # The first question to the accessibility bus starts it.
        time.sleep(1)

    def steps(self):
        lines = self.trace.read_text().splitlines() if self.trace.exists() else []
        return [(int(at), step) for at, step in (l.split("\t") for l in lines if "\t" in l)]

    def count(self, name):
        return sum(step == name for _, step in self.steps())

    def wait_for(self, step, times=1):
        wait(f"{step} in {self.steps()}", lambda: self.count(step) >= times)

    def dictate(self, seconds=4.0):
        before = self.count("listening")
        press(SHORTCUT)
        self.wait_for("listening", before + 1)
        time.sleep(seconds)
        press(SHORTCUT)

    def window(self):
        return wait("the window", lambda: window_of(self.process, "^Voxrilo$"))

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.terminate()
        self.process.wait(10)


def text_arrives_once(toolkit):
    with Voxrilo() as app, Field(toolkit) as field:
        for number in range(1, 3):
            press("bracketleft")
            app.dictate()
            app.wait_for("inserted", number)
            wait("the end of the text", lambda: SPECIAL in field.text(), 3)
            time.sleep(0.3)
            press("bracketright")
            time.sleep(0.2)
            text = field.text()
            print(f"    {text}")
            assert re.fullmatch(r"\[And so,? my [^\[\]]+\]", text), text
            assert text.count(SPECIAL) == 1, text
            field.clear()
        report(app.steps())


def test_gtk3():
    text_arrives_once("gtk3")


def test_gtk4():
    text_arrives_once("gtk4")


def test_qt5():
    text_arrives_once("qt5")


def test_password_is_refused():
    for toolkit in ("gtk3", "gtk4", "qt5"):
        with Voxrilo() as app, Field(toolkit) as field:
            field.focus("password")
            press(SHORTCUT)
            time.sleep(3)
            assert field.text("password") == "", toolkit
            assert app.count("recognized") == 0, toolkit


def test_changed_focus_types_nothing():
    with Voxrilo() as app, Field("gtk3") as field, Field("gtk3") as other:
        field.focus()
        app.dictate()
        other.focus()
        app.wait_for("not-inserted")
        time.sleep(0.3)
        assert (field.text(), other.text()) == ("", "")
        # The same window, but another field of it.
        field.focus()
        app.dictate()
        field.focus("password")
        app.wait_for("not-inserted", 2)
        time.sleep(0.3)
        assert (field.text(), field.text("password")) == ("", "")


def test_escape_discards():
    with Voxrilo() as app, Field("gtk3") as field:
        press(SHORTCUT)
        app.wait_for("listening")
        time.sleep(0.5)
        press("Escape")
        time.sleep(1)
        assert (field.text(), app.count("recognized")) == ("", 0)


def test_keyboard_is_given_back():
    before = run("xmodmap", "-pke")
    with Voxrilo() as app, Field("gtk3"):
        app.dictate()
        app.wait_for("inserted")
        assert run("xmodmap", "-pke") != before, "nothing was lent"
        time.sleep(4)
        assert run("xmodmap", "-pke") == before


def test_words_appear_while_speaking():
    with Voxrilo('typing = "as-i-speak"\n' + CONFIG) as app, Field("gtk3") as field:
        press(SHORTCUT)
        app.wait_for("typed", 2)
        assert app.count("stop") == 0, "typed only after the end"
        app.wait_for("inserted")
        time.sleep(0.3)
        print(f"    {field.text()}")
        assert field.text().count("ask not what your country") == 1


def test_second_start_and_toggle():
    data = Path(os.environ["XDG_DATA_HOME"]) / "voxrilo"
    with Voxrilo(folder=data) as app, Field("gtk3") as field:
        assert subprocess.run([PROGRAM, "--toggle"], timeout=5).returncode == 0
        app.wait_for("listening")
        time.sleep(4)
        assert subprocess.run([PROGRAM, "--toggle"], timeout=5).returncode == 0
        app.wait_for("inserted")
        time.sleep(0.3)
        assert field.text().count(SPECIAL) == 1
        assert subprocess.run([PROGRAM], timeout=5).returncode == 0
        app.window()


def test_settings_by_keyboard():
    data = Path(os.environ["XDG_DATA_HOME"]) / "voxrilo"
    with Voxrilo(folder=data) as app:
        subprocess.run([PROGRAM], timeout=5, check=True)
        window = app.window()
        run("xdotool", "windowactivate", "--sync", window)
        # The fifth page is about text; its first switch is punctuation.
        for _ in range(4):
            press("Down")
        press("space")
        time.sleep(0.3)
        for _ in range(12):
            press("Tab")
            press("space")
            time.sleep(0.2)
            if "punctuation = false" in (data / "config.toml").read_text(encoding="utf-8"):
                break
        else:
            raise AssertionError("the switch was not reached")
        press("Escape")
        time.sleep(0.5)
        assert not window_of(app.process, "^Voxrilo$")


def test_setup_ends_with_a_first_dictation():
    # Without settings, the setup opens by itself.
    with Voxrilo(config=None) as app:
        window = app.window()
        run("xdotool", "windowactivate", "--sync", window)
        time.sleep(0.5)
        for _ in range(2):
            click_last_button(window)
            time.sleep(0.5)
        press("ctrl+alt+d")
        app.wait_for("listening")
        time.sleep(4)
        press("ctrl+alt+d")
        app.wait_for("inserted")
        time.sleep(0.3)
        press("ctrl+a")
        press("ctrl+c")
        time.sleep(0.3)
        text = run("xclip", "-selection", "clipboard", "-o")
        print(f"    {text}")
        assert text.lower().count("my fellow americans") == 1, text


def click_last_button(window):
    """The one that leads on is at the bottom right."""
    lines = run("xdotool", "getwindowgeometry", "--shell", window).split()
    size = dict(line.split("=") for line in lines)
    click(window, int(size["WIDTH"]) - 100, int(size["HEIGHT"]) - 54)


def click(window, x, y):
    run("xdotool", "mousemove", "--window", window, str(x), str(y), "click", "1")


def test_ending_politely():
    app = Voxrilo()
    app.process.send_signal(signal.SIGTERM)
    assert app.process.wait(5) == 0


def report(steps):
    pairs = [
        ("shortcut", "indicator"),
        ("shortcut", "listening"),
        ("stop", "recorded"),
        ("recorded", "recognized"),
        ("recognized", "inserted"),
    ]
    print(f"    started in {steps[0][0] / 1000:.0f} ms")
    for start, end in pairs:
        spans, since = [], None
        for at, step in steps:
            if step == start:
                since = at
            elif step == end and since is not None:
                spans.append(f"{(at - since) / 1000:.1f}")
                since = None
        print(f"    {start} -> {end}: {', '.join(spans)} ms")


def main():
    wanted = sys.argv[4:]
    tests = {n[5:]: t for n, t in globals().items() if n.startswith("test_")}
    failed = []
    for name in wanted or tests:
        print(name, flush=True)
        try:
            tests[name]()
        except (AssertionError, subprocess.SubprocessError) as problem:
            failed.append(name)
            print(f"    FAILED: {problem}", flush=True)
            if folder := os.environ.get("SCREENSHOTS"):
                subprocess.run(["import", "-window", "root", f"{folder}/failed-{name}.png"])
    print(f"{len(wanted or tests) - len(failed)} passed, {len(failed)} failed")
    sys.exit(bool(failed))


main()

"""Uses the real program like a person, with recorded speech.

Usage: session.sh python3 end_to_end.py PROGRAM MODEL_FILE RECORDING [NAME...]
Runs the tests with these names, or all. See session.sh for the desktop.
"""
import json
import os
import pty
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


def wait(what, condition, limit=20.0, state=lambda: ""):
    until = time.monotonic() + limit
    while True:
        value = condition()
        if value:
            return value
        assert time.monotonic() < until, f"waited in vain: {what} {state()}"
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
        self.focus()
        press("ctrl+a")
        press("BackSpace")
        wait("an empty field", lambda: not self.text())

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.kill()
        self.process.wait()


class Voxrilo:
    def __init__(self, config=CONFIG, recording=SPEECH, folder=None, **variables):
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
        self.process = subprocess.Popen(command, env=dict(os.environ, **variables))
        self.wait_for("ready")
        # The first question to the accessibility bus starts it.
        time.sleep(1)

    def steps(self):
        lines = self.trace.read_text().splitlines() if self.trace.exists() else []
        return [(int(at), step) for at, step in (l.split("\t") for l in lines if "\t" in l)]

    def count(self, name):
        return sum(step == name for _, step in self.steps())

    def wait_for(self, step, times=1):
        wait(step, lambda: self.count(step) >= times, state=lambda: f"in {self.steps()}")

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

    def __exit__(self, problem, *_):
        if problem and (folder := os.environ.get("SCREENSHOTS")):
            name = f"{folder}/failed-{time.monotonic_ns()}.png"
            subprocess.run(["import", "-window", "root", name])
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
        # As late as possible: the text is about to be ready.
        for times in (3, 4, 5):
            field.focus()
            app.dictate()
            app.wait_for("recorded", times)
            press("alt+p")
            wait("an end", lambda: app.count("inserted") + app.count("not-inserted") == times)
            time.sleep(0.3)
            assert field.text("password") == ""
            field.clear()


def test_words_survive_without_a_text_field():
    for toolkit in ("gtk3", "gtk4", "qt5"):
        with Voxrilo('typing = "as-i-speak"\n' + CONFIG) as app, Field(toolkit) as field:
            field.focus("password")
            press("Tab")
            press(SHORTCUT)
            app.wait_for("not-inserted")
            assert app.count("typed") == 0, toolkit
            field.focus()
            app.wait_for("typed")
            time.sleep(3)
            press(SHORTCUT)
            # Nothing is left to insert if every word was typed already.
            app.wait_for("recognized")
            time.sleep(0.5)
            assert field.text().startswith("And so"), (toolkit, field.text())
            assert field.text().count(SPECIAL) == 1, (toolkit, field.text())
            print(f"    {field.text()}")


def test_the_indicator_is_on_every_screen():
    halves = {"left": "720/190x900/238+0+0", "right": "720/190x900/238+720+0"}
    for name, place in halves.items():
        run("xrandr", "--setmonitor", name, place, "none")
    try:
        with Voxrilo() as app, Field("gtk3") as field:
            def shown():
                search = ["xdotool", "search", "--onlyvisible", "--class", "^voxrilo$"]
                found = subprocess.run(search, capture_output=True, text=True).stdout.split()
                ask = ["xdotool", "getwindowgeometry", "--shell"]
                answers = [subprocess.run([*ask, w], capture_output=True, text=True) for w in found]
                # A window may close between the two questions.
                return [a.stdout for a in answers if a.returncode == 0]

            press(SHORTCUT)
            app.wait_for("listening")
            time.sleep(1)
            places = [dict(l.split("=") for l in g.split()) for g in shown()]
            middles = sorted(int(p["X"]) + int(p["WIDTH"]) // 2 for p in places)
            assert len(middles) == 2, places
            assert abs(middles[0] - 360) < 3 and abs(middles[1] - 1080) < 3, places
            # Until the expected words were spoken.
            time.sleep(3)
            press(SHORTCUT)
            app.wait_for("inserted")
            wait("no indicator", lambda: not shown(), 3)
            assert field.text().count(SPECIAL) == 1, field.text()
    finally:
        for name in halves:
            run("xrandr", "--delmonitor", name)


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
        # The Fast model mishears a word when it gets the speech in parts.
        assert field.text().count("country can do for you") == 1, field.text()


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
        # The fifth of nine pages is about text; its first switch is punctuation.
        for _ in range(4):
            press("Down")
        press("space")
        for _ in range(5):
            press("Tab")
        press("space")
        config = data / "config.toml"
        wait("the switch", lambda: "punctuation = false" in config.read_text("utf-8"), 3)
        # Three switches further is the box for replacements.
        for _ in range(3):
            press("Tab")
        press("ctrl+End")
        run("xdotool", "type", "\nnew york = NYC")
        press("shift+Tab")
        wait("the replacement", lambda: "NYC" in config.read_text("utf-8"), 3)
        press("Escape")
        time.sleep(0.5)
        assert not window_of(app.process, "^Voxrilo$")


def test_setup_ends_with_a_first_dictation():
    # Without settings, the setup opens by itself.
    with Voxrilo(config=None) as app:
        window = app.window()
        run("xdotool", "windowactivate", "--sync", window)
        time.sleep(0.5)
        click_last_button(window)
        time.sleep(0.5)
        # The first model is the one that is there already.
        click(window, 300, 160)
        time.sleep(0.5)
        click_last_button(window)
        time.sleep(0.5)
        # Ctrl+Alt+D belongs to this window manager, so this is the next choice.
        press("ctrl+alt+space")
        app.wait_for("listening")
        time.sleep(4)
        press("ctrl+alt+space")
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


def card(words):
    """Whether the overlay says this. xdotool does not know its kind of title."""
    search = ["xdotool", "search", "--onlyvisible", "--class", "voxrilo"]
    windows = subprocess.run(search, capture_output=True, text=True).stdout.split()
    titles = [["xprop", "-id", window, "_NET_WM_NAME"] for window in windows]
    return any(
        re.search(words, subprocess.run(title, capture_output=True, text=True).stdout)
        for title in titles
    )


class Portal:
    """See portal.py."""

    def __init__(self, mode):
        pipes = dict(stdin=subprocess.PIPE, stdout=(WORK / "portal.txt").open("w"))
        command = [sys.executable, HERE / "portal.py", mode]
        self.process = subprocess.Popen(command, text=True, **pipes)
        wait("the portal", lambda: self.told("ready"))

    def told(self, what):
        lines = (WORK / "portal.txt").read_text().splitlines()
        return [entry for entry in map(json.loads, lines) if entry[0] == what]

    def tap(self):
        for direction in ("down", "up"):
            self.process.stdin.write(direction + "\n")
            self.process.stdin.flush()
            time.sleep(0.05)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.kill()
        self.process.wait()


def character(symbol):
    return chr(symbol - 0x1000000 if symbol >= 0x1000000 else symbol)


def test_wayland_types_through_the_portal():
    data = Path(os.environ["XDG_DATA_HOME"]) / "voxrilo"
    for remembered in ("", "remember-me"):
        with Portal("allow") as portal, Voxrilo(folder=data, WAYLAND_DISPLAY="none") as app:
            wait("the shortcut", lambda: portal.told("shortcut"))
            assert portal.told("shortcut") == [["shortcut", "CTRL+SHIFT+F11"]]
            wait("the question", lambda: portal.told("devices"))
            assert portal.told("devices") == [["devices", 1, remembered]]
            with Field("gtk3"):
                portal.tap()
                app.wait_for("listening")
                time.sleep(4)
                portal.tap()
                app.wait_for("inserted")
            keys = portal.told("key")
            text = "".join(character(symbol) for _, symbol, down in keys if down)
            print(f"    {text}")
            assert text.count(SPECIAL) == 1, text
            assert len(keys) == 2 * len(text)
    assert (data / "typing-permission").stat().st_mode & 0o777 == 0o600


def test_wayland_says_what_is_missing():
    data = Path(os.environ["XDG_DATA_HOME"]) / "voxrilo"
    for mode in ("refuse", "missing"):
        with Portal(mode), Voxrilo(folder=data, WAYLAND_DISPLAY="none") as app:
            wait("a message", lambda: card("not allowed|no shortcuts|does not let"))
            # Dictation still works, and offers the text instead of losing it.
            with Field("gtk3") as field:
                subprocess.run([PROGRAM, "--toggle"], timeout=5, check=True)
                app.wait_for("listening")
                time.sleep(4)
                subprocess.run([PROGRAM, "--toggle"], timeout=5, check=True)
                wait("the text", lambda: card("And so"))
                assert field.text() == ""


def test_tray_menu():
    import dbus

    with Voxrilo() as app, Field("gtk3") as field:
        bus = dbus.SessionBus()
        name = f"org.kde.StatusNotifierItem-{app.process.pid}-1"
        wait("the icon", lambda: bus.name_has_owner(name))
        menu = dbus.Interface(bus.get_object(name, "/MenuBar"), "com.canonical.dbusmenu")
        start = time.monotonic()
        menu.AboutToShow(0)
        _, (_, _, entries) = menu.GetLayout(0, -1, dbus.Array([], signature="s"))
        print(f"    menu ready in {(time.monotonic() - start) * 1000:.1f} ms")
        labels = {str(e[1].get("label", "")): int(e[0]) for e in entries}
        press("Shift_L")
        menu.Event(labels["Start dictating"], "clicked", dbus.String(""), dbus.UInt32(0))
        app.wait_for("listening")
        time.sleep(4)
        press(SHORTCUT)
        app.wait_for("inserted")
        time.sleep(0.3)
        assert field.text().count(SPECIAL) == 1


def answer(command, text, variables):
    """Runs a command in a terminal and types an answer."""
    ours, theirs = pty.openpty()
    with subprocess.Popen(command, env=variables, stdin=theirs, stdout=theirs) as process:
        os.write(ours, text.encode())
        assert process.wait(20) == 0
    os.close(ours)
    os.close(theirs)


def test_install_and_remove():
    home = WORK / "installed"
    data = home / ".local/share"
    variables = dict(HOME=str(home), XDG_DATA_HOME=str(data), XDG_CONFIG_HOME=str(home / ".config"))
    program = home / ".local/bin/voxrilo"
    entry = data / "applications/io.github.makogai.Voxrilo.desktop"
    icon = data / "icons/hicolor/scalable/apps/io.github.makogai.Voxrilo.svg"
    program.parent.mkdir(parents=True)
    other = program.with_name("other")
    other.write_text("of the user")
    everything = dict(os.environ, **variables)
    app = Voxrilo(folder=data / "voxrilo", **variables)
    subprocess.run([PROGRAM], env=everything, timeout=5, check=True)
    window = app.window()
    run("xdotool", "windowactivate", "--sync", window)
    time.sleep(0.3)
    click(window, 800, 475)
    wait("the installed copy", lambda: program.exists() and entry.exists() and icon.exists())
    run("desktop-file-validate", str(entry))
    assert app.process.wait(10) == 0
    time.sleep(1)
    assert subprocess.run([program, "--toggle"], env=everything, timeout=5).returncode == 0
    answer([program, "--uninstall"], "k\n", everything)
    assert not any(file.exists() for file in (program, entry, icon))
    assert other.exists() and (data / "voxrilo/config.toml").exists()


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
    print(f"{len(wanted or tests) - len(failed)} passed, {len(failed)} failed")
    sys.exit(bool(failed))


main()

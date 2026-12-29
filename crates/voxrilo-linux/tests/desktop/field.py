"""An app of its own with a text field, a password field and a button.

Usage: field.py gtk3|gtk4|qt5 OUTPUT. Writes both contents to OUTPUT as JSON
whenever they change. Alt+T, Alt+P move the focus to the fields, and Tab from
there to the button.
"""
import json
import os
import sys

toolkit, output = sys.argv[1:]
contents = {"text": "", "password": ""}


def changed(name, text):
    contents[name] = text
    with open(output + ".new", "w", encoding="utf-8") as file:
        json.dump(contents, file)
    os.replace(output + ".new", output)


if toolkit in ("gtk3", "gtk4"):
    import gi

    gi.require_version("Gtk", "3.0" if toolkit == "gtk3" else "4.0")
    from gi.repository import GLib, Gtk

    def fill(window):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        view, text = Gtk.TextView(), Gtk.Entry()
        text.set_size_request(560, -1)
        if toolkit == "gtk3":
            password = Gtk.Entry(visibility=False, input_purpose=Gtk.InputPurpose.PASSWORD)
        else:
            password = Gtk.PasswordEntry()
        for name, entry in (("text", text), ("password", password)):
            entry.connect("changed", lambda e, name=name: changed(name, e.get_text()))
            label = Gtk.Label(label="_" + name.title(), use_underline=True, mnemonic_widget=entry)
            for widget in (label, entry):
                box.append(widget) if toolkit == "gtk4" else box.add(widget)
        button = Gtk.Button(label="Button")
        box.append(button) if toolkit == "gtk4" else box.add(button)
        window.set_child(box) if toolkit == "gtk4" else window.add(box)
        window.set_title("Field " + toolkit)

    if toolkit == "gtk3":
        window = Gtk.Window()
        fill(window)
        window.show_all()
        window.connect("destroy", Gtk.main_quit)
        changed("text", "")
        Gtk.main()
    else:
        app = Gtk.Application(application_id="org.example.Field")

        def start(app):
            window = Gtk.ApplicationWindow(application=app)
            fill(window)
            window.present()
            changed("text", "")

        app.connect("activate", start)
        app.run([])
else:
    from PyQt5.QtWidgets import QApplication, QFormLayout, QLineEdit, QPushButton, QWidget

    app = QApplication([])
    window = QWidget()
    window.setWindowTitle("Field qt5")
    window.setMinimumWidth(560)
    form = QFormLayout(window)
    for name in contents:
        line = QLineEdit()
        if name == "password":
            line.setEchoMode(QLineEdit.Password)
        line.textChanged.connect(lambda text, name=name: changed(name, text))
        form.addRow("&" + name.title(), line)
    form.addRow(QPushButton("Button"))
    window.show()
    changed("text", "")
    app.exec()

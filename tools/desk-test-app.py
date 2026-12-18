#!/usr/bin/env python3
# A test app for tools/check-desk.sh, run only inside its private headless sway.
# Two windows: "Send" (one button, so the check can aim at its window from
# swaymsg), "Fields" (a text field, then a password field) and "Notes" (one
# text field). Prints "clicked" when Send is pressed, "typed <text>" when the
# text field changes, "focus password" when the password field gets the focus
# (after "hello"), "password typed" if anything ever reaches the password
# field, and "notes <text>" when the Notes field changes. "Short" takes three
# characters at most ("short <text>"), "Paste" has one field ("paste <text>").
# With --one TITLE: one empty window with that title, nothing else (an app opened
# from the private desk's Open an app).
import sys

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gtk  # noqa: E402


def say(line):
    print(line, flush=True)


if sys.argv[1:2] == ["--one"]:
    one = Gtk.Window(title=sys.argv[2])
    one.connect("destroy", Gtk.main_quit)
    one.show_all()
    say("ready")
    Gtk.main()
    sys.exit()


send = Gtk.Window(title="Send")
button = Gtk.Button(label="Send")
button.connect("clicked", lambda _b: say("clicked"))
send.add(button)

fields = Gtk.Window(title="Fields")
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
text = Gtk.Entry()
password = Gtk.Entry(visibility=False)


def typed(entry):
    say("typed " + entry.get_text())
    # GTK3 does not move the focus on a Tab from wtype, so the app moves it itself
    if entry.get_text() == "hello":
        password.grab_focus()


text.connect("changed", typed)
password.connect("focus-in-event", lambda *_: say("focus password"))
password.connect("changed", lambda _e: say("password typed"))
box.pack_start(text, False, False, 0)
box.pack_start(password, False, False, 0)
fields.add(box)

notes = Gtk.Window(title="Notes")
note = Gtk.Entry()
note.connect("changed", lambda e: say("notes " + e.get_text()))
notes.add(note)

secret = Gtk.Window(title="Secret")
hidden = Gtk.Entry(visibility=False)
hidden.connect("changed", lambda _e: say("password typed"))
secret.add(hidden)

form = Gtk.Window(title="Form")
form_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
form_text = Gtk.Entry()
form_password = Gtk.Entry(visibility=False)


def form_typed(entry):
    say("form " + entry.get_text())
    if entry.get_text() == "hello":
        form_password.grab_focus()


form_text.connect("changed", form_typed)
form_password.connect("changed", lambda _e: say("password typed"))
form_box.pack_start(form_text, False, False, 0)
form_box.pack_start(form_password, False, False, 0)
form.add(form_box)

short = Gtk.Window(title="Short")
three = Gtk.Entry(max_length=3)
three.connect("changed", lambda e: say("short " + e.get_text()))
short.add(three)

paste = Gtk.Window(title="Paste")
pasted = Gtk.Entry()
pasted.connect("changed", lambda e: say("paste " + e.get_text()))
paste.add(pasted)

for w in (send, fields, notes, secret, form, short, paste):
    w.connect("destroy", Gtk.main_quit)
    w.show_all()
note.grab_focus()
hidden.grab_focus()
form_text.grab_focus()
three.grab_focus()
pasted.grab_focus()
fields.present()
text.grab_focus()
say("ready")
Gtk.main()

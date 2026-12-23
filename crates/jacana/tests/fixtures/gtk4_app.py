# A window with a button that says what the pointer last did to it, and a text field.
import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gtk

RIGHT_BUTTON = 3


def activate(app):
    status = Gtk.Label(label="idle")
    button = Gtk.Button(label="Go")

    pointer = Gtk.GestureClick(button=0)
    # The button's own gesture would take the click otherwise.
    pointer.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)

    def pressed(gesture, count, _x, _y):
        if gesture.get_current_button() == RIGHT_BUTTON:
            status.set_label("right-clicked")
        else:
            status.set_label({1: "clicked", 2: "double-clicked"}.get(count, f"{count} clicks"))

    pointer.connect("pressed", pressed)
    button.add_controller(pointer)

    hover = Gtk.EventControllerMotion()
    hover.connect("enter", lambda *_: status.set_label("hovered"))
    button.add_controller(hover)

    entry = Gtk.Entry()
    entry.connect("changed", lambda changed: status.set_label(changed.get_text()))

    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=20)
    for widget in (button, status, entry):
        box.append(widget)
    window = Gtk.ApplicationWindow(application=app, title="Conformance", child=box)
    window.set_default_size(300, 200)
    window.present()


app = Gtk.Application(application_id="org.jacana.Conformance")
app.connect("activate", activate)
app.run(None)

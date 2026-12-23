# Walks an isolated Linux AT-SPI accessibility bus and prints a `UiSnapshot` JSON object
# on stdout. Expects `AT_SPI_BUS_ADDRESS` in the environment and `width height scale` as argv.
import json
import sys
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi


def node_state(acc):
    try:
        st = acc.get_state_set()
    except Exception:
        return {
            "visible": False,
            "enabled": False,
            "focused": False,
            "hovered": False,
            "pressed": False,
            "checked": None,
            "selected": None,
        }
    visible = st.contains(Atspi.StateType.VISIBLE) and st.contains(Atspi.StateType.SHOWING)
    enabled = st.contains(Atspi.StateType.ENABLED)
    focused = st.contains(Atspi.StateType.FOCUSED)
    pressed = st.contains(Atspi.StateType.PRESSED)
    checked = True if st.contains(Atspi.StateType.CHECKED) else None
    selected = True if st.contains(Atspi.StateType.SELECTED) else None
    return {
        "visible": visible,
        "enabled": enabled,
        "focused": focused,
        "hovered": False,
        "pressed": pressed,
        "checked": checked,
        "selected": selected,
    }


def node_value(acc):
    try:
        txt = acc.get_text_iface()
        if txt is not None:
            count = txt.get_character_count()
            if count > 0:
                return txt.get_text(0, min(count, 256))
    except Exception:
        pass
    return None


def walk(acc, path, scale):
    role = (acc.get_role_name() or "unknown").strip()
    name = (acc.get_name() or "").strip()
    try:
        ext = acc.get_extents(Atspi.CoordType.WINDOW)
        bounds = {
            "x": float(ext.x) / scale,
            "y": float(ext.y) / scale,
            "width": float(max(ext.width, 0)) / scale,
            "height": float(max(ext.height, 0)) / scale,
        }
    except Exception:
        bounds = {"x": 0.0, "y": 0.0, "width": 0.0, "height": 0.0}

    children = []
    try:
        count = acc.get_child_count()
    except Exception:
        count = 0
    for idx in range(count):
        try:
            child = acc.get_child_at_index(idx)
        except Exception:
            child = None
        if child is not None:
            children.append(walk(child, f"{path}-{idx}", scale))

    slug = role.replace(" ", "-")
    return {
        "id": f"{slug}-{path}",
        "role": role,
        "label": name[:120] if name else None,
        "value": node_value(acc),
        "bounds": bounds,
        "state": node_state(acc),
        "style_hint": None,
        "children": children,
    }


def main():
    width = int(sys.argv[1]) if len(sys.argv) > 1 else 0
    height = int(sys.argv[2]) if len(sys.argv) > 2 else 0
    scale = float(sys.argv[3]) if len(sys.argv) > 3 else 1.0
    if scale <= 0.0:
        scale = 1.0

    desktop = Atspi.get_desktop(0)
    app = None
    window = None
    for i in range(desktop.get_child_count()):
        candidate = desktop.get_child_at_index(i)
        if candidate is None:
            continue
        if candidate.get_child_count() > 0:
            app = candidate
            window = candidate.get_child_at_index(0)
            break

    if app is None or window is None:
        sys.stderr.write("no AT-SPI application window found on bus\n")
        sys.exit(2)

    root = walk(window, "0", scale)
    title = (window.get_name() or "").strip() or None
    app_id = (app.get_name() or "linux-app").strip() or "linux-app"
    snapshot = {
        "protocol_version": 1,
        "app_id": app_id,
        "toolkit": "gtk4",
        "title": title,
        "viewport": [width, height],
        "scale_factor": scale,
        "effective_scale_factor": scale,
        "coordinate_space": {"space": "window", "origin": [0.0, 0.0]},
        "timestamp_ms": int(time.time() * 1000),
        "source": "atspi",
        "root": root,
    }
    sys.stdout.write(json.dumps(snapshot))


if __name__ == "__main__":
    main()

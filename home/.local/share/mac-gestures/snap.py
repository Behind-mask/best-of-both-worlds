"""Windows-key + arrow window snapping, with a Snap Assist picker.

Runs inside ~/.local/bin/mac-gestures. Keyboard shortcuts call
~/.local/bin/win-key, which writes the arrow's name into a small pipe.
"""
import os, subprocess, time

from gi.repository import Gtk, Gdk, GdkX11, GLib, Wnck
import cairo
import overview as o

PIPE = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "win-snap.fifo")
REMEMBERED = os.path.expanduser("~/.config/immersive-apps")
MASK = (Wnck.WindowMoveResizeMask.X | Wnck.WindowMoveResizeMask.Y
        | Wnck.WindowMoveResizeMask.WIDTH | Wnck.WindowMoveResizeMask.HEIGHT)

# (place, arrow) -> new place
MOVES = {
    "left": {"free": "L", "max": "L", "L": "restore", "R": "restore",
             "TL": "restore", "BL": "restore", "TR": "TL", "BR": "BL"},
    "right": {"free": "R", "max": "R", "R": "restore", "L": "restore",
              "TR": "restore", "BR": "restore", "TL": "TR", "BL": "BR"},
    "up": {"free": "max", "L": "TL", "R": "TR", "BL": "L", "BR": "R",
           "TL": "max", "TR": "max"},
    "down": {"max": "restore", "L": "BL", "R": "BR", "TL": "L", "TR": "R",
             "BL": "min", "BR": "min", "free": "min"},
}


def screen_size():
    geo = Gdk.Display.get_default().get_monitor(0).get_geometry()
    return geo.width, geo.height


def slots():
    w, h = screen_size()
    a, b = w // 2, h // 2
    return {"L": (0, 0, a, h), "R": (a, 0, w - a, h),
            "TL": (0, 0, a, b), "TR": (a, 0, w - a, b),
            "BL": (0, b, a, h - b), "BR": (a, b, w - a, h - b)}


import ctypes as _C
_X = _C.CDLL("libX11.so.6")
_X.XOpenDisplay.restype = _C.c_void_p
_X.XInternAtom.restype = _C.c_ulong
_X.XInternAtom.argtypes = [_C.c_void_p, _C.c_char_p, _C.c_int]
_X.XGetWindowProperty.argtypes = [_C.c_void_p, _C.c_ulong, _C.c_ulong, _C.c_long, _C.c_long, _C.c_int,
                                  _C.c_ulong, _C.POINTER(_C.c_ulong), _C.POINTER(_C.c_int),
                                  _C.POINTER(_C.c_ulong), _C.POINTER(_C.c_ulong),
                                  _C.POINTER(_C.POINTER(_C.c_long))]
_X.XDeleteProperty.argtypes = [_C.c_void_p, _C.c_ulong, _C.c_ulong]
_X.XFree.argtypes = [_C.c_void_p]
_X.XFlush.argtypes = [_C.c_void_p]
_X.XSync.argtypes = [_C.c_void_p, _C.c_int]
_X.XSetErrorHandler.restype = _C.c_void_p
_X.XSetErrorHandler.argtypes = [_C.c_void_p]
_IGNORE = _C.CFUNCTYPE(_C.c_int, _C.c_void_p, _C.c_void_p)(lambda *_: 0)
_dpy = None


class _quiet:
    """X errors (a window closing meanwhile) must not reach GDK's handler, which would
    end the whole helper: ignore them while we talk to the server."""
    def __enter__(self):
        self.old = _X.XSetErrorHandler(_C.cast(_IGNORE, _C.c_void_p))

    def __exit__(self, *a):
        _X.XSync(_display(), 0)
        _X.XSetErrorHandler(self.old)


def _display():
    """Own X connection for reading window properties (used on the GTK thread only)."""
    global _dpy
    if _dpy is None:
        _dpy = _C.c_void_p(_X.XOpenDisplay(None))
    return _dpy


def prop(win, name):
    """A window's list of numbers for one property (empty if not set). Read directly from
    the X server: starting xprop for this took 10-20 ms per call."""
    d = _display()
    t, f, n, after = _C.c_ulong(), _C.c_int(), _C.c_ulong(), _C.c_ulong()
    data = _C.POINTER(_C.c_long)()
    atom = _X.XInternAtom(d, name.encode(), 1)
    if not atom:
        return []
    with _quiet():
        bad = _X.XGetWindowProperty(d, win.get_xid(), atom, 0, 64, 0, 0, _C.byref(t), _C.byref(f),
                                    _C.byref(n), _C.byref(after), _C.byref(data)) != 0
    if bad or not data:
        return []
    out = [data[i] for i in range(n.value)] if f.value == 32 else []
    _X.XFree(data)
    return out


def remove_prop(win, name):
    d = _display()
    atom = _X.XInternAtom(d, name.encode(), 1)
    if atom:
        with _quiet():
            _X.XDeleteProperty(d, win.get_xid(), atom)


def shadow(win):
    """Invisible border some apps draw around themselves: left, right, top, bottom."""
    return (prop(win, "_GTK_FRAME_EXTENTS") + [0, 0, 0, 0])[:4]


def visible_rect(win):
    x, y, w, h = win.get_geometry()
    l, r, t, b = shadow(win)
    return x + l, y + t, w - l - r, h - t - b


def move(win, rect):
    x, y, w, h = rect
    l, r, t, b = shadow(win)
    x, y, w, h = x - l, y - t, w + l + r, h + t + b
    win.set_geometry(Wnck.WindowGravity.STATIC, MASK, x, y, w, h)


class Snapper:
    def __init__(self, ui):
        self.ui = ui
        self.before = {}            # window -> where it was before snapping
        self.minimized = None       # (window, time) of the last one sent down
        self.assist = None

    def place_of(self, win):
        if win.is_maximized() or prop(win, "_TOPBAR_IMMERSIVE"):
            return "max"
        rect = visible_rect(win)
        for name, slot in slots().items():
            # terminals round their size to whole characters, hence the slack
            if all(abs(p - q) <= 40 for p, q in zip(rect, slot)):
                return name
        return "free"

    def release(self, win):
        """Make a maximized or full-screen-browser window movable."""
        if prop(win, "_TOPBAR_IMMERSIVE"):
            remove_prop(win, "_TOPBAR_IMMERSIVE")
        if win.is_fullscreen():
            win.set_fullscreen(False)
        win.unmaximize()

    def snap(self, win, name):
        self.release(win)
        move(win, slots()[name])
        # some apps put their old size back a moment later: insist once
        GLib.timeout_add(180, lambda: move(win, slots()[name]) and False)

    def maximize(self, win):
        win.maximize()
        wm_class = (win.get_class_instance_name() or "")
        try:
            apps = open(REMEMBERED).read().split()
        except OSError:
            apps = []
        if wm_class in apps:        # browsers go back to their full-screen style
            win.activate(self.ui.now())
            GLib.timeout_add(150, lambda: subprocess.Popen(
                [os.path.expanduser("~/.local/bin/immersive-toggle")]) and False)

    def restore(self, win):
        old = self.before.pop(win.get_xid(), None)
        was_max = win.is_maximized()
        self.release(win)
        if old is None and was_max:
            return                  # the window manager remembers the old size
        if old == "max":
            return self.maximize(win)
        w, h = screen_size()
        rect = old or (int(w * .15), int(h * .12), int(w * .7), int(h * .76))
        move(win, rect)
        GLib.timeout_add(180, lambda: move(win, rect) and False)

    def target(self):
        if self.assist and self.assist.window is not None:
            return self.assist.snapped
        screen = self.ui.screen
        screen.force_update()
        win = screen.get_active_window()
        return win if win and self.ui.ordinary(win) else None

    def press(self, arrow):
        if arrow not in MOVES:
            return
        win = self.target()
        if self.ui.view is not None:
            self.ui.close()
        self.assist = None
        if self.minimized and arrow == "up" and time.monotonic() - self.minimized[1] < 6:
            gone, self.minimized = self.minimized[0], None
            self.ui.screen.force_update()
            if gone in self.ui.screen.get_windows() and gone.is_minimized():
                return gone.unminimize(self.ui.now())
        if win is None:
            return
        here = self.place_of(win)
        new = MOVES[arrow].get(here)
        if new is None:
            return
        if here in ("free", "max") and new in ("L", "R"):
            self.before[win.get_xid()] = "max" if here == "max" else visible_rect(win)
        elif here == "free" and new == "max":
            self.before[win.get_xid()] = visible_rect(win)
        if new == "min":
            self.minimized = (win, time.monotonic())
            win.minimize()
        elif new == "max":
            self.maximize(win)
        elif new == "restore":
            self.restore(win)
        else:
            self.snap(win, new)
            win.activate(self.ui.now())
            if here in ("free", "max") and new in ("L", "R"):
                self.offer(win, "R" if new == "L" else "L")

    def offer(self, snapped, side):
        """Snap Assist: pick a window for the other half."""
        screen = self.ui.screen
        space = screen.get_active_workspace()
        others = [w for w in reversed(screen.get_windows_stacked())
                  if w != snapped and self.ui.ordinary(w) and not w.is_minimized()
                  and w.is_visible_on_workspace(space)][:8]
        if not others:
            return
        self.ui.remember(others)
        self.assist = self.ui.view = Assist(self.ui, self, snapped, others, side)
        self.assist.open()

    def listen(self, touch=None):
        """touch: handles "touch:..." words from touch-gestures (the touchscreen)."""
        if os.path.exists(PIPE):
            os.unlink(PIPE)
        os.mkfifo(PIPE, 0o600)
        # opened for writing too, so it never reports "end of file"
        fd = os.open(PIPE, os.O_RDWR | os.O_NONBLOCK)

        def read(*_):
            words = os.read(fd, 1024).decode(errors="ignore").split()
            keys = [w for w in words if not w.startswith("touch:")][-3:]
            for word in [w for w in words if w.startswith("touch:")] + keys:
                try:
                    if word.startswith("touch:"):
                        if touch:
                            touch(word.split(":")[1:])
                        continue
                    if word in ("tab", "shift-tab"):
                        self.ui.alt_tab(1 if word == "tab" else -1)
                        continue
                    self.press(word)
                except Exception as e:
                    print("snap failed: %r" % e, flush=True)
            return True
        GLib.io_add_watch(fd, GLib.PRIORITY_DEFAULT, GLib.IOCondition.IN, read)


class Assist(o.Screen):
    """Window picker covering the empty half of the screen."""

    def __init__(self, ui, snapper, snapped, others, side):
        super().__init__(ui)
        self.snapper, self.snapped, self.side = snapper, snapped, side
        self.x, self.y, self.width, self.height = slots()[side]
        self.items = o.grid(others, self.width - 90, self.height - 140, 220,
                            self.width / 2, self.height / 2, 24)
        self.window.connect("focus-out-event", lambda *a: GLib.idle_add(self.close) and False)

    def shape_window(self):
        self.window.set_default_size(self.width, self.height)
        self.window.set_size_request(self.width, self.height)
        self.window.move(self.x, self.y)

    def pointed(self):
        for i, (_, (x, y, w, h)) in enumerate(self.items):
            if o.inside((x, y - o.HEAD, w, h + o.HEAD), self.mouse):
                return i

    def render(self, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0.09, 0.09, 0.11, 0.9)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)
        for win, rect in self.items:
            o.card(cr, win, rect, self.owner.cache.get(win.get_xid()))

    def highlight(self, cr):
        i = self.pointed()
        if i is not None:
            o.outline(cr, self.items[i][1])

    def on_click(self, _, e):
        self.mouse = (e.x, e.y)
        i = self.pointed()
        if i is None:
            self.close()
            return True
        win = self.items[i][0]
        self.snapper.before.setdefault(win.get_xid(), "max" if self.snapper.place_of(win) == "max"
                                       else visible_rect(win))

        def fill(ts):
            self.snapper.snap(win, self.side)
            win.activate(ts)
        self.close(fill)
        return True

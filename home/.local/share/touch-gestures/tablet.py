"""Tablet mode for touch-gestures: what changes while the laptop is folded into a tablet or
tent, so it works like an Android tablet rather than a desktop with a touchscreen.

  - apps fill the screen: each app window is maximized (Xfwm then drops its title bar),
    and new ones open that way; small pop-ups, dialogs and on-top windows (Teams' call
    window) are left as they are
  - text and controls are bigger: the screen's DPI goes from 96 to 120 (GTK apps, menus,
    the top bar, the touch keyboard), and the top bar and dock get taller
  - Home: touch-gestures shows the desktop (all windows out of the way) for a swipe up
    from the bottom edge, as Android does

Unfolding puts everything back: the windows it maximized go back to their own size, and
the DPI and bar sizes are what they were. The old values are written to SAVED first, so
if touch-gestures stops while folded they are put back the next time it starts.
"""
import json, os, subprocess

SAVED = os.path.expanduser("~/.cache/bobw/tablet-saved.json")
DPI = 120                      # 1.25 times the usual 96
SMALL = (560, 420)             # windows smaller than this when they open stay as they are
SETTINGS = [                   # (channel, property, type, tablet value)
    ("xsettings", "/Xft/DPI", "int", DPI),
    ("xfce4-panel", "/panels/panel-1/size", "uint", 38),      # top bar
    ("xfce4-panel", "/panels/panel-2/size", "uint", 76),      # dock
]


def xfconf_get(channel, prop):
    try:
        r = subprocess.run(["xfconf-query", "-c", channel, "-p", prop],
                           capture_output=True, text=True, timeout=5)
        return r.stdout.strip() if r.returncode == 0 else None
    except (OSError, subprocess.SubprocessError):
        return None


def xfconf_set(channel, prop, kind, value):
    try:
        subprocess.run(["xfconf-query", "-c", channel, "-p", prop, "-n", "-t", kind,
                        "-s", str(value)], capture_output=True, timeout=5)
    except (OSError, subprocess.SubprocessError):
        pass


class Tablet:
    def __init__(self, log, GLib):
        self.log, self.GLib = log, GLib
        self.on = False
        self.maximized = {}         # xid: size and place before this maximized it
        self.screen = None
        try:
            import gi
            gi.require_version("Wnck", "3.0")
            from gi.repository import Wnck
            self.Wnck = Wnck
            self.screen = Wnck.Screen.get_default()
            self.screen.force_update()
            self.screen.connect("window-opened", self.opened)
            self.screen.connect("active-window-changed", self.activated)
        except (ImportError, ValueError) as e:
            log("tablet mode: no window control (%s)" % e)
        self.put_back_settings()    # left over from a run that stopped while folded

    # ---- settings (DPI, bar sizes)
    def put_back_settings(self):
        try:
            with open(SAVED) as f:
                old = json.load(f)
        except (OSError, ValueError):
            return
        for channel, prop, kind, _value in SETTINGS:
            key = channel + prop
            if key in old and old[key] is not None:
                xfconf_set(channel, prop, kind, old[key])
        os.remove(SAVED)
        self.log("tablet mode: settings put back")

    def tablet_settings(self):
        old = {c + p: xfconf_get(c, p) for c, p, _k, _v in SETTINGS}
        os.makedirs(os.path.dirname(SAVED), exist_ok=True)
        with open(SAVED + ".tmp", "w") as f:
            json.dump(old, f)
        os.replace(SAVED + ".tmp", SAVED)
        for channel, prop, kind, value in SETTINGS:
            xfconf_set(channel, prop, kind, value)

    # ---- windows
    def app_window(self, w, opening=False):
        W = self.Wnck.WindowType
        if w.get_window_type() != W.NORMAL or w.is_skip_tasklist() or w.is_above():
            return False
        if w.get_transient() is not None:
            return False                         # a dialog of another window
        if opening:
            _x, _y, ww, wh = w.get_geometry()
            if ww < SMALL[0] or wh < SMALL[1]:
                return False
        return True

    def fill(self, w):
        if w.is_fullscreen() or w.is_maximized():
            return
        if w.is_minimized():
            return                               # done when it is opened again
        self.maximized[w.get_xid()] = tuple(w.get_geometry())
        w.maximize()

    def opened(self, _screen, w):
        if not self.on:
            return
        xid = w.get_xid()

        def later():                             # once it has its size and type
            for win in self.screen.get_windows():
                if win.get_xid() == xid and self.on and self.app_window(win, True):
                    self.fill(win)
            return False
        self.GLib.timeout_add(250, later)

    def activated(self, _screen, _previous):
        """A window brought back (from minimized, or from the dock) fills the screen too."""
        w = self.screen.get_active_window() if self.on else None
        if w is not None and self.app_window(w, True):
            self.fill(w)

    def home(self):
        """Android's Home: every window out of the way, the desktop and dock showing."""
        if self.screen:
            self.screen.toggle_showing_desktop(True)

    # ---- switching
    def set(self, on):
        if on == self.on:
            return
        self.on = on
        if on:
            self.tablet_settings()
            if self.screen:
                self.screen.force_update()
                for w in self.screen.get_windows():
                    if self.app_window(w):
                        self.fill(w)
            self.log("tablet mode: on (%d window(s) filled the screen)" % len(self.maximized))
        else:
            self.put_back_settings()
            back = []
            if self.screen:
                self.screen.force_update()
                for w in self.screen.get_windows():
                    if w.get_xid() in self.maximized and w.is_maximized():
                        w.unmaximize()
                        back.append((w, self.maximized[w.get_xid()]))
            self.maximized = {}
            n = len(back)

            def sizes():                         # Electron apps pick a size of their own
                M = self.Wnck.WindowMoveResizeMask
                for w, g in back:
                    if not w.is_maximized():
                        w.set_geometry(self.Wnck.WindowGravity.NORTHWEST,
                                       M.X | M.Y | M.WIDTH | M.HEIGHT, *g)
                return False
            if back:
                self.GLib.timeout_add(400, sizes)
            self.log("tablet mode: off (%d window(s) back to their size)" % n)

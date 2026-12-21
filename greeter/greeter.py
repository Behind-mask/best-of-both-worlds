#!/usr/bin/env python3
"""macOS-style login and lock screen for LightDM (Best of Both Worlds).

LightDM runs this as its greeter. The same screen is shown when the screen is
locked (light-locker asks LightDM for a greeter with the lock hint).

  greeter.py              run as the LightDM greeter
  greeter.py --check      start-up self test, used by the wrapper to fall back
  greeter.py --preview [lock|login] [--fullscreen]
                          show it in a normal window with a pretend LightDM
"""
import glob
import json
import math
import os
import subprocess
import sys
import time

import gi
gi.require_version('Gtk', '3.0')
gi.require_version('Gdk', '3.0')
gi.require_version('GdkPixbuf', '2.0')
gi.require_version('PangoCairo', '1.0')
from gi.repository import Gdk, GdkPixbuf, Gio, GLib, Gtk, Pango, PangoCairo  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
# The lock screen picture is chosen in the Wallpaper settings (wallpaper-settings), which
# writes it to /var/lib/bobw-greeter (owned by the user, readable by the login screen).
WALLPAPERS = [os.environ.get('BOBW_GREETER_WALLPAPER', ''), '/var/lib/bobw-greeter/wallpaper.jpg',
              os.path.join(HERE, 'wallpaper.jpg'),
              '/usr/share/backgrounds/xfce/xfce-shapes.svg']
FONT = 'Ubuntu Sans'

CSS = b"""
* { font-family: "Ubuntu Sans", "Lato", sans-serif; }
window, .bg { background: transparent; }
label { color: white; text-shadow: 0 1px 3px rgba(0,0,0,0.35); }
.name { font-size: 17px; font-weight: 600; }
.small-name { font-size: 12px; font-weight: 500; }
.ph { font-size: 13px; color: rgba(255,255,255,0.62); text-shadow: none; }
.hint { font-size: 12px; color: rgba(255,255,255,0.80); }
.status { font-size: 13px; font-weight: 600; }
entry.pw {
  background: rgba(255,255,255,0.20);
  color: white; caret-color: white;
  border: none; border-radius: 999px; box-shadow: none; outline: none;
  min-height: 30px; padding: 0 6px 0 14px;
  font-size: 13px;
}
entry.pw:focus { background: rgba(255,255,255,0.26); box-shadow: none; }
entry.pw image { color: white; -gtk-icon-shadow: none; }
entry.pw selection { background: rgba(255,255,255,0.35); }
button.flat-round {
  background: transparent; border: none; box-shadow: none; padding: 2px;
}
button.flat-round:hover .circle { background: rgba(255,255,255,0.32); }
button.flat-round:active .circle { background: rgba(255,255,255,0.42); }
.circle {
  background: rgba(255,255,255,0.20); border-radius: 999px;
  min-width: 40px; min-height: 40px;
}
.circle image { color: white; }
button.flat-round label { font-size: 12px; font-weight: 500; }
button.user { background: transparent; border: none; box-shadow: none; padding: 6px; border-radius: 12px; }
button.user:hover { background: rgba(255,255,255,0.12); }
"""


# ---------------------------------------------------------------- helpers
def cover_pixbuf(path, w, h):
    """Wallpaper scaled to fill w x h (cropped, never stretched)."""
    try:
        pb = GdkPixbuf.Pixbuf.new_from_file(path)
    except GLib.Error:
        return None
    s = max(w / pb.get_width(), h / pb.get_height())
    sw, sh = max(w, round(pb.get_width() * s)), max(h, round(pb.get_height() * s))
    pb = pb.scale_simple(sw, sh, GdkPixbuf.InterpType.BILINEAR)
    return pb.new_subpixbuf((sw - w) // 2, (sh - h) // 2, w, h)


def load_wallpaper(w, h):
    for p in WALLPAPERS:
        if os.path.exists(p):
            pb = cover_pixbuf(p, w, h)
            if pb:
                return pb
    return None


def symbolic(name, size, rgba=(1, 1, 1, 1)):
    theme = Gtk.IconTheme.get_default()
    info = theme.lookup_icon(name, size, Gtk.IconLookupFlags.FORCE_SIZE)
    if not info:
        return None
    try:
        pb, _ = info.load_symbolic(Gdk.RGBA(*rgba), None, None, None)
        return pb
    except GLib.Error:
        return None


def rounded_rect(cr, x, y, w, h, r):
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 1.5 * math.pi)
    cr.close_path()


class Avatar(Gtk.DrawingArea):
    """Round user picture, or a grey monogram like macOS."""

    def __init__(self, size, name, image=None):
        super().__init__()
        self.size, self.name = size, name or '?'
        self.set_size_request(size, size)
        self.set_halign(Gtk.Align.CENTER)
        self.pb = None
        if image and os.path.isfile(image):
            try:
                pb = GdkPixbuf.Pixbuf.new_from_file(image)
                s = size / min(pb.get_width(), pb.get_height())
                self.pb = pb.scale_simple(max(size, round(pb.get_width() * s)),
                                          max(size, round(pb.get_height() * s)),
                                          GdkPixbuf.InterpType.BILINEAR)
            except GLib.Error:
                self.pb = None
        self.connect('draw', self.on_draw)

    def on_draw(self, _w, cr):
        s = self.size
        cr.arc(s / 2, s / 2, s / 2, 0, 2 * math.pi)
        cr.clip()
        if self.pb:
            Gdk.cairo_set_source_pixbuf(cr, self.pb, (s - self.pb.get_width()) / 2,
                                        (s - self.pb.get_height()) / 2)
            cr.paint()
            return
        import cairo
        g = cairo.LinearGradient(0, 0, 0, s)
        g.add_color_stop_rgb(0, 0.66, 0.68, 0.72)
        g.add_color_stop_rgb(1, 0.46, 0.48, 0.53)
        cr.set_source(g)
        cr.paint()
        initials = ''.join(p[0] for p in self.name.split()[:2]).upper() or '?'
        lay = PangoCairo.create_layout(cr)
        lay.set_font_description(Pango.FontDescription(f'{FONT} Medium {int(s * 0.40)}px'))
        lay.set_text(initials, -1)
        _ink, log = lay.get_pixel_extents()
        cr.set_source_rgb(1, 1, 1)
        cr.move_to((s - log.width) / 2 - log.x, (s - log.height) / 2 - log.y)
        PangoCairo.show_layout(cr, lay)


class StatusIcons(Gtk.DrawingArea):
    """Battery and Wi-Fi, top right (read from UPower / NetworkManager)."""

    def __init__(self):
        super().__init__()
        self.set_size_request(120, 24)
        self.battery = None   # (percent, charging)
        self.wifi = None      # True connected / False / None no Wi-Fi
        self.connect('draw', self.on_draw)
        self.refresh()
        GLib.timeout_add_seconds(30, self.refresh)

    def _prop(self, bus, name, path, iface, prop):
        try:
            v = bus.call_sync(name, path, 'org.freedesktop.DBus.Properties', 'Get',
                              GLib.Variant('(ss)', (iface, prop)), GLib.VariantType('(v)'),
                              Gio.DBusCallFlags.NONE, 800, None)
            return v.unpack()[0]
        except GLib.Error:
            return None

    def refresh(self):
        try:
            bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
        except GLib.Error:
            return True
        up = ('org.freedesktop.UPower', '/org/freedesktop/UPower/devices/DisplayDevice',
              'org.freedesktop.UPower.Device')
        present = self._prop(bus, *up, 'IsPresent')
        if present:
            pct = self._prop(bus, *up, 'Percentage') or 0
            state = self._prop(bus, *up, 'State')
            self.battery = (pct, state in (1, 4))
        nm = ('org.freedesktop.NetworkManager', '/org/freedesktop/NetworkManager',
              'org.freedesktop.NetworkManager')
        if self._prop(bus, *nm, 'WirelessHardwareEnabled') is not None:
            on = self._prop(bus, *nm, 'WirelessEnabled')
            ctype = self._prop(bus, *nm, 'PrimaryConnectionType') or ''
            self.wifi = bool(on) and ctype == '802-11-wireless'
        self.queue_draw()
        return True

    def on_draw(self, w, cr):
        width, h = w.get_allocated_width(), w.get_allocated_height()
        x = width
        cr.set_source_rgba(1, 1, 1, 1)
        if self.battery:
            pct, charging = self.battery
            bw, bh = 25, 12
            x -= bw + 3
            y = (h - bh) / 2
            rounded_rect(cr, x + 0.5, y + 0.5, bw - 1, bh - 1, 3.5)
            cr.set_source_rgba(1, 1, 1, 0.55)
            cr.set_line_width(1)
            cr.stroke()
            cr.rectangle(x + bw + 0.5, y + 4, 1.6, bh - 8)
            cr.fill()
            fill = max(1.5, (bw - 4) * min(pct, 100) / 100)
            rounded_rect(cr, x + 2, y + 2, fill, bh - 4, 1.8)
            if pct <= 10 and not charging:
                cr.set_source_rgba(1, 0.27, 0.23, 1)
            else:
                cr.set_source_rgba(1, 1, 1, 1)
            cr.fill()
            if charging:   # little bolt
                cx, cy = x + bw / 2, h / 2
                cr.move_to(cx + 1.5, cy - 6)
                cr.line_to(cx - 3, cy + 1)
                cr.line_to(cx, cy + 1)
                cr.line_to(cx - 1.5, cy + 6)
                cr.line_to(cx + 3, cy - 1)
                cr.line_to(cx, cy - 1)
                cr.close_path()
                cr.set_source_rgba(1, 1, 1, 1)
                cr.fill_preserve()
                cr.set_source_rgba(0, 0, 0, 0.6)
                cr.set_line_width(0.8)
                cr.stroke()
            lay = PangoCairo.create_layout(cr)
            lay.set_font_description(Pango.FontDescription(f'{FONT} Semi-Bold 13px'))
            lay.set_text(f'{round(pct)}%', -1)
            _i, log = lay.get_pixel_extents()
            x -= log.width + 6
            cr.set_source_rgba(1, 1, 1, 1)
            cr.move_to(x, (h - log.height) / 2)
            PangoCairo.show_layout(cr, lay)
        if self.wifi is not None:
            x -= 26
            cx, cy = x + 10, h / 2 + 6
            cr.set_line_width(2.2)
            cr.set_line_cap(1)
            for i, r in enumerate((4.5, 8.5, 12.5)):
                if i == 0:
                    cr.move_to(cx, cy)
                    cr.arc(cx, cy, r + 0.6, math.radians(225), math.radians(315))
                    cr.close_path()
                    cr.set_source_rgba(1, 1, 1, 1 if self.wifi else 0.35)
                    cr.fill()
                    continue
                cr.arc(cx, cy, r, math.radians(225), math.radians(315))
                cr.set_source_rgba(1, 1, 1, 1 if self.wifi else 0.35)
                cr.stroke()


class Background(Gtk.DrawingArea):
    def __init__(self, w, h):
        super().__init__()
        self.pb = load_wallpaper(w, h)
        self.connect('draw', self.on_draw)

    def on_draw(self, w, cr):
        import cairo
        width, h = w.get_allocated_width(), w.get_allocated_height()
        if self.pb:
            Gdk.cairo_set_source_pixbuf(cr, self.pb, 0, 0)
        else:
            cr.set_source_rgb(0.16, 0.20, 0.30)
        cr.paint()
        # soft shade at top and bottom so the white text reads on any picture
        for y0, y1, a in ((0, h * 0.42, 0.28), (h, h * 0.55, 0.38)):
            g = cairo.LinearGradient(0, y0, 0, y1)
            g.add_color_stop_rgba(0, 0, 0, 0, a)
            g.add_color_stop_rgba(1, 0, 0, 0, 0)
            cr.set_source(g)
            cr.paint()


# ---------------------------------------------------------------- pretend LightDM for --preview
class FakeUser:
    def __init__(self, name, real):
        self.name, self.real = name, real

    def get_name(self): return self.name
    def get_display_name(self): return self.real
    def get_image(self): return None
    def get_logged_in(self): return False


class FakeGreeter:
    def __init__(self, lock):
        self.lock = lock
        self.cb = {}
        self.user = None

    def connect(self, sig, fn): self.cb[sig] = fn
    def connect_to_daemon_sync(self): return True
    def get_lock_hint(self): return self.lock
    def get_select_user_hint(self): return os.environ.get('USER', 'user') if self.lock else None
    def get_hide_users_hint(self): return False
    def get_show_manual_login_hint(self): return False
    def get_in_authentication(self): return self.user is not None
    def get_is_authenticated(self): return False
    def get_authentication_user(self): return self.user
    def cancel_authentication(self): self.user = None

    def authenticate(self, user):
        self.user = user
        GLib.timeout_add(50, lambda: self.cb['show-prompt'](self, 'Password: ', 1) and False)

    def respond(self, text):
        GLib.timeout_add(700, lambda: self.cb['authentication-complete'](self) and False)

    def start_session_sync(self, session): return True


def fake_users():
    import pwd
    me = pwd.getpwuid(os.getuid())
    return [FakeUser(me.pw_name, me.pw_gecos.split(',')[0] or me.pw_name)]


LAST_USER = os.path.join(GLib.get_user_cache_dir(), 'bobw-greeter', 'last-user')


def read_last_user():
    try:
        with open(LAST_USER) as f:
            return f.read().strip() or None
    except OSError:
        return None


def save_last_user(name):
    if not name:
        return
    try:
        os.makedirs(os.path.dirname(LAST_USER), exist_ok=True)
        with open(LAST_USER, 'w') as f:
            f.write(name)
    except OSError:
        pass


def power(action):
    """Sleep / restart / shut down from the login window (LightDM asks logind)."""
    try:
        from gi.repository import LightDM
        fn = {'sleep': LightDM.suspend, 'restart': LightDM.restart,
              'shutdown': LightDM.shutdown}[action]
        fn()
    except Exception as e:  # noqa: BLE001
        print('power action failed:', e, file=sys.stderr)


# ---------------------------------------------------------------- the screen
BUILTIN = ('eDP', 'LVDS', 'DSI')       # the laptop's own screen


def lid_closed():
    for p in glob.glob('/proc/acpi/button/lid/*/state'):
        try:
            with open(p) as f:
                if 'closed' in f.read():
                    return True
        except OSError:
            pass
    return False


# The desktop (touch-to-laptop, mac-lock) writes its screen layout here: which screens are
# on, where, turned which way, and which one is the main one.
SESSION_LAYOUT = '/var/lib/bobw-greeter/screens.json'


def run(*a):
    try:
        return subprocess.run(a, capture_output=True, text=True, timeout=5)
    except (OSError, subprocess.SubprocessError):
        return None


def connected_outputs():
    r = run('xrandr', '--query')
    return sorted(l.split()[0] for l in (r.stdout if r else '').splitlines()
                  if not l.startswith(' ') and ' connected' in l)


def apply_session_layout():
    """Set the screens up as the desktop had them when it was locked, so the password
    box is where the user is looking: this X server starts with every screen on, side by
    side, the laptop screen first (lit even behind a folded or closed lid). Used only when
    the same screens are plugged in and the lid is as it was. Returns the main screen's
    name, or None when the layout was not used."""
    try:
        with open(SESSION_LAYOUT) as f:
            data = json.load(f)
        on = data['on']
        if data['connected'] != connected_outputs() or bool(data['lid_closed']) != lid_closed() \
                or not on:
            return None
        cmd = ['xrandr']
        for n in data['connected']:
            if n not in on:
                cmd += ['--output', n, '--off']
        for n, sc in on.items():
            cmd += ['--output', n] + (['--mode', sc['mode']] if sc.get('mode') else ['--auto'])
            cmd += ['--pos', '%dx%d' % (int(sc['x']), int(sc['y'])),
                    '--rotate', sc.get('rotate') or 'normal']
        main = next((n for n, sc in on.items() if sc.get('primary')), None) or \
            max(on, key=lambda n: on[n]['w'] * on[n]['h'])
        cmd += ['--output', main, '--primary']
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return None
    r = run(*cmd)
    if not r or r.returncode != 0:
        print('screen layout not applied:', r and r.stderr, file=sys.stderr)
        return None
    # wait until GDK has seen the change
    display, end = Gdk.Display.get_default(), time.monotonic() + 3
    while time.monotonic() < end:
        while Gtk.events_pending():
            Gtk.main_iteration_do(False)
        p = display.get_primary_monitor()
        if display.get_n_monitors() == len(on) and p and p.get_model() == main:
            break
        time.sleep(0.05)
    return main


def map_touch_to_builtin():
    """X spreads the touchscreen over all screens; keep it on the laptop's own."""
    r = run('xrandr', '--listactivemonitors')
    names = [l.split()[-1] for l in (r.stdout if r else '').splitlines()[1:] if l.split()]
    builtin = next((n for n in names if n.startswith(BUILTIN)), None)
    if builtin:
        for t in touchscreens():
            run('xinput', 'map-to-output', t, builtin)


def main_monitor(display, mons, want=None):
    """The screen that gets the clock, picture and password box: the one named `want`
    (the desktop's main screen), else the primary one, unless the lid is closed and a
    monitor is attached. The login/lock screen runs on a fresh X server where the laptop
    screen is still on (and usually primary) behind the lid."""
    if want:
        for m in mons:
            if m.get_model() == want:
                return m
    primary = display.get_primary_monitor() or mons[0]
    if lid_closed():
        ext = [m for m in mons if not (m.get_model() or '').startswith(BUILTIN)]
        if ext and (primary.get_model() or '').startswith(BUILTIN):
            return max(ext, key=lambda m: m.get_geometry().width * m.get_geometry().height)
    return primary


def touchscreens():
    try:
        out = subprocess.run(['xinput', 'list', '--name-only'], capture_output=True,
                             text=True, timeout=3).stdout
    except (OSError, subprocess.SubprocessError):
        return []
    # a switched-off device is listed with a leading "~" (floating)
    return [n.strip().lstrip('\u223c~').strip() for n in out.splitlines()
            if 'touchscreen' in n.lower()]


def set_touch(on):
    """Touchscreen on/off on this screen's own X server. The lock screen runs on a
    separate one, so the desktop's touch-to-laptop switching it off doesn't reach here;
    a closed lid presses on the touchscreen and makes phantom touches."""
    for t in touchscreens():
        try:
            subprocess.run(['xinput', 'enable' if on else 'disable', t],
                           capture_output=True, timeout=3)
        except (OSError, subprocess.SubprocessError):
            pass


TILT_IN, TILT_OUT = 55, 45     # as touch-gestures: screen leaning back this far = tablet
SIDEWAYS = 0.6                 # share of gravity across the screen: held sideways


class Posture:
    """Laptop or tablet/tent, from the accelerometer in the screen (this Yoga's firmware
    never says when it is folded back). Same rule as the desktop's touch-gestures."""

    def __init__(self):
        self.dev = None
        for d in sorted(glob.glob('/sys/bus/iio/devices/iio:device*')):
            try:
                with open(os.path.join(d, 'name')) as f:
                    if 'accel' in f.read() and os.path.exists(os.path.join(d, 'in_accel_z_raw')):
                        self.dev = d
                        break
            except OSError:
                pass
        self.tablet, self.seen, self.count = False, False, 0

    def judge(self, was):
        try:
            x, y, z = (int(open(os.path.join(self.dev, 'in_accel_%s_raw' % a)).read())
                       for a in 'xyz')
        except (OSError, ValueError, TypeError):
            return was
        g = math.sqrt(x * x + y * y + z * z)
        if g < 1:
            return was
        if abs(x) > SIDEWAYS * g or y > SIDEWAYS * g:      # sideways, or upside down
            return True
        tilt = math.degrees(math.atan2(-z, -y))              # 0: upright, 90: flat, face up
        if tilt > TILT_IN:
            return True
        if tilt < TILT_OUT:
            return False
        return was

    def judge_now(self):
        self.tablet = self.seen = bool(self.dev) and self.judge(False)

    def poll(self):
        """Called each second; True when the posture has just changed (seen twice running)."""
        if not self.dev:
            return False
        seen = self.judge(self.tablet)
        if seen != self.seen:
            self.seen, self.count = seen, 1
        elif seen != self.tablet:
            self.count += 1
            if self.count >= 2:
                self.tablet = seen
                return True
        return False


class TouchKeyboard:
    """Onboard, embedded at the bottom of the screen with the password box. The desktop's
    own Onboard lives on the desktop's X server and can't show on the lock screen's."""

    def __init__(self, screen):
        self.screen = screen
        self.shown = False
        self.proc = None
        self.win = Gtk.Window(type=Gtk.WindowType.POPUP)   # never takes the keyboard focus
        self.win.set_accept_focus(False)
        self.socket = Gtk.Socket()
        self.socket.connect('plug-removed', self.on_gone)
        self.win.add(self.socket)
        self.socket.show()
        self.win.realize()
        self.place(screen.geo)
        self.start()

    def place(self, geo):
        portrait = geo.height > geo.width
        self.height = max(200, int(geo.height * (0.26 if portrait else 0.34)))
        self.win.move(geo.x, geo.y + geo.height - self.height)
        self.win.resize(geo.width, self.height)
        self.win.set_size_request(geo.width, self.height)
        self.screen.place_password()

    def start(self):
        cmd = ['onboard', '--xid', '-l', 'Compact',
               '-t', '/usr/share/onboard/themes/Nightshade.theme']
        if not os.environ.get('DBUS_SESSION_BUS_ADDRESS') and \
                os.path.exists('/usr/bin/dbus-run-session'):
            cmd = ['dbus-run-session', '--'] + cmd   # Onboard wants a session bus
        try:
            self.proc = subprocess.Popen(cmd, stdout=subprocess.PIPE,
                                         stderr=subprocess.DEVNULL, start_new_session=True)
        except OSError as e:
            print('touch keyboard not started:', e, file=sys.stderr)
            return
        GLib.io_add_watch(self.proc.stdout, GLib.PRIORITY_DEFAULT,
                          GLib.IO_IN | GLib.IO_HUP, self.on_xid)

    def on_xid(self, src, cond):
        line = src.readline() if cond & GLib.IO_IN else b''
        try:
            self.socket.add_id(int(line.strip()))
        except ValueError:
            print('touch keyboard: no window from onboard', file=sys.stderr)
        return False

    def on_gone(self, *_):
        """Onboard closed (its own close key) or crashed: hide, and have it ready again."""
        self.set_shown(False)
        self.stop()
        GLib.timeout_add_seconds(1, lambda: self.start() and False)
        return True                      # keep the socket for the next one

    def set_shown(self, on):
        if on == self.shown:
            return
        self.shown = on
        if on:
            self.win.show()
        else:
            self.win.hide()
        self.screen.place_password()

    def stop(self):
        if self.proc and self.proc.poll() is None:
            try:
                os.killpg(self.proc.pid, 15)
            except OSError:
                pass


class LoginScreen:
    def __init__(self, greeter, users, preview=False, fullscreen=True):
        self.g = greeter
        self.users = users
        self.preview = preview
        self.lock = greeter.get_lock_hint()
        self.user = None
        self.busy = False
        self.pending_start = False

        greeter.connect('show-prompt', self.on_prompt)
        greeter.connect('show-message', self.on_message)
        greeter.connect('authentication-complete', self.on_complete)

        want = None
        if not preview:                  # never touch the desktop's screens in a preview
            want = apply_session_layout()
            map_touch_to_builtin()
        display = Gdk.Display.get_default()
        mons = [display.get_monitor(i) for i in range(display.get_n_monitors())]
        primary = main_monitor(display, mons, want)
        pg = primary.get_geometry()
        self.windows = []
        self.screens = []                # (window, overlay, geometry) for each screen
        self.keyboard = None
        self.has_touch = bool(touchscreens())
        self.posture = Posture()
        for m in mons:
            geo = m.get_geometry()
            if m is not primary and (geo.x, geo.y, geo.width, geo.height) == \
                    (pg.x, pg.y, pg.width, pg.height):
                continue             # mirrors the main screen: its window would cover the password box
            if preview:
                if m is not primary:
                    continue
                if not fullscreen:
                    geo = Gdk.Rectangle()
                    geo.x, geo.y, geo.width, geo.height = 0, 0, 1280, 720
            win = Gtk.Window(type=Gtk.WindowType.TOPLEVEL)
            win.set_title('Login')
            win.set_decorated(False)
            win.move(geo.x, geo.y)
            win.set_default_size(geo.width, geo.height)
            win.set_size_request(geo.width, geo.height)
            win.set_resizable(False)
            overlay = Gtk.Overlay()
            overlay.add(Background(geo.width, geo.height))
            win.add(overlay)
            if m is primary:
                self.build(overlay, geo)
                self.main = win
                self.current = len(self.screens)
            win.connect('key-press-event', self.on_key)
            win.add_events(Gdk.EventMask.POINTER_MOTION_MASK | Gdk.EventMask.BUTTON_PRESS_MASK)
            win.connect('motion-notify-event', self.on_pointer)
            win.connect('button-press-event', self.on_pointer)
            self.screens.append((win, overlay, geo))
            self.windows.append(win)
            if preview and fullscreen:
                win.fullscreen()
        if preview:
            self.main.connect('destroy', self.quit_preview)

        self.lid = None                  # last lid state seen (touchscreen follows it)
        self.tick()
        GLib.timeout_add_seconds(1, self.tick)

        for w in self.windows:
            w.show_all()
        self.kb_button.set_visible(self.has_touch and not lid_closed())
        if not preview:
            self.warp_pointer()
        self.after_show()
        if self.has_touch:
            self.keyboard = TouchKeyboard(self)
            self.auto_keyboard(force=True)

    def quit_preview(self, *_):          # also on SIGTERM
        if self.keyboard:
            self.keyboard.stop()
        Gtk.main_quit()

    # -------- layout
    def build(self, overlay, geo):
        self.moving = []                 # widgets that go with the password box to another screen
        top = self.top = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        top.set_halign(Gtk.Align.CENTER)
        top.set_valign(Gtk.Align.START)
        self.date_label = Gtk.Label()
        self.time_label = Gtk.Label()
        top.pack_start(self.date_label, False, False, 0)
        top.pack_start(self.time_label, False, False, 0)
        self.moving.append(top)

        status = StatusIcons()
        status.set_halign(Gtk.Align.END)
        status.set_valign(Gtk.Align.START)
        status.set_margin_top(10)
        status.set_margin_end(18)
        self.moving.append(status)

        self.bottom = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.bottom.set_halign(Gtk.Align.CENTER)
        self.bottom.set_valign(Gtk.Align.END)
        self.moving.append(self.bottom)

        # users to pick from (only when there is more than one and none is chosen)
        self.picker = Gtk.Box(spacing=26)
        self.picker.set_halign(Gtk.Align.CENTER)
        self.bottom.pack_start(self.picker, False, False, 0)

        self.single = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.single.set_halign(Gtk.Align.CENTER)
        self.avatar_slot = Gtk.Box()
        self.avatar_slot.set_halign(Gtk.Align.CENTER)
        self.single.pack_start(self.avatar_slot, False, False, 0)
        self.name_label = Gtk.Label()
        self.name_label.get_style_context().add_class('name')
        self.name_label.set_margin_top(12)
        self.single.pack_start(self.name_label, False, False, 0)

        self.entry = Gtk.Entry()
        self.entry.get_style_context().add_class('pw')
        self.entry.set_visibility(False)
        self.entry.set_invisible_char('●')
        self.entry.set_width_chars(20)
        self.entry.set_max_width_chars(20)
        self.entry.set_size_request(210, -1)
        self.entry.set_halign(Gtk.Align.CENTER)
        self.entry.connect('activate', self.submit)
        self.entry.connect('changed', self.on_changed)
        self.entry.connect('icon-press', lambda *a: self.submit())
        self.entry_box = Gtk.Box()
        self.entry_box.set_halign(Gtk.Align.CENTER)
        self.entry_box.set_margin_top(12)
        self.ph = Gtk.Label()
        self.ph.get_style_context().add_class('ph')
        self.ph.set_halign(Gtk.Align.START)
        self.ph.set_margin_start(15)
        ov = Gtk.Overlay()
        ov.add(self.entry)
        ov.add_overlay(self.ph)
        ov.set_overlay_pass_through(self.ph, True)
        self.entry_box.pack_start(ov, False, False, 0)
        self.single.pack_start(self.entry_box, False, False, 0)

        self.hint = Gtk.Label()
        self.hint.get_style_context().add_class('hint')
        self.hint.set_margin_top(10)
        self.hint.set_no_show_all(True)
        self.single.pack_start(self.hint, False, False, 0)

        self.back_btn = Gtk.Button(label='Other users')
        self.back_btn.get_style_context().add_class('user')
        self.back_btn.set_halign(Gtk.Align.CENTER)
        self.back_btn.set_margin_top(6)
        self.back_btn.set_no_show_all(True)
        self.back_btn.connect('clicked', lambda *_: self.show_picker())
        self.single.pack_start(self.back_btn, False, False, 0)
        self.bottom.pack_start(self.single, False, False, 0)

        self.row = None
        if not self.lock:
            row = self.row = Gtk.Box(spacing=36)
            row.set_halign(Gtk.Align.CENTER)
            row.set_valign(Gtk.Align.END)
            for label, icon, act in (('Sleep', 'weather-clear-night-symbolic', 'sleep'),
                                     ('Restart', 'system-reboot-symbolic', 'restart'),
                                     ('Shut Down', 'system-shutdown-symbolic', 'shutdown')):
                row.pack_start(self.power_button(label, icon, act), False, False, 0)
            self.moving.append(row)

        # touch keyboard button, bottom right (like the one on Windows' tablet taskbar)
        self.kb_button = self.power_button(None, 'input-keyboard-symbolic', None)
        self.kb_button.set_halign(Gtk.Align.END)
        self.kb_button.set_valign(Gtk.Align.END)
        self.kb_button.get_child().show_all()
        self.kb_button.set_no_show_all(True)
        self.moving.append(self.kb_button)

        for w in self.moving:
            overlay.add_overlay(w)
        self.size_for(geo)

    def size_for(self, geo):
        """Clock size and margins for the screen the password box is on."""
        h = geo.height
        self.geo = geo
        self.top.set_margin_top(int(h * 0.075))
        self.date_px = max(18, int(h * 0.022))
        self.time_px = max(64, int(h * 0.105))
        if self.row:
            self.row.set_margin_bottom(int(h * 0.035))
        self.kb_button.set_margin_end(int(h * 0.025))
        self.kb_button.set_margin_bottom(int(h * 0.025))
        self.place_password()

    def place_password(self):
        """Password box above the touch keyboard while it is up."""
        h = self.geo.height
        m = int(h * (0.20 if not self.lock else 0.13))
        kb = self.keyboard
        if kb and kb.shown:
            m = max(m, kb.height + 24)
            self.kb_button.set_margin_bottom(kb.height + 12)
        else:
            self.kb_button.set_margin_bottom(int(h * 0.025))
        self.bottom.set_margin_bottom(m)
        if self.row:                     # power buttons would sit under the keyboard
            self.row.set_visible(not (kb and kb.shown))

    # -------- several screens: the password box goes where the pointer or a finger is
    def warp_pointer(self):
        g = self.geo
        seat = Gdk.Display.get_default().get_default_seat()
        if seat and seat.get_pointer():
            seat.get_pointer().warp(Gdk.Screen.get_default(), g.x + g.width // 2,
                                    g.y + g.height // 2)

    def on_pointer(self, win, _ev):
        i = next((i for i, s in enumerate(self.screens) if s[0] is win), None)
        if i is not None and i != self.current:
            self.move_to(i)
        return False

    def move_to(self, i):
        old = self.screens[self.current][1]
        win, overlay, geo = self.screens[i]
        for w in self.moving:
            old.remove(w)
            overlay.add_overlay(w)
        self.current, self.main = i, win
        self.size_for(geo)
        self.tick_clock()
        if self.keyboard:
            self.keyboard.place(geo)
        GLib.idle_add(self.focus_entry)

    # -------- touch keyboard
    def toggle_keyboard(self):
        if not self.keyboard:
            return
        self.keyboard.set_shown(not self.keyboard.shown)
        GLib.idle_add(self.focus_entry)

    def auto_keyboard(self, force=False):
        """Up in tablet or tent posture, down in laptop posture (as on the desktop)."""
        if not self.keyboard:
            return
        # between posture changes the user's own choice (button, real keyboard) stands
        if force:
            self.posture.judge_now()
        elif not self.posture.poll():
            return
        self.keyboard.set_shown(self.posture.tablet and not lid_closed())

    def power_button(self, label, icon, action):
        b = Gtk.Button()
        b.get_style_context().add_class('flat-round')
        b.set_can_focus(False)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        circle = Gtk.Box()
        circle.get_style_context().add_class('circle')
        circle.set_halign(Gtk.Align.CENTER)
        pb = symbolic(icon, 18)
        img = Gtk.Image.new_from_pixbuf(pb) if pb else Gtk.Image()
        img.set_hexpand(True)
        img.set_vexpand(True)
        circle.pack_start(img, True, True, 0)
        box.pack_start(circle, False, False, 0)
        if label:
            box.pack_start(Gtk.Label(label=label), False, False, 0)
        b.add(box)
        b.action = action
        b.connect('clicked', self.on_power)
        return b

    def on_power(self, b):
        if b.action is None:             # the keyboard button
            return self.toggle_keyboard()
        print('power', b.action) if self.preview else power(b.action)

    # -------- users
    def after_show(self):
        chosen = self.g.get_select_user_hint()
        if not chosen and len(self.users) == 1:
            chosen = self.users[0].get_name()
        if not chosen and not self.preview:
            chosen = read_last_user()
        if chosen and any(u.get_name() == chosen for u in self.users):
            self.choose(chosen)
        elif self.users and not self.g.get_hide_users_hint():
            self.show_picker()
        else:
            self.choose(None)   # type a user name

    def show_picker(self):
        self.g.cancel_authentication() if self.g.get_in_authentication() else None
        self.user = None
        for c in self.picker.get_children():
            self.picker.remove(c)
        for u in self.users:
            b = Gtk.Button()
            b.get_style_context().add_class('user')
            b.set_can_focus(False)
            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
            box.pack_start(Avatar(72, u.get_display_name(), u.get_image()), False, False, 0)
            lab = Gtk.Label(label=u.get_display_name())
            lab.get_style_context().add_class('small-name')
            box.pack_start(lab, False, False, 0)
            b.add(box)
            b.connect('clicked', lambda _b, n=u.get_name(): self.choose(n))
            self.picker.pack_start(b, False, False, 0)
        self.single.hide()
        self.picker.show_all()

    def choose(self, name):
        self.picker.hide()
        for c in self.avatar_slot.get_children():
            self.avatar_slot.remove(c)
        self.user = name
        if name:
            u = next(u for u in self.users if u.get_name() == name)
            self.avatar_slot.pack_start(Avatar(88, u.get_display_name(), u.get_image()),
                                        False, False, 0)
            self.name_label.set_text(u.get_display_name())
            self.entry.set_visibility(False)
            self.set_placeholder('Enter Password')
        else:   # no user list: ask for the name first
            self.avatar_slot.pack_start(Avatar(88, '?'), False, False, 0)
            self.name_label.set_text('Other…')
            self.entry.set_visibility(True)
            self.set_placeholder('Name')
        self.single.show_all()
        self.hint.hide()
        if len(self.users) > 1 and not self.lock:
            self.back_btn.show()
        else:
            self.back_btn.hide()
        self.entry.set_text('')
        self.start_auth()
        self.focus_entry()

    def start_auth(self):
        if self.g.get_in_authentication():
            self.g.cancel_authentication()
        self.busy = False
        self.entry.set_sensitive(True)
        if self.user:
            self.g.authenticate(self.user)

    def focus_entry(self):
        # No window manager runs on the login screen: give focus ourselves.
        gw = self.main.get_window()
        if gw:
            gw.focus(Gdk.CURRENT_TIME)
        self.entry.grab_focus()
        return False

    # -------- LightDM signals
    def on_prompt(self, _g, text, ptype):
        secret = int(ptype) == 1
        self.busy = False
        self.entry.set_sensitive(True)
        self.entry.set_visibility(not secret)
        self.entry.set_text('')
        if secret:
            self.set_placeholder('Enter Password')
        else:
            t = (text or '').strip().rstrip(':')
            self.set_placeholder('Name' if t.lower() in ('login', 'username', '') else t)
        self.update_icons()
        GLib.idle_add(self.focus_entry)

    def on_message(self, _g, text, mtype):
        self.show_hint(text)

    def on_complete(self, g):
        if g.get_is_authenticated():
            self.hint.hide()
            if not self.preview:
                save_last_user(self.user)
            if self.keyboard:
                self.keyboard.set_shown(False)
                self.keyboard.stop()
            try:
                ok = g.start_session_sync(None)
            except GLib.Error as e:
                ok = False
                print('start session failed:', e, file=sys.stderr)
            if not ok:
                self.show_hint('Could not start the session.')
                self.start_auth()
            return
        self.shake()
        self.entry.set_text('')
        self.entry.set_sensitive(True)
        if self.user:
            self.start_auth()
        else:
            self.choose(None)
        GLib.idle_add(self.focus_entry)

    # -------- input
    def submit(self, *_):
        if self.busy:
            return
        text = self.entry.get_text()
        if not self.g.get_in_authentication():
            if not self.user:   # typed a user name
                if not text.strip():
                    return
                self.user = text.strip()
                self.name_label.set_text(self.user)
                self.entry.set_text('')
                self.start_auth()
                return
            self.start_auth()
            return
        self.busy = True
        self.entry.set_sensitive(False)
        self.hint.hide()
        self.g.respond(text)

    def on_changed(self, *_):
        self.update_icons()

    def set_placeholder(self, text):
        self.ph_text = text
        self.ph.set_text(text)

    def update_icons(self):
        has = bool(self.entry.get_text())
        self.ph.set_visible(not has)
        caps = Gdk.Keymap.get_for_display(Gdk.Display.get_default()).get_caps_lock_state()
        if has:
            self.entry.set_icon_from_gicon(Gtk.EntryIconPosition.SECONDARY,
                                           Gio.ThemedIcon.new('go-next-symbolic'))
        elif caps and not self.entry.get_visibility():
            self.entry.set_icon_from_gicon(Gtk.EntryIconPosition.SECONDARY,
                                           Gio.ThemedIcon.new('caps-lock-symbolic'))
        else:
            self.entry.set_icon_from_gicon(Gtk.EntryIconPosition.SECONDARY, None)

    def on_key(self, _w, ev):
        kb = self.keyboard
        dev = ev.get_source_device()
        if kb and kb.shown and dev and 'xtest' not in (dev.get_name() or '').lower():
            kb.set_shown(False)          # typing on a real keyboard: no need for the touch one
        if ev.keyval == Gdk.KEY_Escape:
            self.entry.set_text('')
            if len(self.users) > 1 and not self.lock and self.user:
                self.show_picker()
            return True
        GLib.idle_add(self.update_icons)
        if not self.entry.has_focus() and self.single.get_visible() and ev.string and ev.string.isprintable():
            self.focus_entry()
            self.entry.event(ev)
            return True
        return False

    def show_hint(self, text):
        self.hint.set_text(text)
        self.hint.show()

    def shake(self):
        t0 = time.monotonic()

        def step():
            t = time.monotonic() - t0
            if t >= 0.45:
                self.entry_box.set_margin_start(0)
                self.entry_box.set_margin_end(0)
                return False
            dx = int(14 * math.sin(t * 2 * math.pi * 6.5) * (1 - t / 0.45))
            self.entry_box.set_margin_start(max(0, dx) * 2)
            self.entry_box.set_margin_end(max(0, -dx) * 2)
            return True
        GLib.timeout_add(16, step)

    # -------- clock
    def tick(self):
        closed = lid_closed()
        if closed != self.lid:
            if not self.preview:         # never touch the desktop's devices in a preview
                set_touch(not closed)
            self.kb_button.set_visible(self.has_touch and not closed)
            if self.keyboard and closed:
                self.keyboard.set_shown(False)
            self.lid = closed
        self.auto_keyboard()
        return self.tick_clock()

    def tick_clock(self):
        now = time.localtime()
        date = time.strftime('%A %-d %B', now)
        hm = time.strftime('%-I:%M', now)
        self.date_label.set_markup(
            f'<span font_desc="{FONT} {self.date_px}px" weight="600" '
            f'foreground="#ffffff" alpha="92%">{GLib.markup_escape_text(date)}</span>')
        self.time_label.set_markup(
            f'<span font_desc="{FONT} {self.time_px}px" weight="700" '
            f'foreground="#ffffff" alpha="86%" letter_spacing="-2048">{hm}</span>')
        return True


def setup_style():
    s = Gtk.Settings.get_default()
    s.set_property('gtk-theme-name', 'Adwaita')
    s.set_property('gtk-icon-theme-name', 'Adwaita')
    s.set_property('gtk-application-prefer-dark-theme', True)
    prov = Gtk.CssProvider()
    prov.load_from_data(CSS)
    Gtk.StyleContext.add_provider_for_screen(Gdk.Screen.get_default(), prov,
                                             Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION + 10)


def set_root_cursor():
    gw = Gdk.get_default_root_window()
    gw.set_cursor(Gdk.Cursor.new_from_name(Gdk.Display.get_default(), 'default'))


def main():
    args = sys.argv[1:]
    if '--check' in args:
        # Everything the real start needs, without talking to LightDM.
        gi.require_version('LightDM', '1')
        from gi.repository import LightDM  # noqa: F401
        assert Gdk.Display.get_default() is not None, 'no display'
        setup_style()
        d = Gdk.Display.get_default()
        g = main_monitor(d, [d.get_monitor(i) for i in range(d.get_n_monitors())]).get_geometry()
        load_wallpaper(g.width, g.height)
        return 0

    setup_style()
    if '--preview' in args:
        mode = 'lock' if 'lock' in args else 'login'
        screen = LoginScreen(FakeGreeter(mode == 'lock'), fake_users(), preview=True,
                             fullscreen='--fullscreen' in args)
        for sig in (15, 2):
            GLib.unix_signal_add(GLib.PRIORITY_HIGH, sig, screen.quit_preview)
        Gtk.main()
        return 0

    gi.require_version('LightDM', '1')
    from gi.repository import LightDM
    greeter = LightDM.Greeter()
    greeter.connect_to_daemon_sync()
    users = [u for u in LightDM.UserList.get_instance().get_users()]
    screen = LoginScreen(greeter, users)
    set_root_cursor()
    for sig in (15, 2):                  # LightDM stops the greeter with SIGTERM
        GLib.unix_signal_add(GLib.PRIORITY_HIGH, sig, screen.quit_preview)
    Gtk.main()
    return 0


if __name__ == '__main__':
    sys.exit(main())

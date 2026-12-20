"""Windows-style "Task View" (all windows) and app switcher screens.

Used by ~/.local/bin/mac-gestures. For testing: python3 overview.py windows|switch
"""
import ctypes as C, math, subprocess, sys, time

import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
gi.require_version("GdkX11", "3.0")
gi.require_version("Wnck", "3.0")
gi.require_version("PangoCairo", "1.0")
from gi.repository import Gtk, Gdk, GdkX11, Wnck, GLib, Gio, GdkPixbuf, Pango, PangoCairo
import cairo
from PIL import Image, ImageFilter

BLUE = (0.25, 0.58, 1.0)
STRIP_H = 200                    # height of the desktops strip (bottom)
CACHE_SCALE = 0.5                # size of remembered window pictures
FADE = 0.09                      # seconds to fade a screen in
anchor = None                    # hidden X window that pictures are made for

# ------------------------------------------------------------------ helpers
xlib = C.CDLL("libX11.so.6")
xlib.XOpenDisplay.restype = C.c_void_p
xlib.XOpenDisplay.argtypes = [C.c_char_p]
xlib.XQueryTree.argtypes = [C.c_void_p, C.c_ulong, C.POINTER(C.c_ulong),
                            C.POINTER(C.c_ulong), C.POINTER(C.c_void_p),
                            C.POINTER(C.c_uint)]
xlib.XFree.argtypes = [C.c_void_p]
_dpy = None


def frame_of(xid):
    """The window manager frame around a window (so title bars are included)."""
    global _dpy
    _dpy = _dpy or xlib.XOpenDisplay(None)
    while True:
        root, parent, kids, n = C.c_ulong(), C.c_ulong(), C.c_void_p(), C.c_uint()
        if not xlib.XQueryTree(_dpy, xid, C.byref(root), C.byref(parent),
                               C.byref(kids), C.byref(n)):
            return None
        if kids:
            xlib.XFree(kids)
        if not parent.value or parent.value == root.value:
            return xid
        xid = parent.value


def new_surface(w, h):
    """A picture kept inside the X server, so scaling and drawing it is quick."""
    return anchor.get_window().create_similar_surface(cairo.CONTENT_COLOR_ALPHA, w, h)


def capture(win):
    """(picture, width, height) of a window, or None if it cannot be taken."""
    display = Gdk.Display.get_default()
    display.error_trap_push()
    try:
        xid = frame_of(win.get_xid())
        if not xid:
            return None
        gw = GdkX11.X11Window.foreign_new_for_display(display, xid)
        if gw is None or not gw.is_viewable():
            return None
        w, h = gw.get_width(), gw.get_height()
        tw, th = max(1, int(w * CACHE_SCALE)), max(1, int(h * CACHE_SCALE))
        surface = new_surface(tw, th)
        cr = cairo.Context(surface)
        cr.scale(tw / w, th / h)
        Gdk.cairo_set_source_window(cr, gw, 0, 0)
        cr.get_source().set_filter(cairo.FILTER_BILINEAR)
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.paint()
        surface.flush()
        return surface, tw, th
    finally:
        display.sync()
        display.error_trap_pop_ignored()


def rounded(cr, x, y, w, h, r):
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 3 * math.pi / 2)
    cr.close_path()


def text(cr, s, cx, y, size=11, width=200, alpha=1.0, shadow=True):
    layout = PangoCairo.create_layout(cr)
    layout.set_font_description(Pango.FontDescription("Sans %g" % size))
    layout.set_text(s, -1)
    layout.set_width(int(width * Pango.SCALE))
    layout.set_alignment(Pango.Alignment.CENTER)
    layout.set_ellipsize(Pango.EllipsizeMode.END)
    if shadow:
        cr.set_source_rgba(0, 0, 0, 0.55 * alpha)
        cr.move_to(cx - width / 2, y + 1)
        PangoCairo.show_layout(cr, layout)
    cr.set_source_rgba(1, 1, 1, alpha)
    cr.move_to(cx - width / 2, y)
    PangoCairo.show_layout(cr, layout)
    return layout.get_pixel_size()


def paint(cr, pixbuf, x, y, w, h):
    cr.save()
    cr.translate(x, y)
    cr.scale(w / pixbuf.get_width(), h / pixbuf.get_height())
    Gdk.cairo_set_source_pixbuf(cr, pixbuf, 0, 0)
    cr.paint()
    cr.restore()


def paint_picture(cr, picture, x, y, w, h):
    """Draw a captured picture fitted inside the box, without stretching."""
    surface, sw, sh = picture
    s = min(w / sw, h / sh)
    cr.save()
    cr.translate(x + (w - sw * s) / 2, y + (h - sh * s) / 2)
    cr.scale(s, s)
    cr.set_source_surface(surface, 0, 0)
    cr.get_source().set_filter(cairo.FILTER_BILINEAR)
    cr.rectangle(0, 0, sw, sh)
    cr.fill()
    cr.restore()


def to_pixbuf(img):
    img = img.convert("RGB")
    w, h = img.size
    return GdkPixbuf.Pixbuf.new_from_bytes(GLib.Bytes.new(img.tobytes()),
                                           GdkPixbuf.Colorspace.RGB, False, 8, w, h, w * 3)


_walls = {}


def xfconf_get(channel, prop):
    """One xfconf setting as text ('' if not set), over D-Bus: no xfconf-query process."""
    try:
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        v = bus.call_sync("org.xfce.Xfconf", "/org/xfce/Xfconf", "org.xfce.Xfconf", "GetProperty",
                          GLib.Variant("(ss)", (channel, prop)), GLib.VariantType("(v)"),
                          Gio.DBusCallFlags.NONE, 1000, None)
        return str(v.unpack()[0]).strip()
    except GLib.Error:
        return ""


def wallpaper(workspace, w, h):
    """(small thumbnail, blurred full-size picture) of a desktop's wallpaper."""
    monitor = Gdk.Display.get_default().get_monitor(0).get_model() or ""
    path = ""
    for key in ("monitor%s/workspace%d" % (monitor, workspace),
                "monitor%s/workspace0" % monitor):
        path = xfconf_get("xfce4-desktop", "/backdrop/screen0/%s/last-image" % key)
        if path:
            break
    if (path, w, h) not in _walls:
        try:
            img = Image.open(path)
            img.draft("RGB", (w, h))          # decode big photos much faster
            img = img.convert("RGB")
        except OSError:
            img = Image.new("RGB", (w, h), (40, 45, 70))
        s = max(w / img.width, h / img.height)
        img = img.resize((math.ceil(img.width * s), math.ceil(img.height * s)))
        x, y = (img.width - w) // 2, (img.height - h) // 2
        img = img.crop((x, y, x + w, y + h))
        soft = img.resize((w // 6, h // 6)).filter(ImageFilter.GaussianBlur(5))
        blurred = new_surface(w, h)
        cr = cairo.Context(blurred)
        Gdk.cairo_set_source_pixbuf(cr, to_pixbuf(soft.resize((w, h), Image.BILINEAR)), 0, 0)
        cr.paint()
        cr.set_source_rgba(0.03, 0.03, 0.05, 0.42)
        cr.paint()
        thumb = to_pixbuf(img.resize((192, int(192 * h / w))))
        _walls[path, w, h] = (thumb, blurred)
    return _walls[path, w, h]


HEAD = 32                        # title row above each window picture
FLICK = 0.12                     # Task View: a card dragged up this share of the screen closes


def card(cr, win, rect, picture):
    """A window as Windows shows it: icon and name above its picture."""
    x, y, w, h = rect
    for spread, alpha in ((7, .10), (3, .18)):
        cr.set_source_rgba(0, 0, 0, alpha)
        rounded(cr, x - spread, y - HEAD - spread + 5, w + 2 * spread,
                h + HEAD + 2 * spread, 8 + spread)
        cr.fill()
    cr.set_source_rgb(0.17, 0.17, 0.19)
    rounded(cr, x, y - HEAD, w, h + HEAD, 8)
    cr.fill()
    icon = win.get_icon()
    if icon:
        paint(cr, icon, x + 10, y - HEAD + 8, 16, 16)
    layout = PangoCairo.create_layout(cr)
    layout.set_font_description(Pango.FontDescription("Sans 10"))
    layout.set_text(win.get_name(), -1)
    layout.set_width(int(max(10, w - 78) * Pango.SCALE))
    layout.set_ellipsize(Pango.EllipsizeMode.END)
    cr.set_source_rgb(1, 1, 1)
    cr.move_to(x + 34, y - HEAD + 8)
    PangoCairo.show_layout(cr, layout)
    if picture:
        paint_picture(cr, picture, x + 4, y, w - 8, h - 4)
    elif icon:
        paint(cr, icon, x + w / 2 - 24, y + h / 2 - 24, 48, 48)


def named_card(cr, win, rect, picture):
    """Switcher card: the picture on top, icon and name underneath, a close button."""
    x, y, w, h = rect
    top, whole = y - HEAD, h + HEAD
    cr.set_source_rgb(0.17, 0.17, 0.19)
    rounded(cr, x, top, w, whole, 8)
    cr.fill()
    icon = win.get_icon()
    if picture:
        paint_picture(cr, picture, x + 4, top + 4, w - 8, h - 4)
    elif icon:
        paint(cr, icon, x + w / 2 - 24, top + h / 2 - 24, 48, 48)
    layout = PangoCairo.create_layout(cr)
    layout.set_font_description(Pango.FontDescription("Sans 10"))
    layout.set_text(win.get_name(), -1)
    layout.set_width(int(max(10, w - 40) * Pango.SCALE))
    layout.set_ellipsize(Pango.EllipsizeMode.END)
    tw = layout.get_pixel_size()[0]
    left = x + max(8, (w - tw - 22) / 2)
    if icon:
        paint(cr, icon, left, y + h - HEAD + 8, 16, 16)
    cr.set_source_rgb(1, 1, 1)
    cr.move_to(left + 22 - layout.get_pixel_extents()[1].x, y + h - HEAD + 7)
    PangoCairo.show_layout(cr, layout)
    close_button(cr, rect, False)


def close_spot(rect):
    """The square around a switcher card's close button."""
    x, y, w, _ = rect
    return x + w - 30, y - HEAD + 4, 26, 26


def close_button(cr, rect, hot):
    bx, by, size, _ = close_spot(rect)
    cx, cy = bx + size / 2, by + size / 2
    cr.new_sub_path()
    cr.arc(cx, cy, 11, 0, 2 * math.pi)
    cr.set_source_rgba(*((0.86, 0.2, 0.15, 1) if hot else (0.05, 0.05, 0.06, 0.78)))
    cr.fill()
    cr.set_source_rgb(1, 1, 1)
    cr.set_line_width(1.6)
    for sign in (1, -1):
        cr.move_to(cx - 4, cy - 4 * sign)
        cr.line_to(cx + 4, cy + 4 * sign)
        cr.stroke()


_x_pointer = None


def alt_held():
    global _dpy, _x_pointer
    _dpy = _dpy or xlib.XOpenDisplay(None)
    if _x_pointer is None:
        xlib.XDefaultRootWindow.restype = C.c_ulong
        xlib.XDefaultRootWindow.argtypes = [C.c_void_p]
        xlib.XQueryPointer.argtypes = [C.c_void_p, C.c_ulong] + [C.c_void_p] * 7
        _x_pointer = xlib.XQueryPointer
    a, b = C.c_ulong(), C.c_ulong()
    pos = [C.c_int() for _ in range(4)]
    mask = C.c_uint()
    _x_pointer(_dpy, xlib.XDefaultRootWindow(_dpy), C.byref(a), C.byref(b),
               *[C.byref(v) for v in pos], C.byref(mask))
    return bool(mask.value & 8)          # Mod1 = Alt


def outline(cr, rect):
    x, y, w, h = rect
    cr.set_source_rgb(*BLUE)
    cr.set_line_width(3)
    rounded(cr, x - 3, y - HEAD - 3, w + 6, h + HEAD + 6, 10)
    cr.stroke()


def grid(wins, area_w, area_h, max_h, centre_x, centre_y, gap):
    """Windows in equal-height rows, kept in the order given."""
    shape = {w: max(0.7, min(2.0, w.get_geometry()[2] / max(1, w.get_geometry()[3])))
             for w in wins}
    h = max_h
    while True:
        rows, used = [[]], 0
        for w in wins:
            wide = int(shape[w] * h)
            if rows[-1] and used + gap + wide > area_w:
                rows.append([])
                used = 0
            used += (gap if rows[-1] else 0) + wide
            rows[-1].append((w, wide))
        total = len(rows) * (h + HEAD + gap) - gap
        if total <= area_h or h <= 90:
            break
        h -= 10
    # even out the rows (2 + 2 rather than 3 + 1) when that still fits
    items = [item for row in rows for item in row]
    per = math.ceil(len(items) / len(rows))
    even = [items[i:i + per] for i in range(0, len(items), per)]
    if all(sum(wide for _, wide in r) + gap * (len(r) - 1) <= area_w for r in even):
        rows = even
        total = len(rows) * (h + HEAD + gap) - gap
    y = centre_y - total / 2 + HEAD
    placed = []
    for row in rows:
        x = centre_x - (sum(wide for _, wide in row) + gap * (len(row) - 1)) / 2
        for win, wide in row:
            placed.append((win, (int(x), int(y), wide, h)))
            x += wide + gap
        y += h + HEAD + gap
    return placed


# ------------------------------------------------------------------ screens
def inside(rect, point):
    x, y, w, h = rect
    return x <= point[0] < x + w and y <= point[1] < y + h


class Screen:
    """One overlay window. Its picture is made once; after that only the
    highlight changes, so it stays quick on a slow graphics chip."""

    def __init__(self, owner):
        self.owner = owner
        geo = Gdk.Display.get_default().get_monitor(0).get_geometry()
        self.W, self.H = geo.width, geo.height
        self.base, self.mouse = None, (-1, -1)
        w = self.window = Gtk.Window(type=getattr(self, "kind", Gtk.WindowType.TOPLEVEL),
                                    title="mac-overview")
        w.set_decorated(False)
        w.set_skip_taskbar_hint(True)
        w.set_skip_pager_hint(True)
        w.set_keep_above(True)
        w.set_app_paintable(True)
        visual = w.get_screen().get_rgba_visual()
        if visual:
            w.set_visual(visual)
        w.add_events(Gdk.EventMask.POINTER_MOTION_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK
                     | Gdk.EventMask.PROPERTY_CHANGE_MASK | Gdk.EventMask.KEY_PRESS_MASK)
        w.connect("draw", self.on_draw)
        w.connect("motion-notify-event", self.on_motion)
        w.connect("button-release-event", self.on_click)
        w.connect("key-press-event", self.on_key)
        w.connect("delete-event", lambda *a: self.close() or True)

    def open(self):
        self.shape_window()
        self.window.set_opacity(0)
        self.window.show_all()
        self.window.present_with_time(self.time())
        start = time.monotonic()

        def fade():
            if self.window is None:
                return False
            done = (time.monotonic() - start) / FADE
            self.window.set_opacity(min(1.0, done))
            return done < 1
        GLib.timeout_add(15, fade)

    def time(self):
        self.window.realize()
        return GdkX11.x11_get_server_time(self.window.get_window())

    def on_draw(self, _, cr):
        if self.base is None:
            alloc = self.window.get_allocation()
            self.base = new_surface(alloc.width, alloc.height)
            self.render(cairo.Context(self.base))
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_surface(self.base, 0, 0)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)
        self.highlight(cr)
        return True

    def redraw(self, fresh=False):
        if fresh:
            self.base = None
        if self.window:
            self.window.queue_draw()

    def close(self, after=None):
        if self.window is None:
            return
        if after:
            after(self.time())
        self.window.destroy()
        self.window = None
        self.owner.closed(self)

    def on_motion(self, _, e):
        before = self.pointed()
        self.mouse = (e.x, e.y)
        if self.pointed() != before:
            self.redraw()

    def on_key(self, _, e):
        if e.keyval == Gdk.KEY_Escape:
            self.close()
        return True


class TaskView(Screen):
    def __init__(self, owner):
        super().__init__(owner)
        screen = owner.screen
        screen.force_update()
        self.current = screen.get_active_workspace()
        self.spaces = screen.get_workspaces()
        self.stack = [w for w in screen.get_windows_stacked() if owner.ordinary(w)]
        owner.remember(self.stack)
        self.wall = wallpaper(self.current.get_number(), self.W, self.H)[1]
        self.walls = [wallpaper(i, self.W, self.H)[0] for i in range(len(self.spaces))]
        self.press = self.drag = None    # a card being dragged up to close it (as on Android)
        self.window.add_events(Gdk.EventMask.BUTTON_PRESS_MASK)
        self.window.connect("button-press-event", self.on_press)
        n, tw, th, gap = len(self.spaces), 192, int(192 * self.H / self.W), 36
        x0 = (self.W - n * tw - (n - 1) * gap) / 2
        self.thumbs = [(int(x0 + i * (tw + gap)), self.H - th - 34, tw, th) for i in range(n)]
        self.arrange()

    def arrange(self):
        wins = [w for w in reversed(self.stack)          # most recent first
                if not w.is_minimized() and w.is_visible_on_workspace(self.current)]
        area_h = self.H - STRIP_H - 120
        self.tiles = grid(wins, self.W - 160, area_h, 330, self.W / 2,
                          60 + area_h / 2, 40) if wins else []

    def shape_window(self):
        self.window.set_default_size(self.W, self.H)
        self.window.fullscreen()

    def pointed(self):
        """What the mouse is over: ("close"|"window"|"desktop", number)."""
        for i, (win, (x, y, w, h)) in enumerate(self.tiles):
            if inside((x + w - 40, y - HEAD, 40, HEAD), self.mouse):
                return "close", i
            if inside((x, y - HEAD, w, h + HEAD), self.mouse):
                return "window", i
        for i, rect in enumerate(self.thumbs):
            if inside(rect, self.mouse):
                return "desktop", i

    def render(self, cr):
        cr.set_source_surface(self.wall, 0, 0)
        cr.paint()
        for win, rect in self.tiles:
            card(cr, win, rect, self.owner.cache.get(win.get_xid()))
        if not self.tiles:
            text(cr, "No open windows on this desktop", self.W / 2, self.H / 2 - 100, 15, 500)
        cr.set_source_rgba(0.1, 0.1, 0.12, 0.72)
        cr.rectangle(0, self.H - STRIP_H, self.W, STRIP_H)
        cr.fill()
        for i, (space, rect) in enumerate(zip(self.spaces, self.thumbs)):
            x, y, w, h = rect
            cr.save()
            rounded(cr, x, y, w, h, 7)
            cr.clip()
            paint(cr, self.walls[i], x, y, w, h)
            k = w / self.W
            for win in self.stack:
                if win.is_minimized() or not win.is_visible_on_workspace(space):
                    continue
                gx, gy, gw, gh = win.get_geometry()
                box = (x + gx * k, y + gy * k, gw * k, gh * k)
                picture = self.owner.cache.get(win.get_xid())
                if picture:
                    paint_picture(cr, picture, *box)
                else:
                    cr.set_source_rgba(0.2, 0.2, 0.23, 0.95)
                    rounded(cr, *box, 4)
                    cr.fill()
                    icon = win.get_icon()
                    if icon:
                        paint(cr, icon, box[0] + box[2] / 2 - 12, box[1] + box[3] / 2 - 12, 24, 24)
            cr.restore()
            if space == self.current:
                cr.set_source_rgb(*BLUE)
                cr.set_line_width(3)
                rounded(cr, x - 3, y - 3, w + 6, h + 6, 9)
                cr.stroke()
            text(cr, "Desktop %d" % (i + 1), x + w / 2, y - 28, 11, w)

    def on_press(self, _, e):
        self.mouse = (e.x, e.y)
        what = self.pointed()
        self.press = (what[1], e.y) if what and what[0] == "window" else None
        self.drag = None
        return True

    def on_motion(self, w, e):
        if self.press and getattr(e, "state", 0) & Gdk.ModifierType.BUTTON1_MASK:
            i, y0 = self.press
            dy = min(0, e.y - y0)
            if self.drag is not None or dy < -12:
                self.drag = (i, dy)
                self.redraw()
                return True
        return super().on_motion(w, e)

    def highlight(self, cr):
        if self.drag is not None:        # the card follows the finger up, fading out
            i, dy = self.drag
            win, (x, y, w, h) = self.tiles[i]
            cr.save()
            cr.rectangle(x - 12, y - HEAD - 12, w + 24, h + HEAD + 24)
            cr.clip()
            cr.set_source_surface(self.wall, 0, 0)
            cr.paint()
            cr.restore()
            cr.push_group()
            card(cr, win, (x, y + dy, w, h), self.owner.cache.get(win.get_xid()))
            cr.pop_group_to_source()
            cr.paint_with_alpha(max(0.15, 1 + dy / (2 * FLICK * self.H)))
            return
        what = self.pointed()
        if not what:
            return
        kind, i = what
        if kind == "desktop":
            x, y, w, h = self.thumbs[i]
            cr.set_source_rgba(1, 1, 1, 0.7)
            cr.set_line_width(2)
            rounded(cr, x - 2, y - 2, w + 4, h + 4, 8)
            cr.stroke()
            return
        x, y, w, h = self.tiles[i][1]
        outline(cr, (x, y, w, h))
        bx, by = x + w - 40, y - HEAD
        if kind == "close":
            cr.set_source_rgb(0.77, 0.17, 0.11)
            rounded(cr, bx, by, 40, HEAD, 8)
        else:
            cr.set_source_rgb(0.17, 0.17, 0.19)
            cr.rectangle(bx, by + 2, 36, HEAD - 4)
        cr.fill()
        cr.set_source_rgb(1, 1, 1)
        cr.set_line_width(1.5)
        for sign in (1, -1):
            cr.move_to(bx + 15, by + HEAD / 2 - 5 * sign)
            cr.line_to(bx + 25, by + HEAD / 2 + 5 * sign)
            cr.stroke()

    def on_click(self, _, e):
        self.mouse = (e.x, e.y)
        drag, self.press, self.drag = self.drag, None, None
        if drag is not None:
            i, dy = drag
            if dy <= -FLICK * self.H:    # flicked away: the app closes
                win = self.tiles[i][0]
                win.close(self.time())
                self.stack.remove(win)
                self.arrange()
                self.redraw(fresh=True)
            else:
                self.redraw()
            return True
        what = self.pointed()
        if not what:
            if e.y < self.H - STRIP_H:
                self.close()
            return True
        kind, i = what
        if kind == "desktop":
            self.close(self.spaces[i].activate)
        elif kind == "window":
            self.close(self.tiles[i][0].activate)
        else:
            win = self.tiles[i][0]
            win.close(self.time())
            self.stack.remove(win)
            self.arrange()
            self.redraw(fresh=True)
        return True

    def on_key(self, _, e):
        if e.keyval in (Gdk.KEY_Escape, Gdk.KEY_Return):
            self.close()
        return True


class Switcher(Screen):
    """Alt+Tab panel. With the keyboard: hold Alt, Tab moves, letting go chooses;
    click a card's cross (or press W / Delete) to close that window.
    With the touchpad: keep sliding to move, lift the fingers to choose."""
    PAD = 28

    def __init__(self, owner, keyboard=False):
        self.keyboard = keyboard
        if keyboard:             # unmanaged, so Alt+click is not taken for "move window"
            self.kind = Gtk.WindowType.POPUP
        super().__init__(owner)
        owner.screen.force_update()
        space = owner.screen.get_active_workspace()
        # minimized windows count too (like Windows' Alt+Tab); choosing one restores it.
        # is_visible_on_workspace() would leave them out, so ask is_on_workspace().
        wins = [w for w in reversed(owner.screen.get_windows_stacked())
                if owner.ordinary(w) and w.is_on_workspace(space)][:12]
        owner.remember(wins)
        self.index = 0
        self.grabbed = False
        self.layout(wins)

    def layout(self, wins):
        self.items = grid(wins, self.W - 200, self.H - 160, 180, 0, 0, 22) if wins else []
        if self.items:
            left = min(r[0] for _, r in self.items) - self.PAD
            top = min(r[1] for _, r in self.items) - HEAD - self.PAD
            self.width = max(r[0] + r[2] for _, r in self.items) + self.PAD - left
            self.height = max(r[1] + r[3] for _, r in self.items) + self.PAD - top
            self.items = [(w, (r[0] - left, r[1] - top, r[2], r[3])) for w, r in self.items]
        else:
            self.width, self.height = 420, 90

    def shape_window(self):
        # only as big as the panel, so there is little to draw
        self.window.set_default_size(self.width, self.height)
        self.window.set_size_request(self.width, self.height)
        self.window.resize(self.width, self.height)
        self.window.move((self.W - self.width) // 2, (self.H - self.height) // 2)

    def open(self):
        super().open()
        if self.keyboard:
            GLib.timeout_add(30, self.watch_keys)

    def watch_keys(self):
        if self.window is None:
            return False
        if not alt_held():
            self.choose()
            return False
        if not self.grabbed:      # the shortcut still holds the keyboard for a moment
            seat = Gdk.Display.get_default().get_default_seat()
            self.grabbed = seat.grab(self.window.get_window(), Gdk.SeatCapabilities.ALL,
                                     True, None, None, None) == Gdk.GrabStatus.SUCCESS
        return True

    def close(self, after=None):
        if self.window is not None and getattr(self, "grabbed", False):
            Gdk.Display.get_default().get_default_seat().ungrab()
            self.grabbed = False
        super().close(after)

    def render(self, cr):
        cr.set_operator(cairo.OPERATOR_SOURCE)
        cr.set_source_rgba(0, 0, 0, 0)
        cr.paint()
        cr.set_operator(cairo.OPERATOR_OVER)
        cr.set_source_rgba(0.11, 0.11, 0.13, 0.95)
        rounded(cr, 0, 0, self.width, self.height, 14)
        cr.fill()
        for win, rect in self.items:
            named_card(cr, win, rect, self.owner.cache.get(win.get_xid()))
        if not self.items:
            text(cr, "No open windows", self.width / 2, 32, 14, 380)

    def highlight(self, cr):
        if self.items:
            outline(cr, self.items[self.index][1])
        what = self.cross()
        if what is not None:
            close_button(cr, self.items[what][1], True)

    def cross(self):
        for i, (_, rect) in enumerate(self.items):
            if inside(close_spot(rect), self.mouse):
                return i

    def pointed(self):
        for i, (_, (x, y, w, h)) in enumerate(self.items):
            if inside((x, y - HEAD, w, h + HEAD), self.mouse):
                return i

    def on_motion(self, _, e):
        before = self.cross()
        self.mouse = (e.x, e.y)
        i = self.pointed()
        if i is not None and i != self.index:
            self.index = i
            self.redraw()
        elif self.cross() != before:
            self.redraw()

    def step(self, n):
        if self.items:
            self.index = (self.index + n) % len(self.items)
            self.redraw()

    def choose(self):
        self.close(self.items[self.index][0].activate if self.items else None)

    def close_item(self, i):
        win = self.items[i][0]
        xid = win.get_xid()
        win.close(self.time())
        wins = [w for w, _ in self.items if w != win]
        if not wins:
            self.close()
        else:
            self.index = min(i, len(wins) - 1)
            self.layout(wins)
            self.shape_window()
            self.redraw(fresh=True)

        def still_there():
            # the app is asking something ("save changes?"): show it to the user
            self.owner.screen.force_update()
            for w in self.owner.screen.get_windows():
                if w.get_xid() == xid:
                    self.close()
                    w.activate(self.owner.now())
            return False
        GLib.timeout_add(1500, still_there)

    def on_click(self, _, e):
        self.mouse = (e.x, e.y)
        if self.cross() is not None:
            self.close_item(self.cross())
        elif self.pointed() is not None:
            self.index = self.pointed()
            self.choose()
        else:
            self.close()
        return True

    def on_key(self, _, e):
        back = e.state & Gdk.ModifierType.SHIFT_MASK
        if e.keyval == Gdk.KEY_Escape:
            self.close()
        elif e.keyval == Gdk.KEY_Return:
            self.choose()
        elif e.keyval in (Gdk.KEY_Tab, Gdk.KEY_ISO_Left_Tab):
            self.step(-1 if back else 1)
        elif e.keyval in (Gdk.KEY_Left, Gdk.KEY_Right):
            self.step(1 if e.keyval == Gdk.KEY_Right else -1)
        elif e.keyval in (Gdk.KEY_Delete, Gdk.KEY_w, Gdk.KEY_W) and self.items:
            self.close_item(self.index)
        return True


# ------------------------------------------------------------------ control
class Overview:
    def __init__(self):
        Wnck.set_client_type(Wnck.ClientType.PAGER)
        global anchor
        anchor = self.clock = Gtk.Window(type=Gtk.WindowType.POPUP)
        anchor.add_events(Gdk.EventMask.PROPERTY_CHANGE_MASK)
        anchor.realize()
        self.screen = Wnck.Screen.get_default()
        self.screen.force_update()
        self.view = None
        self.cache = {}
        GLib.timeout_add_seconds(3, self.warm_up)

    def warm_up(self):
        """Do the slow first-time work before the first swipe."""
        geo = Gdk.Display.get_default().get_monitor(0).get_geometry()
        for space in self.screen.get_workspaces():
            wallpaper(space.get_number(), geo.width, geo.height)
        self.remember()
        return False

    def ordinary(self, w):
        return (w.get_window_type() in (Wnck.WindowType.NORMAL, Wnck.WindowType.DIALOG)
                and not w.is_skip_tasklist() and w.get_name() != "mac-overview")

    def remember(self, windows=None):
        """Keep a picture of windows on this desktop for when they are hidden."""
        self.screen.force_update()
        if windows is None:
            windows = [w for w in self.screen.get_windows() if self.ordinary(w)]
        space = self.screen.get_active_workspace()
        for w in windows:
            if w.is_minimized() or not w.is_visible_on_workspace(space):
                continue
            picture = capture(w)
            if picture:
                self.cache[w.get_xid()] = picture
        alive = {w.get_xid() for w in self.screen.get_windows()}
        for xid in list(self.cache):
            if xid not in alive:
                del self.cache[xid]

    def mode(self):
        if self.view is None:
            return None
        return "switch" if isinstance(self.view, Switcher) else "windows"

    def show(self, mode):
        if self.view is not None:
            self.view.close()
        self.view = (Switcher if mode == "switch" else TaskView)(self)
        self.view.open()

    def close(self):
        if self.view is not None:
            self.view.close()

    def alt_tab(self, n):
        """Alt+Tab (n=1) or Alt+Shift+Tab (n=-1)."""
        if self.mode() == "switch":
            return self.view.step(n)
        if self.view is not None:
            self.view.close()
        self.view = Switcher(self, keyboard=True)
        self.view.step(n)
        self.view.open()

    def step(self, n):
        if self.mode() == "switch":
            self.view.step(n)

    def choose(self):
        if self.mode() == "switch":
            self.view.choose()

    def now(self):
        """X server time, needed to be allowed to change desktops."""
        return GdkX11.x11_get_server_time(self.clock.get_window())

    def closed(self, view):
        if self.view is view:
            self.view = None


if __name__ == "__main__":
    o = Overview()
    o.closed = lambda view: Gtk.main_quit()
    GLib.idle_add(lambda: o.show(sys.argv[1] if len(sys.argv) > 1 else "windows"))
    if len(sys.argv) > 2:                      # take a screenshot, then close
        GLib.timeout_add(700, lambda: o.view and hasattr(o.view, "step") and o.view.step(1))
        GLib.timeout_add(1800, lambda: subprocess.run(["scrot", "-o", sys.argv[2]]) and False)
        GLib.timeout_add(2300, lambda: o.close())
    Gtk.main()

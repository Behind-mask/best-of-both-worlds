# Settings > Wallpaper: choose the desktop picture and the lock/login screen picture separately.
# Desktop: sets every xfce4-desktop "last-image". Lock screen: saves a 1920x1080 copy to
# /var/lib/bobw-greeter/wallpaper.jpg, which the login/lock screen reads (folder made by
# greeter/setup.sh and owned by you, so no password is needed).
import hashlib
import math
import os
import subprocess
import threading
import time

import gi
gi.require_version('Gtk', '3.0')
gi.require_version('Gdk', '3.0')
gi.require_version('GdkPixbuf', '2.0')
gi.require_version('PangoCairo', '1.0')
from gi.repository import Gdk, GdkPixbuf, Gio, GLib, Gtk, Pango, PangoCairo  # noqa: E402

LOCK_DIR = '/var/lib/bobw-greeter'
LOCK_FILE = os.path.join(LOCK_DIR, 'wallpaper.jpg')
LOCK_FALLBACK = '/usr/share/bobw-greeter/wallpaper.jpg'
HOME = os.path.expanduser('~')
FOLDERS = [os.path.join(HOME, 'Pictures'), os.path.join(HOME, '.local/share/backgrounds'),
           '/usr/share/backgrounds', '/usr/share/xfce4/backdrops']
EXTS = ('.jpg', '.jpeg', '.png', '.webp')
PW, PH = 300, 169          # preview size
TW, TH = 144, 81           # gallery thumbnail size
THUMBS = os.path.join(os.environ.get('XDG_CACHE_HOME') or os.path.join(HOME, '.cache'), 'wallpaper-settings')

CSS = b"""
.wp-page-title { font-weight: 700; font-size: 15px; }
.wp-title { font-weight: 700; font-size: 13px; }
.wp-sub { font-size: 11px; opacity: 0.7; }
.wp-thumb { padding: 3px; border-radius: 9px; background: transparent; border: none; box-shadow: none; }
.wp-thumb:hover { background: alpha(#0a7aff, 0.25); }
.wp-thumb.selected { background: #0a7aff; }
.wp-msg { color: #ff453a; font-size: 12px; }
"""


def xfconf(*args):
    return subprocess.run(['xfconf-query', '-c', 'xfce4-desktop', *args],
                          capture_output=True, text=True).stdout


def desktop_props():
    return [p for p in xfconf('-l').split() if p.endswith('/last-image')]


def monitor_name():
    d = Gdk.Display.get_default()
    m = d.get_primary_monitor() or d.get_monitor(0)
    return (m.get_model() or '') if m else ''


def current_desktop(name=None):
    """Desktop picture path. Pass name (from monitor_name()) when calling from a thread."""
    props = desktop_props()
    if name is None:
        name = monitor_name()
    for p in props:
        if name and f'/monitor{name}/workspace0/' in p:
            return xfconf('-p', p).strip()
    return xfconf('-p', props[0]).strip() if props else ''


def current_lock():
    for p in (LOCK_FILE, LOCK_FALLBACK):
        if os.path.isfile(p):
            return p
    return ''


def cover(pb, w, h):
    s = max(w / pb.get_width(), h / pb.get_height())
    sw, sh = max(w, round(pb.get_width() * s)), max(h, round(pb.get_height() * s))
    pb = pb.scale_simple(sw, sh, GdkPixbuf.InterpType.BILINEAR)
    return pb.new_subpixbuf((sw - w) // 2, (sh - h) // 2, w, h).copy()


def load_cover(path, w, h):
    """A w x h picture of path. Small copies are kept in ~/.cache/wallpaper-settings, so
    big photos (one took 1.4 s to shrink) are only decoded once."""
    try:
        st = os.stat(path)
        key = hashlib.sha1(f'{os.path.realpath(path)}|{st.st_mtime_ns}|{st.st_size}|{w}x{h}'.encode()).hexdigest()
        cached = os.path.join(THUMBS, key + '.png')
    except OSError:
        return None
    try:
        return GdkPixbuf.Pixbuf.new_from_file(cached)
    except GLib.Error:
        pass
    try:
        # decode at a reduced size first: much faster for big photos
        pb = GdkPixbuf.Pixbuf.new_from_file_at_scale(path, w * 2, h * 2, True)
        pb = cover(pb, w, h)
    except GLib.Error:
        return None
    try:
        os.makedirs(THUMBS, exist_ok=True)
        pb.savev(cached + '.tmp', 'png', [], [])
        os.replace(cached + '.tmp', cached)
    except (GLib.Error, OSError):
        pass
    return pb


def rounded(cr, x, y, w, h, r):
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 1.5 * math.pi)
    cr.close_path()


class Preview(Gtk.DrawingArea):
    def __init__(self, lock):
        super().__init__()
        self.lock = lock
        self.pb = None
        self.set_size_request(PW, PH)
        self.connect('draw', self.on_draw)

    def set_path(self, path):
        self.set_picture(load_cover(path, PW, PH) if path else None)

    def set_picture(self, pb):
        self.pb = pb
        self.queue_draw()
        return False

    def text(self, cr, s, px, weight, y, alpha=0.95):
        lay = PangoCairo.create_layout(cr)
        lay.set_font_description(Pango.FontDescription(f'Ubuntu Sans {weight} {px}px'))
        lay.set_text(s, -1)
        _i, log = lay.get_pixel_extents()
        cr.set_source_rgba(1, 1, 1, alpha)
        cr.move_to((PW - log.width) / 2 - log.x, y)
        PangoCairo.show_layout(cr, lay)

    def on_draw(self, _w, cr):
        rounded(cr, 0.5, 0.5, PW - 1, PH - 1, 10)
        cr.save()
        cr.clip()
        if self.pb:
            Gdk.cairo_set_source_pixbuf(cr, self.pb, 0, 0)
        else:
            cr.set_source_rgb(0.3, 0.3, 0.32)
        cr.paint()
        if self.lock:     # a tiny lock screen on top, so it is clear what this is
            now = time.localtime()
            self.text(cr, time.strftime('%A %-d %B', now), 8, 600, 14)
            self.text(cr, time.strftime('%-I:%M', now), 30, 700, 22, 0.88)
            cr.arc(PW / 2, PH - 38, 9, 0, 2 * math.pi)
            cr.set_source_rgba(0.62, 0.64, 0.68, 0.95)
            cr.fill()
            rounded(cr, PW / 2 - 30, PH - 22, 60, 9, 4.5)
            cr.set_source_rgba(1, 1, 1, 0.3)
            cr.fill()
        else:             # a tiny top bar and dock
            cr.rectangle(0, 0, PW, 7)
            cr.set_source_rgba(0.1, 0.1, 0.12, 0.6)
            cr.fill()
            rounded(cr, PW / 2 - 55, PH - 16, 110, 12, 4)
            cr.set_source_rgba(1, 1, 1, 0.28)
            cr.fill()
        cr.restore()
        rounded(cr, 0.5, 0.5, PW - 1, PH - 1, 10)
        cr.set_source_rgba(0, 0, 0, 0.18)
        cr.set_line_width(1)
        cr.stroke()


class Page:
    """The Wallpaper page of Settings: host is the Settings app (host.win is its window)."""
    def __init__(self, host):
        self.host = host
        prov = Gtk.CssProvider()
        prov.load_from_data(CSS)
        Gtk.StyleContext.add_provider_for_screen(Gdk.Screen.get_default(), prov,
                                                 Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
        self.widget = self.build()

    # ------------------------------------------------------------ layout
    def build(self):
        outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        outer.set_margin_top(18)
        outer.set_margin_bottom(14)
        outer.set_margin_start(22)
        outer.set_margin_end(22)
        t = Gtk.Label(label='Wallpaper', xalign=0)
        t.get_style_context().add_class('wp-page-title')
        outer.pack_start(t, False, False, 0)

        cards = Gtk.Box(spacing=24, homogeneous=True)
        self.desk_prev, desk = self.card('Desktop', 'Behind your windows and apps', False)
        self.lock_prev, lock = self.card('Lock Screen', 'When the screen is locked and at login', True)
        cards.pack_start(desk, True, True, 0)
        cards.pack_start(lock, True, True, 0)
        outer.pack_start(cards, False, False, 0)

        self.msg = Gtk.Label(xalign=0)
        self.msg.get_style_context().add_class('wp-msg')
        self.msg.set_line_wrap(True)
        self.msg.set_no_show_all(True)
        outer.pack_start(self.msg, False, False, 0)

        outer.pack_start(Gtk.Separator(), False, False, 2)

        head = Gtk.Box(spacing=10)
        t = Gtk.Label(label='Pictures', xalign=0)
        t.get_style_context().add_class('wp-title')
        head.pack_start(t, False, False, 0)
        head.pack_end(self.target_switch(), False, False, 0)
        lab = Gtk.Label(label='Click a picture to use it for:')
        lab.get_style_context().add_class('wp-sub')
        head.pack_end(lab, False, False, 0)
        outer.pack_start(head, False, False, 0)

        self.flow = Gtk.FlowBox()
        self.flow.set_selection_mode(Gtk.SelectionMode.NONE)
        self.flow.set_homogeneous(True)
        self.flow.set_max_children_per_line(8)
        self.flow.set_row_spacing(6)
        self.flow.set_column_spacing(6)
        self.flow.set_valign(Gtk.Align.START)
        sc = Gtk.ScrolledWindow()
        sc.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        sc.add(self.flow)
        outer.pack_start(sc, True, True, 0)
        # pictures fill in from a thread, so the page shows at once
        name = monitor_name()
        threading.Thread(target=lambda: (self.load_previews(name), self.load_gallery(name)),
                         daemon=True).start()
        return outer

    def card(self, title, sub, lock):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        prev = Preview(lock)
        prev.set_halign(Gtk.Align.CENTER)
        box.pack_start(prev, False, False, 0)
        t = Gtk.Label(label=title)
        t.get_style_context().add_class('wp-title')
        t.set_margin_top(4)
        box.pack_start(t, False, False, 0)
        s = Gtk.Label(label=sub)
        s.get_style_context().add_class('wp-sub')
        box.pack_start(s, False, False, 0)
        row = Gtk.Box(spacing=8)
        row.set_halign(Gtk.Align.CENTER)
        row.set_margin_top(4)
        b = Gtk.Button(label='Choose Picture…')
        b.connect('clicked', lambda *_: self.choose_file(lock))
        row.pack_start(b, False, False, 0)
        if lock:
            same = Gtk.Button(label='Same as Desktop')
            same.connect('clicked', lambda *_: self.apply(current_desktop(), 'lock'))
            row.pack_start(same, False, False, 0)
        else:
            same = Gtk.Button(label='Same as Lock Screen')
            same.connect('clicked', lambda *_: self.apply(current_lock(), 'desktop'))
            row.pack_start(same, False, False, 0)
        box.pack_start(row, False, False, 0)
        return prev, box

    def target_switch(self):
        box = Gtk.Box()
        box.get_style_context().add_class('linked')
        self.target = 'desktop'
        first = None
        for label, key in (('Desktop', 'desktop'), ('Lock Screen', 'lock'), ('Both', 'both')):
            b = Gtk.RadioButton.new_with_label_from_widget(first, label)
            b.set_mode(False)      # looks like a segmented control
            b.connect('toggled', self.on_target, key)
            first = first or b
            box.pack_start(b, False, False, 0)
        return box

    def on_target(self, b, key):
        if b.get_active():
            self.target = key

    # ------------------------------------------------------------ gallery
    def load_gallery(self, name):
        seen, paths = set(), []
        for p in (current_desktop(name), current_lock()):
            if p and os.path.isfile(p):
                paths.append(p)
        for d in FOLDERS:
            try:
                names = sorted(os.listdir(d))
            except OSError:
                continue
            for n in names:
                if n.lower().endswith(EXTS) and not n.startswith('.'):
                    paths.append(os.path.join(d, n))
        for p in paths:
            real = os.path.realpath(p)
            if real in seen or real in (os.path.realpath(LOCK_FILE), os.path.realpath(LOCK_FALLBACK)):
                continue
            seen.add(real)
            pb = load_cover(p, TW, TH)
            if pb:
                GLib.idle_add(self.add_thumb, p, pb)

    def add_thumb(self, path, pb):
        b = Gtk.Button()
        b.get_style_context().add_class('wp-thumb')
        b.set_tooltip_text(os.path.basename(path))
        b.set_relief(Gtk.ReliefStyle.NONE)
        img = Gtk.DrawingArea()
        img.set_size_request(TW, TH)

        def draw(_w, cr, pb=pb):
            rounded(cr, 0, 0, TW, TH, 7)
            cr.clip()
            Gdk.cairo_set_source_pixbuf(cr, pb, 0, 0)
            cr.paint()
        img.connect('draw', draw)
        b.add(img)
        b.connect('clicked', lambda *_: self.apply(path, self.target))
        b.show_all()
        self.flow.add(b)
        return False

    # ------------------------------------------------------------ actions
    def choose_file(self, lock):
        dlg = Gtk.FileChooserNative.new('Choose a Picture', self.host.win, Gtk.FileChooserAction.OPEN,
                                        'Choose', 'Cancel')
        f = Gtk.FileFilter()
        f.set_name('Pictures')
        f.add_pixbuf_formats()
        dlg.add_filter(f)
        pics = os.path.join(HOME, 'Pictures')
        if os.path.isdir(pics):
            dlg.set_current_folder(pics)
        if dlg.run() == Gtk.ResponseType.ACCEPT:
            self.apply(dlg.get_filename(), 'lock' if lock else 'desktop')
        dlg.destroy()

    def apply(self, path, target):
        if not path or not os.path.isfile(path):
            return
        self.msg.hide()
        if target in ('desktop', 'both'):
            self.set_desktop(path)
        if target in ('lock', 'both'):
            self.set_lock(path)
        self.refresh_previews()

    def set_desktop(self, path):
        for p in desktop_props():
            subprocess.run(['xfconf-query', '-c', 'xfce4-desktop', '-p', p, '-s', path])

    def set_lock(self, path):
        if not os.access(LOCK_DIR, os.W_OK):
            self.show_msg('The lock screen picture needs a one-time setup. In a terminal run:\n'
                          'sudo sh ~/best-of-both-worlds/greeter/setup.sh')
            return
        try:
            pb = GdkPixbuf.Pixbuf.new_from_file(path)
            d = Gdk.Display.get_default()
            m = d.get_primary_monitor() or d.get_monitor(0)
            g = m.get_geometry()
            sc = m.get_scale_factor()
            pb = cover(pb, g.width * sc, g.height * sc)
            tmp = LOCK_FILE + '.new'
            pb.savev(tmp, 'jpeg', ['quality'], ['92'])
            os.chmod(tmp, 0o644)
            os.replace(tmp, LOCK_FILE)
        except (GLib.Error, OSError) as e:
            self.show_msg(f'Could not set the lock screen picture: {e}')

    def show_msg(self, text):
        self.msg.set_text(text)
        self.msg.show()

    def load_previews(self, name):
        """In a thread: the two big previews."""
        for prev, path in ((self.desk_prev, current_desktop(name)), (self.lock_prev, current_lock())):
            pb = load_cover(path, PW, PH) if path else None
            GLib.idle_add(prev.set_picture, pb)

    def refresh_previews(self):
        name = monitor_name()
        threading.Thread(target=self.load_previews, args=(name,), daemon=True).start()


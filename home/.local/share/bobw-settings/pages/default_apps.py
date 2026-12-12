# Settings > Default Apps, like Windows Settings > Apps > Default apps.
#   system-settings default-apps            the main list: web browser, email, music, video…
#   system-settings default-apps --types    straight to "Choose defaults by file type"
#   system-settings default-apps --links    straight to "Choose defaults by link type"
# Each row shows the app that opens that kind of thing now; click it to pick another.
# A choice is written everywhere Linux looks for one, so every app agrees:
#   ~/.config/mimeapps.list           what most apps use (GIO, xdg-open)
#   ~/.config/xfce4/helpers.rc        Xfce's own preferred browser, email, files, terminal
#   Flatpak's saved choices           Flatpak apps (Teams…) open links through a portal that
#                                     remembers a choice per app: those are kept in step too,
#                                     or Teams would keep opening the old browser.
import os
import re
import shutil
import subprocess
import sys
import threading

import gi
gi.require_version('Gtk', '3.0')
gi.require_version('Gdk', '3.0')
from gi.repository import Gdk, Gio, GLib, Gtk, Pango  # noqa: E402

HOME = os.path.expanduser('~')
HELPERS_RC = os.path.join(GLib.get_user_config_dir(), 'xfce4', 'helpers.rc')
HELPERS_DIRS = [os.path.join(GLib.get_user_data_dir(), 'xfce4', 'helpers')] + \
    [os.path.join(d, 'xfce4', 'helpers') for d in GLib.get_system_data_dirs()]
SHOW_MAX = 150      # rows on the file/link type pages before you have to search

CSS = b"""
.da-page-title { font-weight: 700; font-size: 15px; }
.da-group {
  background-color: alpha(currentColor, 0.045); border-radius: 10px;
  border: 1px solid alpha(currentColor, 0.09);
}
.da-row { padding: 9px 12px; }
.da-row-button { padding: 0; border-radius: 0; border: none; box-shadow: none;
  background: transparent; background-image: none; }
.da-row-button:hover { background-color: alpha(currentColor, 0.05); }
.da-group > .da-sep { min-height: 1px; background-color: alpha(currentColor, 0.09);
  margin: 0 12px; }
.da-name { font-weight: 600; font-size: 13px; }
.da-status { font-size: 11px; opacity: 0.7; }
.da-section { font-weight: 700; font-size: 13px; margin: 6px 4px 0 4px; }
.da-chevron { opacity: 0.45; }
.da-back { padding: 2px 6px; border: none; box-shadow: none; background: transparent; }
.da-back:hover { background-color: alpha(currentColor, 0.08); }
.da-picker { padding: 3px 8px; }
.da-picker-label { font-size: 13px; }
.da-choice { padding: 6px 10px; border: none; box-shadow: none; background: transparent;
  background-image: none; border-radius: 6px; }
.da-choice:hover { background-color: alpha(currentColor, 0.08); }
"""

# key, name, what it opens, symbol, badge colour, file/link types (first is the one shown),
# Xfce helper category (or None).
CATEGORIES = [
    ('browser', 'Web browser', 'Links and web pages', 'web-browser-symbolic', '#0a7aff',
     ['x-scheme-handler/https', 'x-scheme-handler/http', 'text/html', 'application/xhtml+xml',
      'x-scheme-handler/about', 'x-scheme-handler/unknown'], 'WebBrowser'),
    ('mail', 'Email', 'Email links (mailto:)', 'mail-unread-symbolic', '#0a7aff',
     ['x-scheme-handler/mailto'], 'MailReader'),
    ('music', 'Music player', 'MP3, M4A, FLAC, WAV, OGG…', 'audio-x-generic-symbolic', '#ff2d55',
     ['audio/mpeg', 'audio/mp4', 'audio/x-m4a', 'audio/flac', 'audio/x-flac', 'audio/ogg',
      'audio/x-vorbis+ogg', 'audio/x-opus+ogg', 'audio/x-wav', 'audio/wav', 'audio/aac',
      'audio/x-aac', 'audio/webm', 'audio/x-ms-wma'], None),
    ('video', 'Video player', 'MP4, MKV, WebM, AVI, MOV…', 'video-x-generic-symbolic', '#af52de',
     ['video/mp4', 'video/x-matroska', 'video/webm', 'video/x-msvideo', 'video/quicktime',
      'video/mpeg', 'video/ogg', 'video/3gpp', 'video/x-flv', 'video/x-ms-wmv', 'video/mp2t'], None),
    ('photos', 'Photo viewer', 'JPEG, PNG, GIF, WebP, HEIC…', 'image-x-generic-symbolic', '#ff9500',
     ['image/jpeg', 'image/png', 'image/gif', 'image/bmp', 'image/webp', 'image/tiff',
      'image/heic', 'image/heif', 'image/avif', 'image/x-icon'], None),
    ('pdf', 'PDF viewer', 'PDF documents', 'x-office-document-symbolic', '#ff3b30',
     ['application/pdf'], None),
    ('text', 'Text editor', 'Plain text files', 'accessories-text-editor-symbolic', '#8e8e93',
     ['text/plain', 'text/markdown', 'text/x-log'], None),
    ('files', 'File manager', 'Folders', 'folder-symbolic', '#34c759',
     ['inode/directory'], 'FileManager'),
    ('archive', 'Archives', 'ZIP, 7Z, RAR, TAR…', 'package-x-generic-symbolic', '#a2845e',
     ['application/zip', 'application/x-7z-compressed', 'application/x-rar',
      'application/vnd.rar', 'application/x-tar', 'application/x-compressed-tar',
      'application/x-bzip-compressed-tar', 'application/x-xz-compressed-tar', 'application/gzip'],
     None),
    ('calendar', 'Calendar', 'Calendar invites (.ics)', 'x-office-calendar-symbolic', '#ff3b30',
     ['text/calendar'], None),
    ('terminal', 'Terminal', 'Command line windows', 'utilities-terminal-symbolic', '#3a3a3c',
     [], 'TerminalEmulator'),
]

# Setting one of these types on its own also sets Xfce's matching preferred app.
TYPE_HELPER = {'x-scheme-handler/https': 'WebBrowser', 'x-scheme-handler/http': 'WebBrowser',
               'x-scheme-handler/mailto': 'MailReader', 'inode/directory': 'FileManager'}
WEB = ('x-scheme-handler/http', 'x-scheme-handler/https')


# ------------------------------------------------------------------ finding apps
def default_for(ctype):
    try:
        return Gio.AppInfo.get_default_for_type(ctype, False)
    except (GLib.Error, TypeError):
        return None


def dedupe(apps, keep=None):
    """One entry per app name (Brave installs two launchers with the same name), sorted."""
    seen = {}
    for a in apps:
        k = a.get_display_name().casefold()
        if k not in seen or (keep and a.get_id() == keep.get_id()):
            seen[k] = a
    return sorted(seen.values(), key=lambda a: a.get_display_name().casefold())


def apps_for(ctype):
    apps = [a for a in Gio.AppInfo.get_all_for_type(ctype) if a.should_show()]
    return dedupe(apps, default_for(ctype))


def terminals():
    out = []
    for a in Gio.AppInfo.get_all():
        cats = a.get_categories() if isinstance(a, Gio.DesktopAppInfo) else None
        if a.should_show() and cats and 'TerminalEmulator' in cats.split(';'):
            out.append(a)
    return dedupe(out)


def supports(app, ctype):
    return ctype in (app.get_supported_types() or [])


# ------------------------------------------------------------------ Xfce's preferred apps
def read_rc():
    try:
        with open(HELPERS_RC) as f:
            return f.read().splitlines()
    except OSError:
        return []


def helper_for(category):
    """The helper id Xfce uses now for a category, e.g. 'brave-browser'."""
    for line in read_rc():
        if line.startswith(category + '='):
            return line.split('=', 1)[1].strip()
    return None


def helper_file(hid):
    for d in HELPERS_DIRS:
        p = os.path.join(d, hid + '.desktop')
        if os.path.isfile(p):
            return p
    return None


def helper_app(category, options):
    """(app, name) for Xfce's current helper of a category, matched to an installed app."""
    hid = helper_for(category)
    path = helper_file(hid) if hid else None
    if not path:
        return None, None
    kf = GLib.KeyFile()
    try:
        kf.load_from_file(path, GLib.KeyFileFlags.NONE)
    except GLib.Error:
        return None, hid

    def get(key):
        try:
            return kf.get_string('Desktop Entry', key)
        except GLib.Error:
            return ''
    ours = get('X-BOBW-App')
    if ours:
        try:
            return Gio.DesktopAppInfo.new(ours), None
        except TypeError:
            pass
    bins = [b for b in get('X-XFCE-Binaries').split(';') if b]
    cmd = get('X-XFCE-Commands').split(';')[0].split()
    if cmd and cmd[0] != '%B':
        bins.append(cmd[0])
    def names(cmd):
        """A command's name, and the name of the program it really is (x-terminal-emulator
        -> lite-terminal through /etc/alternatives)."""
        full = shutil.which(cmd) or cmd
        return {os.path.basename(cmd), os.path.basename(os.path.realpath(full))}
    want = set().union(*(names(b) for b in bins)) if bins else set()
    want.add(get('Name'))
    for a in options:
        mine = names(a.get_executable()) if a.get_executable() else set()
        if mine & want or (a.get_id() or '')[:-len('.desktop')] in want:
            return a, None
    return None, get('Name') or hid


def plain_command(app):
    """The app's command without %u, %F, @@u… placeholders."""
    cmd = app.get_commandline() or app.get_executable() or ''
    cmd = re.sub(r'\s+(@@[a-z]?|%[a-zA-Z])(?=\s|$)', '', cmd)
    return cmd.strip()


def set_helper(category, app):
    """Makes `app` Xfce's preferred app for a category (what Preferred Applications does)."""
    cmd = plain_command(app)
    if not cmd:
        return
    param = f'{cmd} "mailto:%s"' if category == 'MailReader' else f'{cmd} "%s"'
    icon = app.get_icon()
    hid = f'bobw-{category}'
    lines = ['[Desktop Entry]', 'NoDisplay=true', 'Version=1.0', 'Type=X-XFCE-Helper',
             f'X-XFCE-Category={category}', f'X-XFCE-Commands={cmd}',
             f'X-XFCE-CommandsWithParameter={param}',
             f'Icon={icon.to_string() if icon else ""}', f'Name={app.get_display_name()}',
             f'X-BOBW-App={app.get_id()}']
    os.makedirs(HELPERS_DIRS[0], exist_ok=True)
    with open(os.path.join(HELPERS_DIRS[0], hid + '.desktop'), 'w') as f:
        f.write('\n'.join(lines) + '\n')
    rc = [line for line in read_rc() if not line.startswith(category + '=')]
    rc.append(f'{category}={hid}')
    os.makedirs(os.path.dirname(HELPERS_RC), exist_ok=True)
    with open(HELPERS_RC, 'w') as f:
        f.write('\n'.join(rc) + '\n')


# ------------------------------------------------------------------ Flatpak's saved choices
def sync_flatpak(types, app):
    """Flatpak apps open files and links through the desktop portal, which remembers one app
    per Flatpak app and type, ahead of the default. Point those saved choices at the new
    default; for web links, give every Flatpak app one, so none asks 'which app?'."""
    if not shutil.which('flatpak'):
        return
    types = set(types)

    def work():
        try:
            table = subprocess.run(['flatpak', 'permissions', 'desktop-used-apps'],
                                   capture_output=True, text=True, timeout=15).stdout
            pairs = set()
            for line in table.splitlines():
                parts = line.split('\t')
                if len(parts) >= 3 and parts[1] in types:
                    pairs.add((parts[1], parts[2]))
            if types & set(WEB):
                flatpaks = subprocess.run(['flatpak', 'list', '--app', '--columns=application'],
                                          capture_output=True, text=True, timeout=15).stdout.split()
                pairs |= {(t, fp) for t in types & set(WEB) for fp in flatpaks}
            for t, fp in sorted(pairs):
                subprocess.run(['flatpak', 'permission-set', 'desktop-used-apps', t, fp,
                                app.get_id(), '3', '3'], capture_output=True, timeout=15)
        except (OSError, subprocess.SubprocessError) as e:
            print('settings: default apps: flatpak:', e, file=sys.stderr)
    threading.Thread(target=work, daemon=True).start()


def make_default(app, types, primary=None):
    """Makes `app` the default for each type it can open (and always for `primary`)."""
    done = []
    for t in types:
        if t == primary or supports(app, t):
            app.set_as_default_for_type(t)
            done.append(t)
    for cat in {TYPE_HELPER[t] for t in done if t in TYPE_HELPER}:
        set_helper(cat, app)
    sync_flatpak(done, app)


# ------------------------------------------------------------------ file types
def extensions():
    """mime type -> ['.png', …] from the shared MIME database."""
    out = {}
    for d in [GLib.get_user_data_dir()] + list(GLib.get_system_data_dirs()):
        try:
            with open(os.path.join(d, 'mime', 'globs2')) as f:
                for line in f:
                    parts = line.rstrip('\n').split(':')
                    if len(parts) < 3 or line.startswith('#'):
                        continue
                    glob = parts[2]
                    if re.fullmatch(r'\*\.[A-Za-z0-9+_.-]+', glob):
                        ext = glob[1:].lower()
                        lst = out.setdefault(parts[1], [])
                        if ext not in lst:
                            lst.append(ext)
        except OSError:
            pass
    return out


def known_types():
    """Every file and link type that some installed app says it can open."""
    types = set()
    for a in Gio.AppInfo.get_all():
        if a.should_show():
            types.update(a.get_supported_types() or [])
    return types


# ------------------------------------------------------------------ small widgets
class Badge(Gtk.DrawingArea):
    """A round coloured icon with a white symbol, like macOS System Settings."""
    def __init__(self, icon, colour, size=30):
        super().__init__()
        self.size = size
        self.bg = Gdk.RGBA()
        self.bg.parse(colour)
        self.set_size_request(size, size)
        self.set_valign(Gtk.Align.CENTER)
        theme = Gtk.IconTheme.get_default()
        px = int(size * 0.55)
        info = theme.lookup_icon(icon, px, Gtk.IconLookupFlags.FORCE_SIZE) or \
            theme.lookup_icon('application-x-executable-symbolic', px, Gtk.IconLookupFlags.FORCE_SIZE)
        white = Gdk.RGBA()
        white.parse('#ffffff')
        self.pb = None
        if info:
            try:
                self.pb = info.load_symbolic(white, None, None, None)[0]
            except GLib.Error:
                pass
        self.connect('draw', self.on_draw)

    def on_draw(self, _w, cr):
        r = self.size / 2
        cr.arc(r, r, r, 0, 6.2832)
        Gdk.cairo_set_source_rgba(cr, self.bg)
        cr.fill()
        if self.pb:
            Gdk.cairo_set_source_pixbuf(cr, self.pb, (self.size - self.pb.get_width()) / 2,
                                        (self.size - self.pb.get_height()) / 2)
            cr.paint()


def label(text, cls, **kw):
    lb = Gtk.Label(label=text, xalign=0, **kw)
    lb.get_style_context().add_class(cls)
    return lb


def group(rows):
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    box.get_style_context().add_class('da-group')
    for i, r in enumerate(rows):
        if i:
            sep = Gtk.Box()
            sep.get_style_context().add_class('da-sep')
            box.pack_start(sep, False, False, 0)
        box.pack_start(r, False, False, 0)
    return box


def app_icon(app, size=20):
    img = Gtk.Image.new_from_gicon(app.get_icon(), Gtk.IconSize.LARGE_TOOLBAR) if app and app.get_icon() \
        else Gtk.Image.new_from_icon_name('application-x-executable', Gtk.IconSize.LARGE_TOOLBAR)
    img.set_pixel_size(size)
    return img


class Picker(Gtk.Button):
    """The button on the right of a row: the current app; click to choose another."""
    def __init__(self, owner, current, options, apply, ctype=None):
        super().__init__()
        self.owner, self.current, self.options, self.apply, self.ctype = owner, current, options, apply, ctype
        self.get_style_context().add_class('da-picker')
        self.set_valign(Gtk.Align.CENTER)
        self.box = Gtk.Box(spacing=7)
        self.add(self.box)
        self.connect('clicked', self.open)
        owner.pickers.add(self)
        self.connect('destroy', lambda *_: owner.pickers.discard(self))
        self.update()

    def update(self):
        for c in self.box.get_children():
            c.destroy()
        app, name = self.current()
        if app:
            self.box.pack_start(app_icon(app), False, False, 0)
            text = app.get_display_name()
        else:
            self.box.pack_start(Gtk.Image.new_from_icon_name('list-add-symbolic', Gtk.IconSize.MENU),
                                False, False, 0)
            text = name or 'Choose a default'
        lb = label(text, 'da-picker-label', ellipsize=Pango.EllipsizeMode.END, max_width_chars=22)
        self.box.pack_start(lb, False, False, 0)
        arrow = Gtk.Image.new_from_icon_name('pan-down-symbolic', Gtk.IconSize.MENU)
        arrow.get_style_context().add_class('da-chevron')
        self.box.pack_start(arrow, False, False, 0)
        self.set_tooltip_text(f'Opens with {text}. Click to choose another app.' if app else
                              'Click to choose the app that opens these')
        self.box.show_all()

    def open(self, *_):
        pop = Gtk.Popover(relative_to=self, position=Gtk.PositionType.BOTTOM)
        outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2, margin=6)
        outer.pack_start(label('Choose an app', 'da-status', margin_start=10, margin_bottom=4,
                               margin_top=2), False, False, 0)
        lst = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1)
        cur = self.current()[0]
        opts = self.options()
        for a in opts:
            b = Gtk.Button(relief=Gtk.ReliefStyle.NONE)
            b.get_style_context().add_class('da-choice')
            row = Gtk.Box(spacing=10)
            row.pack_start(app_icon(a, 24), False, False, 0)
            row.pack_start(label(a.get_display_name(), 'da-name'), True, True, 0)
            if cur and a.get_id() == cur.get_id():
                row.pack_end(Gtk.Image.new_from_icon_name('object-select-symbolic', Gtk.IconSize.MENU),
                             False, False, 0)
            b.add(row)
            b.connect('clicked', lambda _b, a=a: (pop.popdown(), self.choose(a)))
            lst.pack_start(b, False, False, 0)
        if not opts:
            lst.pack_start(label('No installed app says it can open these.', 'da-status',
                                 margin=10), False, False, 0)
        sc = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER,
                                propagate_natural_height=True, max_content_height=380,
                                min_content_width=260)
        sc.add(lst)
        outer.pack_start(sc, False, False, 0)
        if self.ctype:
            outer.pack_start(Gtk.Separator(margin_top=4, margin_bottom=4), False, False, 0)
            more = Gtk.Button(label='Look for another app on this PC…', relief=Gtk.ReliefStyle.NONE)
            more.get_style_context().add_class('da-choice')
            more.connect('clicked', lambda *_: (pop.popdown(), self.more()))
            outer.pack_start(more, False, False, 0)
        pop.add(outer)
        outer.show_all()
        pop.popup()

    def more(self):
        dlg = Gtk.AppChooserDialog.new_for_content_type(self.owner.win, Gtk.DialogFlags.MODAL, self.ctype)
        dlg.get_widget().set_show_all(True)
        dlg.get_widget().set_show_default(True)
        app = dlg.get_app_info() if dlg.run() == Gtk.ResponseType.OK else None
        dlg.destroy()
        if app:
            self.choose(app)

    def choose(self, app):
        try:
            self.apply(app)
        except (GLib.Error, OSError) as e:
            dlg = Gtk.MessageDialog(transient_for=self.owner.win, modal=True,
                                    message_type=Gtk.MessageType.ERROR, buttons=Gtk.ButtonsType.OK,
                                    text=f'Could not make {app.get_display_name()} the default',
                                    secondary_text=getattr(e, 'message', None) or str(e))
            dlg.run()
            dlg.destroy()
        self.owner.update_all()


def picker_row(owner, badge, name, sub, picker):
    row = Gtk.Box(spacing=12)
    row.get_style_context().add_class('da-row')
    if badge:
        row.pack_start(badge, False, False, 0)
    txt = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2, valign=Gtk.Align.CENTER)
    txt.pack_start(label(name, 'da-name', ellipsize=Pango.EllipsizeMode.END), False, False, 0)
    if sub:
        txt.pack_start(label(sub, 'da-status', ellipsize=Pango.EllipsizeMode.END), False, False, 0)
    row.pack_start(txt, True, True, 0)
    row.pack_end(picker, False, False, 0)
    return row


def nav_row(name, sub, icon, colour, cb):
    b = Gtk.Button(relief=Gtk.ReliefStyle.NONE)
    b.get_style_context().add_class('da-row-button')
    row = Gtk.Box(spacing=12)
    row.get_style_context().add_class('da-row')
    row.pack_start(Badge(icon, colour), False, False, 0)
    txt = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2, valign=Gtk.Align.CENTER)
    txt.pack_start(label(name, 'da-name'), False, False, 0)
    txt.pack_start(label(sub, 'da-status'), False, False, 0)
    row.pack_start(txt, True, True, 0)
    chev = Gtk.Image.new_from_icon_name('go-next-symbolic', Gtk.IconSize.MENU)
    chev.get_style_context().add_class('da-chevron')
    row.pack_end(chev, False, False, 0)
    b.add(row)
    b.connect('clicked', lambda *_: cb())
    return b


# ------------------------------------------------------------------ the page
class Page:
    """The Default Apps page of Settings: host is the Settings app (host.win is its window)."""
    def __init__(self, host):
        self.host = host
        self.pickers = set()
        self.page = None          # None for the main list, 'files' or 'links'
        self._exts = None
        self._types = None
        self.widget = self.build()

    @property
    def win(self):
        return self.host.win

    def open(self, args):
        if '--types' in args:
            self.show_types('files')
        elif '--links' in args:
            self.show_types('links')

    def build(self):
        prov = Gtk.CssProvider()
        prov.load_from_data(CSS)
        Gtk.StyleContext.add_provider_for_screen(Gdk.Screen.get_default(), prov,
                                                 Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
        outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        for side in ('top', 'bottom', 'start', 'end'):
            getattr(outer, f'set_margin_{side}')(18 if side in ('top', 'bottom') else 22)
        head = Gtk.Box(spacing=6)
        self.back = Gtk.Button.new_from_icon_name('go-previous-symbolic', Gtk.IconSize.BUTTON)
        self.back.get_style_context().add_class('da-back')
        self.back.set_tooltip_text('Back to Default Apps')
        self.back.connect('clicked', lambda *_: self.show_main())
        self.back.set_no_show_all(True)
        head.pack_start(self.back, False, False, 0)
        self.title = label('Default Apps', 'da-page-title')
        head.pack_start(self.title, False, False, 0)
        outer.pack_start(head, False, False, 0)

        self.stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.SLIDE_LEFT_RIGHT,
                               transition_duration=180)
        self.main_page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        sc = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER)
        sc.add(self.main_page)
        self.stack.add_named(sc, 'main')

        tp = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        self.search = Gtk.SearchEntry()
        self.search.connect('search-changed', lambda *_: self.fill_types())
        tp.pack_start(self.search, False, False, 0)
        self.types_list = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        self.types_scroll = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER)
        self.types_scroll.add(self.types_list)
        tp.pack_start(self.types_scroll, True, True, 0)
        self.stack.add_named(tp, 'types')
        outer.pack_start(self.stack, True, True, 0)

        self.fill_main()
        # Apps installed or removed, or defaults changed by another program: show it.
        self.monitor = Gio.AppInfoMonitor.get()
        self.monitor.connect('changed', lambda *_: self.on_apps_changed())
        return outer

    def on_key(self, ev):
        ctrl = ev.state & Gdk.ModifierType.CONTROL_MASK
        if ev.keyval == Gdk.KEY_Escape and self.page:
            self.show_main()
            return True
        if ev.keyval == Gdk.KEY_f and ctrl and self.page:
            self.search.grab_focus()
            return True
        return False

    def update_all(self):
        for p in list(self.pickers):
            p.update()

    def on_apps_changed(self):
        self._types = None
        self.update_all()

    # ------------------------------------------------------------ main list
    def fill_main(self):
        for c in self.main_page.get_children():
            c.destroy()
        self.main_page.pack_start(label('Choose the app that opens each kind of file and link.',
                                        'da-status'), False, False, 0)
        rows = []
        for key, name, sub, icon, colour, types, helper in CATEGORIES:
            if key == 'terminal':
                picker = Picker(self, lambda: helper_app('TerminalEmulator', terminals()),
                                terminals, lambda a: set_helper('TerminalEmulator', a))
            else:
                picker = Picker(self, lambda t=types[0]: (default_for(t), None),
                                lambda t=types[0]: apps_for(t),
                                lambda a, ts=types: make_default(a, ts, ts[0]), types[0])
            rows.append(picker_row(self, Badge(icon, colour), name, sub, picker))
        self.main_page.pack_start(group(rows), False, False, 0)

        self.main_page.pack_start(label('Related settings', 'da-section'), False, False, 0)
        self.main_page.pack_start(group([
            nav_row('Choose defaults by file type', 'For example .pdf, .docx or .png',
                    'text-x-generic-symbolic', '#8e8e93', lambda: self.show_types('files')),
            nav_row('Choose defaults by link type', 'For example mailto: or msteams:',
                    'insert-link-symbolic', '#8e8e93', lambda: self.show_types('links')),
        ]), False, False, 0)
        self.main_page.show_all()

    def show_main(self):
        self.page = None
        self.title.set_text('Default Apps')
        self.back.hide()
        self.stack.set_visible_child_name('main')

    # ------------------------------------------------------------ by file / link type
    def show_types(self, which):
        self.page = which
        self.title.set_text('Defaults by file type' if which == 'files' else 'Defaults by link type')
        self.search.set_placeholder_text('Search for a file type, e.g. .pdf' if which == 'files'
                                         else 'Search for a link type, e.g. mailto')
        self.back.show()
        self.search.set_text('')
        self.fill_types()
        self.stack.set_visible_child_name('types')
        self.search.grab_focus()

    def rows_for(self, which):
        if self._exts is None:
            self._exts = extensions()
        if self._types is None:
            self._types = known_types()
        out = []
        for t in self._types:
            link = t.startswith('x-scheme-handler/')
            if link != (which == 'links'):
                continue
            desc = Gio.content_type_get_description(t) or t
            if link:
                title, sub, words = t.split('/', 1)[1], desc, t
            else:
                exts = self._exts.get(t, [])
                title = exts[0] if exts else desc
                sub = ', '.join(exts[1:4] + [desc]) if exts else t
                words = ' '.join(exts + [t])
            out.append((title.casefold().lstrip('.'), title, sub, t, f'{words} {desc}'.casefold()))
        # file types with an extension first, alphabetical, as Windows lists them
        out.sort(key=lambda r: (not r[1].startswith('.') and self.page == 'files', r[0]))
        return out

    def fill_types(self):
        if not self.page:
            return
        for c in self.types_list.get_children():
            c.destroy()
        q = self.search.get_text().strip().casefold()
        rows = [r for r in self.rows_for(self.page) if not q or q in r[4]]
        if q.startswith('.') and self.page == 'files':
            # an extension: put the exact match on top
            rows.sort(key=lambda r: r[1].casefold() != q)
        shown = rows[:SHOW_MAX]
        widgets = []
        for _k, title, sub, t, _w in shown:
            picker = Picker(self, lambda t=t: (default_for(t), None), lambda t=t: apps_for(t),
                            lambda a, t=t: make_default(a, [t], t), t)
            widgets.append(picker_row(self, None, title, sub, picker))
        if widgets:
            self.types_list.pack_start(group(widgets), False, False, 0)
        else:
            self.types_list.pack_start(label('No installed app opens that.' if q else
                                             'Nothing found.', 'da-status'), False, False, 0)
        if len(rows) > SHOW_MAX:
            self.types_list.pack_start(label(f'Showing {SHOW_MAX} of {len(rows)}. Search to find the rest.',
                                             'da-status'), False, False, 0)
        self.types_list.show_all()
        self.types_scroll.get_vadjustment().set_value(0)


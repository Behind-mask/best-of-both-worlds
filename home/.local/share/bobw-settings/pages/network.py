# Settings > Network, like macOS System Settings > Network.
#   system-settings network            the list: Ethernet, Wi-Fi, VPN… each with a coloured dot
#   system-settings network DEVICE     open straight to one connection's details (e.g. enp3s0)
# Green = connected, yellow = connected without internet or connecting, red = not
# connected, grey = off. Click a connection for its address, router, DNS and hardware,
# and to turn it off or on. "Advanced…" opens the full connection editor.
# Everything is read live from NetworkManager, so the window updates by itself.
import socket
import subprocess
import sys

import gi
gi.require_version('Gtk', '3.0')
gi.require_version('Gdk', '3.0')
gi.require_version('NM', '1.0')
from gi.repository import Gdk, Gio, GLib, Gtk, NM, Pango  # noqa: E402

GREEN, YELLOW, RED, GREY = '#30d158', '#ffcc00', '#ff453a', '#8e8e93'

CSS = b"""
.ns-page-title { font-weight: 700; font-size: 15px; }
.ns-group {
  background-color: alpha(currentColor, 0.045); border-radius: 10px;
  border: 1px solid alpha(currentColor, 0.09);
}
.ns-row { padding: 9px 12px; }
.ns-row-button { padding: 0; border-radius: 0; border: none; box-shadow: none;
  background: transparent; background-image: none; }
.ns-row-button:hover { background-color: alpha(currentColor, 0.05); }
.ns-group > .ns-sep { min-height: 1px; background-color: alpha(currentColor, 0.09);
  margin: 0 12px; }
.ns-name { font-weight: 600; font-size: 13px; }
.ns-status { font-size: 11px; opacity: 0.7; }
.ns-key { font-size: 13px; }
.ns-value { font-size: 13px; opacity: 0.7; }
.ns-big-name { font-weight: 700; font-size: 17px; }
.ns-section { font-weight: 700; font-size: 13px; margin: 6px 4px 0 4px; }
.ns-chevron { opacity: 0.45; }
.ns-back { padding: 2px 6px; border: none; box-shadow: none; background: transparent; }
.ns-back:hover { background-color: alpha(currentColor, 0.08); }
"""

KINDS = {   # device type: (name, icon, colour of the round badge)
    NM.DeviceType.ETHERNET: ('Ethernet', 'network-wired-symbolic', '#0a7aff'),
    NM.DeviceType.WIFI: ('Wi-Fi', 'network-wireless-symbolic', '#0a7aff'),
    NM.DeviceType.BT: ('Bluetooth PAN', 'bluetooth-symbolic', '#0a7aff'),
    NM.DeviceType.MODEM: ('Mobile Broadband', 'network-cellular-symbolic', '#30b158'),
    NM.DeviceType.WIREGUARD: ('VPN', 'network-vpn-symbolic', '#8e8e93'),
    NM.DeviceType.TUN: ('VPN', 'network-vpn-symbolic', '#8e8e93'),
}

BUSY = (NM.DeviceState.PREPARE, NM.DeviceState.CONFIG, NM.DeviceState.NEED_AUTH,
        NM.DeviceState.IP_CONFIG, NM.DeviceState.IP_CHECK, NM.DeviceState.SECONDARIES)


def run(cmd):
    """Runs a command without blocking the window; returns nothing."""
    try:
        Gio.Subprocess.new(cmd, Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE)
    except GLib.Error as e:
        print('settings: network:', e.message, file=sys.stderr)


def mask(prefix):
    n = (0xffffffff << (32 - prefix)) & 0xffffffff
    return socket.inet_ntoa(n.to_bytes(4, 'big'))


def ssid_of(dev):
    ap = dev.get_active_access_point() if isinstance(dev, NM.DeviceWifi) else None
    s = ap.get_ssid() if ap else None
    return NM.utils_ssid_to_utf8(s.get_data()) if s else None


def connectivity(dev):
    try:
        return dev.get_connectivity(socket.AF_INET)
    except (AttributeError, TypeError):
        return NM.ConnectivityState.UNKNOWN


def status(client, dev):
    """(dot colour, text), like the grey line under each service on macOS."""
    st = dev.get_state()
    if isinstance(dev, NM.DeviceWifi) and not client.wireless_get_enabled():
        return GREY, 'Off'
    if st == NM.DeviceState.ACTIVATED:
        c = connectivity(dev)
        if c == NM.ConnectivityState.PORTAL:
            return YELLOW, 'Connected, sign-in needed'
        if c in (NM.ConnectivityState.LIMITED, NM.ConnectivityState.NONE):
            return YELLOW, 'Connected, no internet'
        return GREEN, 'Connected'
    if st in BUSY:
        return YELLOW, 'Connecting…'
    if st == NM.DeviceState.DEACTIVATING:
        return YELLOW, 'Disconnecting…'
    if st == NM.DeviceState.UNAVAILABLE and isinstance(dev, NM.DeviceEthernet):
        return RED, 'Cable unplugged'
    if st == NM.DeviceState.UNAVAILABLE:
        return RED, 'Not available'
    if st == NM.DeviceState.FAILED:
        return RED, 'Could not connect'
    return RED, 'Not connected'


def services(client):
    """The devices to list, connected ones first (the one used for the internet on top)."""
    primary = client.get_primary_connection()
    out = []
    for d in client.get_devices():
        if d.get_device_type() not in KINDS or not d.get_managed():
            continue
        if d.get_device_type() in (NM.DeviceType.WIREGUARD, NM.DeviceType.TUN) and \
                d.get_state() != NM.DeviceState.ACTIVATED:
            continue
        out.append(d)
    names = {}
    for d in out:   # two ethernet ports: "Ethernet", "Ethernet 2"
        names.setdefault(KINDS[d.get_device_type()][0], []).append(d)

    def key(d):
        ac = d.get_active_connection()
        return (not (primary and ac and ac.get_id() == primary.get_id()),
                d.get_state() != NM.DeviceState.ACTIVATED, d.get_device_type() != NM.DeviceType.ETHERNET,
                d.get_iface())
    out.sort(key=key)
    return out, names


def display_name(dev, names):
    base = KINDS[dev.get_device_type()][0]
    if dev.get_device_type() in (NM.DeviceType.WIREGUARD, NM.DeviceType.TUN):
        ac = dev.get_active_connection()
        return ac.get_id() if ac else base
    same = sorted(names.get(base, [dev]), key=lambda d: d.get_iface())
    return base if len(same) < 2 else f'{base} {same.index(dev) + 1}'


# ------------------------------------------------------------------ small widgets
class Dot(Gtk.DrawingArea):
    def __init__(self, colour, size=8):
        super().__init__()
        self.rgba = Gdk.RGBA()
        self.rgba.parse(colour)
        self.size = size
        self.set_size_request(size, size)
        self.set_valign(Gtk.Align.CENTER)
        self.connect('draw', self.on_draw)

    def on_draw(self, _w, cr):
        r = self.size / 2
        cr.arc(r, r, r, 0, 6.2832)
        Gdk.cairo_set_source_rgba(cr, self.rgba)
        cr.fill()


class Badge(Gtk.DrawingArea):
    """A round coloured icon with a white symbol, like macOS uses for services."""
    def __init__(self, icon, colour, size=30):
        super().__init__()
        self.size = size
        self.bg = Gdk.RGBA()
        self.bg.parse(colour)
        self.set_size_request(size, size)
        self.set_valign(Gtk.Align.CENTER)
        theme = Gtk.IconTheme.get_default()
        info = theme.lookup_icon(icon, int(size * 0.55), Gtk.IconLookupFlags.FORCE_SIZE) or \
            theme.lookup_icon('network-workgroup-symbolic', int(size * 0.55), Gtk.IconLookupFlags.FORCE_SIZE)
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
    """A rounded box of rows with thin lines between them (macOS grouped list)."""
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    box.get_style_context().add_class('ns-group')
    for i, r in enumerate(rows):
        if i:
            sep = Gtk.Box()
            sep.get_style_context().add_class('ns-sep')
            box.pack_start(sep, False, False, 0)
        box.pack_start(r, False, False, 0)
    return box


def info_row(key, value, selectable=True):
    row = Gtk.Box(spacing=12)
    row.get_style_context().add_class('ns-row')
    row.pack_start(label(key, 'ns-key'), False, False, 0)
    v = label(value, 'ns-value', selectable=selectable, ellipsize=Pango.EllipsizeMode.END, justify=Gtk.Justification.RIGHT)
    v.set_xalign(1)
    v.set_can_focus(False)
    row.pack_end(v, True, True, 0)
    return row


# ------------------------------------------------------------------ the page
class Page:
    """The Network page of Settings: host is the Settings app (host.win is its window)."""
    def __init__(self, host):
        self.host = host
        self.current = None      # iface shown on the details page, or None for the list
        self.pending = 0
        self.client = None
        self.widget = self.build()

    def open(self, args):
        if args and self.client:
            self.show_device(args[0])

    def build(self):
        prov = Gtk.CssProvider()
        prov.load_from_data(CSS)
        Gtk.StyleContext.add_provider_for_screen(Gdk.Screen.get_default(), prov,
                                                 Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
        outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        for side in ('top', 'bottom', 'start', 'end'):
            getattr(outer, f'set_margin_{side}')(18 if side in ('top', 'bottom') else 22)
        try:
            self.client = NM.Client.new(None)
        except GLib.Error as e:
            outer.pack_start(label('Network', 'ns-page-title'), False, False, 0)
            outer.pack_start(label(f'NetworkManager is not running ({e.message}).', 'ns-status'),
                             False, False, 0)
            return outer
        for sig in ('device-added', 'device-removed', 'notify::primary-connection',
                    'notify::wireless-enabled', 'notify::connectivity', 'active-connection-added',
                    'active-connection-removed'):
            self.client.connect(sig, lambda *a: self.soon())
        for d in self.client.get_devices():
            self.watch(d)
        self.client.connect('device-added', lambda _c, d: self.watch(d))

        head = Gtk.Box(spacing=6)
        self.back = Gtk.Button.new_from_icon_name('go-previous-symbolic', Gtk.IconSize.BUTTON)
        self.back.get_style_context().add_class('ns-back')
        self.back.set_tooltip_text('Back to Network')
        self.back.connect('clicked', lambda *_: self.show_list())
        self.back.set_no_show_all(True)
        head.pack_start(self.back, False, False, 0)
        self.title = label('Network', 'ns-page-title')
        head.pack_start(self.title, False, False, 0)
        outer.pack_start(head, False, False, 0)

        self.stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.SLIDE_LEFT_RIGHT,
                               transition_duration=180)
        self.list_page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        self.detail_page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        for name, page in (('list', self.list_page), ('detail', self.detail_page)):
            sc = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER)
            sc.add(page)
            self.stack.add_named(sc, name)
        outer.pack_start(self.stack, True, True, 0)
        self.fill_list()
        return outer

    def watch(self, d):
        for sig in ('state-changed', 'notify::ip4-config', 'notify::ip6-config',
                    'notify::active-access-point', 'notify::speed'):
            try:
                d.connect(sig, lambda *a: self.soon())
            except TypeError:
                pass   # not every kind of device has every property

    def soon(self):
        """Many NetworkManager changes come at once: redraw once, a moment later."""
        if not self.pending:
            self.pending = GLib.timeout_add(250, self.refresh)

    def refresh(self):
        self.pending = 0
        if self.current:
            self.fill_detail(self.current)
        else:
            self.fill_list()
        return False

    def on_key(self, ev):
        if ev.keyval == Gdk.KEY_Escape and self.current:
            self.show_list()
            return True
        return False

    @staticmethod
    def clear(box):
        for c in box.get_children():
            c.destroy()

    # ------------------------------------------------------------ the list
    def fill_list(self):
        self.clear(self.list_page)
        devs, names = services(self.client)
        rows = []
        for d in devs:
            colour, text = status(self.client, d)
            if isinstance(d, NM.DeviceWifi) and colour == GREEN and ssid_of(d):
                text = f'Connected to {ssid_of(d)}'
            name, icon, badge = KINDS[d.get_device_type()]
            b = Gtk.Button()
            b.get_style_context().add_class('ns-row-button')
            b.set_relief(Gtk.ReliefStyle.NONE)
            row = Gtk.Box(spacing=12)
            row.get_style_context().add_class('ns-row')
            row.pack_start(Badge(icon, badge), False, False, 0)
            txt = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2, valign=Gtk.Align.CENTER)
            txt.pack_start(label(display_name(d, names), 'ns-name'), False, False, 0)
            st = Gtk.Box(spacing=6)
            st.pack_start(Dot(colour), False, False, 0)
            st.pack_start(label(text, 'ns-status'), False, False, 0)
            txt.pack_start(st, False, False, 0)
            row.pack_start(txt, True, True, 0)
            chev = Gtk.Image.new_from_icon_name('go-next-symbolic', Gtk.IconSize.MENU)
            chev.get_style_context().add_class('ns-chevron')
            row.pack_end(chev, False, False, 0)
            b.add(row)
            b.connect('clicked', lambda _b, i=d.get_iface(): self.show_device(i))
            rows.append(b)
        if rows:
            self.list_page.pack_start(group(rows), False, False, 0)
        else:
            self.list_page.pack_start(label('No network hardware found.', 'ns-status'), False, False, 0)

        foot = Gtk.Box(spacing=8)
        adv = Gtk.Button(label='Advanced…')
        adv.set_tooltip_text('Every connection and all of its settings')
        adv.connect('clicked', lambda *_: run(['nm-connection-editor']))
        foot.pack_end(adv, False, False, 0)
        self.list_page.pack_start(foot, False, False, 0)
        self.list_page.show_all()

    def show_list(self):
        self.current = None
        self.fill_list()
        self.title.set_text('Network')
        self.back.hide()
        self.stack.set_visible_child_name('list')

    # ------------------------------------------------------------ one connection
    def show_device(self, iface):
        if not self.client.get_device_by_iface(iface):
            return
        self.current = iface
        self.fill_detail(iface)
        self.back.show()
        self.stack.set_visible_child_name('detail')

    def fill_detail(self, iface):
        d = self.client.get_device_by_iface(iface)
        if not d:
            return self.show_list()
        self.clear(self.detail_page)
        _devs, names = services(self.client)
        name = display_name(d, names)
        self.title.set_text(name)
        kind, icon, badge = KINDS[d.get_device_type()]
        colour, text = status(self.client, d)
        wifi = isinstance(d, NM.DeviceWifi)
        active = d.get_state() == NM.DeviceState.ACTIVATED

        # header: badge, name, status and the on/off switch
        top = Gtk.Box(spacing=12)
        top.get_style_context().add_class('ns-row')
        top.pack_start(Badge(icon, badge, 40), False, False, 0)
        txt = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=3, valign=Gtk.Align.CENTER)
        txt.pack_start(label(name, 'ns-big-name'), False, False, 0)
        st = Gtk.Box(spacing=6)
        st.pack_start(Dot(colour), False, False, 0)
        st.pack_start(label(text, 'ns-status'), False, False, 0)
        txt.pack_start(st, False, False, 0)
        top.pack_start(txt, True, True, 0)
        sw = Gtk.Switch(valign=Gtk.Align.CENTER)
        if wifi:
            sw.set_active(self.client.wireless_get_enabled())
            sw.set_tooltip_text('Turn Wi-Fi on or off')
        else:
            sw.set_active(active or d.get_state() in BUSY)
            sw.set_tooltip_text(f'Use {name} or make it inactive')
            sw.set_sensitive(d.get_state() != NM.DeviceState.UNAVAILABLE)
        sw.connect('state-set', self.on_switch, iface)
        top.pack_end(sw, False, False, 0)
        self.detail_page.pack_start(group([top]), False, False, 0)

        ac = d.get_active_connection()
        if wifi and active:
            ap = d.get_active_access_point()
            rows = [info_row('Network name', ssid_of(d) or '—')]
            if ap:
                f = ap.get_frequency()
                rows.append(info_row('Signal', f'{ap.get_strength()}%'))
                rows.append(info_row('Band', '5 GHz' if f > 4900 else '2.4 GHz' if f else '—'))
            if d.get_bitrate():
                rows.append(info_row('Speed', f'{d.get_bitrate() // 1000} Mb/s'))
            self.detail_page.pack_start(group(rows), False, False, 0)

        if active and ac:
            self.detail_page.pack_start(label('TCP/IP', 'ns-section'), False, False, 0)
            self.detail_page.pack_start(group(self.ip_rows(d, ac)), False, False, 0)

        self.detail_page.pack_start(label('Hardware', 'ns-section'), False, False, 0)
        hw = [info_row('MAC address', d.get_hw_address() or '—'),
              info_row('Device', iface)]
        if isinstance(d, NM.DeviceEthernet):
            sp = d.get_speed() if active else 0
            hw.insert(0, info_row('Speed', f'{sp} Mb/s' if sp else '—'))
            if sp and sp < 1000 and 'Gigabit' in (d.get_description() or '') + (d.get_product() or ''):
                hw.insert(1, info_row('Note', 'This port can do 1000 Mb/s: try another cable or router port',
                                      selectable=False))
        if d.get_product():
            hw.append(info_row('Hardware', (d.get_vendor() + ' ' if d.get_vendor() else '') + d.get_product()))
        self.detail_page.pack_start(group(hw), False, False, 0)

        foot = Gtk.Box(spacing=8, margin_top=4)
        if wifi:
            nets = Gtk.Button(label='Wi-Fi Networks…')
            nets.connect('clicked', lambda *_: run(['sh', '-c', '"$HOME/.local/bin/cc-open" --wifi']))
            foot.pack_start(nets, False, False, 0)
        adv = Gtk.Button(label='Details…' if ac else 'Advanced…')
        adv.set_tooltip_text('All settings of this connection')
        cmd = ['nm-connection-editor'] + ([f'--edit={ac.get_uuid()}'] if ac else [])
        adv.connect('clicked', lambda *_: run(cmd))
        foot.pack_end(adv, False, False, 0)
        self.detail_page.pack_start(foot, False, False, 0)
        self.detail_page.show_all()
        return False

    def ip_rows(self, d, ac):
        rows = []
        conn = ac.get_connection()
        s4 = conn.get_setting_ip4_config() if conn else None
        method = s4.get_method() if s4 else None
        rows.append(info_row('Configure IPv4', {'auto': 'Using DHCP', 'manual': 'Manually',
                                                'shared': 'Sharing', 'link-local': 'Link-local'}
                             .get(method, method or '—'), selectable=False))
        ip4 = d.get_ip4_config()
        if ip4:
            addrs = ip4.get_addresses()
            if addrs:
                rows.append(info_row('IP address', addrs[0].get_address()))
                rows.append(info_row('Subnet mask', mask(addrs[0].get_prefix())))
            rows.append(info_row('Router', ip4.get_gateway() or '—'))
            if ip4.get_nameservers():
                rows.append(info_row('DNS servers', ', '.join(ip4.get_nameservers())))
        ip6 = d.get_ip6_config()
        if ip6:
            glob = [a.get_address() for a in ip6.get_addresses() if not a.get_address().startswith('fe80')]
            if glob:
                rows.append(info_row('IPv6 address', glob[0]))
        return rows

    def on_switch(self, sw, on, iface):
        d = self.client.get_device_by_iface(iface)
        if not d:
            return False
        if isinstance(d, NM.DeviceWifi):
            run(['nmcli', 'radio', 'wifi', 'on' if on else 'off'])
        else:
            run(['nmcli', 'device', 'connect' if on else 'disconnect', iface])
        return False

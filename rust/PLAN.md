# Moving the helpers to Rust

Why: every helper in `home/.local/bin/` is a Python 3 + GTK 3 script. Each one that stays
running carries a Python interpreter, PyGObject and its typelibs (30–75 MB RSS each), and the
short-lived ones (key presses, dialogs) spend most of their time starting Python. Rust binaries
start in milliseconds and the always-running ones idle with a fraction of the memory.

Rule for the whole move: **the user sees no difference**. Same command names in
`~/.local/bin`, same arguments, same FIFOs in `$XDG_RUNTIME_DIR`, same D-Bus names
(`local.bobw.*`, `org.blueman.Tray`, `org.freedesktop.Notifications`), same config files under
`~/.config`, same autostart entries and `*-undo` scripts. A Python script is deleted only once
its Rust replacement does everything it did; until then both kinds run side by side.

## What is there now

Sizes are lines. "Runs" says whether it stays running (R), is hosted inside `cc-tray` (H), or
runs once per key press / click (1).

| Script | Lines | Runs | Language | System interfaces |
| --- | --- | --- | --- | --- |
| `cc-tray` | 301 | R | Python | GtkStatusIcon ×2, NetworkManager (libnm), BlueZ (D-Bus ObjectManager), FIFO `control-center.fifo`, X11 root property `AT_SPI_BUS` (ctypes libX11), loads the hosted scripts as modules |
| `control-center` | 1860 | H | Python | GTK3 + cairo, NM, BlueZ, MPRIS, Xfconf, iio accelerometer (rotation lock), `pactl`, `local.bobw.ControlCenter` |
| `volume-hud` | 211 | H | Python | GTK3 popup window + CSS, `pactl`, FIFO `volume-hud.fifo`, `local.bobw.VolumeHUD`, island link (org.gtk.Actions on `/local/bobw/Island`) |
| `mac-notify` | 918 | H / R (systemd) | Python | `org.freedesktop.Notifications` server, GTK3 + cairo banners, X shape, NM, BlueZ, UPower, Xfconf, island link |
| `mac-gestures` | 271 | H | Python | libinput (`libinput debug-events` child) / evdev, Task View (GTK3, `home/.local/share/mac-gestures/`), xdotool-like X calls |
| `desktop-widgets` | 2119 | H | Python | GTK3 + cairo, Wnck (covered-window check), X shape, NM, iCal over HTTPS, notifications, Xfconf, `local.bobw.DesktopWidgets` |
| `mac-island` | 1075 | H | Python | GTK3 + cairo, Wnck (full-screen check), X shape, MPRIS, `local.bobw.Island` (org.gtk.Actions `level`, `announce`) |
| `blueman-tray-blocker` | 75 | H | Python | holds `org.blueman.Tray` (GApplication), kills `/usr/bin/blueman-tray` |
| `touch-gestures` (+ `share/touch-gestures/tablet.py` 165, `swipe.py` 263) | 1206 | R | Python | XInput2 raw touch (ctypes libXi), XTest, XFixes cursor hide, XRandR, X shape overlay windows, cairo, iio accelerometer (sysfs), FIFO, Onboard word list, `~/.cache/touch-keyboard-mode` |
| `topbar-push` | 585 | R | Python | X11 (ctypes): EWMH, struts, window moves, X shape, pointer polling |
| `topbar-buttons-filter` | 581 | R | Python | X11 (ctypes): EWMH active window per monitor, X shape |
| `fullscreen-edges` | 204 | R | Python | X11 (ctypes): pointer at edges, EWMH full-screen state |
| `teams-fix` | 248 | R | Python | X11 (ctypes): EWMH state, MapNotify / PropertyNotify |
| `touch-to-laptop` | 371 | R | Python | XRandR, XInput2 device enable/disable, Xfconf, lid state (`/proc/acpi`), `xfce4-panel -r`, writes greeter `screens.json` |
| `auto-rotate` | 228 | R | Python | iio accelerometer (sysfs), XRandR, XInput coordinate matrix, Wnck (window places), X shape |
| `power-key-watch` | 89 | R | Python | XInput2 key events (ctypes) |
| `dock-preview-center` | 89 | R | Python | X11 (ctypes) |
| `lite-update-tray-autohide` | 28 | R | Python | wraps `/usr/bin/lite-update-tray` (Python module from the distro) |
| `mac-power` | 247 | 1 | Python | GTK3 dialog, `xfce4-session-logout`, `systemctl` |
| `alt-f4` | 83 | 1 | Python | X11 (ctypes) |
| `immersive-toggle` | 154 | 1 | Python | X11 (ctypes), XTest |
| `dock-recents` | 141 | 1 | Python | `recently-used.xbel` |
| `system-settings` | 471 | 1 | Python | GTK3, GtkPlug/XEmbed of Xfce settings, pages from `share/bobw-settings/pages/` (Python) |
| `app-uninstall` | 373 | 1 | Python | GTK3 dialogs, apt / flatpak / snap via `pkexec` |
| `touch-text-boxes` | 128 | 1 | Python | `.desktop` file rewriting |
| `lite-updates` | 10 | 1 | Python | exec wrapper |
| `volume-key`, `cc-open`, `clipboard-popup`, `clipman-start`, `menu-popup`, `mac-lock`, `win-key`, `default-apps`, `network-settings`, `wallpaper-settings`, `portal-display-fix`, `theme-toggle` | 3–43 | 1 | sh / bash | FIFOs, `xfconf-query`, `xdotool`, `gsettings` |
| `*-undo` (9 scripts) | 6–21 | 1 | sh / bash | edit autostart files, restart helpers |

Measured on this machine before the move (Python, everything hosted): `cc-tray` ≈ 140 MB RSS,
`mac-notify` as its own systemd service ≈ 75 MB, `touch-gestures` ≈ 38 MB.

## Layout

One Cargo workspace in `rust/`:

```
rust/
  Cargo.toml            workspace, release profile: opt-level=3, lto, codegen-units=1, strip, panic=abort
  bobw/                 shared library (everything that is used by more than one binary)
    paths.rs            ~/.local/bin, $XDG_RUNTIME_DIR, ~/.config/autostart, ~/.local/share/bobw
    fifo.rs             "make or reuse a FIFO, keep a writer open so it never sees EOF, watch it
                        on the GLib main loop, split into lines/words"  (cc-open, volume-key)
    autostart.rs        "is this helper switched on" (autostart entry present, no Hidden=true)
    single.rs           single instance: a gio::Application that owns local.bobw.X, forwards
                        the command line when another copy already has it (Python's
                        HANDLES_COMMAND_LINE + register() + get_is_remote() pattern)
    island.rs           island link: org.gtk.Actions Activate("level"/"announce") on
                        /local/bobw/Island with a name watcher; in-process handle once the
                        island itself is Rust
    theme.rs            dark mode (gtk-theme-name contains "Dark"), colours, symbolic icons
                        recoloured like cc-tray did, CSS loading
    x11.rs              x11rb connection, atoms, EWMH helpers, XShape, XRandR, XInput2
    dbus.rs             small helpers over gio::DBusConnection (get property, GetManagedObjects,
                        signal subscribe with a burst debounce)
    hosted/             helpers that cc-tray hosts and that also have their own binary:
      volume_hud.rs, blueman_blocker.rs, (later) control_center/, notify/, gestures/,
      widgets/, island/
  cc-tray/              binary
  volume-hud/           binary (thin: bobw::hosted::volume_hud standalone)
  blueman-tray-blocker/ binary
  …one small binary crate per helper as it is ported
```

Crate choices:

- **gtk 0.18 / gdk / gio / glib / cairo-rs / pango (gtk3-rs)** for every GTK 3 window, the
  status icons, CSS and cairo drawing. gtk3-rs is in maintenance mode but complete and is what
  Xfce 4.20 + GTK 3 needs; it gives the same widgets, CSS and theme behaviour as PyGObject.
- **D-Bus through gio::DBusConnection**, not zbus: it runs on the GLib main loop we already have
  (no second executor, no tokio), exports org.gtk.Actions through gio::Application for free, and
  is how the Python code talks D-Bus today, so behaviour (timeouts, name ownership) is identical.
  zbus stays an option for helpers with no GTK at all.
- **x11rb** for X11 (EWMH, XShape, XRandR, XInput2, XTest, XFixes), replacing the ctypes libX11
  code. Pure Rust, async-free, one connection per helper, fd watched by GLib where needed.
- **libnm is not used**: NetworkManager's few properties are read over D-Bus (saves the large
  libnm client the Python version holds).
- **libinput** for touchpad gestures in `mac-gestures`, opened at run time (`dlopen`, as the
  Python version's ctypes did), so a missing library leaves only the gestures out;
  `touch-gestures` keeps XInput2 raw touch through x11rb, as now.
- **libwnck is not wrapped** where EWMH through x11rb does the job (the island's full-screen
  check, the widgets' covered check). Task View, the app switcher and Win+arrow snapping keep
  libwnck itself (window list, stacking, close/activate/geometry as a pager), opened at run
  time with a hand-written table of the ~30 calls they use, so they act exactly as before.
- iio accelerometer: plain sysfs reads (`std::fs`), as now.
- `pactl` stays a child process for now (same behaviour, same PipeWire path); moving to
  libpulse-binding is a later, optional saving.
- iCal for the Calendar widget: `ureq` (rustls) + a small hand-written VEVENT parser like the
  Python one (same recurrence subset), so behaviour matches exactly.

## Running side by side during the move

*(Over since step 6: the Rust `cc-tray` hosts everything itself and no longer starts the Python
host. The Python `cc-tray` keeps its `--rest` mode, but nothing runs it.)*

`cc-tray` hosts most of the always-running helpers, and Python modules cannot be loaded into a
Rust process. So while the move is going on:

1. The Rust `cc-tray` does what is already ported (tray icons, the AT_SPI_BUS guard, Control
   Center, the volume popup, the Blueman blocker, the island, the notification banners, the
   touchpad gestures with Task View; more as they are ported).
2. It starts **one** Python host for everything not yet ported: the Python `cc-tray` with
   `--rest`, kept at `~/.local/share/bobw/python/cc-tray`. With `--rest` the Python one shows no
   tray icons and skips the pieces the Rust one already has (each piece also steps aside on its
   own: the GApplication names are already taken). The child dies with its parent
   (`PR_SET_PDEATHSIG`), so the `*-undo` scripts that kill and restart `cc-tray` keep working.
3. Messages between the two go over what already existed for separate processes: the island
   link (org.gtk.Actions on `/local/bobw/Island`) and `control-center.fifo` / `cc-open`.
4. Each port moves one piece from the Python host into the Rust process and adds it to the
   skip list. When the list is everything, the Python host is no longer started and is deleted.

If the Rust build fails or the user declines installing Rust, the installer leaves the Python
scripts in place exactly as before.

Python callers of a ported helper must not load it as a Python module any more. Done for the
island: `mac-notify` and `volume-hud` used to load `~/.local/bin/mac-island` as Python source
for its link; they now carry their own small D-Bus `IslandLink`.

The Rust island gets meetings from a file: the Calendar widget (Rust since step 6) writes the timed
events of the next two days to `~/.cache/desktop-widgets/upcoming.json` whenever it reads its
calendars, and touches it every 15 minutes. When the file is older than that (the widget is
off), the island runs `desktop-widgets --upcoming` once per 15 minutes, which reads the
calendars and writes the file, as the Python island read the calendars itself. The Rust
`desktop-widgets --upcoming` does this in 0.06 s and 15 MB (Python: 0.56 s, 125 MB), so the
island keeps using the file even now that both are in one process.

**Restarting a helper by hand:** start it inside the login session (for example through
Thunar's `org.xfce.FileManager.Execute` over D-Bus), not from a terminal of another app's
session scope. Outside the session, polkit refuses NetworkManager's Wi-Fi scan
("not authorized"), and Control Center's Wi-Fi list stops scanning.

## Order

Always-running processes first, biggest saving first:

1. **`cc-tray` host** with its Wi-Fi and Bluetooth icons, the AT_SPI_BUS guard, `volume-hud`
   and `blueman-tray-blocker`. *(done: `rust/cc-tray`, `rust/volume-hud`,
   `rust/blueman-tray-blocker`, `rust/bobw`)*
2. **`mac-island`**: MPRIS, the cairo pill, top bar and full-screen check over EWMH
   (x11rb, no Wnck), meetings from the Calendar widget's file. *(done: `rust/bobw/src/island/`,
   `rust/mac-island`; hosted in the Rust `cc-tray`, which now shows the volume level in the
   island in-process)*
3. **`mac-notify`**: the Notifications server, banners, UPower/NM/BlueZ messages, Do Not
   Disturb from Xfconf, levels and messages to the island. *(done: `rust/bobw/src/notify/`,
   `rust/mac-notify`; hosted in the Rust `cc-tray` while the banners are switched on, otherwise
   the same binary is the `xfce4-notifyd.service` override, with the same takeover from the
   stock daemon, pid file and signals)*
4. **`control-center`**: the tiles, Edit Controls (drag, resize, remove, the same layout file),
   Now Playing with the cover and its blurred backdrop, the sliders, the Wi-Fi and Bluetooth
   lists. *(done: `rust/bobw/src/control_center/`, `rust/control-center`; hosted in the Rust
   `cc-tray`, which also reads `control-center.fifo` for `cc-open`. The Python host no longer
   loads libnm.)*
5. **`mac-gestures`**: libinput swipes on their own thread, Task View, the app switcher
   (touchpad and Alt+Tab), Win+arrow snapping with Snap Assist, the touchscreen's gestures
   through `win-snap.fifo`. *(done: `rust/bobw/src/gestures/`, `rust/mac-gestures`; hosted in
   the Rust `cc-tray` while the gestures are switched on, with the same lock file, so the
   autostarted `mac-gestures` still steps aside. The Python host no longer loads libwnck.)*
6. **`desktop-widgets`**: the glass cards over the blurred wallpaper, System (rings, network
   graph), Calendar (iCal feeds with recurring events and time zones, events of your own,
   reminders with the chime), the storage scan and the Widgets window. *(done:
   `rust/bobw/src/widgets/`, `rust/desktop-widgets`; hosted in the Rust `cc-tray` while the
   widgets are switched on. The Python host is no longer started.)*
7. **`touch-gestures`** with `tablet.py` and `swipe.py`: the XInput 2.2 touch grab (x11rb),
   the gesture recognizer, press-and-hold ring and Back arrow, double-tap skipping in video
   players, posture from the accelerometer, tablet mode (Xfconf DPI and bar sizes, windows
   filling the screen through libwnck), the touch keyboard's auto-show and button, and swipe
   typing on Onboard with its word list. *(done: `rust/bobw/src/touch/`, `rust/touch-gestures`.
   `onboard-keys` stays Python: it runs Onboard's own layout code, once per keyboard size.
   `tablet.py` stays for `touch-gestures-undo`, which uses it to put the settings back.)*
8. `topbar-push`, `topbar-buttons-filter`, `fullscreen-edges`, `teams-fix` (pure X11, small,
   good x11rb exercises; can be done in parallel). *(`topbar-push` done: `rust/topbar-push`, a
   program of its own on x11rb with no toolkit, so it stays tiny. `topbar-buttons-filter`,
   `fullscreen-edges` and `teams-fix` done the same way: `rust/topbar-buttons-filter`,
   `rust/fullscreen-edges`, `rust/teams-fix`. Step 8 is complete.)*
9. `touch-to-laptop`, `auto-rotate`, `power-key-watch`, `dock-preview-center`. *(`touch-to-laptop`
   done: `rust/touch-to-laptop`, a program of its own on x11rb with no toolkit; it still runs
   `xrandr`, `xinput`, `xfconf-query` and `xfce4-panel` as the Python one did `auto-rotate` done:
   `rust/auto-rotate`, GIO for D-Bus and the main loop, window places over X as libwnck does
   it, no toolkit. `power-key-watch` and `dock-preview-center` done: `rust/power-key-watch`,
   `rust/dock-preview-center`, x11rb only. Step 9 is complete.)*
10. The once-per-use ones, where start-up time is what counts: `alt-f4`, `immersive-toggle`,
    `mac-power`, `dock-recents`, then `system-settings` (its pages are Python modules too) and
    `app-uninstall`, `touch-text-boxes`. *(`alt-f4` and `immersive-toggle` done: `rust/alt-f4`,
    `rust/immersive-toggle`, x11rb only. `mac-power` done: `rust/mac-power`, GTK 3 as before. `dock-recents`
    done: `rust/dock-recents`, GIO only for other apps, SQLite loaded when needed.
    `system-settings` done: `rust/system-settings`, GTK 3 as before, with the Network, Wallpaper
    and Default Apps pages built in and NetworkManager's libnm loaded when Network opens.
    `app-uninstall` done: `rust/app-uninstall`, GTK 3 as before. `touch-text-boxes` done:
    `rust/touch-text-boxes`, the standard library only. Step 10 is complete.)*

11. `clipboard-popup` *(done: `rust/clipboard-popup`, GTK 3. Not a port: it replaces Clipman, its
    add-on and `clipman-start` with one program, and adds emojis. The shell `clipboard-popup` and
    `clipman-start` are what runs when the Rust programs aren't built.)*

Stays as shell: `volume-key`, `cc-open`, `menu-popup`,
`mac-lock`, `win-key`, `default-apps`, `network-settings`, `wallpaper-settings`,
`portal-display-fix`, `theme-toggle` and all `*-undo` scripts. They are a few lines, start in a
millisecond under `sh`, and mostly edit files or run one command. `lite-updates` and
`lite-update-tray-autohide` wrap the distro's own Python program and stay Python.
The greeter (`greeter/greeter.py`) is outside `home/.local/bin`; it moved last, after step 10:
`rust/bobw-greeter`, GTK 3 as before, with LightDM's library loaded at run time.
`greeter/setup.sh` installs it next to `greeter.py`, and the session wrapper tests the Rust one
first, then the Python one, then falls back to `lightdm-gtk-greeter`.

## Installer

`install.sh` gets a `build_rust` step after the C add-ons:

- If `cargo` is missing it asks ("Install the Rust compiler (cargo, rustc) to build the faster
  helpers?") and installs Ubuntu's `cargo rustc` packages with apt, like its other package
  steps; GTK headers come from `libgtk-3-dev`, already installed for the C add-ons.
- `cargo build --release --locked` in `rust/` (the log is kept in `~/.local/share/bobw/rust-build.log` when it fails).
- On success, for each ported helper: the Python original is moved to
  `~/.local/share/bobw/python/<name>` (kept for reference; until step 6 the side-by-side host ran from there) and the
  binary is copied to `~/.local/bin/<name>`. `files.list` already lists `.local/bin/<name>`, so
  `uninstall.sh` removes the binary and puts the user's old file back as before; the Python
  copies go with `~/.local/share/bobw`.
- On failure it warns and keeps the Python scripts. Nothing else changes.
- `--no-rust` (or `BOBW_SKIP_RUST=1`) skips the step and keeps the Python helpers.

## Measurements

From `/proc/PID/smaps_rollup` and `/proc/PID/stat` on the Yoga 500 (Linux Lite 8.2, Xfce
4.20, 7.7 GB RAM), 21 December 2026, after step 1. CPU is the share of one core while idle.
PSS splits shared library pages between the processes using them, so it adds up honestly;
RSS counts GTK and the other shared libraries again in every process.

**Same conditions** (fresh start on a separate test display and session bus, 60 s to settle,
then 90 s measured):

| | RSS | PSS | Private dirty | CPU idle |
| --- | --- | --- | --- | --- |
| Python `cc-tray`, everything hosted | 175 MB | 104 MB | 69 MB | 3.1 % |
| Rust `cc-tray` (icons, volume popup, Blueman blocker, AT_SPI guard) | 91 MB | 41 MB | 13 MB | 0.14 % |
| Python host (`--rest`: Control Center, gestures, widgets, island, banners) | 119 MB | 71 MB | — | 2.0 % |
| Rust + Python host together | 210 MB | 111 MB | — | 2.1 % |

**On the desktop** (Python before: running since the morning; Rust after: 3 minutes in,
then 2 minutes measured). `mac-notify` runs as its own systemd service on this machine, so
the banners are not in either column.

| | RSS | Swapped out | PSS | Private dirty | CPU idle |
| --- | --- | --- | --- | --- | --- |
| Python `cc-tray` before | 73 MB | 67 MB | 33 MB (+67 MB in swap) | — | 2.0–2.3 % |
| Rust `cc-tray` after | 42 MB | 0 | 15 MB | 12 MB | 0.21 % |
| Python host after | 123 MB | 0 | 78 MB | 68 MB | 0.78 % |

What this says:

- The Rust part does its share (two tray icons, Wi-Fi/Bluetooth over D-Bus, the volume popup)
  in about **12–13 MB of its own memory and 0.1–0.2 % CPU**. The Wi-Fi icon no longer needs
  libnm's client, which kept every NetworkManager object in memory.
- **For now the total is about the same** (PSS 111 MB against 104 MB in the same-conditions
  test): this step adds a second GTK process while the Python host still loads Python, GTK,
  libnm and the rest. Total idle CPU is lower (about 2.1 % against 3.1 %) but most of
  what is left is the Python host's.
- The saving comes with the next steps: each piece that moves takes its share out of the
  Python host, and when the host is gone (after step 6) the ~70 MB of private Python memory
  and its CPU go with it. `mac-notify` (step 3) also removes its own separate ~50–75 MB
  process.

### After step 2 (the island in Rust)

Same conditions as above (separate test display, 60 s to settle, 90 s measured, nothing playing):

| | PSS | Private dirty | CPU idle |
| --- | --- | --- | --- |
| Python `cc-tray`, everything hosted (Python island) | 87 MB | 68 MB | 2.3 % |
| Rust `cc-tray` (icons, volume popup, Blueman blocker, AT_SPI guard, **island**) | 24 MB | 13 MB | 0.28 % |
| Python host (`--rest`: Control Center, gestures, widgets, banners) | 69 MB | 60 MB | 1.7 % |
| Rust + Python host together | 93 MB | 73 MB | 1.9 % |

The island costs the Rust process almost nothing (13 MB of its own before and after), and the
Python host is 8 MB smaller without it. The two together now use about 5 MB more than the
all-Python process (the second GTK process), down from about 7 MB after step 1, and somewhat less
CPU. On the desktop after the switch: Rust `cc-tray` 43 MB RSS / 15 MB PSS / 12 MB private,
0.4 % CPU; the Python host 137 MB RSS / 91 MB PSS / 78 MB private, 1.0 % CPU (with Control
Center opened during the session).

Behaviour checked side by side with the Python island on a test display (same pictures): the
volume level, a charger message, the timer in the pill, the opened view with the next meeting
and the timer, media from a test MPRIS player (cover, bars, progress, Play/Pause reaching the
player), `--timer`, `--cancel-timer`, `--quit`. On the desktop: the volume keys and
`mac-notify`'s brightness level show in the island. One difference: `mac-island --timer x`
crashed the Python island's command handler (`printerr` does not exist in PyGObject) and the
command hung; the Rust one prints "--timer needs minutes" and exits with status 1.

### After step 3 (the banners in Rust)

Same conditions (separate test display and session bus; the same seven notifications sent, all
expired and settled, then 30 s measured), `mac-notify` on its own as the systemd service runs it:

| | RSS | PSS | Private dirty | CPU idle |
| --- | --- | --- | --- | --- |
| Python `mac-notify` | 119 MB | 36 MB | 30 MB | 0.10 % |
| Rust `mac-notify` | 93 MB | 19 MB | 13 MB | 0.10 % |

Hosted, it costs the Rust `cc-tray` next to nothing: on the desktop after the switch, `cc-tray`
with the icons, volume popup, island and banners was 45 MB RSS / 14 MB PSS / 11 MB private,
0.2 % CPU, and the separate `mac-notify` service process (which ran on this machine because the
Python host started after it) is gone. The Python host was 120 MB RSS / 70 MB PSS / 62 MB
private, 0.5 % CPU.

Behaviour checked side by side with the Python one on two test displays: the screenshots of
plain, markup, wrapped three-line, browser (origin line), Teams (own icon), progress-bar,
critical, replaced, image-data and action-button banners, the hover cross, and Do Not Disturb
(hidden, critical still shown) are the same to the pixel; `GetServerInformation`,
`GetCapabilities`, and the `ActionInvoked` / `NotificationClosed` signals for an action button,
a click on the banner (default action), the cross area, the timeout and `CloseNotification` come
in the same order with the same ids and reasons. Hosted in `cc-tray`: the brightness level shows
in the island and a separate `mac-notify` steps aside ("already running", status 0).

### After step 4 (Control Center in Rust)

Same conditions (separate test display and session bus, a throwaway home with only the
Python scripts, so the Python host has nothing else to host; Control Center opened and closed
three times, then 30 s measured):

| | PSS | Private dirty |
| --- | --- | --- |
| Python host with Control Center (before) | 46 MB | 38 MB |
| Python host without it, no libnm (after) | 29 MB | 26 MB |
| Rust `cc-tray` before opening the Control Center / after opening it 3 times | 20 → 22 MB | 12 → 14 MB |

So the Control Center costs the Rust process about 2 MB, and the Python host is 12 MB smaller:
about 10 MB less in all. On the desktop after the switch (with your layout, gestures and
widgets still in the Python host): Rust `cc-tray` 48 MB RSS / 17 MB PSS / 13 MB private,
0.2 % CPU; the Python host 119 MB RSS / 70 MB PSS / 60 MB private, 0.6 % CPU.

Start-up when it runs on its own (no `cc-tray`), from the command to the window on screen,
five runs after one warm-up: Python 250–456 ms (about 260 typical), Rust 63–289 ms (about 120
typical); most of what is left is the three `pactl` calls for the volume. Hosted in `cc-tray`
it opens in 40–370 ms on the desktop (the first open after a restart is the slowest).

Behaviour checked side by side with the Python one on two test displays (same pictures apart
from where the sliding song title is at that moment): the main view with Now Playing from a
test player (cover, blurred backdrop within 1 step per colour of Pillow's, the sliding title,
Play/Pause reaching the player), the Wi-Fi list and its options, the Bluetooth list with the
live search, dark mode with the album-cover size and small and tall tiles, a hand-written
layout file, and Edit Controls: dragging a control, a corner click to the next size and
removing one save the same `layout.json`, byte for byte. `pack` and `arrange` give the same
results as Python's on 400 random layouts (`cargo test`, with `BOBW_LAYOUT_CASES` pointing at
the cases). Hosted: `cc-open` opens and closes it through the pipe, and a separate
`control-center --bt` hands its request to `cc-tray` and exits.

### After step 5 (touchpad gestures and Task View in Rust)

`mac-gestures` on its own on a test display with four windows (its settings daemon and home
kept apart), Task View and the switcher used three times, then 30 s measured:

| | RSS | PSS | Private dirty |
| --- | --- | --- | --- |
| Python `mac-gestures` | 89 MB | 47 MB | 41 MB |
| Rust `mac-gestures` | 48 MB | 17 MB | 13 MB |

On the desktop, hosted: the Rust `cc-tray` with the gestures is 51 MB RSS / 19 MB PSS / 10 MB
private, 0.2 % CPU idle (the touchpad thread sleeps in `poll` until a finger moves); the
Python host (now only the desktop widgets) 103 MB RSS / 62 MB PSS / 53 MB private, 0.6 % CPU.
Before this step they were 13 MB and 60 MB private: 10 MB less in all.

Your wallpapers are large photos (5472 × 3648 and 7680 × 4320). Decoding one for Task View's
blurred background takes tens of MB for a moment; the C allocator kept that memory after it
was freed (cc-tray was at 23 MB private), so it is handed back (`malloc_trim`) once the
wallpaper pictures are made. The blur itself is Pillow's GaussianBlur redone in Rust (the same
code as the Control Center's cover backdrop); big photos are decoded straight at about screen
size by gdk-pixbuf, as Pillow's `draft` did.

Behaviour checked side by side with the Python one on two test displays with xfwm4 and five
windows, driving both through `win-snap.fifo` and the keyboard and mouse (XTest). Every window
position, the desktop, showing-the-desktop and every screenshot matched after each of these:
Task View (with hover), Escape, the touchpad switcher (step, lift), Alt+Tab held with Tab
twice, Win+Left with Snap Assist and a pick in it, Win+Up/Down/Right through quarter, half,
maximized, restored and minimized and back up within 6 s, three-finger down and up (show the
desktop and back), four-finger sideways (next desktop), Task View on an empty desktop and a
click on another desktop, dragging a card up a little (it comes back) and flicking one away (the
app closes), the close button in Task View, the switcher's cross and Delete, and a click on a
switcher card. One difference was found and fixed: closing a window from the switcher made the
panel smaller, but xfwm4 sometimes kept it at its old height when the resize came within a few
ms of the close (the Python version was just slow enough never to hit this); the Rust one now
checks the size 120 ms later and asks again. `mac-gestures --watch` finds the touchpad
(`/dev/input/event7`) as the Python one does. Hosted: cc-tray holds `mac-gestures.lock`, a
separate `mac-gestures` exits with "mac-gestures is already running", and Task View and
Win+Left work through the pipe.

### After step 6 (desktop widgets in Rust; no Python host)

On the desktop with your two calendars, wallpaper and theme. Before, with the Python host still
running the widgets (20 s measured); after, the Rust `cc-tray` hosting everything (60 s):

| | RSS | PSS | Private dirty | In swap | CPU |
| --- | --- | --- | --- | --- | --- |
| Rust `cc-tray` (before) | 32 MB | 9 MB | 6 MB | 15 MB | 0.20 % |
| Python host with the widgets (before) | 76 MB | 42 MB | 35 MB | 23 MB | 0.45 % |
| Rust `cc-tray` with the widgets (after) | 64 MB | 34 MB | 21 MB | 0 | 0.62 % |

Before, the two were 51 MB PSS plus 38 MB that had been pushed out to swap; after, one process
of 34 MB with nothing in swap, and no Python running at all. Idle CPU is the same: most of it is
the System widget's once-a-second update, which both versions do. `desktop-widgets --upcoming`
(what the island runs when the widget is off): Python 0.56 s / 125 MB peak, Rust 0.06 s / 15 MB.

Behaviour checked side by side with the Python one on two test displays (xfwm4, a throwaway
home with two test calendars served over HTTP, your wallpaper and theme):
- the calendar reader gives the same events, line for line, for your two real cached calendars
  and for a test calendar of edge cases (monthly last Friday with an exception, Windows and
  custom time zones, moved and cancelled repeats, yearly second Sunday, biweekly until a date,
  day 31 and the last day of the month, a bad date skipped with the same message);
- screenshots are the same to the pixel apart from the System widget's live numbers: light and
  dark, the start, a picked day, the menus, New Event, Add Calendar (a bad link with its
  message, then a good one), Manage Calendars and removing one, the Widgets window with its
  switches, Put Back in the Corner, the reminder banner, the storage scan;
- `config.json`, `events.json`, `upcoming.json` and the cache file names come out the same,
  byte for byte, after each of those steps;
- hosted: a second `desktop-widgets` opens the Widgets window in `cc-tray` and exits,
  `--quit` removes the widgets and `--background` brings them back, `cc-tray` keeps running.

Differences on purpose:
- calendar links are fetched with `curl`, so when a link can't be reached the reason given
  after "Could not reach it" is curl's wording, not Python's;
- the storage scan's legend ("Your files · Apps & system · Other") now shows; in the Python one
  the `&` broke the markup and the line stayed empty;
- the 15-minute calendar refresh stops when the Calendar widget is switched off (the Python
  timer kept running; the island's `--upcoming` covers that case);
- the wallpaper path is read from Xfconf over D-Bus instead of running `xfconf-query`.

### After step 7 (touchscreen gestures in Rust)

`touch-gestures` started fresh on a test display (its own home, settings daemon and a fake
accelerometer), 30 s to settle, then 30 s measured:

| | RSS | PSS | Private dirty | CPU |
| --- | --- | --- | --- | --- |
| Python `touch-gestures` | 115 MB | 55 MB | 30 MB | 0.17 % |
| Rust `touch-gestures` | 84 MB | 32 MB | 11 MB | 0.07 % |

On the desktop after the switch: 40 MB RSS / 17 MB PSS / 12 MB private, 0.2 % CPU (the Python
one it replaced had 6 MB of its 29 MB private in memory and 23 MB pushed out to swap). The idle
CPU is the once-a-second accelerometer check, which both do. Swipe typing's word decoder, the
slow part, runs about 12 times faster (1,500 paths: 1.9 s against about 22 s).

Behaviour checked against the Python one:
- the gesture recognizer gives the same calls in the same order, to the last digit, for 12,000
  random touch scripts (taps, holds, every edge, edge swipes along the edge and turned back,
  2, 3 and 4 fingers, the touch keyboard, double taps, tablet mode on and off): about 130,000
  lines of output, identical; the posture rules are the same code;
- the swipe-typing decoder gives the same four words, in the same order, for 1,500 paths over
  a QWERTY layout (Python's compensated `sum()` is reproduced so scores match to the bit);
- end to end on a private Xorg with a fake touchscreen (`xf86-input-inputtest`), the dummy
  video driver, xfwm4, a probe app with a text box and a window of class `mpv`: the same
  clicks, keys and pipe messages reach the apps and mac-gestures, and the logs are the same,
  for a tap, press and hold (right-click), a drag, the left edge (Control Center), the right
  edge (Back, and cancelled), the top edge (top bar, and Control Center from the right
  quarter), the bottom edge (dock, Task View), 3 fingers up, down and sideways with the
  switcher steps, 4 fingers sideways, a pinch and a two-finger scroll (left to the app),
  double taps in the player (skip back, skip forward, middle left alone) and the mouse
  bringing the pointer back;
- tablet mode (fake accelerometer folded, then unfolded): the same DPI and bar sizes saved
  and set, both windows filling the screen, the keyboard button shown, the keyboard mode file,
  the left edge as Back, the top edge as Control Center, Home from the bottom edge, and
  everything put back on unfolding;
- swipe typing with Onboard (your Onboard settings): the keys found (26 letters), "hello"
  swiped and typed with the same suggestions. A second word swiped right after the first
  was typed by Rust every time; the Python one sometimes handed it to Onboard instead
  (Onboard still lit the keys just typed when Python looked).

`onboard-keys` stays Python: it is Onboard's own layout code, run once per keyboard size.
`tablet.py` stays installed for `touch-gestures-undo`, which uses it to put the settings back.

### After step 8: topbar-push

Started fresh on a test display with a hidden top bar, 20 s to settle, then 30 s measured:

| | RSS | PSS | Private dirty | CPU |
| --- | --- | --- | --- | --- |
| Python `topbar-push` | 15 MB | 7 MB | 6 MB | 0.07 % |
| Rust `topbar-push` | 3 MB | 1 MB | 0.2 MB | 0.00 % |

On the desktop after the switch: 2.7 MB RSS / 0.7 MB PSS / 0.2 MB private, 0.05 % CPU over a
minute (the Python one: 10 MB RSS with 5 MB in swap, 0.13 %).

Behaviour checked against the Python one on a test display (Xvfb, xfwm4, a fake
`xfce4-panel` dock window slid in and out by a script, a maximized app, and a remembered
`chromium` window), recording the strut helpers, the bar's opacity and every window's
position every 5 ms. The settled states after each step are the same, step for step (only
the number of fade frames the recorder happened to catch differs):
- a big new window of a remembered app opens immersive (toolbar tucked above the screen),
  a small pop-up of it doesn't;
- the bar fades in, then the maximized app steps down under it and the immersive window slides
  down with it; hiding, the app steps up and the bar fades out;
- with the pointer on the toolbar the immersive window stays down when the bar hides, and
  tucks away once the pointer leaves;
- an immersive window maximized by the window manager is put back; full screen (F11) drops
  immersive mode;
- the panel restarting (window gone, a new one), unmapped and mapped again;
- two screens (Xvfb monitors), each with its own bar reserving only its own screen's strip;
- SIGTERM and SIGINT, shown and hidden: the bar is left visible and the strip freed.

### After step 8: topbar-buttons-filter

Started fresh on a test display with a top bar holding the buttons and app menu slots, 20 s to
settle, then 30 s measured:

| | RSS | PSS | Private dirty | CPU |
| --- | --- | --- | --- | --- |
| Python `topbar-buttons-filter` | 15 MB | 7 MB | 6 MB | 0.00 % |
| Rust `topbar-buttons-filter` | 3 MB | 1 MB | 0.2 MB | 0.00 % |

On the desktop after the switch: 2.7 MB RSS / 0.7 MB PSS / 0.2 MB private, 0.10 % CPU over a
minute while in use (the Python one: 9 MB RSS with 5 MB in swap, 0.20 %). With two screens the
app-name label loads libX11 and libXft (as the Python one always did) to draw its text, which
adds a few MB then.

Behaviour checked against the Python one on a test display with two screens (Xvfb monitors),
two fake top bars whose button and app menu slots are named by fake `wrapper-2.0` plugin
processes (in a private process namespace, so the desktop's real plugins were never seen),
and a small window manager in the test script that logs every activation request. The
results were the same at every step: which bar's buttons are hidden (no maximized window,
an app drawing its own buttons, a minimized one), the activation sent when the pointer
enters a bar's buttons or app menu (window, source, time), the app-name label over the other
screen's app menu, pixel for pixel (Roboto bold through Xft, names from the .desktop files or
the WM class), the panel restarting, and the buttons put back on SIGTERM.

One difference, on purpose: a maximized window shown on all workspaces now counts. The
Python one meant to count it (`desk != 0xFFFFFFFF`), but Xlib returns 32-bit properties
sign-extended, so the comparison never matched and such windows were skipped. The same
holds for `topbar-push`'s Rust version (windows on all workspaces are pushed and slide like
the others).

### After step 8: fullscreen-edges

Started fresh on a test display with a full-screen window in front (when it checks the pointer
10 times a second; with nothing full screen both sleep and use no CPU), 15 s to settle, then
30 s measured:

| | RSS | PSS | Private dirty | CPU while full screen |
| --- | --- | --- | --- | --- |
| Python `fullscreen-edges` | 13 MB | 5 MB | 5 MB | 1.37 % |
| Rust `fullscreen-edges` | 3 MB | 1 MB | 0.2 MB | 0.63 % |

The Rust one asks for the pointer and the screens in one go (one wait instead of two per
check); what remains is x11rb's pure-Rust connection, about a dozen system calls per round
trip. On the desktop after the switch: 2.6 MB RSS / 0.6 MB PSS / 0.2 MB private (the Python
one: 9 MB RSS with 4 MB in swap).

Behaviour checked against the Python one on a test display, with the test script as a small
window manager logging every activation request (same requests, same order, same active window
after each step): a window not full screen (nothing), resting on the top and bottom edges
(focus to the desktop), passing by (nothing), staying in the bar or dock zone, back in the app
(focus back), something else clicked meanwhile (left alone), the pointer held by another app
or a mouse button held (nothing until released), a Teams pop-up focused over its full-screen
call view (the call view gets the focus back), full screen ended meanwhile, a minimized
full-screen window, and two screens (only back in the same screen gives the focus back).
One small change: when nothing is full screen it also wakes for events that came in while it
was asking the X server something (the Python one could sleep past those until the next one).

### After step 8: teams-fix

Started fresh on a test display, 10 s to settle, then 30 s measured (both sleep until X reports
a change):

| | RSS | PSS | Private dirty | CPU |
| --- | --- | --- | --- | --- |
| Python `teams-fix` | 14 MB | 7 MB | 6 MB | 0.00 % |
| Rust `teams-fix` | 3 MB | 1 MB | 0.2 MB | 0.00 % |

On the desktop after the switch: 2.7 MB RSS / 0.7 MB PSS / 0.2 MB private (the Python one:
10 MB RSS with 7 MB in swap). The user's Teams settings were already right and were left
untouched.

Behaviour checked against the Python one:
- the settings files at login, for 13 cases (no Teams, no config.json yet, other keys with
  non-ASCII text, floats and big numbers, already right in either key order, broken JSON, a
  list, `isFullScreen` true / 1 / "yes" / false / 0.0 / {} / missing, a bare string): the same
  files rewritten, byte for byte the same (through `pyjson`, shared with bobw by path);
- the windows, with the test script as a small window manager applying and logging every
  state change asked of it and every re-map: another app full screen (left alone), Teams'
  main window full screen (left alone, it is yours to choose), the call pop-up arriving full
  screen without a frame (taken out of full screen, given a frame and mapped again, once only),
  the on-top call window maximized or full screen (put back), the main window without a
  title bar while not maximized (maximized and put back after a second), and asking for no
  frame itself or minimized (left alone): the same requests in the same order.

One difference, on purpose: the title-bar repair is tried again 10 s after the last try while
the window still has none, as the Python one's comment says. The Python one never got to the
second try: the window manager's answers to its own repair came in while it was busy, Xlib
queued them, and it then slept with nothing due (the same as in `fullscreen-edges`). Two
crashes are gone too: a `screenSharing` setting that is not a dictionary is left alone, and
Motif hints shorter than five numbers are read as zeros.

### After step 9: touch-to-laptop

Started fresh on a test display with fake `xrandr`, `xinput`, `xfconf-query` and `xfce4-panel`,
10 s to settle, then 30 s measured (both look at the lid once a second):

| | RSS | PSS | Private dirty | CPU |
| --- | --- | --- | --- | --- |
| Python `touch-to-laptop` | 15 MB | 8 MB | 7 MB | 0.03 % |
| Rust `touch-to-laptop` | 3 MB | 1 MB | 0.2 MB | 0.00 % |

On the desktop after the switch: 3 MB RSS / 1 MB PSS / 0.2 MB private, 0.05 % CPU over a
minute (the Python one: 9 MB RSS with 6 MB in swap, 0.05 %). The bars, the touchscreen's
mapping and the lock screen's `screens.json` were the same after the switch.

Behaviour checked against the Python one, each in a sandbox with its own `/proc` (so the panel
check sees only the fake panel), a fake lid file and its own lock-screen folder, the fake
commands logging every change, and real RandR events from the test display: laptop only; a
monitor plugged in to the right; mirrored (the copies of the bars hidden); apart again with
the monitor turned; lid closed (touchscreen off, laptop screen off, its bars moved to the
monitor and the monitor's hidden, panel restarted); lid opened (all put back); closed again;
monitor unplugged while closed; opened with no monitor; closed and opened with no monitor
(touchscreen only); a monitor plugged in but off and the lid closed (monitor switched on);
stopped with SIGTERM while the bars were moved (put back); and `--save-layout`. The commands
run, in order, and the state, moved-bars and `screens.json` files after each step were the
same, byte for byte.

`mac-lock` now runs `touch-to-laptop --save-layout` directly instead of through `python3 -I`
(which can't run the Rust program; the direct call works with either).

### After step 9: auto-rotate

Started fresh on a test display with a fake iio-sensor-proxy on a private bus, 10 s to settle,
then 30 s measured (both run `xrandr --current` every 3 s to check the screen matches the
sensor, which is most of the CPU):

| | RSS | PSS | Private dirty | CPU |
| --- | --- | --- | --- | --- |
| Python `auto-rotate` | 107 MB | 43 MB | 25 MB | 0.10 % |
| Rust `auto-rotate` | 8 MB | 1 MB | 1 MB | 0.07 % |

On the desktop after the switch: 8 MB RSS / 1 MB PSS / 1 MB private, 0.05 % CPU over a minute
(the Python one: 33 MB RSS with 19 MB more in swap, 0.10 %). Most of the 8 MB is GLib and GIO,
shared with other programs. Rotation and Rotation Lock were as before.

The Python one loaded GTK only to use libwnck for the window places. The Rust one reads and sets
them over X the way libwnck does: the `_NET_CLIENT_LIST` windows of type normal, dialog
(including a window with no type that belongs to another) or utility, not maximized or full
screen; the place is the client area widened by `_NET_FRAME_EXTENTS` (or narrowed by
`_GTK_FRAME_EXTENTS`), and putting it back is a `_NET_MOVERESIZE_WINDOW` with the frame taken
off again (north-west gravity, sent as an application).

Behaviour checked against the Python one, with a fake sensor on a private system bus, a fake
`xrandr`, a fake lid and the test script as the window manager (it squeezes windows into the
turned screen as xfwm4 does, and logs every move asked of it): turning left and back (four
windows put back: framed, a dialog without a frame, a utility with a client-side shadow, one of
an unknown type; a dock, toolbar, maximized and full-screen window left alone; a closed one
skipped, one opened in portrait only put back to its portrait place), upside down (same shape,
nothing put back), Rotation Lock on (stays) and off (turns at once), `--toggle-lock` and
`--status`, lid closed (stays) and opened (turns at the next check), a monitor on (stays) and
off, `xrandr` failing (logged, tried again) and working again, three quick changes (one turn, to
the last), flat on a table (stays), the sensor going away and coming back (claimed again), and
coming back without an accelerometer (not claimed). The turns, the claims, every window move
asked for (with the same flags) and the log lines were the same; the only differences were
whether the test's snapshot came just before or just after a turn made by the 3-second check.

### After step 9: power-key-watch

Started fresh on a test display, 5 s to settle, then 20 s measured (both sleep until X sends
a key event):

| | RSS | PSS | Private dirty | CPU |
| --- | --- | --- | --- | --- |
| Python `power-key-watch` | 16 MB | 8 MB | 7 MB | 0.00 % |
| Rust `power-key-watch` | 3 MB | 1 MB | 0.2 MB | 0.00 % |

On the desktop after the switch: 3 MB RSS (the Python one: 9 MB with 6 MB more in swap).

Behaviour checked against the Python one on a test display, pressing keys through XTest, with
a fake `mac-power` noting each start: a press opens the dialog, presses within a second of the
last opening are ignored, another key does nothing, holding the key opens it once, and a press
while another program grabs the power key still opens it (both ask for XInput 2.4, so raw
events come during grabs). The dialog starts in its own session with the same signal state, and
no finished dialogs are left as zombies. The same starts, in the same steps.

One difference, on purpose: if `mac-power` is missing the Python one ended with an error, so
the power key did nothing until the next login; the Rust one carries on.

`lock-screen-undo` found the watcher by looking for a `python3` process; it now stops it by its
path, which finds either.

### After step 9: dock-preview-center

Started fresh on a test display, 5 s to settle, then 20 s measured (both sleep until X reports
a window shown, resized or closed):

| | RSS | PSS | Private dirty | CPU |
| --- | --- | --- | --- | --- |
| Python `dock-preview-center` | 16 MB | 8 MB | 7 MB | 0.00 % |
| Rust `dock-preview-center` | 3 MB | 1 MB | 0.2 MB | 0.00 % |

On the desktop after the switch: 2.5 MB RSS (the Python one: 9 MB with 6 MB more in swap).

Behaviour checked against the Python one on a test display 3840 wide with RandR monitors, the
test script making the dock's popups (override-redirect, class `wrapper-2.0`) and moving the
pointer: a popup centred over the pointer, re-centred on the same spot when it grows (not on
where the pointer went), left alone when the dock moves it at the same width or the change is
2 pixels or less, kept 4 pixels inside the left and right edges of its monitor, a point outside
every monitor using the whole screen, a monitor added while running (read again), and other
programs' popups, narrow ones, ones not near the bottom, normal windows and short ones left
alone; 20 popups shown and closed at once did not upset it. Every popup ended in the same place.

### Step 10: alt-f4

Run 100 times in a row on a test display with an ordinary window active (each run sends the
close request and exits):

| | Time per run | Peak RSS |
| --- | --- | --- |
| Python `alt-f4` | 69 ms | 16 MB |
| Rust `alt-f4` | 3 ms | 2.5 MB |

Behaviour checked against the Python one on a test display, the test script acting as the
window manager and recording what reached it, with a stand-in `mac-power`. The same in all 12
cases: no active-window property, active window 0, and the desktop window (also when the desktop
type is second in the list) open `mac-power power`; an ordinary window, one with no type, one
whose type is not 32-bit, and an active window given as two CARDINALs get the same
`_NET_CLOSE_WINDOW` (format 32, data 0, 2) sent to the root; an active-window property that is
not 32-bit counts as none; an active window that no longer exists, a missing `mac-power` and no
display end with exit status 1 and nothing sent.

### Step 10: immersive-toggle

Ten times on and off on a test display, average per run, shell start included. Turning it on
waits 450 ms on purpose (0.15 s for the window manager to un-maximize, 0.3 s before insisting
on the size once more):

| | On | Off | Peak RSS |
| --- | --- | --- | --- |
| Python `immersive-toggle` | 529 ms | 49 ms | 13.5 MB |
| Rust `immersive-toggle` | 478 ms | 14 ms | 2.7 MB |

Behaviour checked against the Python one on a test display 3840 wide, the test script acting as
the window manager and recording every `_NET_WM_STATE` message, resize request and property
change, and the remembered-apps file after each run. The same in 22 of 23 cases: no active
window or window 0; Chrome, Firefox (110 px), an unknown app and a window with no class turned
on and off again; Brave on the right-hand of two monitors, a window above the top edge, one
whose middle is outside every monitor (the first monitor), one inside a frame; an existing
`~/.config/immersive-apps` with spaces, `\r\n`, `\r`, control separators, a no-break space and
blank lines, read as Python reads it; a class that is not UTF-8 and one in capitals; an
immersive property with no items (counts as off); a list file that is not UTF-8, a missing
`~/.config`, an active window that no longer exists and an 8-bit active-window property all end
with exit status 1 at the same point. The one difference on purpose: with no display the Python
one crashed (segmentation fault); the Rust one ends with exit status 1.

### Step 10: mac-power

On a test display with its own session bus, eight runs each, median:

| | Dialog shown after | RSS with the dialog open | `sleep` (no dialog) |
| --- | --- | --- | --- |
| Python `mac-power` | 289 ms | 62 MB | 259 ms |
| Rust `mac-power` | 129 ms | 37 MB | 66 ms |

Most of what is left is GTK itself. The application id stays `local.bobw.MacPower`, so a
second call goes to the dialog already open, whichever version it is.

Behaviour checked against the Python one on two test displays side by side, each with its own
session bus and home, with stand-ins for `xfce4-session-logout` and `xflock4`. Every
screenshot was the same pixel for pixel (power dialog, the question dialogs, Tab and
Shift+Tab focus, light and dark theme), and so were the window's place, size, type, state,
class and application id. Return, keypad Enter, Tab then Space, Down Down Space, Escape and the
window manager's close did the same; `sleep` and `lock` run at once in a new session; a missing
`xflock4` gives the same message; an unknown word gives the usage and exit status 2, also when
handed to a dialog already open (the message then comes from the open one, as before); a second
call replaces the open dialog; left alone, the restart question restarts after 60 seconds. The
only difference: a screenshot 10 s into the countdown showed 50 in one and 49 in the other,
because GLib's one-second timers fire on whole seconds; both ran the restart at the same time.

### Step 10: dock-recents

Twenty runs each on the real desktop's files (VS Code's history, `recently-used.xbel`, GTK
bookmarks), average per run:

| | VS Code | File manager | Other app (GIMP) | Peak RSS |
| --- | --- | --- | --- | --- |
| Python `dock-recents` | 64 ms | 68 ms | 213 ms | 15–33 MB |
| Rust `dock-recents` | 6 ms | 7 ms | 12 ms | 5–7 MB |

No XML or SQLite crate is available offline, so `rust/dock-recents` has a small XML reader that
gives what ElementTree gives (namespaces expanded to `{uri}local`, entities, the same
documents refused), loads the system's `libsqlite3.so.0` (what Python's sqlite3 uses) only for
VS Code, and copies Python's `urlparse`, `unquote`, `shlex.join` and `str.split()`.

Behaviour checked against the Python one with a made-up home (in /var/tmp, since folders under
/tmp are left out on purpose) in 50 cases with the same output and exit status: VS Code folders,
files, workspaces, SSH, WSL and dev-container remotes (names shortened, never the address),
missing files, the limit of 10, the second database when the first has no history, blobs,
values that stopped the Python one (NULL, a number, not JSON, not an object, an entry that is
not an object, a uri that is a number, a bad bracketed address) with the lines printed before
it kept; folders from recent files newest first, without the home folder, hidden folders and
/tmp, then GTK bookmarks (`\r\n` and `\r` lines, escapes, other schemes left out); other apps'
documents matched by program name (case, a path in front), icons by MIME type; broken
`recently-used.xbel` files (not well-formed, unbound prefix, undefined entity, junk after the
end, empty, duplicate attribute, control character, not UTF-8) stopping both, and a
default namespace, comments, DOCTYPE, CDATA, character references and tabs in attributes read
the same. A `.desktop` file GIO cannot use (missing, broken, its program not installed) stops
both with exit status 1. Then all 214 `.desktop` files on the desktop, read-only against the
real files: the same output from both (111 lines). Not covered: sorting two entries for the
same file with the same date and MIME type (Python then compared the sets of programs).

### Step 10: system-settings

Five runs each on a test display with its own session bus and home, time from start until the
window is on screen, then memory and CPU time 3 s later (median):

| | Network | Wallpaper | Default Apps | Mouse (Xfce, embedded) | RSS | CPU |
| --- | --- | --- | --- | --- | --- | --- |
| Python `system-settings` | 642 ms | 578 ms | 971 ms | 506 ms | 64–71 MB | 0.66–1.00 s |
| Rust `system-settings` | 331 ms | 239 ms | 485 ms | 239 ms | 39–44 MB | 0.39–0.64 s |

`rust/system-settings` is one program with the three pages that were Python modules (Network,
Wallpaper, Default Apps) built in. Network loads NetworkManager's `libnm.so.0` when it opens, as
Python's `NM` module did, so names, speeds and hardware text are libnm's own. Wallpaper keeps
the same thumbnail cache (`~/.cache/wallpaper-settings`, same file names) and loads pictures in
a thread. The "this page could not load" page was not ported: built-in pages cannot fail to
import. The Python pages stay in `home/.local/share/bobw-settings/pages/` for the Python
`system-settings`, which is used if the Rust build fails.

Checked against the Python one side by side on two test displays (each with its own home, fake
`xfconf-query`, `nmcli`, `nm-connection-editor` and `flatpak`, and `/var/lib/bobw-greeter`
replaced by an empty folder): screenshots identical for the first page, Network (list, Wi-Fi
and Ethernet details from the real NetworkManager, Escape back, an unknown device), Wallpaper,
Default Apps (main list, by file type with ".pdf" typed, by link type, Escape back), sidebar
search with and without matches, Return opening the embedded Mouse settings, an unknown page and
the embedded Keyboard settings. The only differences were the blinking text cursor and the
fading overlay scrollbar, which changed from shot to shot in both directions. Same
`xfconf-query` calls and a byte-identical lock screen JPEG (mode 644) for Desktop, Lock Screen,
Both and "Same as…"; 49 of 51 thumbnail cache files byte-identical (the other two are the test
pictures, at different paths in the two homes); the Wi-Fi switch ran `nmcli radio wifi off`
then `on`; the unplugged Ethernet switch did nothing; choosing a PDF viewer, a terminal and the
web browser wrote the same `mimeapps.list`, `helpers.rc` and helper `.desktop` files and the
same Flatpak calls in the same order. Not checked by hand on the real desktop.

### Step 10: app-uninstall

Seven runs each on a test display (median): time until the dialog is on screen, memory a
second later, and `--check`, which prints the plan without a window:

| | Dialog, own launcher | Dialog, apt package | `--check`, own launcher | `--check`, apt package | RSS |
| --- | --- | --- | --- | --- | --- |
| Python `app-uninstall` | 685 ms | 3747 ms | 511 ms | 3561 ms | 61 MB |
| Rust `app-uninstall` | 464 ms | 3563 ms | 308 ms | 3373 ms | 37 MB |

For a package, about 3 s of that is `apt-get -s remove` working out what would go with it, the
same in both.

Checked against the Python one: `--check` for every launcher on the computer, by file and by
name (427 cases, read-only: `dpkg-query` and `apt-get -s` only) gave the same output and exit
status. A made-up home gave the same in 49 more cases: AppImages and programs in
`~/Applications` (moved to the Trash with the launcher), `env VAR=…` in front, launchers of your
own that change a system one, Flatpak (`--user` and `--system`), Snap (instance name, or app
name only under `/snapd/`), a hand-made launcher for a packaged program, desktop parts refused,
an unknown install, a name matched by GenericName, a hidden twin, quotes and Unicode in names,
bad quoting in Exec, wrong arguments (usage and exit status 2, `--check` anywhere), an app not
found, and `dpkg-query` missing. A launcher GIO cannot load stops both with exit status 1 (the
Python one with a traceback, this one with a one-line message). The dialogs, side by side on
two test displays with a fake `pkexec`, gave pixel-identical screens and the same window class,
type and state: asking (light and dark), a refused app, Cancel focused, "apt is busy", another
apt error, a command that cannot be started; and the same results for Return, keypad Enter,
Escape (ignored while it runs), Shift+Tab then Space, the window manager's close, a cancelled
password window (closes quietly), success (`notify-send`, files in the Trash). One change: if
the program's error output is not UTF-8, the Python one stopped with the spinner gone and the
window stuck; this one shows the error.

### Step 10: touch-text-boxes

Fifteen runs each with the real system launchers and an empty home (median):

| | Adding (8 copies made) | Again (nothing to do) | `--undo` | Peak RSS |
| --- | --- | --- | --- | --- |
| Python `touch-text-boxes` | 46 ms | 45 ms | 45 ms | 12 MB |
| Rust `touch-text-boxes` | 3.8 ms | 3.0 ms | 3.1 ms | 2.3 MB |

Checked against the Python one with a made-up set of launchers (add, add again, undo, undo
again; output, exit status and every file's contents and mode the same): the flag after the
program, after `env VAR=…` (not past an option that has `=`), before Flatpak's `@@u`/`@@`,
on every Exec line including actions, on empty and `env`-only lines; `\r\n` and `\r` line ends
read as Python reads them; no last newline; `[Desktop Entry]` with spaces around it, or
missing (no mark, so undo edits instead of removing); Python's whitespace (`\x1c`, no-break
space); a launcher already flagged, and one of your own (flag added, then taken out again,
mark-less); the first match along `XDG_DATA_DIRS` (an empty entry and `..` included) and the
Flatpak export folders; `XDG_DATA_HOME`; and the cases that stopped the Python one (a file
that is not UTF-8, the folder being a file or read-only, a copy that cannot be removed, a
folder with a launcher's name), which stop this one with exit status 1 after the same lines
and with Python's last traceback line. Then the real launchers on this computer, read-only,
into an empty home: the same 8 copies, byte for byte, and the same undo.

### After step 10: bobw-greeter (the login and lock screen)

Ten runs each of `--preview lock --fullscreen` on a 1920×1080 virtual screen (median): time
until the window is on screen, memory once settled, CPU used, and the `--check` self test the
session wrapper runs when something changed.

| | On screen | RSS | CPU | `--check` |
| --- | --- | --- | --- | --- |
| Python `greeter.py`, with the 5472×3648 lock picture | 1168 ms | 89 MB | 1320 ms | 1133 ms |
| Rust `bobw-greeter`, with the same picture | 846 ms | 62 MB | 1050 ms | 813 ms |
| Python, no picture (dark fallback) | 474 ms | 73 MB | 530 ms | 392 ms |
| Rust, no picture | 277 ms | 46 MB | 300 ms | 176 ms |

Decoding and scaling the large picture (gdk-pixbuf, the same C code in both) is about 600 ms of
the start; the rest is roughly halved.

Checked side by side with the Python one, both run at the same moment on their own virtual
screens with an empty home, a pretend lid, touchscreen and accelerometer, and the real lock
picture folder hidden:

- `--preview` login and lock, full screen and windowed, a portrait screen, the fallback picture:
  every screenshot pixel-identical (only the blinking text cursor differs). Typing, Enter, the
  wrong-password shake, Caps Lock's icon, Escape, the touch keyboard button (keyboard up, password
  box moved, power buttons hidden), the power buttons (`power sleep` and so on on stdout),
  SIGTERM (exit 0).
- Tablet, laptop and sideways posture from the accelerometer: the keyboard comes up and goes away
  at the same moments; closing and opening the lid hides and shows it and its button.
- Under a real LightDM (`lightdm --test-mode` with an Xvfb standing in for Xephyr): the user list
  and hint, the PAM password prompt, a wrong password, Escape: identical screenshots and the same
  LightDM log. 18 variants of `screens.json` (valid, lid or screens changed, numbers as floats,
  strings and booleans, Unicode digits, no `primary`, ties, an empty name, broken JSON, xrandr
  failing): the same `xrandr` and `xinput` commands and messages; the three that stopped the
  Python greeter (a number as the mode or rotation, a NUL byte) stop this one with exit status 1
  and Python's last traceback line.
- The session wrapper: Rust when its self test passes (remembered), Python when it fails, then
  `lightdm-gtk-greeter`.

Not tried: several monitors (Xvfb here makes only one that GTK 3 sees), so the password box
following the pointer to another screen is checked by reading the code only; a correct password
(it would have needed your password).

Deliberate differences: non-standard JSON in `screens.json` (`NaN`, `Infinity`, lone surrogates,
integers past 64 bits) now counts as an unusable layout; a `last-user` file or program output
that is not UTF-8 no longer stops the login screen.

### Control Center: faster switches

Measured on this computer: `pactl` 16 ms a call, `nmcli` 60 ms, `bluetoothctl` 80 ms, a D-Bus
property 1–4 ms. Changes:

| Control | Before | Now |
| --- | --- | --- |
| Volume slider | 2 `pactl` per step, all at once (a drag could end on the wrong level) | one worker applies only the latest level, in order (a 45-step drag: 11 calls, ending on the slider's value); unmutes once |
| Sound (mute) | 3 `pactl` on the main thread (~50 ms) | the known state flips at once, 1 `pactl` in the background |
| Wi-Fi | `nmcli`, tile changed after a fixed 1.2 s | NetworkManager's `WirelessEnabled` over D-Bus; tile changes at once (`nmcli` if refused) |
| Bluetooth | `rfkill` + `bluetoothctl`, tile after a fixed 0.8 s | BlueZ `Adapter1.Powered` over D-Bus, `rfkill` only when soft-blocked; tile at once (`bluetoothctl` if refused) |
| Focus | `xfconf-query` on the main thread | Xfconf over D-Bus in the background; tile at once |
| Opening | 4 `pactl` calls on the main thread while building | none: the level and mute state arrive from the background refresh |
| While open | 2 `pactl` every 2 s | one `pactl subscribe` for the window's life; reads only on a change |

Checked against pretend NetworkManager, BlueZ and `pactl` on a private bus: every tile shows
its new state within 0.15 s of the tap, and a refused D-Bus switch falls back to the commands.
Dark Mode keeps `theme-toggle`'s panel restart: without it the panel does not fully repaint.

## The island moved out (creative-island)

The top-bar island is its own app now, [creative-island](https://github.com/Behind-mask/creative-island)
(Rust, winit + tiny-skia, also for Windows and macOS). Removed here: `rust/bobw/src/island/`,
`rust/mac-island`, the Python `mac-island` / `mac-island-undo` and its autostart entry, cc-tray's
hosting of it, and desktop-widgets' `upcoming.json` / `--upcoming` (only the island read them).
`bobw::pill` (and a `Pill` class in the Python volume-hud and mac-notify) hands levels and the
charger / Bluetooth / Wi-Fi messages to creative-island over 127.0.0.1:48651; when it does not
answer they show their own popup or banner as before. `lookup_value` moved to `bobw::variant`.
`install.sh` removes the old island and offers to download creative-island's latest release.

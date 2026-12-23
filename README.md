# Best of Both Worlds

A macOS look with the good bits of Windows, for Linux Lite 8.2 (Xfce 4.20, X11).
Top bar with global menu and a Dynamic Island ([creative-island](https://github.com/Behind-mask/creative-island)), glassy dock with live previews, Control Center, notification banners,
touchpad and touchscreen gestures, screen rotation for 2-in-1s, a touch keyboard, window snapping, an app store (GNOME Software with Flathub), "Uninstall…" in the menu, Task View, light/dark mode, and a macOS-style login screen,
lock screen and shut down dialogs.

## Install (one command)

```bash
curl -fsSL https://raw.githubusercontent.com/Behind-mask/best-of-both-worlds/main/install.sh | bash
```

Then save your work, log out and log back in.

The installer asks before doing anything, asks for your password to install packages, backs up
your current files, downloads the WhiteSur theme, icons and cursors, and builds the improved dock.
It replaces your top bar, dock, shortcuts, theme, wallpaper, notifications and some power and
touchpad settings.

Read [`install.sh`](install.sh) first if you want to see exactly what it runs.

**Made and used on one laptop** (1920x1080, Linux Lite 8.2). The installer has been tested in a
throwaway home folder, not yet on a fresh computer. Other versions or distributions may not work.

## Uninstall

```bash
bash ~/.local/share/bobw/uninstall.sh
```

Then log out and back in. Your old settings return; installed packages and themes stay.

## What each thing does

All scripts are in `home/.local/bin/`.

| Item | What it does |
| --- | --- |
| `control-center`, `cc-open` | Control Center: Wi-Fi, Bluetooth, music, Focus (do not disturb), Dark Mode, screenshot, Rotation Lock, touch keyboard, brightness, volume. Tiles can be rearranged. It runs inside `cc-tray`, so it opens at once; `cc-open` (the top-bar button) passes the click to it. |
| `cc-tray` | Wi-Fi and Bluetooth icons in the top bar that open Control Center. To save memory this one process also hosts Control Center, the volume popup, the Bluetooth icon blocker, the notification banners (`mac-notify`), touchpad gestures and Task View (`mac-gestures`), and the desktop widgets: one process instead of seven. `cc-tray` and everything it hosts (`control-center`, `volume-hud`, `blueman-tray-blocker`, `mac-notify`, `mac-gestures`, `desktop-widgets`) are Rust programs, built at install from `rust/`: together about 34 MB (PSS) where the Python ones took about 90 MB (the plan for the other helpers is in `rust/PLAN.md`). If Rust can't be built, the Python helpers are installed as before. Each of those is hosted only while it is switched on, and each still runs on its own if `cc-tray` is not running: their own autostart entries start a few seconds later and step aside when `cc-tray` already has them. |
| `theme-toggle` | Switches light and dark. The dock, menu and top-bar colors are kept in each WhiteSur theme (it adds them there), so everything changes in place without restarting the top bar. |
| Terminal | The terminal looks like macOS Terminal: the plain `you@computer folder %` prompt, Terminal.app's colors (white in light mode, dark gray in dark mode, same 16 ANSI colors), a Menlo-like font (DejaVu Sans Mono), a little padding round the text, a "Last login" line, and new windows open at 80 × 24. The prompt and colors are in `home/.local/share/mac-terminal/` and are read from a line at the end of `~/.bashrc` (delete that line to get your own prompt back; uninstall removes it). If you use Starship, the same prompt is drawn through Starship. In Lite Terminal, **Ctrl+C** copies when text is selected and stops the running program when nothing is, and **Ctrl+V** pastes, like the rest of the desktop; Ctrl+Shift+C and Ctrl+Shift+V still work. Programs in the terminal no longer receive Ctrl+V (in Vim, use Ctrl+Q for block selection). This comes from a small add-on in `terminal-keys/`. |
| `mac-notify` | macOS-style notification banners, including battery, charger, Wi-Fi and Bluetooth messages. |
| `topbar-push` | Fades the hidden top bar in and moves maximized windows down to make room. A small Rust program (built at install from `rust/`). |
| `topbar-buttons-filter` | Hides the top-bar window buttons for apps that draw their own. With two screens, makes each bar's buttons and app menu act on the window of its own screen, and shows the name of that screen's app on the bar you are not using. A small Rust program (built at install from `rust/`). |
| `menu-popup` | Super key: opens the start menu on the top bar that is showing (on its own the menu key only knew the laptop screen's top bar, so with the lid closed nothing opened). |
| `immersive-toggle` | Super+Ctrl+F hides a browser's toolbar, macOS full-screen style. A small Rust program (built at install from `rust/`). |
| `fullscreen-edges` | Top bar and dock work over full-screen apps too (any app: videos, F11, Teams): rest the pointer on the top or bottom edge and they slide in, move back into the app and it has the keyboard again. Leaves games and open menus alone. When a Teams pop-up (the call toast, a share view) has the focus, a full-screen Teams window counts too. A small Rust program (built at install from `rust/`). |
| `teams-fix` | Teams (the teams-for-linux Flatpak) opens maximized instead of stuck in full screen, where it covers the top bar and dock, and without its small screen-share preview window, which turns into an endless mirror when made full screen. It keeps running. Full screen works as on Windows and Mac: F11 (or Teams' own Full screen) puts the main window in full screen and F11 or Esc takes it out, with the top bar and dock still there at the screen edges; only Teams' pop-ups are put back if they go full screen. The incoming-call pop-up comes without a title bar, so it is given one (with its close button) when it appears. The small call window that stays on top ("Meeting compact view") is kept small: maximized, it covered the whole screen without a title bar, so it could not be closed or moved; now it goes straight back to its own size. If the main window ever ends up neither maximized nor full screen but still without its title bar (so with no close, minimize or maximize button anywhere), it is maximized and put back once, which brings the title bar back. A small Rust program (built at install from `rust/`). |
| `portal-display-fix` | Links clicked in Teams (and other Flatpak apps) open in the browser on your screen. Those apps open links through the desktop portal, a background service that keeps the screen of whichever session started it: after Chrome Remote Desktop had started it, links opened a browser on the remote desktop's invisible screen. At each login this points the portal at the screen you logged in on, restarting it if needed. |
| `mac-gestures`, `win-key` | Three and four finger touchpad gestures (and, through `touch-gestures`, touchscreen ones), Task View, Alt+Tab and Windows-key snapping. Runs inside `cc-tray` while switched on (the Python version's screens are in `home/.local/share/mac-gestures/`). |
| `creative-island` | The pill in the middle of the top of the screen (music with its cover and controls, timers, volume and brightness levels, your next meeting with Join) is its own app now: [creative-island](https://github.com/Behind-mask/creative-island), which also runs on Windows and macOS. The installer offers to put it in; it stays when you uninstall Best of Both Worlds. When it runs, the volume and brightness keys show their level in it (instead of the box at the bottom), and the charger, Bluetooth devices and Wi-Fi show a short message there (instead of a banner; low battery stays a banner). Its calendars are set from its tray icon, not from the Calendar widget. |
| `volume-hud`, `volume-key` | Volume popup for the volume keys (the keys run the tiny `volume-key`, which passes the press to the popup running inside `cc-tray`). |
| `dock-preview-center` | Centres dock window previews over their icon. A small Rust program (built at install from `rust/`). |
| `touch-gestures` | Makes the touchscreen work like a Windows 11 touch laptop. Press and hold to right-click (a ring fills under the finger first). Swipe in from the right edge to go Back, as on a phone (an arrow follows the finger; slide it back to the edge to cancel): browsers, Files, VS Code and most apps go back a page. Swipe in from the left edge, or down from the right quarter of the top edge (as on an iPad), for Control Center. Swipe down from the top edge for the top bar, up from the bottom edge for the dock, and keep sliding up a third of the screen for Task View. Double tap the right side of a video in a player (VLC, mpv, Celluloid, Videos, Haruna, SMPlayer...) to skip forward, the left side to skip back, and keep tapping to skip more, as on YouTube's phone app; a double tap in the middle is still the player's (full screen). Three and four fingers do the same as on the touchpad: up for Task View, down for the desktop, sideways to switch apps (three) or desktops (four). The pointer hides while you touch and comes back when the mouse or touchpad moves. Taps, drags, scrolling, pinching and two-finger gestures still go straight to the app. A Rust program (built at install from `rust/`); the Onboard key layout reader `share/touch-gestures/onboard-keys` stays Python, as it runs Onboard's own code. |
| Tablet mode | Fold the laptop into a tablet or tent (with no monitor attached) and it works like an Android tablet; unfold it and everything is as it was. Apps fill the screen without a title bar, and new ones open that way (small pop-ups, dialogs and Teams' on-top call window stay as they are). Text and controls get bigger (the screen's DPI goes from 96 to 120) and the top bar and dock get taller; desktop widgets keep their size and place. The edges work like Android's gesture navigation: swipe in from either side for Back, down from the top for Control Center, a short swipe up from the bottom for Home (the desktop and dock, windows out of the way), and keep going up for Task View, Android's Recents, where you flick a card up to close that app. When you unfold, each window goes back to the size and place it had before. (`home/.local/share/touch-gestures/tablet.py`, run by `touch-gestures`.) |
| `auto-rotate` | On a 2-in-1 (folded into a tablet or tent), the screen turns with the device, as on Windows. Rotation Lock in Control Center keeps it as it is. Only turns while the laptop screen is the only screen on. Windows that shrink to fit a portrait screen (Teams, Brave, Claude and other Electron apps do) get their size and place back when the screen turns back, and desktop widgets keep one spot for each screen shape, so nothing ends up out of place after a turn. A small Rust program (built at install from `rust/`). |
| Touch keyboard | Onboard, docked at the bottom like the Windows touch keyboard. It starts hidden and comes up when a text box is tapped on the touchscreen while the laptop is folded into a tablet or tent (judged from the accelerometer: screen sideways, upside down, or leaning back past 55°), never in laptop mode or for a mouse click. It hides when you unfold, and typing on a real keyboard hides it for a minute. Swipe typing works on it, as on a phone: slide a finger over the letters of a word without lifting it, and the word is typed (with a space before the next swiped word); a bar above the keyboard offers the next likely words, tap one to swap it in. Taps and held keys work as before. (`home/.local/share/touch-gestures/swipe.py`: it learns where the keys are from the keyboard on the screen, and picks words from Onboard's English word list.) While folded, a keyboard button sits in the bottom-right corner (like the one on the Windows taskbar in tablet mode): tap it to bring the keyboard up in any app, even one that doesn't say when a text box is tapped. The Keyboard tile in Control Center brings it up any time. |
| `touch-text-boxes` | The touch keyboard learns that a text box was tapped through accessibility, which Chromium-based apps (Brave, Chrome, VS Code, Claude, Teams, Anytype, Discord...) keep off. This adds `--force-renderer-accessibility` to their menu and dock launchers (copies in `~/.local/share/applications`), only on computers with a touchscreen. Reopen an app after it runs. `touch-text-boxes --undo` takes it out. A small Rust program (built at install from `rust/`). |
| `touch-to-laptop` | Keeps the touchscreen on the laptop's own screen when a monitor is attached. With the lid closed it switches off the touchscreen (no phantom touches) and, with a monitor attached, the laptop screen. When mirrored, it hides the duplicate top bar and dock. With the laptop screen off it moves the laptop's top bar and dock to the monitor (only that top bar has the Wi-Fi, Bluetooth and clipboard icons) and moves them back when the lid opens. When a screen goes off or comes back it restarts the panel once, so the top bar keeps sliding in (and again if a hidden bar's invisible hover strip is later found covering a visible one), and starts it again if it doesn't come back by itself. Each time the screens change it saves their layout for the lock screen. A small Rust program (built at install from `rust/`). |
| `dock-recents` | Supplies "recent items" for the dock's right-click menu. A small Rust program (built at install from `rust/`). |
| `lite-updates`, `lite-update-tray-autohide` | Gives the updates window the right dock icon; shows the update icon only when there are updates. |
| `blueman-tray-blocker` | Stops a second Bluetooth icon appearing. |
| `mac-power` | macOS-style "Are you sure you want to shut down / restart / log out?" with a 60 second countdown, and the power-button dialog (Shut Down, Restart, Sleep, Log Out). Used by the menu, Ctrl+Alt+Delete and Shift+Super+Q. A Rust program (GTK 3, built at install from `rust/`). |
| `alt-f4` | Alt+F4 as on Windows: closes the active window, and on the desktop opens that shut down dialog (Xfce opened its own log out dialog there). A small Rust program (built at install from `rust/`). |
| `power-key-watch` | Opens that dialog when the power button is pressed. A small Rust program (built at install from `rust/`). |
| `mac-lock` | Locks the screen with the macOS-style lock screen (Super+L, Ctrl+Super+Q, menu). First saves the screen layout, so the lock screen shows on the screens you are using. |
| `clipboard-popup` | Super+V: what you copied and emojis in one panel at the pointer, as on Windows. The **Clipboard** tab has the last 50 things you copied (10 of them pictures), each on its own card; the **Emoji** tab has every emoji your emoji font can draw, by category, with the ones you used last on top. Type to search (emojis by name or everyday words such as "lol" or "thanks"), Tab switches tabs, arrows and Return or a click pick one, and it is pasted into the window you were in. An emoji doesn't take the place of what you had copied. Delete removes a copied item, Esc closes. What password managers copy is never kept. It keeps a copy when the program it came from closes, and the list survives a restart (in `~/.local/share/clipboard-popup`, readable only by you; Clipman's texts are taken over the first time). A Rust program (GTK 3, built at install from `rust/`). |
| `clipman-start` | Used only if the Rust programs aren't built: Super+V then shows Clipman's list (no emojis) as cards, through a small add-on (`clipman/clipman-style.c`). |
| `app-uninstall` | "Uninstall…" in the right-click menu of every app in the menu. Finds out how the app was installed (apt package, Flatpak, Snap, or an AppImage/launcher of your own, which goes to the Trash), asks first, and removes it. Parts of the desktop are refused. The menu item comes from a small add-on (`menu-uninstall/menu-uninstall.c`, built at install) that only acts inside the menu. A Rust program (GTK 3, built at install from `rust/`). |
| `system-settings` | Settings: every setting in one window, like macOS System Settings. "Settings" in the menu, or Super+I as on Windows. A searchable sidebar on the left (Network, Bluetooth, Displays, Sound, Mouse & Touchpad, Keyboard, Battery & Power, Appearance, Wallpaper, Top Bar & Dock, Default Apps, Users, Date & Time…), the page on the right. Xfce's own settings (Displays, Keyboard, Power…) show inside the window, the way Xfce's Settings Manager does it; apps that can only open in their own window (Bluetooth, Sound, Printers…) get a page with an Open button. Any other settings app on the computer is listed under "More". `system-settings PAGE` opens one page, e.g. `system-settings display`. A Rust program (GTK 3, built at install from `rust/`); our own pages (Network, Wallpaper, Default Apps) are part of it, and their Python versions in `home/.local/share/bobw-settings/pages/` stay for the Python `system-settings`, which is used if the Rust build fails. |
| Network page | Ethernet, Wi-Fi and VPN with a coloured status dot; click one for its address, router, DNS, speed and an on/off switch. "Advanced…" opens the full connection editor. "Network Settings…" in Control Center opens it. (`network-settings` still works and opens this page.) |
| Wallpaper page | Pick the desktop picture and the lock screen picture separately. (`wallpaper-settings` still works.) |
| Default Apps page | Like Windows' Default apps: choose the web browser, email, music, video and photo apps, PDF viewer, text editor, file manager, archive app, calendar and terminal; or the app for any one file type (search ".pdf") or link type ("mailto"). A choice is written to `~/.config/mimeapps.list`, to Xfce's preferred applications (browser, email, files, terminal), and to the choices Flatpak apps remember: without that, Flatpak apps such as Teams kept opening links in the old browser, or asked which app to use in a window that never appeared. |
| `desktop-widgets` | macOS-style desktop widgets: frosted-glass cards on the desktop, under your windows, following light and dark mode. **System**: Storage, Memory and CPU rings, and network download/upload speed with a one-minute graph; click the Storage ring for a storage scan (biggest folders in your home, app caches, system, what is safe to clear). **Calendar**: today, your next meetings with a Join button for Teams, Zoom, Meet and Webex links shortly before they start, and the month with a dot on days that have events (click a day to see its events). It shows any calendar you add by its iCal (.ics) link (Outlook/Microsoft 365, Google, iCloud; right-click › Add Calendar…, refreshed every 15 minutes, kept for offline use) and events you add in the widget (right-click › New Event…). Drag a widget to move it; "Widgets" in the menu turns each one on or off. While a window covers a widget it stops updating (no CPU at all) and catches up as soon as it shows again. Settings are in `~/.config/desktop-widgets/`. It reminds you 10 minutes before each timed event and again when it starts, with a chime (none in Do Not Disturb); the banner stays until you dismiss it, and clicking it joins the meeting. All-day events are not announced, and reminders stop while the Calendar widget is hidden. |
| `*-undo` | Each one reverses one feature. |

Other settings:

- `.config/gtk-3.0/`: dock and menu styling.
- `.config/xfce4/`: top bar, dock, keyboard shortcuts, window manager and touchpad settings.
- `.config/autostart/`: starts the helpers at login.
- `.config/systemd/user/`: makes `mac-notify` the notification service.
- Sound goes through PipeWire (Ubuntu's own, it replaces PulseAudio). Bluetooth earbuds switch to
  call mode whenever an app uses the mic, then back.
- `.config/wireplumber/wireplumber.conf.d/51-bobw-bluetooth.conf`: earbuds play LDAC at a steady
  330 kbps (the full 990 kbps breaks up on this laptop's Intel AC 3165 Bluetooth chip), and call
  mode uses the narrowband codec, because the chip garbles the wideband (mSBC) one.
- `.local/share/applications/`: launcher and icon changes (includes a crash fix for Anytype).
- `etc/udev/rules.d/71-mac-gestures.rules`: lets gestures read the touchpad.

## Login and lock screen

`greeter/` holds a macOS-style login screen for LightDM: big date and time at the top, your
picture and a round password field at the bottom, Sleep / Restart / Shut Down buttons, battery and
Wi-Fi at the top right. A wrong password shakes the field. The same screen is used to lock the
screen (through `light-locker`), like on a Mac.

- **Screens as on your desktop.** The lock screen runs on its own display server, which on its own
  turns every screen on side by side and puts the password on the laptop screen, even behind a
  folded or closed lid. So the desktop (`touch-to-laptop`, and `mac-lock` just before locking)
  writes its screen layout to `/var/lib/bobw-greeter/screens.json`, and the lock screen turns the
  same screens on, the same way round, with the password field on your main screen. With several
  screens on, the password field moves to whichever screen you move the pointer to or touch. If the
  screens or the lid have changed since, it falls back to the main screen (the monitor when the lid
  is closed). The touchscreen stays on the laptop's own screen.
- **Touch keyboard.** Onboard docks at the bottom of the lock screen when the laptop is folded
  into a tablet or tent (the same accelerometer rule as the desktop), and goes away in laptop
  posture or when you type on a real keyboard. The keyboard button at the bottom right brings it
  up or puts it away at any time (shown when there is a touchscreen and the lid is open). It takes a
  few seconds to be ready after the lock screen appears.

- Try it in a window first, nothing changes: `sh greeter/try.sh [wallpaper.jpg]`
- Install on its own: `sudo sh greeter/setup.sh [wallpaper.jpg]` (the installer does this for you)
- Change its picture with **Wallpaper** in the menu (no password needed). Your own picture comes from
  **About Me** in the menu.
- The screen is a Rust program (`bobw-greeter`, GTK 3, built at install from `rust/`); the
  Python `greeter.py` it was ported from is installed next to it as the fallback.
- If the new screen cannot start, the standard Linux Lite login screen appears instead.
- If logging in ever fails: press Ctrl+Alt+F2, log in with your name and password, then run
  `sudo touch /etc/lightdm/bobw-greeter.disable && sudo systemctl restart lightdm`.
- Optional: `sudo sh greeter/faster-wrong-password.sh` makes a wrong password shake after ~0.5 s
  instead of ~2.3 s (login/lock screen only; `sudo` keeps its wait). `... undo` puts it back.
- Undo: `sudo sh /usr/share/bobw-greeter/undo.sh`, and `lock-screen-undo` for the shortcuts and lock.

`kubectl edit` opens in a **Mousepad** window (like Notepad on Windows): save and close it to
apply the change. Set by one line in `~/.bashrc` (`KUBE_EDITOR`).

## Notes

- `@HOME@` in the files stands for your home folder; the installer fills it in.
- VS Code menu in the top bar (optional): in its settings set `window.titleBarStyle` to `native`,
  `window.menuStyle` to `native` and `window.menuBarVisibility` to `classic`.

## Dock changes

`docklike/macos-dock.patch` changes xfce4-docklike-plugin 0.5.1-2: bigger previews for small windows,
recent items on right-click, media buttons on previews, and an icon that hops (macOS style) when
its app asks for attention, such as a new Teams message: over a hidden dock only the icon peeks up
from the screen edge; in the shown dock it keeps hopping until you go to the app. It is under the plugin's own licence
(`docklike/COPYING`, authors in `docklike/AUTHORS`).

The installer applies it to the sources kept in `docklike/` and builds the package on your computer.
A newer package update will replace the patched plugin.

## Credits

- Theme, icons and cursors: [WhiteSur by vinceliuice](https://github.com/vinceliuice), downloaded at install.
- Wallpaper: photo by Cassie Boca on [Unsplash](https://unsplash.com/photos/gFyy2Po7T-k), under the Unsplash License.
- Dock: [xfce4-docklike-plugin](https://gitlab.xfce.org/panel-plugins/xfce4-docklike-plugin) and its authors.
- Icons: `tux-menu.svg` and `file-manager-win.svg` come from the
  [Papirus icon theme](https://github.com/PapirusDevelopmentTeam/papirus-icon-theme) (GPL-3.0).

## Licence

The scripts, styling and settings written for this project are under the [MIT License](LICENSE).
Third-party parts keep their own licences and are not covered by it:

- everything in `docklike/` (the plugin sources and the patch to them)
- the two Papirus icons
- the wallpaper (Unsplash License)
- the launcher files in `home/.local/share/applications/` and `home/.config/autostart/` that were
  copied from system packages and adjusted

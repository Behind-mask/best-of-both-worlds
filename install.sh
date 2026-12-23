#!/usr/bin/env bash
# Best of Both Worlds: a macOS look with Windows habits for Linux Lite (Xfce, X11).
#   curl -fsSL https://raw.githubusercontent.com/Behind-mask/best-of-both-worlds/main/install.sh | bash
# Your current settings are backed up first. Undo: bash ~/.local/share/bobw/uninstall.sh
#
# Options: --yes (don't ask)  --no-dock-patch (keep the stock dock plugin)

REPO=Behind-mask/best-of-both-worlds
GTK_SHA=d5782652d412137e26fb8ff55b55a5572e4c6995
ICON_SHA=73d8040da51a9ed74e47c7366e7e9ff437601a5c
CURSOR_SHA=e190baf618ed95ee217d2fd45589bd309b37672b

STATE="$HOME/.local/share/bobw"
HOOK_MARK='# best-of-both-worlds'
SKIP_SYSTEM=${BOBW_SKIP_SYSTEM:-}      # for testing: no sudo, packages or live changes
SELF=${BASH_SOURCE[0]:-}               # empty when piped from curl

say()  { printf '\n\033[1m==> %s\033[0m\n' "$*"; }
warn() { printf '\033[33m !  %s\033[0m\n' "$*"; }
die()  { printf '\033[31mStopped: %s\033[0m\n' "$*" >&2; exit 1; }

ask() {
  [ -n "$ASSUME_YES" ] && return 0
  local a
  { read -r -p "$1 [y/N] " a </dev/tty; } 2>/dev/null || die "no terminal to ask in; run again with --yes"
  [[ $a == [yY]* ]]
}

check_system() {
  [ "$(id -u)" -ne 0 ] || die "run this as your normal user, not with sudo"
  [ -n "$SKIP_SYSTEM" ] && return 0
  command -v apt-get >/dev/null || die "this needs an Ubuntu or Debian based system"
  command -v xfce4-panel >/dev/null || die "this needs the Xfce desktop"
  grep -qi 'linux lite' /etc/os-release 2>/dev/null ||
    warn "This was made on Linux Lite 8.2. On other systems parts may not work."
  [ "${XDG_SESSION_TYPE:-x11}" = x11 ] || warn "This needs an X11 session, not Wayland."
}

fetch_source() {
  # Use local files only when run from a copy of the repository.
  if [ -f "$SELF" ] && [ -f "$(dirname "$SELF")/docklike/macos-dock.patch" ]; then
    SRC=$(cd "$(dirname "$SELF")" && pwd)
  else
    say "Downloading Best of Both Worlds"
    curl -fsSL "https://github.com/$REPO/archive/refs/heads/main.tar.gz" -o "$WORK/repo.tar.gz" ||
      die "download failed"
    mkdir -p "$WORK/repo" && tar -xzf "$WORK/repo.tar.gz" -C "$WORK/repo" --strip-components=1
    SRC="$WORK/repo"
  fi
}

install_packages() {
  say "Installing packages (your password may be asked)"
  local pkgs=(xfce4-docklike-plugin xfce4-appmenu-plugin appmenu-gtk3-module appmenu-registrar
    xfce4-windowck-plugin xfce4-clipman xfce4-datetime-plugin xfce4-power-manager-plugins
    xfce4-screenshooter blueman network-manager-gnome python3-gi python3-gi-cairo python3-cairo
    python3-pil gir1.2-gtk-3.0 gir1.2-wnck-3.0 gir1.2-nm-1.0 libinput10 acl x11-utils
    pulseaudio-utils sound-theme-freedesktop curl light-locker gir1.2-lightdm-1
    pipewire-audio   # sound through PipeWire (replaces PulseAudio): earbuds keep a good mic and sound
    gnome-software gnome-software-plugin-flatpak flatpak   # the app store
    fonts-noto-color-emoji   # emojis for the Super+V panel
    onboard iio-sensor-proxy at-spi2-core x11-xserver-utils   # touch keyboard, screen rotation
    libxi6 libxfixes3 libxtst6 libxrandr2)                     # touchscreen gestures
  [ -n "$(find /usr/lib -name libwhiskermenu.so -print -quit 2>/dev/null)" ] ||
    pkgs+=(xfce4-whiskermenu-plugin)
  sudo apt-get update || warn "could not refresh the package list"
  sudo apt-get install -y "${pkgs[@]}" || die "package install failed; nothing of yours was changed"
  # Flathub: the big catalogue of desktop apps, shown in the app store next to Ubuntu's.
  sudo flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo ||
    warn "could not add Flathub; the app store shows Ubuntu's apps only"
}

# Downloads a theme at the exact version this desktop was built with.
get_theme_source() {  # name sha
  if [ -n "${BOBW_THEME_SRC:-}" ]; then cp -r "$BOBW_THEME_SRC/$1" "$WORK/$1"; return; fi
  mkdir -p "$WORK/$1"
  curl -fsSL "https://github.com/vinceliuice/$1/archive/$2.tar.gz" | tar -xz -C "$WORK/$1" --strip-components=1
}

install_themes() {
  say "Installing the WhiteSur theme, icons and cursors (by vinceliuice)"
  mkdir -p "$HOME/.themes" "$HOME/.icons"
  if [ ! -d "$HOME/.themes/WhiteSur-Dark" ] || [ ! -d "$HOME/.themes/WhiteSur-Light" ]; then
    if get_theme_source WhiteSur-gtk-theme $GTK_SHA; then
      for v in Dark Light; do tar -xf "$WORK/WhiteSur-gtk-theme/release/WhiteSur-$v.tar.xz" -C "$HOME/.themes"; done
    else warn "theme download failed"; fi
  fi
  if [ ! -d "$HOME/.icons/WhiteSur-dark" ]; then
    if get_theme_source WhiteSur-icon-theme $ICON_SHA; then
      (cd "$WORK/WhiteSur-icon-theme" && ./install.sh -d "$HOME/.icons" >"$WORK/icons.log" 2>&1) ||
        warn "icon install failed"
    else warn "icon download failed"; fi
  fi
  if [ ! -d "$HOME/.icons/WhiteSur-cursors" ]; then
    if get_theme_source WhiteSur-cursors $CURSOR_SHA; then
      cp -r "$WORK/WhiteSur-cursors/dist" "$HOME/.icons/WhiteSur-cursors"
    else warn "cursor download failed"; fi
  fi
}

# Builds the dock plugin with bigger previews, recent items, media buttons and the attention hop.
build_dock() {  # prints nothing important; leaves the .deb in $WORK/dock
  local d="$WORK/dock"
  mkdir -p "$d" && tar -xf "$SRC/docklike/xfce4-docklike-plugin_0.5.1.orig.tar.xz" -C "$d" &&
    cd "$d/xfce4-docklike-plugin-0.5.1" &&
    tar -xf "$SRC/docklike/xfce4-docklike-plugin_0.5.1-2.debian.tar.xz" &&
    patch -p1 <"$SRC/docklike/macos-dock.patch" &&
    dpkg-buildpackage -b -uc -us >"$WORK/dock-build.log" 2>&1
}

install_dock() {
  local have
  have=$(dpkg-query -W -f='${Version}' xfce4-docklike-plugin 2>/dev/null)
  case $have in
    *+bounce3) return 0 ;;
    0.[0-4].*|0.5.0*|0.5.1*) ;;
    *) warn "dock plugin $have is newer than the patch; keeping the stock dock"; return 0 ;;
  esac
  say "Building the improved dock (takes a few minutes)"
  if sudo apt-get install -y build-essential debhelper meson pkgconf intltool libxi-dev libx11-dev \
       libice-dev libwnck-3-dev xfce4-dev-tools libxfce4ui-2-dev libxfce4panel-2.0-dev \
       libxfce4windowing-0-dev && (build_dock) &&
     sudo apt-get install -y --allow-downgrades "$WORK"/dock/xfce4-docklike-plugin_*+bounce3_*.deb; then
    [ -f "$STATE/dock-previous-version" ] || echo "$have" >"$STATE/dock-previous-version"
  else
    cp "$WORK/dock-build.log" "$STATE/" 2>/dev/null
    warn "the dock build did not work; keeping the stock dock"
  fi
}

build_gtk_addons() {  # small add-ons: clipboard card look, menu Uninstall option, terminal keys
  if [ -z "$SKIP_SYSTEM" ] && ! pkg-config --exists gtk+-3.0 2>/dev/null; then
    sudo apt-get install -y gcc pkgconf libgtk-3-dev >/dev/null || true
  fi
  # shellcheck disable=SC2046
  gcc -shared -fPIC -O2 -o "$STATE/clipman-style.so" "$SRC/clipman/clipman-style.c" \
      $(pkg-config --cflags --libs gtk+-3.0 2>/dev/null) 2>/dev/null ||
    warn "could not build the clipboard style; the clipboard keeps its plain look"
  # "Uninstall…" in the right-click menu of apps in the menu (see menu-uninstall/).
  # shellcheck disable=SC2046
  gcc -shared -fPIC -O2 -o "$STATE/menu-uninstall.so" "$SRC/menu-uninstall/menu-uninstall.c" \
      $(pkg-config --cflags --libs gtk+-3.0 2>/dev/null) 2>/dev/null ||
    warn "could not build the menu's Uninstall option"
  # Ctrl+C / Ctrl+V copy and paste in Lite Terminal (see terminal-keys/).
  gcc -shared -fPIC -O2 -Wl,-z,nodelete -o "$STATE/terminal-keys.so" \
      "$SRC/terminal-keys/terminal-keys.c" -ldl 2>/dev/null ||
    warn "could not build the terminal's Ctrl+C / Ctrl+V; it keeps Ctrl+Shift+C / V"
}

# The helpers written in Rust (see rust/PLAN.md), built into $WORK/rust-bin.
RUST_HELPERS=(cc-tray volume-hud blueman-tray-blocker mac-notify control-center mac-gestures
              desktop-widgets touch-gestures topbar-push
              topbar-buttons-filter fullscreen-edges teams-fix touch-to-laptop auto-rotate
              power-key-watch dock-preview-center alt-f4 immersive-toggle mac-power
              dock-recents system-settings app-uninstall touch-text-boxes clipboard-popup)

# Runs before anything of the user's is changed: without these programs there is no desktop to install.
build_rust() {
  if ! command -v cargo >/dev/null; then
    [ -n "$SKIP_SYSTEM" ] && die "cargo (the Rust compiler) is missing"
    ask "Install the Rust compiler (Ubuntu's cargo and rustc)? It is needed to build the helpers." ||
      die "the helpers can't be built without Rust; your settings were not changed"
    sudo apt-get install -y cargo rustc || die "could not install Rust; your settings were not changed"
  fi
  if [ -z "$SKIP_SYSTEM" ] && ! pkg-config --exists gtk+-3.0 2>/dev/null; then
    sudo apt-get install -y gcc pkgconf libgtk-3-dev >/dev/null || true
  fi
  say "Building the helpers (the first time takes a few minutes)"
  local h
  if ! CARGO_TARGET_DIR="$WORK/rust-target" cargo build --release --locked \
         --manifest-path "$SRC/rust/Cargo.toml" >"$WORK/rust-build.log" 2>&1; then
    cp "$WORK/rust-build.log" "$STATE/" 2>/dev/null
    die "the helpers did not build (log: $STATE/rust-build.log); your settings were not changed"
  fi
  mkdir -p "$WORK/rust-bin"
  for h in "${RUST_HELPERS[@]}" bobw-greeter; do
    cp "$WORK/rust-target/release/$h" "$WORK/rust-bin/" || die "$h was not built; your settings were not changed"
  done
}

install_rust() {
  local h
  mkdir -p "$HOME/.local/bin"
  for h in "${RUST_HELPERS[@]}"; do
    remember ".local/bin/$h"
    # swapped in with mv: the old one may be running
    cp "$WORK/rust-bin/$h" "$HOME/.local/bin/$h.new" && mv -f "$HOME/.local/bin/$h.new" "$HOME/.local/bin/$h" ||
      die "could not install $h"
  done
  # Python files of older versions; nothing runs them any more
  local d="$HOME/.local/share"
  rm -rf "$STATE/python" "$d/mac-gestures/__pycache__" "$d/touch-gestures/__pycache__" "$d/bobw-settings/pages/__pycache__"
  rm -f "$d"/mac-gestures/{overview,snap}.py "$d"/touch-gestures/{swipe,tablet}.py \
        "$d"/bobw-settings/pages/{default_apps,network,wallpaper}.py
  rmdir "$d/bobw-settings/pages" "$d/bobw-settings" 2>/dev/null
  return 0
}

# The pill at the top of the screen (music, timers, volume, meetings) is its own app now,
# creative-island: https://github.com/Behind-mask/creative-island. It is not part of the undo:
# it stays when Best of Both Worlds is uninstalled (it has its own "Start at login" switch).
PILL_REPO=Behind-mask/creative-island
install_pill() {
  # the pill that used to be part of Best of Both Worlds
  pkill -u "$(id -u)" -f '/\.local/bin/mac-island' 2>/dev/null
  rm -f "$HOME/.local/bin/mac-island" "$HOME/.local/bin/mac-island-undo" \
        "$HOME/.config/autostart/mac-island.desktop"
  [ -n "$SKIP_SYSTEM" ] && return 0
  [ -x "$HOME/.local/bin/creative-island" ] && return 0
  [ "$(uname -m)" = x86_64 ] || { warn "creative-island has no download for this computer yet"; return 0; }
  ask "Also install creative-island, the pill at the top of the screen for music, timers, volume and meetings?" ||
    return 0
  say "Installing creative-island"
  local url
  url=$(curl -fsSL "https://api.github.com/repos/$PILL_REPO/releases/latest" |
        grep -o '"browser_download_url": *"[^"]*linux-x86_64\.tar\.gz"' | grep -o 'https://[^"]*') &&
    mkdir -p "$WORK/pill" && curl -fsSL "$url" | tar -xz -C "$WORK/pill" --strip-components=1 &&
    install -D -m 755 "$WORK/pill/creative-island" "$HOME/.local/bin/creative-island" || {
      warn "could not download creative-island; get it later from https://github.com/$PILL_REPO"; return 0; }
  mkdir -p "$HOME/.config/autostart"
  printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=creative-island' \
    'Comment=A pill at the top of the screen for music, timers and meetings' \
    "Exec=\"$HOME/.local/bin/creative-island\"" 'X-GNOME-Autostart-enabled=true' \
    >"$HOME/.config/autostart/creative-island.desktop"
}

# Remember what was there before, once, so uninstall can put it back.
remember() {  # path relative to $HOME
  grep -qxF -- "$1" "$STATE/files.list" 2>/dev/null && return 0
  if [ -e "$HOME/$1" ] || [ -L "$HOME/$1" ]; then
    mkdir -p "$STATE/backup/$(dirname "$1")" && cp -a "$HOME/$1" "$STATE/backup/$1" ||
      die "could not back up $1"
  fi
  echo "$1" >>"$STATE/files.list"
}

put() {  # source destination
  mkdir -p "$(dirname "$2")"
  rm -f "$2"
  cp "$1" "$2"
  if grep -qI '@HOME@' "$2"; then sed -i "s|@HOME@|$HOME|g" "$2"; fi
}

install_files() {
  say "Backing up your settings and copying the new ones"
  # Xfce's settings service rejects a file whose array values come after its child settings,
  # then saves what it managed to read: a bad panel file would leave you with an empty panel.
  python3 - "$SRC"/home/.config/xfce4/xfconf/xfce-perchannel-xml/*.xml <<'PY' ||
import sys, xml.etree.ElementTree as ET
def ok(e):
    seen = False
    for c in e:
        if c.tag == 'property': seen = True
        elif c.tag == 'value' and seen: return False
        if not ok(c): return False
    return True
bad = [p for p in sys.argv[1:] if not ok(ET.parse(p).getroot())]
for p in bad: print('Xfce would reject ' + p, file=sys.stderr)
sys.exit(1 if bad else 0)
PY
    die "A settings file in this copy is broken; your settings were not changed."
  mkdir -p "$STATE/pending"
  local f rel
  while IFS= read -r -d '' f; do
    rel=${f#"$SRC/home/"}
    # Skip app-specific files when the app isn't here.
    case $rel in
      */anytype*.desktop) [ -x /opt/Anytype/anytype ] || continue ;;
      */lite-update-tray*) [ -x /usr/bin/lite-update-tray ] || continue ;;
      */lite-updates*) [ -x /usr/bin/lite-updates ] || continue ;;
    esac
    remember "$rel"
    case $rel in
      # Xfce rewrites these while running, so they are swapped in at the next login.
      .config/xfce4/*) put "$f" "$STATE/pending/$rel" ;;
      *) put "$f" "$HOME/$rel" ;;
    esac
    # On a reinstall, keep the apps you pinned to the dock.
    case $rel in
      .config/xfce4/panel/docklike-*.rc)
        local pins
        pins=$(grep -m1 '^pinned=' "$HOME/$rel" 2>/dev/null) &&
          sed -i "s|^pinned=.*|$(printf %s "$pins" | sed 's|[\&|]|\\&|g')|" "$STATE/pending/$rel" ;;
    esac
  done < <(find "$SRC/home" -type f -print0)

  rel=.local/share/backgrounds/best-of-both-worlds.jpg
  remember $rel
  put "$SRC/wallpaper/cassie-boca-gFyy2Po7T-k-unsplash.jpg" "$HOME/$rel"
  chmod +x "$HOME"/.local/bin/* "$HOME/.local/share/mac-gestures/setup.sh" 2>/dev/null
  # Don't ask apps to load an add-on that did not build.
  local so
  for so in menu-uninstall.so terminal-keys.so; do
    [ -f "$STATE/$so" ] ||
      sed -i "s|:$STATE/$so||" "$STATE/pending/.config/xfce4/xfconf/xfce-perchannel-xml/xsettings.xml"
  done
}

write_helpers() {
  cp "$SRC/uninstall.sh" "$STATE/uninstall.sh"

  # Runs at the next login, before Xfce starts.
  cat >"$STATE/apply.sh" <<'EOF'
#!/bin/sh
S="$HOME/.local/share/bobw"
# The login screen leaves its own accessibility bus address on the display; apps that read
# it cannot connect, and the top bar's tray crashes on it. Without it they ask D-Bus instead.
xprop -root -remove AT_SPI_BUS 2>/dev/null
[ -d "$S/pending" ] || exit 0
[ -n "$BOBW_SKIP_SYSTEM" ] || pkill -u "$(id -u)" -x xfconfd 2>/dev/null
cp -a "$S/pending/." "$HOME/" || exit 1
if [ -f "$S/remove.list" ]; then
  while IFS= read -r f; do rm -f "$HOME/$f"; done <"$S/remove.list"
  rm -f "$S/remove.list"
fi
rm -rf "$S/pending"
if [ -f "$S/uninstalling" ]; then
  sed -i '/# best-of-both-worlds$/d' "$HOME/.xsessionrc"
  rm -rf "$S"
fi
EOF

  cat >"$STATE/firstlogin.sh" <<'EOF'
#!/bin/sh
S="$HOME/.local/share/bobw"
sleep 8
if [ -d "$S/pending" ]; then
  # The login hook did not run: apply now and ask for one more log out.
  xfce4-panel --quit; sh "$S/apply.sh"
  notify-send "Best of Both Worlds" "Please log out and back in once more."
fi
i=org.gnome.desktop.interface
gsettings set $i color-scheme prefer-dark
gsettings set $i gtk-theme WhiteSur-Dark
gsettings set $i icon-theme WhiteSur-dark
gsettings set org.blueman.general plugin-list "['!StatusNotifierItem', '!StatusIcon', '!ConnectionNotifier']"
# Touch keyboard (Onboard): starts hidden, docked at the bottom like the Windows one, and
# comes up by itself only when the laptop is folded into a tablet or tent and a text box
# is tapped on the touchscreen: auto-show stays on, and Onboard first reads the mode file
# that touch-gestures keeps ("tablet" only then). Typing on a real keyboard hides it for
# a minute. Text boxes are found through accessibility; touch-text-boxes turns that on
# in the launchers of Chromium-based apps (Brave, VS Code...), which have it off.
gsettings set org.gnome.desktop.interface toolkit-accessibility true
o=org.onboard
gsettings set $o start-minimized true
gsettings set $o show-status-icon false
gsettings set $o system-theme-tracking-enabled false
gsettings set $o theme /usr/share/onboard/themes/Nightshade.theme
gsettings set $o.window docking-enabled true
gsettings set $o.window docking-aspect-change-range '[0.0, 3.0]'   # keys fill the width
mkdir -p "$HOME/.cache" && printf 'laptop\n' >"$HOME/.cache/touch-keyboard-mode"
gsettings set $o.auto-show tablet-mode-detection-enabled true
gsettings set $o.auto-show tablet-mode-state-file "$HOME/.cache/touch-keyboard-mode"
gsettings set $o.auto-show tablet-mode-state-file-pattern 'tablet'
gsettings set $o.auto-show enabled true
"$HOME/.local/bin/touch-text-boxes" >/dev/null 2>&1
# Its floating keyboard button (shown by touch-gestures only in tablet posture): bottom right.
w=$(xrandr --current 2>/dev/null | sed -n 's/.* connected \(primary \)\{0,1\}\([0-9]*\)x\([0-9]*\)+.*/\2 \3/p' | head -1)
set -- ${w:-1920 1080}
[ "$1" -ge "$2" ] || set -- "$2" "$1"          # long side first, whichever way it is turned
gsettings set $o.icon-palette in-use false
gsettings set $o.icon-palette.landscape x $(( $1 - 88 )); gsettings set $o.icon-palette.landscape y $(( $2 - 160 ))
gsettings set $o.icon-palette.portrait x $(( $2 - 88 )); gsettings set $o.icon-palette.portrait y $(( $1 - 160 ))
gsettings set $o.auto-show hide-on-key-press true
gsettings set $o.auto-show hide-on-key-press-pause 60.0
# Terminal looks like the Mac's: Menlo-like font, solid Terminal.app colors, no banner, and
# new windows open at 80 x 24 characters. The prompt and the 16 colors are set in
# ~/.local/share/mac-terminal/bashrc; theme-toggle switches the colors with light and dark.
t=org.linuxliteos.LiteTerminal
if gsettings list-keys $t >/dev/null 2>&1; then
  gsettings set $t use-system-font false
  gsettings set $t font 'DejaVu Sans Mono 12'
  gsettings set $t background '#1E1E1E'
  gsettings set $t foreground '#F2F2F2'
  gsettings set $t opacity 1.0
  gsettings set $t show-logo false
  gsettings set $t custom-size-enabled true
  gsettings set $t custom-width 834
  gsettings set $t custom-height 476   # 80 x 24 characters, with the padding from gtk.css
fi
# Lock with the macOS-style login screen (light-locker); only it locks on sleep.
xfconf-query -c xfce4-session -p /general/LockCommand -n -t string -s "$HOME/.local/bin/mac-lock"
xfconf-query -c xfce4-screensaver -p /lock/sleep-activation -n -t bool -s false
gsettings set apps.light-locker lock-on-suspend true 2>/dev/null
for p in $(xfconf-query -c xfce4-desktop -l | grep '/last-image$'); do
  xfconf-query -c xfce4-desktop -p "$p" -s "$HOME/.local/share/backgrounds/best-of-both-worlds.jpg"
done
systemctl --user daemon-reload
systemctl --user restart xfce4-notifyd.service
rm -f "$HOME/.config/autostart/bobw-firstlogin.desktop"
EOF

  mkdir -p "$HOME/.config/autostart"
  printf '[Desktop Entry]\nType=Application\nName=Best of Both Worlds setup\nExec=sh "%s/firstlogin.sh"\n' \
    "$STATE" >"$HOME/.config/autostart/bobw-firstlogin.desktop"

  grep -qF "$HOOK_MARK" "$HOME/.xsessionrc" 2>/dev/null ||
    printf 'sh "$HOME/.local/share/bobw/apply.sh" || true  %s\n' "$HOOK_MARK" >>"$HOME/.xsessionrc"
  # `kubectl edit` (and other tools that ask for an editor) open in a Mousepad window,
  # like Notepad on Windows: save and close the window to apply.
  grep -qF 'KUBE_EDITOR=' "$HOME/.bashrc" 2>/dev/null ||
    printf 'export KUBE_EDITOR="mousepad --disable-server"  # kubectl edit in a window; best-of-both-worlds\n' >>"$HOME/.bashrc"
  # The macOS Terminal prompt and colors, read at the end of ~/.bashrc.
  grep -qF 'mac-terminal/bashrc' "$HOME/.bashrc" 2>/dev/null ||
    printf '[ -f ~/.local/share/mac-terminal/bashrc ] && . ~/.local/share/mac-terminal/bashrc  # macOS Terminal look; best-of-both-worlds\n' >>"$HOME/.bashrc"
  rm -f "$STATE/uninstalling" "$STATE/remove.list"
}

main() {
  ASSUME_YES= DOCK=1
  for a in "$@"; do
    case $a in
      --yes) ASSUME_YES=1 ;;
      --no-dock-patch) DOCK= ;;
      *) die "unknown option $a" ;;
    esac
  done
  check_system
  echo "Best of Both Worlds will change your top bar, dock, theme, shortcuts, wallpaper,"
  echo "notifications, login and lock screen, and some power and touchpad settings."
  echo "Your current files are backed up."
  ask "Continue?" || die "cancelled"

  WORK=$(mktemp -d) && trap 'rm -rf "$WORK"' EXIT
  mkdir -p "$STATE"
  fetch_source
  [ -z "$SKIP_SYSTEM" ] && install_packages
  build_rust
  if [ -z "$SKIP_SYSTEM" ]; then
    # Each setting's value from before the first install, for uninstall. Settings added
    # in later versions are saved when this runs again to update.
    touch "$STATE/gsettings.old"
    for k in "org.gnome.desktop.interface color-scheme" "org.gnome.desktop.interface gtk-theme" \
             "org.gnome.desktop.interface icon-theme" "org.blueman.general plugin-list" \
             "org.gnome.desktop.interface toolkit-accessibility" "org.onboard start-minimized" \
             "org.onboard show-status-icon" "org.onboard system-theme-tracking-enabled" \
             "org.onboard theme" "org.onboard.window docking-enabled" \
             "org.onboard.window docking-aspect-change-range" "org.onboard.auto-show enabled" \
             "org.onboard.auto-show hide-on-key-press" "org.onboard.auto-show hide-on-key-press-pause" \
             "org.onboard.auto-show tablet-mode-detection-enabled" \
             "org.onboard.auto-show tablet-mode-state-file" \
             "org.onboard.auto-show tablet-mode-state-file-pattern" \
             "org.onboard.icon-palette in-use" "org.onboard.icon-palette.landscape x" \
             "org.onboard.icon-palette.landscape y" "org.onboard.icon-palette.portrait x" \
             "org.onboard.icon-palette.portrait y" \
             "org.linuxliteos.LiteTerminal font" "org.linuxliteos.LiteTerminal use-system-font" \
             "org.linuxliteos.LiteTerminal background" "org.linuxliteos.LiteTerminal foreground" \
             "org.linuxliteos.LiteTerminal opacity" "org.linuxliteos.LiteTerminal show-logo" \
             "org.linuxliteos.LiteTerminal custom-size-enabled" "org.linuxliteos.LiteTerminal custom-width" \
             "org.linuxliteos.LiteTerminal custom-height"; do
      grep -q "^$k " "$STATE/gsettings.old" && continue
      v=$(gsettings get $k 2>/dev/null) && printf '%s %s\n' "$k" "$v" >>"$STATE/gsettings.old"
    done
  fi
  install_themes
  [ -n "$DOCK" ] && [ -z "$SKIP_SYSTEM" ] && install_dock
  build_gtk_addons
  install_files
  install_rust
  install_pill
  write_helpers
  if [ -z "$SKIP_SYSTEM" ]; then
    say "Allowing gestures to read the touchpad"
    sudo sh "$HOME/.local/share/mac-gestures/setup.sh" || warn "gesture setup failed"
    say "Installing the macOS-style login and lock screen"
    sudo sh "$SRC/greeter/setup.sh" "$HOME/.local/share/backgrounds/best-of-both-worlds.jpg" \
         "$WORK/rust-bin/bobw-greeter" ||
      warn "login screen setup failed; the standard one stays"
  fi
  say "Done. Save your work, then log out and log back in."
  echo "To undo everything later:  bash ~/.local/share/bobw/uninstall.sh"
}

# Everything is inside functions, so a half-finished download runs nothing.
[ -n "${BOBW_LIB:-}" ] || main "$@"

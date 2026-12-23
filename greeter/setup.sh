#!/bin/sh
# Installs the macOS-style login and lock screen. Run with sudo:
#   sudo sh setup.sh [wallpaper.jpg] [bobw-greeter program]
# The program is built with: cargo build --release --locked --manifest-path rust/Cargo.toml
# It is used from the next time the login screen starts (log out, restart or lock).
# Undo:  sudo sh /usr/share/bobw-greeter/undo.sh
# If the login screen ever fails: press Ctrl+Alt+F2, log in with your name and password, then run
#   sudo touch /etc/lightdm/bobw-greeter.disable && sudo systemctl restart lightdm
set -e
[ "$(id -u)" -eq 0 ] || { echo "Please run: sudo sh $0"; exit 1; }
HERE=$(cd "$(dirname "$0")" && pwd)
DEST=/usr/share/bobw-greeter
WALL=${1:-}
BIN=${2:-$HERE/../rust/target/release/bobw-greeter}
[ -x "$BIN" ] || { echo "The login screen program is not built yet ($BIN is missing)."; exit 1; }
USER_HOME=$(getent passwd "${SUDO_USER:-root}" | cut -d: -f6)

if ! command -v light-locker >/dev/null; then
  echo "Installing light-locker (locks the screen with the login screen)..."
  apt-get install -y light-locker
fi

mkdir -p "$DEST"
install -m 755 "$BIN" "$DEST/bobw-greeter"
install -m 755 "$HERE/bobw-greeter-session" "$DEST/"
rm -f "$DEST/greeter.py"   # the Python login screen of older versions
install -m 644 "$HERE/undo.sh" "$DEST/"
if [ -n "$WALL" ] && [ -f "$WALL" ]; then
  install -m 644 "$WALL" "$DEST/wallpaper.jpg"
fi
# Mac-style pointer on the login screen too (copied from your WhiteSur cursors, if any).
if [ ! -d /usr/share/icons/WhiteSur-cursors ] && [ -d "$USER_HOME/.icons/WhiteSur-cursors" ]; then
  cp -r "$USER_HOME/.icons/WhiteSur-cursors" /usr/share/icons/WhiteSur-cursors
  chmod -R a+rX /usr/share/icons/WhiteSur-cursors
fi

# Picture for the login/lock screen that the user can change without a password
# (Wallpaper settings). Only this folder is the user's; the screen itself stays root's.
STATE=/var/lib/bobw-greeter
mkdir -p "$STATE"
if [ -n "${SUDO_USER:-}" ]; then chown "$SUDO_USER": "$STATE"; fi
chmod 755 "$STATE"
if [ ! -f "$STATE/wallpaper.jpg" ] && [ -f "$DEST/wallpaper.jpg" ]; then
  install -m 644 "$DEST/wallpaper.jpg" "$STATE/wallpaper.jpg"
  [ -n "${SUDO_USER:-}" ] && chown "$SUDO_USER": "$STATE/wallpaper.jpg"
fi

cat >/usr/share/xgreeters/bobw-greeter.desktop <<EOT
[Desktop Entry]
Name=Best of Both Worlds login screen
Comment=macOS-style login and lock screen
Exec=$DEST/bobw-greeter-session
Type=Application
EOT

mkdir -p /etc/lightdm/lightdm.conf.d
cat >/etc/lightdm/lightdm.conf.d/90-bobw-greeter.conf <<EOT
# macOS-style login screen (Best of Both Worlds). Undo: sudo sh $DEST/undo.sh
[Seat:*]
greeter-session=bobw-greeter
EOT
rm -f /etc/lightdm/bobw-greeter.disable

echo "Done. The new login screen shows the next time you log out, restart or lock the screen."
echo "If it ever fails: Ctrl+Alt+F2, log in, then:"
echo "  sudo touch /etc/lightdm/bobw-greeter.disable && sudo systemctl restart lightdm"

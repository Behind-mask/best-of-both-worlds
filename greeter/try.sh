#!/bin/sh
# Try the macOS-style login screen safely in a window, before installing it.
#   sh try.sh [wallpaper.jpg]
# LightDM runs in its test mode inside a window (Xephyr). Typing your password there
# only proves that logging in works: it starts a tiny test session, not a second desktop.
# Nothing on the system is changed; no password for sudo is needed.
HERE=$(cd "$(dirname "$0")" && pwd)
BIN="$HERE/../rust/target/release/bobw-greeter"
[ -x "$BIN" ] || {
  echo "Build it first: cargo build --release --locked --manifest-path \"$HERE/../rust/Cargo.toml\""; exit 1; }
T=$(mktemp -d)
trap 'kill "$LDM" 2>/dev/null; rm -rf "$T"' EXIT INT TERM
mkdir -p "$T/xgreeters" "$T/sessions" "$T/bin" "$T/g"
cp "$HERE/bobw-greeter-session" "$BIN" "$T/g/"
[ -n "$1" ] && [ -f "$1" ] && cp "$1" "$T/g/wallpaper.jpg"

XEPHYR=$(command -v Xephyr)
if [ -z "$XEPHYR" ]; then
  echo "Getting Xephyr (a window that acts as a screen) for this test..."
  (cd "$T" && apt-get download xserver-xephyr >/dev/null) || { echo "Could not download Xephyr"; exit 1; }
  dpkg -x "$T"/xserver-xephyr_*.deb "$T/xephyr"
  XEPHYR=$T/xephyr/usr/bin/Xephyr
fi
printf '#!/bin/sh\nexec "%s" "$@" -screen 1280x720\n' "$XEPHYR" >"$T/bin/Xephyr"
chmod +x "$T/bin/Xephyr"

printf '[Desktop Entry]\nName=Try\nExec=%s/g/bobw-greeter-session\nType=Application\n' "$T" >"$T/xgreeters/bobw-greeter.desktop"
printf '#!/bin/sh\ntouch %s/logged-in\nsleep 1\n' "$T" >"$T/bin/test-session"
chmod +x "$T/bin/test-session"
printf '[Desktop Entry]\nName=Test\nExec=%s/bin/test-session\nType=Application\n' "$T" >"$T/sessions/xfce.desktop"
cat >"$T/lightdm.conf" <<EOF
[LightDM]
greeters-directory=$T/xgreeters
sessions-directory=$T/sessions
[Seat:*]
greeter-session=bobw-greeter
user-session=xfce
EOF

PATH="$T/bin:$PATH" lightdm --test-mode -c "$T/lightdm.conf" >"$T/lightdm.out" 2>&1 &
LDM=$!
echo "A window with the login screen opens. Click your name, type your password, press Enter."
echo "(Close this terminal or press Ctrl+C to stop.)"
i=0
while kill -0 "$LDM" 2>/dev/null; do
  # Accepted password: either a test session starts, or (when you are already logged in)
  # LightDM returns to your running session, which is what unlocking does.
  if [ -e "$T/logged-in" ] ||
     grep -q 'Authenticate result for user .*: Success' "$HOME/.cache/lightdm/log/lightdm.log" 2>/dev/null; then
    echo "It works: the password was accepted and a session started."
    exit 0
  fi
  sleep 1
  i=$((i + 1))
  [ $i -gt 600 ] && { echo "Stopped after 10 minutes."; exit 1; }
done
echo "The test stopped by itself. Details: ~/.cache/lightdm/log/"
exit 1

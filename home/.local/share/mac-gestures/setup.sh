#!/bin/sh
# One-time admin step for touchpad gestures. Run with sudo.
set -e
cat > /etc/udev/rules.d/71-mac-gestures.rules <<'RULE'
# Lets the logged-in user read the touchpad (only the touchpad) for gestures.
SUBSYSTEM=="input", KERNEL=="event*", ENV{ID_INPUT_TOUCHPAD}=="1", TAG+="uaccess"
RULE
udevadm control --reload
udevadm trigger --action=change --subsystem-match=input --property-match=ID_INPUT_TOUCHPAD=1
udevadm settle
echo "Done. Gestures start working within a few seconds."

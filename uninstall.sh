#!/usr/bin/env bash
# Puts back the settings saved by install.sh. Installed packages and themes stay.
STATE="$HOME/.local/share/bobw"
[ -f "$STATE/files.list" ] || { echo "Best of Both Worlds is not installed here."; exit 1; }

# Chromium-based apps' launchers: the accessibility flag out again (before the script goes)
[ -x "$HOME/.local/bin/touch-text-boxes" ] && "$HOME/.local/bin/touch-text-boxes" --undo >/dev/null
rm -rf "$STATE/pending"
mkdir -p "$STATE/pending"
: >"$STATE/remove.list"
while IFS= read -r rel; do
  had=
  { [ -e "$STATE/backup/$rel" ] || [ -L "$STATE/backup/$rel" ]; } && had=1
  case $rel in
    .config/xfce4/*)   # swapped back at the next login
      if [ -n "$had" ]; then
        mkdir -p "$STATE/pending/$(dirname "$rel")"; cp -a "$STATE/backup/$rel" "$STATE/pending/$rel"
      else echo "$rel" >>"$STATE/remove.list"; fi ;;
    *)
      rm -f "$HOME/$rel"
      [ -n "$had" ] && cp -a "$STATE/backup/$rel" "$HOME/$rel" ;;
  esac
done <"$STATE/files.list"
rm -f "$HOME/.config/autostart/bobw-firstlogin.desktop"
rm -rf "$HOME/.local/share/clipboard-popup"   # what you copied (the Super+V panel)
sed -i '/# kubectl edit in a window; best-of-both-worlds$/d' "$HOME/.bashrc" 2>/dev/null
sed -i '/# macOS Terminal look; best-of-both-worlds$/d' "$HOME/.bashrc" 2>/dev/null
touch "$STATE/uninstalling"

if [ -z "${BOBW_SKIP_SYSTEM:-}" ]; then
  while read -r schema key value; do gsettings set "$schema" "$key" "$value"; done <"$STATE/gsettings.old"
  systemctl --user daemon-reload
  sudo sh -c 'rm -f /etc/udev/rules.d/71-mac-gestures.rules; udevadm control --reload'
  xfconf-query -c xfce4-session -p /general/LockCommand -s ''
  xfconf-query -c xfce4-screensaver -p /lock/sleep-activation -r 2>/dev/null
  [ -f /usr/share/bobw-greeter/undo.sh ] && sudo sh /usr/share/bobw-greeter/undo.sh
  if [ -f "$STATE/dock-previous-version" ]; then
    sudo apt-get install -y --allow-downgrades "xfce4-docklike-plugin=$(cat "$STATE/dock-previous-version")" ||
      echo "Could not restore the old dock plugin; reinstall xfce4-docklike-plugin by hand."
  fi
fi
echo "Done. Log out and log back in to finish."

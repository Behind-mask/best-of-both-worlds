#!/bin/sh
# Puts the standard Linux Lite login screen back. Run with: sudo sh /usr/share/bobw-greeter/undo.sh
# (light-locker stays installed; remove it with: sudo apt remove light-locker)
[ "$(id -u)" -eq 0 ] || { echo "Please run: sudo sh $0"; exit 1; }
rm -f /etc/lightdm/lightdm.conf.d/90-bobw-greeter.conf /usr/share/xgreeters/bobw-greeter.desktop \
      /etc/lightdm/bobw-greeter.disable
rm -rf /usr/share/bobw-greeter /var/lib/bobw-greeter
echo "The standard login screen is back from the next log out or restart."

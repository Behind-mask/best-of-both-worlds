#!/bin/sh
# Make a wrong password on the login/lock screen answer in ~0.5 s instead of ~2.3 s.
#   sudo sh faster-wrong-password.sh          apply
#   sudo sh faster-wrong-password.sh undo     put the original back
# Only the login screen's own password check (/etc/pam.d/lightdm) is changed;
# sudo, su and the text console keep the normal 2-second wait.
# The system's password lines (common-auth) are copied in as they are today, with
# pam_unix told not to add its own wait, and a 0.5 s wait (pam_faildelay) put first.
set -e
F=/etc/pam.d/lightdm
B=/etc/pam.d/lightdm.bak-faildelay
MARK='# bobw: shorter wait after a wrong password'

if [ "$1" = undo ]; then
  [ -f "$B" ] || { echo "No backup found; nothing to undo."; exit 0; }
  cp "$B" "$F" && rm -f "$B"
  echo "Restored the original login screen password settings."
  exit 0
fi

[ "$(id -u)" = 0 ] || { echo "Please run with sudo."; exit 1; }
if grep -qF "$MARK" "$F"; then echo "Already done."; exit 0; fi
[ "$(grep -c '^@include common-auth$' "$F")" = 1 ] || { echo "Unexpected $F; nothing changed."; exit 1; }
grep -q '^auth.*pam_unix\.so' /etc/pam.d/common-auth || { echo "Unexpected common-auth; nothing changed."; exit 1; }

cp -p "$F" "$B"
T=$(mktemp)
awk -v mark="$MARK" '
  /^@include common-auth$/ {
    print mark
    print "auth\toptional\t\t\tpam_faildelay.so delay=500000"
    while ((getline l < "/etc/pam.d/common-auth") > 0) {
      if (l !~ /^auth/) continue
      if (l ~ /pam_unix\.so/ && l !~ /nodelay/) l = l " nodelay"
      print l
    }
    print "# bobw: end"
    next
  }
  { print }' "$B" >"$T"
cat "$T" >"$F"; rm -f "$T"
echo "Done. A wrong password now answers in about half a second."
echo "To undo:  sudo sh $(readlink -f "$0") undo"

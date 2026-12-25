#!/bin/sh
# Removes everything that install.sh put on this computer.
set -eu
if [ "$(id -u)" -ne 0 ]; then
    echo "Please run this with sudo." >&2
    exit 1
fi
systemctl disable --now fingerglide.service || true
rm -f /etc/systemd/system/fingerglide.service /etc/fingerglide.conf
rm -f /usr/local/bin/fingerglide /usr/local/lib/sysusers.d/fingerglide.conf
rm -f /etc/udev/rules.d/70-fingerglide.rules
systemctl daemon-reload
udevadm control --reload
# Give the devices back now; after the next start they are as ever.
if [ "$(stat -c %G /dev/uinput 2>/dev/null)" = fingerglide ]; then chgrp root /dev/uinput; fi
for device in /dev/input/event*; do
    if [ "$(stat -c %G "$device" 2>/dev/null)" = fingerglide ]; then chgrp input "$device"; fi
done
if getent passwd fingerglide >/dev/null; then userdel fingerglide; fi
rm -rf /usr/local/share/fingerglide
echo "fingerglide is removed; the mouse works as before."

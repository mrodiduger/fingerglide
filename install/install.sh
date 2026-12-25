#!/bin/sh
# Installs fingerglide for this computer and starts it, now and at every start.
# Build it first, without sudo:  cargo build --release --locked
set -eu
cd "$(dirname "$0")/.."
if [ "$(id -u)" -ne 0 ]; then
    echo "Please run this with sudo: sudo ./install/install.sh" >&2
    exit 1
fi
if [ ! -x target/release/fingerglide ]; then
    echo "Build it first, without sudo: cargo build --release --locked" >&2
    exit 1
fi
modprobe uinput 2>/dev/null || true
owner=$(stat -c %G /dev/uinput 2>/dev/null || echo root)
if [ "$owner" != root ] && [ "$owner" != fingerglide ]; then
    echo "Another program already manages virtual devices, through the group \"$owner\"." >&2
    echo "Installing fingerglide would take them away from it, so nothing was changed." >&2
    exit 1
fi

install -D -m 644 install/fingerglide.sysusers /usr/local/lib/sysusers.d/fingerglide.conf
systemd-sysusers /usr/local/lib/sysusers.d/fingerglide.conf
install -D -m 644 install/70-fingerglide.rules /etc/udev/rules.d/70-fingerglide.rules
udevadm control --reload
udevadm trigger --action=change --subsystem-match=misc --sysname-match=uinput
udevadm trigger --action=change --subsystem-match=input
udevadm settle --timeout=10 || true
# If another tool, such as Steam, has given people access to virtual devices,
# the device has an access list, and the rule cannot change the group's part of
# it until the next start. Do it now, and leave the other parts alone.
if command -v setfacl >/dev/null; then setfacl -m g::rw /dev/uinput; fi

# Replaced as a whole, so that a running one is not disturbed.
install -D -m 755 target/release/fingerglide /usr/local/bin/fingerglide.new
mv /usr/local/bin/fingerglide.new /usr/local/bin/fingerglide
install -D -m 755 install/uninstall.sh /usr/local/share/fingerglide/uninstall.sh
[ -e /etc/fingerglide.conf ] || install -m 644 install/fingerglide.conf /etc/fingerglide.conf
install -D -m 644 install/fingerglide.service /etc/systemd/system/fingerglide.service
systemctl daemon-reload
systemctl enable fingerglide.service
systemctl restart fingerglide.service
sleep 2
if systemctl --quiet is-active fingerglide.service; then
    echo "fingerglide is running. Move a finger over your mouse!"
else
    echo "fingerglide is installed but does not work yet. It says:" >&2
    journalctl --unit fingerglide.service --lines 3 --no-pager --output cat >&2 || true
    echo "Please restart the computer. If that does not help, open an issue." >&2
    exit 1
fi

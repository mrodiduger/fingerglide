#!/bin/sh
# Removes everything install.sh and its sudo step put on this computer.
set -eu
systemctl --user disable --now glidemouse.service || true
rm -f "$HOME/.local/bin/glidemouse" "$HOME/.config/systemd/user/glidemouse.service"
systemctl --user daemon-reload
if [ -e /etc/udev/rules.d/70-glidemouse.rules ]; then
    sudo rm /etc/udev/rules.d/70-glidemouse.rules
fi
rm -f "$HOME/.local/share/glidemouse/70-glidemouse.rules" "$HOME/.local/share/glidemouse/uninstall.sh"
rmdir "$HOME/.local/share/glidemouse" 2>/dev/null || true
echo "glidemouse is removed; the mouse works as before."

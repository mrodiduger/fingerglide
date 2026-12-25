#!/bin/sh
# Removes everything install.sh and its sudo step put on this computer.
set -eu
systemctl --user disable --now fingerglide.service || true
rm -f "$HOME/.local/bin/fingerglide" "$HOME/.config/systemd/user/fingerglide.service"
systemctl --user daemon-reload
if [ -e /etc/udev/rules.d/70-fingerglide.rules ]; then
    sudo rm /etc/udev/rules.d/70-fingerglide.rules
fi
rm -f "$HOME/.local/share/fingerglide/70-fingerglide.rules" "$HOME/.local/share/fingerglide/uninstall.sh"
rmdir "$HOME/.local/share/fingerglide" 2>/dev/null || true
echo "fingerglide is removed; the mouse works as before."

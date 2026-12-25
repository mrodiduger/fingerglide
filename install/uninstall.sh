#!/bin/sh
# Removes what install.sh put on this computer. The rule needs root to remove;
# the command for that is printed at the end, not run.
set -eu
systemctl --user disable --now fingerglide.service || true
rm -f "$HOME/.local/bin/fingerglide" "$HOME/.config/systemd/user/fingerglide.service"
systemctl --user daemon-reload
rm -f "$HOME/.local/share/fingerglide/uninstall.sh"
rmdir "$HOME/.local/share/fingerglide" 2>/dev/null || true
echo "fingerglide is removed; the mouse works as before."
if [ -e /etc/udev/rules.d/70-fingerglide.rules ]; then
    printf '\nTo remove its permission as well, run:\n\n'
    printf '  sudo rm /etc/udev/rules.d/70-fingerglide.rules\n\nand restart the computer.\n'
fi

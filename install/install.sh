#!/bin/sh
# Installs glidemouse for the current user and starts it, now and at login.
# The one step that needs root is printed at the end, not run.
set -eu
cd "$(dirname "$0")/.."
cargo build --release
share="$HOME/.local/share/glidemouse"
install -D -m 755 target/release/glidemouse "$HOME/.local/bin/glidemouse"
install -D -m 644 install/glidemouse.service "$HOME/.config/systemd/user/glidemouse.service"
install -D -m 644 install/70-glidemouse.rules "$share/70-glidemouse.rules"
install -D -m 755 install/uninstall.sh "$share/uninstall.sh"
systemctl --user daemon-reload
systemctl --user enable glidemouse.service
systemctl --user restart glidemouse.service
if ! cmp -s "$share/70-glidemouse.rules" /etc/udev/rules.d/70-glidemouse.rules; then
    printf '\nTo let it read the mouse after every reconnect, run once:\n\n'
    printf '  sudo install -m 644 ~/.local/share/glidemouse/70-glidemouse.rules /etc/udev/rules.d/\n\n'
    printf 'and then switch the mouse off and on.\n'
fi

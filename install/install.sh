#!/bin/sh
# Installs fingerglide for the current user and starts it, now and at login.
# The one step that needs root is printed at the end, not run.
set -eu
cd "$(dirname "$0")/.."
cargo build --release
share="$HOME/.local/share/fingerglide"
install -D -m 755 target/release/fingerglide "$HOME/.local/bin/fingerglide"
install -D -m 644 install/fingerglide.service "$HOME/.config/systemd/user/fingerglide.service"
install -D -m 644 install/70-fingerglide.rules "$share/70-fingerglide.rules"
install -D -m 755 install/uninstall.sh "$share/uninstall.sh"
systemctl --user daemon-reload
systemctl --user enable fingerglide.service
systemctl --user restart fingerglide.service
if ! cmp -s "$share/70-fingerglide.rules" /etc/udev/rules.d/70-fingerglide.rules; then
    printf '\nTo let it read the mouse after every reconnect, run once:\n\n'
    printf '  sudo install -m 644 ~/.local/share/fingerglide/70-fingerglide.rules /etc/udev/rules.d/\n\n'
    printf 'and then switch the mouse off and on.\n'
fi

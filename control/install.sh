#!/usr/bin/bash
# Run as the desktop user. Only the system installation needs sudo.
set -euo pipefail
cd "$(dirname "$0")"
if (( EUID == 0 )); then
    echo 'Run ./install.sh as your desktop user.' >&2
    exit 1
fi
case ${1:-} in ''|--fast) ;; *) echo 'Usage: ./install.sh [--fast]' >&2; exit 2;; esac
for cmd in efibootmgr systemctl pgrep wmctrl; do command -v "$cmd" >/dev/null; done
cargo build --locked --release --bins
sudo ./packaging/install-system.sh "${1:-}"
data=${XDG_DATA_HOME:-$HOME/.local/share}
config=${XDG_CONFIG_HOME:-$HOME/.config}
install -Dm644 packaging/clevo-control.svg "$data/icons/hicolor/scalable/apps/clevo-control.svg"
install -Dm644 packaging/clevo-control.desktop "$data/applications/clevo-control.desktop"
install -Dm644 packaging/clevo-control-tray.desktop "$config/autostart/clevo-control-tray.desktop"
/usr/local/bin/clevo-control --status
echo 'Clevo Control is installed. The tray starts at login.'

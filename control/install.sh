#!/usr/bin/bash
# Run as the desktop user. Only the system installation needs sudo.
set -euo pipefail
cd "$(dirname "$0")"
if (( EUID == 0 )); then
    echo 'Run ./install.sh as your desktop user.' >&2
    exit 1
fi
case ${1:-} in ''|--fast|--panel-only) ;; *) echo 'Usage: ./install.sh [--fast | --panel-only]' >&2; exit 2;; esac
for cmd in efibootmgr systemctl pgrep wmctrl; do command -v "$cmd" >/dev/null; done
cargo build --locked --release --bins
data=${XDG_DATA_HOME:-$HOME/.local/share}
config=${XDG_CONFIG_HOME:-$HOME/.config}
if [[ ${1:-} == --panel-only ]]; then
    # For an existing service. No service or policy files change.
    test -S /run/clevo-control/control.sock
    app="$HOME/.local/lib/clevo-control/clevo-control"
    install -Dm755 target/release/clevo-control "$app"
    build=$(mktemp -d)
    trap 'rm -rf -- "$build"' EXIT
    for file in clevo-control.desktop clevo-control-tray.desktop; do
        while IFS= read -r line; do
            case "$line" in
                Exec=*) printf 'Exec="%s"%s\n' "$app" "${line#Exec=/usr/local/bin/clevo-control}" ;;
                *) printf '%s\n' "$line" ;;
            esac
        done < "packaging/$file" > "$build/$file"
    done
    if command -v xfce4-terminal >/dev/null; then
        cat >> "$build/clevo-control.desktop" <<DESKTOP
Actions=UpdateController;

[Desktop Action UpdateController]
Name=Update cooling service
Exec=xfce4-terminal --disable-server --title="Update Clevo Control" --execute "$PWD/install.sh"
DESKTOP
    fi
else
    sudo ./packaging/install-system.sh "${1:-}"
    app=/usr/local/bin/clevo-control
    build=packaging
fi
install -Dm644 packaging/clevo-control.svg "$data/icons/hicolor/scalable/apps/clevo-control.svg"
install -Dm644 "$build/clevo-control.desktop" "$data/applications/clevo-control.desktop"
install -Dm644 "$build/clevo-control-tray.desktop" "$config/autostart/clevo-control-tray.desktop"
"$app" --status
echo 'The Clevo Control panel is installed. The tray starts at login.'

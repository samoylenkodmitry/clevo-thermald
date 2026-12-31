#!/usr/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
if (( EUID != 0 )) || [[ ! ${SUDO_UID:-} =~ ^[1-9][0-9]*$ ]]; then
    echo 'Run ./install.sh as your desktop user.' >&2
    exit 1
fi
target/release/clevo-controld check
unit=clevo-control.service
service=/etc/systemd/system/$unit
daemon=/usr/local/libexec/clevo-controld
app=/usr/local/bin/clevo-control
mode=/run/clevo-control/mode
backup=$(mktemp -d /run/clevo-install.XXXXXXXX)
trap 'rm -rf -- "$backup"' EXIT
files=("$service" "$daemon" "$app" "$mode")
for file in "${files[@]}"; do
    if [[ -e $file ]]; then cp -a --parents "$file" "$backup"; fi
done
enabled=()
active=()
for name in "$unit" thermal-throttle.service clevo-thermald.service; do
    if systemctl is-enabled --quiet "$name" 2>/dev/null; then enabled+=("$name"); fi
    if systemctl is-active --quiet "$name"; then active+=("$name"); fi
done
rollback() {
    trap - ERR INT TERM
    set +e
    journalctl -u "$unit" -n 12 --no-pager
    systemctl disable --now "$unit"
    for file in "${files[@]}"; do
        if [[ -e $backup$file ]]; then cp -a --remove-destination "$backup$file" "$file"
        else rm -f -- "$file"; fi
    done
    systemctl daemon-reload
    for name in "${enabled[@]}"; do systemctl enable "$name"; done
    for name in "${active[@]}"; do systemctl start "$name"; done
    echo 'Installation failed. Restored previous service configuration.' >&2
    exit 1
}
sed "s/@UID@/$SUDO_UID/g" packaging/clevo-control.service > "$backup/$unit"
trap rollback ERR INT TERM
for name in "${active[@]}"; do systemctl stop "$name"; done
for name in "${enabled[@]}"; do
    if [[ $name != "$unit" ]]; then systemctl disable "$name"; fi
done
install -Dm755 target/release/clevo-controld "$daemon"
install -Dm755 target/release/clevo-control "$app"
install -Dm644 "$backup/$unit" "$service"
install -d -m755 /run/clevo-control
if [[ ${1:-} == --fast ]]; then printf 'fast\n' > "$mode"; fi
systemctl daemon-reload
systemctl enable --now "$unit"
systemctl is-active --quiet "$unit"
trap - ERR INT TERM

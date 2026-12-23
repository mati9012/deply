#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
readonly SOURCE="${1:-}"
readonly SETTINGS=/home/deply/deply/.env
address=203.0.113.10

run_installer() {
    sudo env ${SOURCE:+DEPLY_RELEASE_URL="$SOURCE"} DEPLY_SERVER_ADDRESS="$address" bash "$1"
}

sudo sed --in-place /^XDG_/d /etc/environment
getfacl --absolute-names /home
sudo setfacl --remove-default /home
installer="${2:-dist/install.sh}"

is_busy() {
    [[ -n $(ss -Hltn "sport = :443") ]]
}
if ! is_busy; then
    sudo timeout 60 python3 -m http.server 443 --bind 127.0.0.1 > /dev/null 2>&1 &
    until is_busy; do sleep 0.2; done
fi
if refusal="$(run_installer "$installer" 2>&1)"; then
    echo "Deply was installed although port 443 is in use." >&2
    exit 1
fi
grep -q "Port 443 is used" <<< "$refusal"
if id deply > /dev/null 2>&1; then
    echo "The installer changed the system before checking the ports." >&2
    exit 1
fi
sudo pkill --full "http.server 443" || true
wait
if is_busy; then
    echo "This machine keeps port 443 for itself, so public addresses are not checked."
    address=""
fi

output="$(run_installer "$installer")"
grep -q "Setup code:" <<< "$output"
settings="$(sudo cat "$SETTINGS")"
if [[ -n $address ]]; then
    grep -q "DEPLY_SERVER_ADDRESS=$address" <<< "$settings"
fi
test "$(sudo stat --format %a "$SETTINGS")" = 600
if sudo -u deply sudo --non-interactive true 2> /dev/null; then
    echo "The user of Deply can use sudo." >&2
    exit 1
fi
user_id="$(id -u deply)"
in_docker() {
    sudo -u deply docker --host "unix:///run/user/$user_id/docker.sock" "$@"
}
if in_docker exec deply-proxy timeout 5 nc -z 169.254.169.254 80; then
    echo "An application can reach the metadata." >&2
    exit 1
fi

run_installer "$installer" > /dev/null
test "$(sudo cat "$SETTINGS")" = "$settings"
sudo test -s /home/deply/.local/state/deply/before-update.sql
curl --silent --fail http://localhost:8080/health

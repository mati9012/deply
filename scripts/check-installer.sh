#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
readonly SOURCE="${1:-}"
readonly SETTINGS=/home/deply/deply/.env

run_installer() {
    if [[ -n $SOURCE ]]; then
        sudo env DEPLY_RELEASE_URL="$SOURCE" DEPLY_SERVER_ADDRESS=203.0.113.10 bash "$1"
    else
        sudo env DEPLY_SERVER_ADDRESS=203.0.113.10 bash "$1"
    fi
}

sudo sed --in-place /^XDG_/d /etc/environment
getfacl --absolute-names /home
sudo setfacl --remove-default /home
installer="${2:-dist/install.sh}"
output="$(run_installer "$installer")"
grep -q "Setup code:" <<< "$output"
settings="$(sudo cat "$SETTINGS")"
grep -q "DEPLY_SERVER_ADDRESS=203.0.113.10" <<< "$settings"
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

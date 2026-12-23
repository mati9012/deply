#!/usr/bin/env bash
set -euo pipefail

readonly SUBORDINATE_IDS="300000-562143"
readonly DOCKER_KEYRING="/etc/apt/keyrings/docker.asc"
readonly DAEMON_CONFIG="$HOME/.config/docker/daemon.json"
readonly DELEGATION_DIRECTORY="/etc/systemd/system/user@.service.d"

if [[ $EUID -eq 0 ]]; then
    echo "Run this script as the user that will run Deply, not as root." >&2
    exit 1
fi

if [[ -e $DAEMON_CONFIG ]] && ! grep -q '"userland-proxy": *false' "$DAEMON_CONFIG"; then
    echo "Add \"userland-proxy\": false to $DAEMON_CONFIG and run this script again." >&2
    exit 1
fi

source /etc/os-release
if [[ $ID != ubuntu ]]; then
    echo "Only Ubuntu is supported." >&2
    exit 1
fi

sudo install -m 0755 -d /etc/apt/keyrings
sudo curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o "$DOCKER_KEYRING"
echo "deb [arch=$(dpkg --print-architecture) signed-by=$DOCKER_KEYRING] https://download.docker.com/linux/ubuntu $VERSION_CODENAME stable" \
    | sudo tee /etc/apt/sources.list.d/docker.list > /dev/null
sudo apt-get update --quiet
sudo apt-get install --yes --quiet \
    containerd.io dbus-user-session docker-ce docker-ce-cli docker-ce-rootless-extras \
    nftables slirp4netns uidmap

sudo systemctl disable --now docker.service docker.socket
sudo rm -f /var/run/docker.sock

sudo usermod --add-subuids "$SUBORDINATE_IDS" --add-subgids "$SUBORDINATE_IDS" "$USER"

sudo mkdir -p "$DELEGATION_DIRECTORY"
printf '[Service]\nDelegate=cpu cpuset io memory pids\n' \
    | sudo tee "$DELEGATION_DIRECTORY/delegate.conf" > /dev/null
sudo systemctl daemon-reload

echo "net.ipv4.ip_unprivileged_port_start=80" \
    | sudo tee /etc/sysctl.d/90-deply.conf > /dev/null
sudo sysctl --quiet --load /etc/sysctl.d/90-deply.conf
echo "br_netfilter" | sudo tee /etc/modules-load.d/deply.conf > /dev/null
sudo modprobe br_netfilter
if [[ ! -e $DAEMON_CONFIG ]]; then
    mkdir -p "$(dirname "$DAEMON_CONFIG")"
    echo '{ "userland-proxy": false }' > "$DAEMON_CONFIG"
fi

sudo loginctl enable-linger "$USER"
sudo systemctl restart "user@$(id -u).service"

XDG_RUNTIME_DIR="/run/user/$(id -u)"
export XDG_RUNTIME_DIR
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
dockerd-rootless-setuptool.sh install
systemctl --user enable --now docker.service

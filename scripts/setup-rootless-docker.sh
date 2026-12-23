#!/usr/bin/env bash
set -euo pipefail

readonly TARGET="${1:-$USER}"
readonly SUBORDINATE_IDS=262144
readonly FIRST_SUBORDINATE_ID=300000
readonly DOCKER_KEYRING="/etc/apt/keyrings/docker.asc"
readonly DELEGATION_DIRECTORY="/etc/systemd/system/user@.service.d"

if [[ $TARGET == root ]]; then
    echo "Docker must run as an ordinary user, not as root." >&2
    exit 1
fi

user_id="$(id -u "$TARGET")"
home="$(getent passwd "$TARGET" | cut -d : -f 6)"
readonly DAEMON_CONFIG="$home/.config/docker/daemon.json"

as_target() {
    (
        cd "$home"
        sudo -u "$TARGET" env --ignore-environment HOME="$home" USER="$TARGET" \
            PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
            XDG_RUNTIME_DIR="/run/user/$user_id" \
            DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$user_id/bus" "$@"
    )
}

if as_target test -e "$DAEMON_CONFIG" \
    && ! as_target grep -q '"userland-proxy": *false' "$DAEMON_CONFIG"; then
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
sudo env DEBIAN_FRONTEND=noninteractive apt-get install --yes --quiet \
    containerd.io dbus-user-session docker-ce docker-ce-cli docker-ce-rootless-extras \
    docker-compose-plugin nftables slirp4netns uidmap

sudo systemctl disable --now docker.service docker.socket
sudo rm -f /var/run/docker.sock

if ! awk -F : -v user="$TARGET" -v count="$SUBORDINATE_IDS" \
    '$1 == user && $3 >= count { found = 1 } END { exit !found }' /etc/subuid; then
    first="$(awk -F : -v first="$FIRST_SUBORDINATE_ID" \
        '$2 + $3 > first { first = $2 + $3 } END { print first }' /etc/subuid /etc/subgid)"
    range="$first-$((first + SUBORDINATE_IDS - 1))"
    sudo usermod --add-subuids "$range" --add-subgids "$range" "$TARGET"
fi

sudo mkdir -p "$DELEGATION_DIRECTORY"
printf '[Service]\nDelegate=cpu cpuset io memory pids\n' \
    | sudo tee "$DELEGATION_DIRECTORY/delegate.conf" > /dev/null
sudo systemctl daemon-reload

echo "net.ipv4.ip_unprivileged_port_start=80" \
    | sudo tee /etc/sysctl.d/90-deply.conf > /dev/null
sudo sysctl --quiet --load /etc/sysctl.d/90-deply.conf
echo "br_netfilter" | sudo tee /etc/modules-load.d/deply.conf > /dev/null
sudo modprobe br_netfilter
if ! as_target test -e "$DAEMON_CONFIG"; then
    as_target mkdir -p "$(dirname "$DAEMON_CONFIG")"
    echo '{ "userland-proxy": false }' | as_target tee "$DAEMON_CONFIG" > /dev/null
fi

sudo loginctl enable-linger "$TARGET"
sudo systemctl restart "user@$user_id.service"

as_target dockerd-rootless-setuptool.sh install
as_target systemctl --user enable --now docker.service

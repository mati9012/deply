#!/usr/bin/env bash
set -euo pipefail

readonly REPOSITORY="mati9012/deply"
readonly COSIGN_VERSION="v3.1.7"
readonly COSIGN_X86_64="51c91de4d1a42872db0067b48518175e8cb08f6c1d53c21bdc8cb1c552f53afe"
readonly COSIGN_AARCH64="c84ae4e7cf6e53144927a255cc74f160d737d916332d2e78eec681ec33b90977"
readonly DEPLY_USER="deply"
readonly PANEL_PORT=8080
readonly PROXY_PORT=8081

fail() {
    echo "$1" >&2
    exit 1
}

check_server() {
    [[ $EUID -eq 0 ]] || fail "Run this script with sudo."
    source /etc/os-release
    [[ $ID == ubuntu ]] || fail "Only Ubuntu is supported."
    dpkg --compare-versions "$VERSION_ID" ge 22.04 || fail "Ubuntu 22.04 or newer is needed."
    if systemctl is-active --quiet docker.service && [[ -n $(docker ps --all --quiet) ]]; then
        fail "This server already runs containers in Docker. Deply needs a server of its own."
    fi
    if id "$DEPLY_USER" > /dev/null 2>&1 && [[ ! -d /home/$DEPLY_USER/deply ]]; then
        fail "The user $DEPLY_USER already exists and does not belong to Deply."
    fi
}

download() {
    curl --fail --silent --show-error --location --output "$2" "$1"
}

verify() {
    local archive="$1" checksum cosign_architecture
    if [[ $architecture == x86_64 ]]; then
        checksum="$COSIGN_X86_64" cosign_architecture=amd64
    else
        checksum="$COSIGN_AARCH64" cosign_architecture=arm64
    fi
    download "https://github.com/sigstore/cosign/releases/download/$COSIGN_VERSION/cosign-linux-$cosign_architecture" "$workspace/cosign"
    echo "$checksum  $workspace/cosign" | sha256sum --check --quiet
    chmod +x "$workspace/cosign"
    download "$source/$archive.sigstore.json" "$workspace/$archive.sigstore.json"
    HOME="$workspace" "$workspace/cosign" verify-blob "$workspace/$archive" \
        --bundle "$workspace/$archive.sigstore.json" \
        --certificate-oidc-issuer https://token.actions.githubusercontent.com \
        --certificate-identity-regexp "^https://github\.com/$REPOSITORY/\.github/workflows/release\.yml@refs/tags/v[0-9]+\.[0-9]+\.[0-9]+$" \
        || fail "The downloaded file was not published by $REPOSITORY. Nothing was installed."
}

is_public() {
    [[ $1 =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] \
        && [[ ! $1 =~ ^(0|10|127)\. && ! $1 =~ ^192\.168\. && ! $1 =~ ^169\.254\. ]] \
        && [[ ! $1 =~ ^172\.(1[6-9]|2[0-9]|3[01])\. ]] \
        && [[ ! $1 =~ ^100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\. ]]
}

find_address() {
    address="${DEPLY_SERVER_ADDRESS:-}"
    if [[ -z $address ]]; then
        address="$(ip -4 route get 1.1.1.1 | grep -o 'src [0-9.]*' | cut -d ' ' -f 2)"
    fi
    if ! is_public "$address" && { : < /dev/tty; } 2> /dev/null; then
        read -r -p "Public IPv4 address of this server (empty: no public addresses): " address < /dev/tty
    fi
    is_public "$address" || address=""
}

check_ports() {
    local port ports=("$PANEL_PORT" "$PROXY_PORT")
    [[ -z $address ]] || ports+=(80 443)
    for port in "${ports[@]}"; do
        if [[ -n $(ss -Hltn "sport = :$port") ]]; then
            ss -Hltnp "sport = :$port" >&2
            fail "Port $port is used by the program above. Stop it and run this script again. Nothing was installed."
        fi
    done
}

as_deply() {
    (
        cd "$home"
        sudo -u "$DEPLY_USER" env --ignore-environment HOME="$home" USER="$DEPLY_USER" \
            PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
            XDG_RUNTIME_DIR="/run/user/$user_id" \
            DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$user_id/bus" \
            DOCKER_HOST="unix:///run/user/$user_id/docker.sock" "$@"
    )
}

write_settings() {
    local password
    password="$(openssl rand -hex 24)"
    as_deply bash -c "umask 077; cat > '$home/deply/.env'" <<SETTINGS
DEPLY_POSTGRES_PASSWORD=$password
DATABASE_URL=postgres://deply:$password@127.0.0.1:54329/deply
DEPLY_LISTEN=127.0.0.1:$PANEL_PORT
DEPLY_PUBLIC_URL=http://localhost:$PANEL_PORT
DEPLY_DOCKER_SOCKET=/run/user/$user_id/docker.sock
${address:+DEPLY_SERVER_ADDRESS=$address}
SETTINGS
}

save_database() {
    as_deply bash -c "umask 077; mkdir -p ~/.local/state/deply
        cd ~/deply && docker compose exec -T postgres pg_dump --username deply deply \
            > ~/.local/state/deply/before-update.sql"
}

wait_until_ready() {
    echo "Starting Deply. The first start downloads images and can take a few minutes."
    for _ in $(seq 300); do
        if curl --silent --fail --output /dev/null "http://localhost:$PANEL_PORT/health"; then
            return
        fi
        sleep 1
    done
    journalctl _UID="$user_id" --lines 50 --no-pager >&2
    fail "Deply did not start. The log above shows why."
}

main() {
    check_server
    architecture="$(uname -m)"
    [[ $architecture == x86_64 || $architecture == aarch64 ]] || fail "$architecture is not supported."
    source="${DEPLY_RELEASE_URL:-https://github.com/$REPOSITORY/releases/latest/download}"
    workspace="$(mktemp -d)"
    trap 'rm -rf "$workspace"' EXIT
    local archive="deply-$architecture.tar.gz"
    echo "Downloading Deply."
    download "$source/$archive" "$workspace/$archive"
    if [[ $source != file://* ]]; then
        verify "$archive"
    fi
    mkdir "$workspace/deply"
    tar --extract --gzip --no-same-owner --file "$workspace/$archive" --directory "$workspace/deply"

    if ! id "$DEPLY_USER" > /dev/null 2>&1; then
        find_address
        check_ports
        useradd --create-home --shell /bin/bash "$DEPLY_USER"
        install -d -m 0755 -o "$DEPLY_USER" -g "$DEPLY_USER" "/home/$DEPLY_USER/deply"
    fi
    user_id="$(id -u "$DEPLY_USER")"
    home="/home/$DEPLY_USER"
    if [[ ! -e $home/.config/systemd/user/docker.service ]]; then
        "$workspace/deply/scripts/setup-rootless-docker.sh" "$DEPLY_USER"
    fi
    if [[ -e $home/deply/.env && -e $home/.config/systemd/user/deply.service ]]; then
        save_database
    fi
    tar --create --directory "$workspace/deply" . | as_deply tar --extract --directory "$home/deply"
    [[ -e $home/deply/.env ]] || write_settings
    as_deply "$home/deply/scripts/setup-firewall.sh"
    as_deply "$home/deply/scripts/install-service.sh" "$home/deply/deply"
    wait_until_ready

    echo
    echo "Deply is running. The panel is private, so open a tunnel on your own computer:"
    echo "  ssh -L $PANEL_PORT:127.0.0.1:$PANEL_PORT ${SUDO_USER:-root}@${address:-SERVER_ADDRESS}"
    if [[ -n ${address:-} ]]; then
        echo "Open ports 80 and 443 in the firewall of your provider, so that applications are reachable."
    fi
    as_deply bash -c "set -a; source ~/deply/.env; ~/.local/bin/deply setup" 2> /dev/null
}

main "$@"

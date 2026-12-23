#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
readonly PORT=18099
readonly ALLOWED="$HOME/.config/deply/allowed-networks"
XDG_RUNTIME_DIR="/run/user/$(id -u)"
export XDG_RUNTIME_DIR
export DOCKER_HOST="unix://$XDG_RUNTIME_DIR/docker.sock"
image="$(grep -o 'postgres:[^ ]*@sha256:[a-f0-9]*' compose.yml)"
address="$(ip -4 route get 1.1.1.1 | grep -o 'src [0-9.]*' | cut -d ' ' -f 2)"

served="$(mktemp -d)"
python3 -m http.server "$PORT" --bind "$address" --directory "$served" > /dev/null 2>&1 &
server=$!
finish() {
    kill "$server"
    rm -rf "$served"
    docker rm --force firewall-neighbour > /dev/null
    docker network rm firewall-check > /dev/null
}
trap finish EXIT
docker network create firewall-check > /dev/null
docker run --detach --name firewall-neighbour --network firewall-check "$image" \
    nc -lk -p 5000 -e true > /dev/null

reaches() {
    docker run --rm --network firewall-check "$image" timeout 5 nc -z "$1" "$2"
}

expect_blocked() {
    if reaches "$1" "$2"; then
        echo "A container reached $1." >&2
        exit 1
    fi
}

reaches "$address" "$PORT"
scripts/setup-firewall.sh
expect_blocked "$address" "$PORT"
expect_blocked 169.254.169.254 80
if docker run --rm --network host "$image" timeout 5 nc -z 169.254.169.254 80; then
    echo "A container on the host network reached the metadata." >&2
    exit 1
fi
reaches github.com 443
reaches firewall-neighbour 5000

echo "$address/32" > "$ALLOWED"
"$(dirname "$ALLOWED")/firewall.sh"
reaches "$address" "$PORT"
expect_blocked 169.254.169.254 80
true > "$ALLOWED"

systemctl --user restart docker.service
docker start firewall-neighbour > /dev/null
expect_blocked "$address" "$PORT"
expect_blocked 169.254.169.254 80
reaches github.com 443
reaches firewall-neighbour 5000

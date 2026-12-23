#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
if [[ -e .env ]]; then
    echo "This check creates .env, so it does not run where one exists." >&2
    exit 1
fi
XDG_RUNTIME_DIR="/run/user/$(id -u)"
export XDG_RUNTIME_DIR
export DOCKER_HOST="unix://$XDG_RUNTIME_DIR/docker.sock"

process() {
    systemctl --user show deply.service --property MainPID --value
}

wait_until_ready() {
    local previous="$1"
    for _ in $(seq 90); do
        if [[ $(process) != "$previous" ]] \
            && curl --silent --fail --output /dev/null http://localhost:18080/health; then
            return
        fi
        sleep 1
    done
    journalctl --user --unit deply --no-pager --lines 40
    exit 1
}

finish() {
    systemctl --user disable --now deply.service
    docker compose down --volumes
    rm -f .env
}

password="$(openssl rand -hex 24)"
cat > .env <<SETTINGS
DEPLY_POSTGRES_PASSWORD=$password
DATABASE_URL=postgres://deply:$password@127.0.0.1:54329/deply
DEPLY_LISTEN=127.0.0.1:18080
DEPLY_PUBLIC_URL=http://localhost:18080
DEPLY_DOCKER_SOCKET=$XDG_RUNTIME_DIR/docker.sock
SETTINGS
trap finish EXIT

scripts/install-service.sh "${1:-target/debug/deply}"
wait_until_ready 0

killed="$(process)"
systemctl --user kill --signal KILL deply.service
wait_until_ready "$killed"

stopped="$(process)"
systemctl --user stop deply.service
systemctl --user restart docker.service
systemctl --user start deply.service
wait_until_ready "$stopped"
test "$(docker compose ps --format '{{.State}}' postgres)" = running
systemctl --user is-enabled deply.service

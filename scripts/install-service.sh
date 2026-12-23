#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
readonly BINARY="${1:-target/release/deply}"
readonly INSTALLED="$HOME/.local/bin/deply"
readonly UNIT_DIRECTORY="$HOME/.config/systemd/user"

if [[ $EUID -eq 0 ]]; then
    echo "Run this script as the user that runs Deply, not as root." >&2
    exit 1
fi
if [[ ! -x $BINARY ]]; then
    echo "Build the panel, then run: cargo build --release --locked" >&2
    exit 1
fi
if [[ ! -f .env ]]; then
    echo "Copy .env.example to .env and fill it in first." >&2
    exit 1
fi
chmod 600 .env

XDG_RUNTIME_DIR="/run/user/$(id -u)"
export XDG_RUNTIME_DIR
export DOCKER_HOST="unix://$XDG_RUNTIME_DIR/docker.sock"
if [[ ! -e /var/lib/systemd/linger/$USER ]]; then
    sudo loginctl enable-linger "$USER"
fi
docker compose up --detach --wait

mkdir -p "$(dirname "$INSTALLED")" "$UNIT_DIRECTORY"
install -m 0755 "$BINARY" "$INSTALLED.new"
mv "$INSTALLED.new" "$INSTALLED"
cat > "$UNIT_DIRECTORY/deply.service" <<UNIT
[Unit]
Description=Deply
Wants=docker.service
After=docker.service
StartLimitIntervalSec=0

[Service]
EnvironmentFile=$PWD/.env
ExecStart="$INSTALLED" server
Restart=always
RestartSec=5
NoNewPrivileges=yes
UMask=0077

[Install]
WantedBy=default.target
UNIT
systemctl --user daemon-reload
systemctl --user enable deply.service
systemctl --user restart deply.service
echo "Deply starts with the server. Logs: journalctl --user --unit deply"

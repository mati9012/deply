#!/usr/bin/env bash
set -euo pipefail

readonly CONFIG="$HOME/.config/deply"
readonly FIREWALL="$CONFIG/firewall.sh"
readonly ALLOWED="$CONFIG/allowed-networks"
readonly DROP_IN="$HOME/.config/systemd/user/docker.service.d"

if [[ $EUID -eq 0 ]]; then
    echo "Run this script as the user that runs Docker, not as root." >&2
    exit 1
fi
if ! command -v nft > /dev/null; then
    echo "Install nftables first: sudo apt-get install nftables" >&2
    exit 1
fi

mkdir -p "$CONFIG" "$DROP_IN"
touch "$ALLOWED"
cat > "$FIREWALL" <<'FIREWALL'
#!/usr/bin/env bash
set -euo pipefail

child="$(cat "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/dockerd-rootless/child_pid")"
inside() {
    nsenter --user --preserve-credentials --net --target "$child" "$@"
}

interface="$(inside ip -4 route show default | awk '{ print $5; exit }')"
[[ -n $interface ]]
allowed="$(grep -Ev '^[[:space:]]*$' "$(dirname "$0")/allowed-networks" | paste -sd, || true)"
exceptions=""
if [[ -n $allowed ]]; then
    exceptions="ip daddr { $allowed } accept"
fi

inside nft --file - <<RULES
table inet deply
delete table inet deply
table inet deply {
    chain forward {
        type filter hook forward priority -10; policy accept;
        oifname != "$interface" accept
        $exceptions
        ip daddr {
            0.0.0.0/8, 10.0.0.0/8, 100.64.0.0/10, 168.63.129.16/32, 169.254.0.0/16,
            172.16.0.0/12, 192.0.0.0/24, 192.168.0.0/16, 198.18.0.0/15
        } reject
        ip6 daddr { fc00::/7, fe80::/10 } reject
    }
    chain output {
        type filter hook output priority -10; policy accept;
        oifname != "$interface" accept
        $exceptions
        ip daddr { 168.63.129.16/32, 169.254.0.0/16 } reject
    }
}
RULES
FIREWALL
chmod 700 "$FIREWALL"
cat > "$DROP_IN/deply-firewall.conf" <<UNIT
[Service]
ExecStartPost=/bin/bash "$FIREWALL"
UNIT

XDG_RUNTIME_DIR="/run/user/$(id -u)"
export XDG_RUNTIME_DIR
systemctl --user daemon-reload
"$FIREWALL"
echo "Containers can no longer reach private networks. Exceptions: $ALLOWED"

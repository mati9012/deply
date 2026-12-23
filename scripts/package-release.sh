#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
readonly BINARY="${1:-target/release/deply}"
readonly OUTPUT="dist/deply-$(uname -m).tar.gz"

staging="$(mktemp -d)"
trap 'rm -rf "$staging"' EXIT
install -m 0755 "$BINARY" "$staging/deply"
install -m 0644 compose.yml "$staging/compose.yml"
install -m 0755 -D --target-directory "$staging/scripts" \
    scripts/install-service.sh scripts/setup-firewall.sh scripts/setup-rootless-docker.sh
mkdir -p dist
tar --create --gzip --owner 0 --group 0 --file "$OUTPUT" --directory "$staging" .
cp scripts/install.sh dist/install.sh
echo "$OUTPUT"

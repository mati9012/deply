#!/usr/bin/env bash
set -euo pipefail

readonly SOURCE="$1"
readonly INSTALLER="$2"
readonly PORT=18098
archive="deply-$(uname -m).tar.gz"
served="$(mktemp -d)"
curl --fail --silent --location --output "$served/$archive" "$SOURCE/$archive"
curl --fail --silent --location --output "$served/$archive.sigstore.json" "$SOURCE/$archive.sigstore.json"
echo "tampered" >> "$served/$archive"
python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$served" > /dev/null 2>&1 &
trap 'kill %1; rm -rf "$served"' EXIT
sleep 1

if output="$(sudo env DEPLY_RELEASE_URL="http://127.0.0.1:$PORT" bash "$INSTALLER" 2>&1)"; then
    echo "A tampered release was installed." >&2
    exit 1
fi
grep -q "was not published by" <<< "$output"
if id deply > /dev/null 2>&1; then
    echo "The installer changed the system before verifying the release." >&2
    exit 1
fi

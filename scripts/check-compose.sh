#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
export DEPLY_POSTGRES_PASSWORD
DEPLY_POSTGRES_PASSWORD="$(openssl rand -hex 24)"

compose() {
  docker compose --project-name deply-compose-check "$@"
}

query() {
  compose exec -T postgres psql --username deply --no-align --tuples-only --quiet --command "$1"
}

trap 'compose down --volumes' EXIT

compose up --detach --wait
query "CREATE TABLE kept (value INTEGER); INSERT INTO kept VALUES (42)"
compose up --detach --wait --force-recreate
test "$(query "SELECT value FROM kept")" = 42

#!/bin/sh
set -eu

if [ "$(id -u)" -eq 0 ]; then
    mkdir -p /app/data
    chown -R bot:bot /app/data
    chmod -R u+rwX /app/data
    exec setpriv --reuid="$(id -u bot)" --regid="$(id -g bot)" --init-groups "$@"
fi

exec "$@"

#!/bin/sh
set -eu

if [ "$(id -u)" -eq 0 ]; then
    mkdir -p /app/data
    if [ ! -e /app/data/.bot-volume-owner-v1 ]; then
        chown -R bot:bot /app/data
        touch /app/data/.bot-volume-owner-v1
        chown bot:bot /app/data/.bot-volume-owner-v1
    fi
    exec setpriv --reuid="$(id -u bot)" --regid="$(id -g bot)" --init-groups "$@"
fi

exec "$@"

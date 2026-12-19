#!/bin/bash
cd "$(dirname "$0")" || exit 1
PID_FILE="bot.pid"
if [ -f "$PID_FILE" ]; then
  PID="$(cat "$PID_FILE" 2>/dev/null)"
  if [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null; then
    kill "$PID" 2>/dev/null || true
    sleep 1
    if kill -0 "$PID" 2>/dev/null; then
      kill -9 "$PID" 2>/dev/null || true
    fi
    echo "🛑 Бот остановлен"
  else
    echo "Бот не был запущен"
  fi
  rm -f "$PID_FILE"
else
  echo "Бот не был запущен"
fi

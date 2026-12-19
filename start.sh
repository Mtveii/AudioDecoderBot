#!/bin/bash
cd "$(dirname "$0")" || exit 1
if [ ! -f .env ]; then
  echo "❌ .env не найден. Скопируй из .env.example и вставь BOT_TOKEN"
  exit 1
fi
BIN="./target/release/audio-decoder-bot"
if [ ! -x "$BIN" ]; then
  echo "❌ Бинарник не найден. Собери: cargo build --release --locked --all-features"
  exit 1
fi
PID_FILE="bot.pid"
if [ -f "$PID_FILE" ]; then
  OLD_PID="$(cat "$PID_FILE" 2>/dev/null)"
  if [ -n "$OLD_PID" ] && kill -0 "$OLD_PID" 2>/dev/null; then
    kill "$OLD_PID" 2>/dev/null || true
    for _ in 1 2 3 4 5; do
      kill -0 "$OLD_PID" 2>/dev/null || break
      sleep 1
    done
    if kill -0 "$OLD_PID" 2>/dev/null; then
      kill -9 "$OLD_PID" 2>/dev/null || true
    fi
  fi
fi
setsid "$BIN" > bot.log 2>&1 < /dev/null &
BOT_PID=$!
echo "$BOT_PID" > "$PID_FILE"
echo "✅ Бот запущен PID $BOT_PID | лог: bot.log"
echo "Проверь: tail -f bot.log"

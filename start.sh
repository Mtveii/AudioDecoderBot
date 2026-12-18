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
pkill -f "target/release/audio-decoder-bot" 2>/dev/null || true
sleep 1
setsid "$BIN" > bot.log 2>&1 < /dev/null &
echo "✅ Бот запущен PID $! | лог: bot.log"
echo "Проверь: tail -f bot.log"

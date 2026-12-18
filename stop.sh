#!/bin/bash
pkill -f "target/release/audio-decoder-bot" && echo "🛑 Бот остановлен" || echo "Бот не был запущен"
pgrep -af "target/release/audio-decoder-bot" || true

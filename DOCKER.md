# Docker — автозапуск без SSH

При запуске через Compose `restart: unless-stopped` поднимает контейнер после перезапуска Docker.
Entrypoint при старте выравнивает владельца и права volume `/app/data`, затем запускает бота
от непривилегированного пользователя `bot`; это нужно для записи SQLite и очистки media.

## Управление

```bash
docker ps | grep ai-dehif_bot          # статус
docker logs -f ai-dehif_bot             # логи (как tail -f bot.log)
docker logs --tail 50 ai-dehif_bot
docker restart ai-dehif_bot             # перезапуск
docker stop ai-dehif_bot                # остановить
docker start ai-dehif_bot               # запустить
docker rm -f ai-dehif_bot               # удалить контейнер (образ останется)
```

## Обновление после правок

```bash
cd /home/matveii/TG_BOTS/ai-dehif_bot
docker build -t ai-dehif_bot:latest .
docker rm -f ai-dehif_bot
docker run -d --restart unless-stopped --name ai-dehif_bot --env-file .env ai-dehif_bot:latest
# или через compose:
docker compose up -d --build
```

Compose stores preferences, analytics and media in the named `bot_data` volume.
Existing `user_prefs.json`, `usage.db` and `media/` bind-mounted files are not deleted,
but are not imported automatically into the new volume; copy any state you need before
switching an existing installation.

## Автозапуск после ребута

- Убедитесь, что Docker включён при старте системы: `systemctl is-enabled docker`
- `restart: unless-stopped` → при ребуте Docker поднимет `ai-dehif_bot`
- Проверка: `docker inspect ai-dehif_bot --format '{{.HostConfig.RestartPolicy.Name}}'` → `unless-stopped`

## Логи и .env

- `.env` не копируется в образ (`.dockerignore`), передаётся через `--env-file` — безопасно
- Логи ротируются `max-size 10m` (в compose), смотри `docker logs`
```


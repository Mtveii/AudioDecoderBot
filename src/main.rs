use std::sync::Arc;

use audio_decoder_bot::bot::state::BotState;
use audio_decoder_bot::config::{Config, STT_MODE_LOCAL};
use audio_decoder_bot::{bot, db, prefs};
use teloxide::prelude::Requester;
use teloxide::Bot;
use tracing_subscriber::EnvFilter;

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,sqlx::query=warn,hyper=warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .init();
}

#[tokio::main]
async fn main() {
    let _ = audio_decoder_bot::bot::status::START_TIME.set(std::time::Instant::now());
    init_tracing();

    // .env подгружается один раз, как `load_dotenv()` в `config.py:3`.
    if let Err(err) = dotenvy::dotenv() {
        tracing::debug!(error = %err, ".env не найден — используются переменные окружения процесса");
    }

    let config = Arc::new(Config::from_env());

    if std::env::args().any(|arg| arg == "--health-check") {
        match std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], config.port)),
            std::time::Duration::from_secs(3),
        ) {
            Ok(_) => println!("ok"),
            Err(error) => {
                eprintln!("health check failed: {error}");
                std::process::exit(1);
            }
        }
        return;
    }

    if let Err(err) = config.validate() {
        tracing::error!("{}", err);
        println!(
            "\n❌ {}\nСоздай .env из .env.example и укажи BOT_TOKEN\n",
            err
        );
        std::process::exit(1);
    }

    if std::env::args().any(|arg| arg == "--metrics") {
        let db = audio_decoder_bot::db::Db::connect(&config.usage_db_path)
            .await
            .ok()
            .map(std::sync::Arc::new);
        audio_decoder_bot::metrics::print_cli(&config, db.as_deref()).await;
        return;
    }

    tracing::info!(
        mode = config.effective_mode(),
        groq_model = %config.groq_model,
        chat_model = %config.groq_chat_model,
        admins = config.admin_ids.len(),
        "конфигурация загружена"
    );

    if audio_decoder_bot::stt::ffmpeg::ffmpeg_path().is_none() {
        tracing::error!("ffmpeg не найден! Установи: sudo apt install ffmpeg");
        println!("ffmpeg not found - install ffmpeg");
        std::process::exit(1);
    }

    let prefs = Arc::new(prefs::Prefs::new(config.user_prefs_path.clone()));
    if let Err(err) = prefs.load() {
        tracing::warn!(error = %err, "prefs load failed");
    }
    tracing::info!(
        langs = prefs.langs_count(),
        tones = prefs.tones_count(),
        "Prefs loaded"
    );

    let db = match db::Db::connect(&config.usage_db_path).await {
        Ok(db) => {
            if let Err(err) = db
                .prune_expired_data(
                    config.event_retention_days,
                    config.cache_retention_days,
                    config.max_transcript_cache_entries,
                )
                .await
            {
                tracing::warn!(error = %err, "retention cleanup failed");
            }
            Some(Arc::new(db))
        }
        Err(err) => {
            tracing::error!(error = %err, "refusing to run without writable persistent storage");
            std::process::exit(1);
        }
    };

    #[cfg(feature = "local-stt")]
    if config.effective_mode() == STT_MODE_LOCAL {
        audio_decoder_bot::stt::local::preload_model().await;
    }

    let port = config.port;
    let metrics_state = audio_decoder_bot::metrics::MetricsState {
        config: config.clone(),
        db: db.clone(),
    };
    let cleanup_config = config.clone();
    let cleanup_db = db.clone();
    let cleanup_handle = tokio::spawn(async move {
        cleanup_loop(cleanup_config, cleanup_db).await;
    });
    let metrics_handle = tokio::spawn(async move {
        if let Err(err) = audio_decoder_bot::server::serve_with_metrics(port, metrics_state).await {
            tracing::warn!(error = %err, "health server failed");
        }
    });

    let bot = Bot::new(config.bot_token.clone());

    match bot.get_me().await {
        Ok(me) => tracing::info!(
            username = ?me.user.username,
            id = me.user.id.0,
            "bot started"
        ),
        Err(err) => {
            tracing::warn!(error = %err, "get_me failed — continuing anyway");
        }
    }

    bot::set_my_commands(&bot, &config).await;

    let state = match BotState::new(config, prefs, db) {
        Ok(state) => Arc::new(state),
        Err(err) => {
            tracing::error!(error = %err, "failed to initialise bot state");
            return;
        }
    };

    bot::run_polling(bot, state).await;

    // Останавливаем фоновые задачи при остановке бота.
    cleanup_handle.abort();
    metrics_handle.abort();
}

/// Порт `_cleanup_loop` (`bot.py:547`) — раз в 24 часа.
async fn cleanup_loop(
    config: std::sync::Arc<Config>,
    db: Option<std::sync::Arc<audio_decoder_bot::db::Db>>,
) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(24 * 60 * 60));
    loop {
        interval.tick().await;
        let media_dir = config.media_dir.clone();
        let days = config.media_retention_days;
        let result = tokio::task::spawn_blocking(move || {
            audio_decoder_bot::bot::cleanup::cleanup_by_retention(&media_dir, days)
        })
        .await
        .unwrap_or(audio_decoder_bot::bot::media::CleanupResult {
            removed: 0,
            failed: 1,
        });
        audio_decoder_bot::bot::cleanup::record(
            result.removed,
            result.failed,
            "автоочистка".to_string(),
        )
        .await;

        if let Some(db) = &db {
            if let Err(err) = db
                .prune_expired_data(
                    config.event_retention_days,
                    config.cache_retention_days,
                    config.max_transcript_cache_entries,
                )
                .await
            {
                tracing::warn!(error = %err, "scheduled retention cleanup failed");
            }
        }
        tracing::info!(
            media_removed = result.removed,
            media_failed = result.failed,
            "scheduled cleanup complete"
        );
    }
}

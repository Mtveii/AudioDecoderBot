use std::net::SocketAddr;

use axum::routing::get;
use axum::Router;

/// Health-сервер для Fly.io и Docker healthcheck.
/// Порт `bot.py:1565` — раньше поднимался aiohttp-приложение на `0.0.0.0:PORT`
/// с маршрутами `/` и `/health`, оба отвечали `ok`.
pub fn router() -> Router {
    Router::new()
        .route("/", get(health))
        .route("/health", get(health))
}

async fn health() -> &'static str {
    "ok"
}

/// Поднимает health-сервер на `0.0.0.0:port`.
/// Ошибка не должна ронять бота — в Python исключение ловилось и логировалось.
pub async fn serve(port: u16) -> anyhow::Result<()> {
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "health server started");
    axum::serve(listener, router())
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(err) => {
                tracing::warn!(error = %err, "не удалось установить SIGTERM-обработчик");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

use audio_decoder_bot::config::Config;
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
    init_tracing();

    // .env подгружается один раз, как `load_dotenv()` в `config.py:3`.
    if let Err(err) = dotenvy::dotenv() {
        tracing::debug!(error = %err, ".env не найден — используются переменные окружения процесса");
    }

    let config = Config::from_env();

    if let Err(err) = config.validate() {
        tracing::error!("{}", err);
        println!(
            "\n❌ {}\nСоздай .env из .env.example и укажи BOT_TOKEN\n",
            err
        );
        std::process::exit(1);
    }

    tracing::info!(
        mode = config.effective_mode(),
        groq_model = %config.groq_model,
        chat_model = %config.groq_chat_model,
        admins = config.admin_ids.len(),
        "конфигурация загружена"
    );

    let port = config.port;
    if let Err(err) = audio_decoder_bot::server::serve(port).await {
        tracing::warn!(error = %err, "health server failed");
    }
}

FROM rust:1-bookworm AS builder

RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential clang cmake pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY db ./db
RUN cargo build --release --locked --all-features && strip target/release/audio-decoder-bot

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    ffmpeg ca-certificates procps \
    && rm -rf /var/lib/apt/lists/*
RUN useradd -r -m bot
COPY --from=builder /src/target/release/audio-decoder-bot /usr/local/bin/
WORKDIR /app
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN mkdir -p /app/data \
    && chown -R bot:bot /app \
    && chmod 755 /usr/local/bin/docker-entrypoint.sh
USER bot
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=10s --retries=3 --start-period=15s \
    CMD ["/usr/local/bin/audio-decoder-bot", "--health-check"]
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
CMD ["audio-decoder-bot"]

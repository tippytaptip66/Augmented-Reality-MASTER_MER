FROM rust:1-bookworm AS builder

WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev cmake clang \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY apps ./apps
COPY crates ./crates
COPY migrations ./migrations
COPY shaders ./shaders
COPY models ./models

RUN cargo build --release -p ar-api -p ar-worker -p ar-cli

FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates libssl3 ffmpeg \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -m -u 10001 aruser

WORKDIR /app
COPY --from=builder /app/target/release/ar-api /usr/local/bin/ar-api
COPY --from=builder /app/target/release/ar-worker /usr/local/bin/ar-worker
COPY --from=builder /app/target/release/ar-cli /usr/local/bin/ar-cli
COPY migrations /app/migrations
COPY models /app/models
COPY shaders /app/shaders

RUN mkdir -p /app/data/storage && chown -R aruser:aruser /app
USER aruser

EXPOSE 8080
ENTRYPOINT ["ar-api"]

# syntax=docker/dockerfile:1
# ClubPub – multi-stage build, result: one static musl binary (spec §2.2, §5.7)

# --- Build -------------------------------------------------------------------
FROM rust:1-alpine AS build
# musl-dev/gcc: for bundled SQLite (libsqlite3-sys) and ring (rustls)
RUN apk add --no-cache musl-dev gcc
WORKDIR /src

# Build dependencies first (layer cache)
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && echo '' > src/lib.rs \
    && cargo build --release --locked \
    && rm -rf src

COPY . .
RUN touch src/main.rs src/lib.rs \
    && cargo build --release --locked \
    && strip target/release/clubpub

# --- Runtime -----------------------------------------------------------------
FROM scratch
# CA certificates for outgoing HTTPS deliveries
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /src/target/release/clubpub /clubpub
USER 65534:65534
EXPOSE 8080
# Data volume: clubpub.sqlite (+wal/shm), backups/, terms.md (§5.7)
VOLUME ["/data"]
# Healthcheck via the binary itself – the image has no shell (§5.7.1).
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/clubpub", "healthcheck", "/config.toml"]
ENTRYPOINT ["/clubpub"]
CMD ["/config.toml"]

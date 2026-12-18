# likes-server in a container. Build from the repository root:
#   docker build -f packaging/server/Dockerfile -t likes-sync-server .
# or use packaging/server/docker-compose.yml. See docs/SERVER.md.

FROM rust:1-trixie AS build
RUN apt-get update \
 && apt-get install -y --no-install-recommends pkg-config libdbus-1-dev \
 && rm -rf /var/lib/apt/lists/*
RUN rustup target add wasm32-unknown-unknown
WORKDIR /src
COPY . .
RUN bash scripts/build-web.sh release \
 && cargo build --release --locked -p likes-server \
 && strip target/release/likes-server

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libdbus-1-3 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin likes \
 && mkdir -p /data /pictures && chown likes:likes /data /pictures && chmod 700 /data
COPY --from=build /src/target/release/likes-server /opt/likes-sync/likes-server
COPY --from=build /src/target/release/web /opt/likes-sync/web
ENV LIKES_SYNC_LISTEN=0.0.0.0:8790 \
    LIKES_SYNC_CONFIG_DIR=/data/config \
    LIKES_SYNC_DATA_DIR=/data \
    LIKES_SYNC_STORAGE_DIR=/pictures \
    LIKES_SYNC_SECRET_KEY_FILE=/data/secret.key \
    PATH=/opt/likes-sync:$PATH
USER likes
VOLUME ["/data", "/pictures"]
EXPOSE 8790
HEALTHCHECK --interval=30s --timeout=10s --start-period=30s CMD ["likes-server", "health"]
ENTRYPOINT ["likes-server"]
CMD ["serve"]

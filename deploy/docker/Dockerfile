# syntax=docker/dockerfile:1
# Ubuntu などの Linux サーバーで動かすためのイメージ（任意。Mac は deploy/install.sh の launchd のまま使える）。
# 使い方は docs/docker.md。ビルドはリポジトリのルートを context にする:
#   docker compose -f deploy/docker/compose.yaml build

# ---- ビルド: サーバー（release）と画面（trunk build --release + wasm-opt）----
FROM rust:1-bookworm AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends brotli git \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# rust-toolchain.toml の版（wasm ターゲット込み）を先に入れて、ソースが変わっても使い回す
COPY rust-toolchain.toml ./
RUN rustup toolchain install
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo install --locked trunk --version 0.20.3

COPY . .
# Git のハッシュは .git から読む（無ければ build-arg で渡せる。画面の ⚙ に出る）
ARG PAPER_READER_GIT_HASH=""
ARG PAPER_READER_GIT_DATE=""
ENV PAPER_READER_GIT_HASH=${PAPER_READER_GIT_HASH} \
    PAPER_READER_GIT_DATE=${PAPER_READER_GIT_DATE}
# 配る前に最大圧縮しておく（deploy/build.sh と同じ。サーバーはその場で圧縮するより軽く返せる）
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -e; \
    mkdir -p /out; \
    git config --global --add safe.directory /src; \
    cargo build --release -p paper-reader-server -p import-dict; \
    (cd crates/web && trunk build --release --dist /out/dist); \
    cp target/release/paper-reader-server target/release/import-dict /out/; \
    for f in /out/dist/*.wasm /out/dist/*.js /out/dist/*.css /out/dist/*.html; do \
      if [ -f "$f" ]; then brotli -q 11 -k -f "$f"; gzip -9 -k -f "$f"; fi; \
    done; \
    ls -lh /out/dist

# ---- 実行 ----
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 1000 --create-home --shell /usr/sbin/nologin app
WORKDIR /app
COPY --from=build /out/paper-reader-server /out/import-dict /usr/local/bin/
COPY --from=build /out/dist /app/dist
# 文法タグのマスターはイメージに入れる（data/ はボリュームで隠れるため）
COPY data/grammar_tags.yaml /app/grammar_tags.yaml
ENV STATIC_DIR=/app/dist \
    GRAMMAR_TAGS_PATH=/app/grammar_tags.yaml \
    DATABASE_URL=sqlite://data/app.db \
    BIND_ADDR=127.0.0.1:8080
# SQLite・辞書の元データ・PDF.js などは /app/data（ホストの data/ をつなぐ）
RUN mkdir -p /app/data && chown app:app /app/data
USER app
CMD ["paper-reader-server"]

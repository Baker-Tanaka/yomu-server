#!/bin/bash
# ペネトレーションテスト用のサーバー（標的）を 127.0.0.1:18080 に立てる。本番（127.0.0.1:8080・配置先・.env・DB）には一切触れない。
#
#   security/target.sh start [--keep]   ビルドして起動（既定は DB を作り直す。--keep で前回の DB を使う）
#   security/target.sh stop             止める（このスクリプトが起動したプロセスだけ）
#   security/target.sh status           動いているか
#
# - DB・ログ・空の PDF.js / WebLLM の置き場はすべて security/out/target/ の下（git 管理外）
# - LLM は security/mock_llm.py（偽の OpenAI 互換。127.0.0.1:18089）。本物の Ollama（11434）は使わない
# - 環境は env -i で空にしてから必要な値だけ渡す（シェルの GITHUB_TOKEN などを引き継がない）。
#   PAPER_READER_NO_DOTENV=1 で .env を読ませない（dotenvy は親のディレクトリの .env も探すため）
# - 外への取得を止める: ALLOWED_HOSTS は存在しないホストだけ、OpenAlex は無効、arXiv の検索などの外向きの HTTPS は
#   届かないプロキシ（127.0.0.1:9）に向ける（NO_PROXY で 127.0.0.1 だけ直接）
# - Issue のトークンを暗号化する鍵は使い捨ての固定値。Issue の API（GitHub・GitLab）はプロキシを使わないので、smoke は
#   トークンの形で断られる要求だけを送る（GitHub・GitLab には送らない）
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/security/out/target"
PORT=18080
LLM_PORT=18089
APP_HOME="$HOME/Library/Application Support/paper-reader"

die() { echo "target.sh: $*" >&2; exit 1; }

case "$ROOT" in
  "$APP_HOME"*) die "本番の配置先（${APP_HOME}）の中では動かしません" ;;
esac

port_busy() { lsof -nP -iTCP:"$1" -sTCP:LISTEN >/dev/null 2>&1; }

pid_alive() {
  local f="$OUT/$1.pid"
  [ -f "$f" ] && kill -0 "$(cat "$f")" 2>/dev/null
}

stop_one() {
  local name="$1" pattern="$2" f="$OUT/$1.pid"
  [ -f "$f" ] || return 0
  local pid; pid="$(cat "$f")"
  # 自分が起動したものか（コマンドラインで確かめる）。別のプロセスに番号が使い回されていたら止めない
  if kill -0 "$pid" 2>/dev/null && ps -o command= -p "$pid" | grep -q -- "$pattern"; then
    kill "$pid" 2>/dev/null || true
    for _ in $(seq 1 20); do kill -0 "$pid" 2>/dev/null || break; sleep 0.2; done
    kill -9 "$pid" 2>/dev/null || true
    echo "止めました: $name (pid $pid)"
  fi
  rm -f "$f"
}

wait_http() {
  for _ in $(seq 1 60); do
    curl -s -o /dev/null --max-time 2 "$1" && return 0
    sleep 0.5
  done
  return 1
}

start() {
  local keep=0
  [ "${1:-}" = "--keep" ] && keep=1
  if pid_alive server; then
    echo "動いています: http://127.0.0.1:$PORT （止めるなら security/target.sh stop）"
    return 0
  fi
  port_busy "$PORT" && die "127.0.0.1:$PORT を別のプロセスが使っています（UI レビューの scripts/ui_server.py かもしれません。止めてから）"
  port_busy "$LLM_PORT" && die "127.0.0.1:$LLM_PORT を別のプロセスが使っています"

  mkdir -p "$OUT/pdfjs" "$OUT/webllm" "$OUT/dist"
  if [ "$keep" = 0 ]; then
    rm -f "$OUT"/app.db "$OUT"/app.db-* "$OUT"/accounts.json "$OUT"/mock_llm.log
  fi

  echo "サーバーをビルドしています（debug）…"
  (cd "$ROOT" && cargo build -q -p paper-reader-server)
  local bin="$ROOT/target/debug/paper-reader-server"
  [ -x "$bin" ] || die "ビルドしたサーバーが見つかりません: $bin"

  # 画面があれば使う（無くても API のテストはできる）
  local dist="$OUT/dist"
  [ -f "$ROOT/crates/web/dist/index.html" ] && dist="$ROOT/crates/web/dist"

  nohup python3 "$ROOT/security/mock_llm.py" --port "$LLM_PORT" --model mock-model \
    --log "$OUT/mock_llm.log" >"$OUT/mock_llm.out" 2>&1 &
  echo $! >"$OUT/mock_llm.pid"

  (
    cd "$OUT"
    env -i \
      HOME="$HOME" PATH="/usr/bin:/bin:/usr/sbin:/sbin" LANG="${LANG:-ja_JP.UTF-8}" TMPDIR="${TMPDIR:-/tmp}" \
      PAPER_READER_NO_DOTENV=1 \
      RUST_LOG="info,tower_http=info,sqlx=warn" \
      BIND_ADDR="127.0.0.1:$PORT" \
      SERVER_HOSTNAMES="localhost,127.0.0.1,[::1],*.ts.net,host.docker.internal" \
      LLM_BASE_URL="http://127.0.0.1:$LLM_PORT/v1" \
      LLM_MODEL="mock-model" \
      LLM_DISABLE_THINKING=true \
      EMBED_MODEL="mock-embed" \
      DATABASE_URL="sqlite://$OUT/app.db" \
      STATIC_DIR="$dist" \
      WEBLLM_DIR="$OUT/webllm" \
      PDFJS_DIR="$OUT/pdfjs" \
      GRAMMAR_TAGS_PATH="$ROOT/data/grammar_tags.yaml" \
      ALLOWED_HOSTS="pentest.invalid" \
      OPENALEX_SEARCH=false \
      FEEDBACK_ENABLED=true \
      OLLAMA_API_KEY="" \
      ISSUE_TOKEN_KEY="$(printf '7%.0s' $(seq 64))" \
      PDF_MAX_MB=5 \
      PDF_STORE_MAX_MB=50 \
      HTTPS_PROXY="http://127.0.0.1:9" HTTP_PROXY="http://127.0.0.1:9" ALL_PROXY="http://127.0.0.1:9" \
      https_proxy="http://127.0.0.1:9" http_proxy="http://127.0.0.1:9" all_proxy="http://127.0.0.1:9" \
      NO_PROXY="127.0.0.1,localhost" no_proxy="127.0.0.1,localhost" \
      nohup "$bin" >"$OUT/server.log" 2>&1 &
    echo $! >"$OUT/server.pid"
  )

  wait_http "http://127.0.0.1:$LLM_PORT/v1/models" || die "偽の LLM が起動しません（$OUT/mock_llm.out）"
  if ! wait_http "http://127.0.0.1:$PORT/api/health"; then
    tail -20 "$OUT/server.log" >&2
    die "サーバーが起動しません（$OUT/server.log）"
  fi
  echo "起動しました: http://127.0.0.1:$PORT （DB: $OUT/app.db、偽の LLM: 127.0.0.1:${LLM_PORT}）"
  curl -s "http://127.0.0.1:$PORT/api/health"; echo
}

stop() {
  stop_one server "target/debug/paper-reader-server"
  stop_one mock_llm "security/mock_llm.py"
}

status() {
  if pid_alive server; then
    echo "server: 動いています（pid $(cat "$OUT/server.pid")、http://127.0.0.1:${PORT}）"
  else
    echo "server: 止まっています"
  fi
  if pid_alive mock_llm; then
    echo "mock_llm: 動いています（pid $(cat "$OUT/mock_llm.pid")、http://127.0.0.1:${LLM_PORT}）"
  else
    echo "mock_llm: 止まっています"
  fi
}

case "${1:-}" in
  start) shift; start "$@" ;;
  stop) stop ;;
  status) status ;;
  *) sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac

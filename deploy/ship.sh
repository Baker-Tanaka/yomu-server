#!/bin/bash
# 仕上げ: 点検 → DB のバックアップ → push → 本番へ反映 → 動いている版の確認、を 1 回で通す。
# 途中で聞かない。だめなら理由を出して止まる（反映の失敗は deploy/update.sh が前の版に戻す）。
#
# 使い方（main で、コミットを済ませてから）:
#   deploy/ship.sh                     点検して push し、本番に反映する
#   deploy/ship.sh --dry-run           push の前まで（条件の確認と点検だけ）
#   deploy/ship.sh close <番号> <file> 反映を確かめ、file の文をコメントして Issue を閉じる
#
# 点検は同じ中身（git の tree）につき 1 回だけ。通った印は target/ship/ に置く。
set -euo pipefail
cd "$(dirname "$0")/.."

app_home="$HOME/Library/Application Support/paper-reader"
health_url=http://127.0.0.1:8080/api/health
out=target/ship
keep_backups=3
min_free_mb=3000
lock="$app_home/update.lock"
mkdir -p "$out"

say() { echo "[ship] $*"; }
stop() { echo "[ship] 止めました: $*" >&2; exit 1; }

# 動いている版が、手元の HEAD か
live_is_head() {
  local live
  live="$(curl -s --max-time 5 "$health_url" | sed -n 's/.*"git_hash":"\([0-9a-f]\{7,\}\)".*/\1/p')"
  [ -n "$live" ] || return 1
  case "$(git rev-parse HEAD)" in "$live"*) return 0 ;; *) return 1 ;; esac
}

preflight() {
  [ "$(git branch --show-current)" = main ] || stop "main ではありません。main に早送りで取り込んでから実行してください"
  [ -z "$(git status --porcelain)" ] || stop "コミットしていない変更があります"
  git fetch -q origin main || stop "GitHub に接続できません"
  git merge-base --is-ancestor origin/main HEAD ||
    stop "origin/main に手元に無いコミットがあります。git pull --rebase してください（force push はしない）"
}

# 公開リポジトリなので、push する全コミットの差分に秘密が無いかを見る（値は出さない）
secret_scan() {
  local patch="$out/push.patch" values="$out/values" found=0
  git log -p --no-color --no-ext-diff origin/main..HEAD > "$patch"
  if grep -qE '^\+.*(gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{50}|glpat-[A-Za-z0-9_-]{20}|sk-ant-[A-Za-z0-9_-]{20}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY)' "$patch"; then
    found=1
  fi
  if [ -f .env ]; then
    (umask 077; sed -nE 's/^[A-Z_]*(KEY|TOKEN|SECRET|PASSWORD)[A-Z_]*=["'\'']?([^"'\'' ]{12,}).*/\2/p' .env > "$values")
    if [ -s "$values" ] && grep -qF -f "$values" "$patch"; then found=1; fi
    rm -f "$values"
  fi
  rm -f "$patch"
  [ "$found" = 0 ] || stop "push するコミットに、鍵やトークンらしい文字列があります"
}

step() {
  local name="$1"; shift
  say "点検: $name"
  "$@" > "$out/$name.log" 2>&1 || { tail -40 "$out/$name.log" >&2; stop "$name が失敗しました（$out/$name.log）"; }
}

checks() {
  local tree
  tree="$(git rev-parse 'HEAD^{tree}')"
  if [ "$(cat "$out/checked" 2>/dev/null)" = "$tree" ]; then
    say "点検: 同じ中身で通っているので省きます"
    return
  fi
  step fmt cargo fmt --check
  step clippy-web cargo clippy -p paper-reader-web --target wasm32-unknown-unknown -- -D warnings
  step clippy cargo clippy --workspace --exclude paper-reader-web --all-targets -- -D warnings
  step test cargo test --workspace --exclude paper-reader-web
  # 画面の JS の状態の計算（Node が無い Mac では省く）
  if command -v node >/dev/null; then step test-js node --test scripts/js_tests/; else say "点検: test-js は Node が無いので省きます"; fi
  step ui-lint python3 scripts/ui_lint.py
  echo "$tree" > "$out/checked"
}

backup() {
  local data="$app_home/data" file
  file="$data/app.db.ship-$(date +%Y%m%d-%H%M%S)"
  sqlite3 "$data/app.db" "VACUUM INTO '$file'" || stop "DB のバックアップに失敗しました"
  [ "$(sqlite3 "$file" 'PRAGMA quick_check')" = ok ] || stop "DB のバックアップが壊れています: $file"
  chmod 600 "$file"
  say "バックアップ: $file"
  # 消すのは、このスクリプトが作った古いものだけ
  ls -1t "$data"/app.db.ship-* | tail -n +$((keep_backups + 1)) | while IFS= read -r old; do rm -f "$old"; done
}

wait_for_updater() {
  local i
  for i in $(seq 1 240); do
    [ -d "$lock" ] || return 0
    [ "$i" = 1 ] && say "自動更新が動いているので、終わるのを待ちます"
    sleep 10
  done
  stop "自動更新が終わりません（$lock）"
}

deploy() {
  local try
  for try in 1 2; do
    wait_for_updater
    live_is_head && return 0
    say "反映します（${try} 回目）"
    deploy/update.sh --force || stop "反映に失敗しました（~/Library/Logs/paper-reader/ の update-build.log・update-install.log）"
  done
  wait_for_updater
  live_is_head || stop "反映しましたが、動いている版が $(git rev-parse --short HEAD) ではありません"
}

ship() {
  local free
  preflight
  secret_scan
  checks
  if [ "${1:-}" = --dry-run ]; then say "条件と点検は通りました（--dry-run なので push しません）"; return; fi
  free="$(df -m "$app_home" | awk 'NR==2 {print $4}')"
  [ "$free" -ge "$min_free_mb" ] || stop "空き容量が ${free} MB しかありません（${min_free_mb} MB 以上要ります）"
  if [ -f .env ] && ! cmp -s .env "$app_home/.env"; then
    say "注意: 手元の .env と本番の .env が違います。本番のものをそのまま使います"
  fi
  wait_for_updater
  backup
  git push -q origin main || stop "push できませんでした"
  say "push しました: $(git rev-parse --short HEAD)"
  deploy
  say "完了: 本番は $(git rev-parse --short HEAD) です（空き容量 $(df -m "$app_home" | awk 'NR==2 {print $4}') MB）"
}

close_issue() {
  local number="$1" file="$2" state
  case "$number" in ''|*[!0-9]*) stop "Issue の番号が正しくありません" ;; esac
  [ -s "$file" ] || stop "コメントのファイルがありません: $file"
  if [ -z "${GH_TOKEN:-}" ]; then
    GH_TOKEN="$(printf 'protocol=https\nhost=github.com\n\n' | git credential fill 2>/dev/null | sed -n 's/^password=//p')"
    export GH_TOKEN
  fi
  git fetch -q origin main && [ "$(git rev-parse origin/main)" = "$(git rev-parse HEAD)" ] || stop "HEAD を push していません"
  live_is_head || stop "本番がまだ HEAD ではないので閉じません"
  state="$(gh issue view "$number" --json state -q .state)" || stop "Issue #$number を読めません"
  if [ "$state" = CLOSED ]; then say "Issue #$number はもう閉じています"; return; fi
  gh issue comment "$number" --body-file "$file"
  gh issue close "$number" --reason completed
}

case "${1:-}" in
  ''|--dry-run) ship "${1:-}" ;;
  close) [ $# = 3 ] || stop "使い方: deploy/ship.sh close <番号> <コメントのファイル>"; close_issue "$2" "$3" ;;
  -h|--help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//' ;;
  *) stop "不明な引数: $1" ;;
esac

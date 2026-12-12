#!/bin/bash
# .env を用意する。
#   - 無ければ .env.example から作る（既にある値はそのまま残す）
#   - ISSUE_TOKEN_KEY（利用者が登録した GitHub・GitLab のトークンを DB に暗号化して置く鍵）が空なら作る。
#     配置先の .env に鍵があればそれを使う（鍵が変わると、登録済みのトークンを読めなくなるため）
#   - .env のパーミッションを 600 にする
#   - --apply で、deploy/install.sh の配置先へコピーしてサーバーを再起動する
#
# 使い方: scripts/setup_env.sh [--apply]
#   --apply       配置先（~/Library/Application Support/paper-reader）の .env を置き換えてサーバーを再起動する
set -euo pipefail
cd "$(dirname "$0")/.."

env_file=.env
apply=0
while [ $# -gt 0 ]; do
  case "$1" in
    --apply) apply=1 ;;
    -h|--help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "不明な引数: $1" >&2; exit 2 ;;
  esac
  shift
done

umask 077

# KEY の値を取り出す（行頭の KEY= だけを見る。前後の空白と引用符は外す）
get_kv() {
  awk -v k="$1" '
    index($0, k "=") == 1 {
      v = substr($0, length(k) + 2)
      gsub(/^[ \t]+|[ \t]+$/, "", v)
      if (v ~ /^".*"$/ || v ~ /^\x27.*\x27$/) v = substr(v, 2, length(v) - 2)
      val = v
    }
    END { printf "%s", val }
  ' "$env_file"
}

# KEY=value を書き換える（無ければ末尾に足す）。値は環境変数で渡し、sed の特殊文字やコマンドラインへの露出を避ける
set_kv() {
  local tmp
  tmp="$(mktemp "${env_file}.XXXXXX")"
  K="$1" V="$2" awk '
    BEGIN { k = ENVIRON["K"]; v = ENVIRON["V"] }
    index($0, k "=") == 1 { if (!done) print k "=" v; done = 1; next }
    { print }
    END { if (!done) print k "=" v }
  ' "$env_file" > "$tmp"
  chmod 600 "$tmp"
  mv -f "$tmp" "$env_file"
}

# --- .env を用意する ---
if [ ! -f "$env_file" ]; then
  cp .env.example "$env_file"
  echo "作成しました: ${env_file}（.env.example から）"
else
  # .env.example に増えた設定を足す（既にある値は変えない）
  added=()
  while IFS= read -r line; do
    case "$line" in ''|'#'*) continue ;; esac
    key="${line%%=*}"
    if ! grep -q "^${key}=" "$env_file"; then
      printf '%s\n' "$line" >> "$env_file"
      added+=("$key")
    fi
  done < .env.example
  if [ ${#added[@]} -gt 0 ]; then
    echo "追加しました: ${added[*]}（.env.example の既定値）"
  fi
fi
chmod 600 "$env_file"

app_home="$HOME/Library/Application Support/paper-reader"

# --- ISSUE_TOKEN_KEY ---
if [ -z "$(get_kv ISSUE_TOKEN_KEY)" ]; then
  key=""
  if [ -f "$app_home/.env" ]; then
    key="$(env_file="$app_home/.env" get_kv ISSUE_TOKEN_KEY)"
  fi
  if [ -n "$key" ]; then
    echo "ISSUE_TOKEN_KEY を配置先の .env から写しました"
  else
    key="$(openssl rand -hex 32)"
    echo "ISSUE_TOKEN_KEY を作りました（失うと、登録された GitHub・GitLab のトークンは登録し直しになります）"
  fi
  set_kv ISSUE_TOKEN_KEY "$key"
else
  echo "ISSUE_TOKEN_KEY=***（設定済み）"
fi

# --- もう使わない設定 ---
for k in DEV_RUNNER_ENABLED DEV_RUNNER_TOKEN DEV_REPO_DIR CLAUDE_BIN DEV_MAX_BUDGET_USD GITHUB_REPO GITHUB_TOKEN; do
  if grep -q "^${k}=" "$env_file"; then
    echo "  ※ ${k} はもう使いません（アプリから Claude Code を動かす機能は削除しました）。${env_file} から消してください"
  fi
done

# --- 配置先へ反映する ---
if [ "$apply" = 1 ]; then
  if [ ! -d "$app_home" ]; then
    echo "配置先がありません（${app_home}）。先に deploy/install.sh を実行してください。" >&2
    exit 1
  fi
  install -m 600 "$env_file" "$app_home/.env"
  echo "コピーしました: ${app_home}/.env"
  if launchctl print "gui/$(id -u)/local.paper-reader.server" >/dev/null 2>&1; then
    launchctl kickstart -k "gui/$(id -u)/local.paper-reader.server"
    echo "サーバーを再起動しました"
  else
    echo "サーバーは動いていません（deploy/ctl.sh start で起動）"
  fi
elif [ -f "$app_home/.env" ] && ! cmp -s "$env_file" "$app_home/.env"; then
  echo
  echo "配置先の .env と内容が違います。反映するなら scripts/setup_env.sh --apply（または deploy/install.sh --no-build）"
fi

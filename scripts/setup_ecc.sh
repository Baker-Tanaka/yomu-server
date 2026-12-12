#!/bin/bash
# ECC（github.com/affaan-m/ECC）の hooks の実行部分を .claude/ に入れる。
#   - skills・commands・agents・rules はリポジトリに入っている（CLAUDE.md の「開発の進め方」）。ここで入れるのは hooks だけ
#   - ECC は版を固定して target/ecc-src に clone する（更新するときは ECC_REF を変える）
#   - インストーラは settings.json に、この Mac の絶対パスを埋め込んだ hooks を書く。
#     それを git 管理外の .claude/settings.local.json に移し、settings.json はコミットした内容に戻す
#   - 生成物（.claude/scripts/・.claude/hooks/・.claude/ecc/・.claude/settings.local.json）は git 管理外
#   - Node 18 以上が要る（brew install node）
#
# 使い方: scripts/setup_ecc.sh
set -euo pipefail

ECC_REF=4adeee6732a12d1540f49a4d50a38ce8c97f9a53 # v2.2.3
ECC_URL=https://github.com/affaan-m/ECC.git

root=$(cd "$(dirname "$0")/.." && pwd)
src="$root/target/ecc-src"
cd "$root"

command -v node >/dev/null || { echo "node がありません（brew install node）" >&2; exit 1; }

if [ ! -d "$src/.git" ]; then
  mkdir -p "$root/target"
  git clone --quiet --filter=blob:none "$ECC_URL" "$src"
fi
if ! git -C "$src" cat-file -e "$ECC_REF^{commit}" 2>/dev/null; then
  git -C "$src" fetch --quiet origin
fi
git -C "$src" checkout --quiet --detach "$ECC_REF"
(cd "$src" && npm ci --ignore-scripts --silent)

backup=$(mktemp)
trap 'rm -f "$backup"' EXIT
cp .claude/settings.json "$backup"

node "$src/scripts/install-apply.js" --target claude-project --modules hooks-runtime --enable-hooks >/dev/null

# インストーラが書いた hooks を settings.local.json に移し、settings.json を元に戻す
python3 - "$backup" <<'EOF'
import json, os, shutil, sys

backup = sys.argv[1]
generated = json.load(open(".claude/settings.json"))
local_path = ".claude/settings.local.json"
local = json.load(open(local_path)) if os.path.exists(local_path) else {}
local["hooks"] = generated.get("hooks", {})
with open(local_path, "w") as f:
    json.dump(local, f, indent=2, ensure_ascii=False)
    f.write("\n")
shutil.copyfile(backup, ".claude/settings.json")
EOF

echo "ECC の hooks を入れました（.claude/settings.local.json）。Claude Code のセッションを開き直してください"

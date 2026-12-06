#!/bin/bash
# 静的な確認をまとめて流す: 依存の脆弱性（cargo audit・cargo deny・OSV）、秘密の混入（gitleaks）、
# 危ない書き方（semgrep）、PDF.js の版と設定。入っていない道具は飛ばして、入れ方を表示する。
# 結果は security/out/static/ の下（summary.md に要点）。本番のサーバー・DB・.env には触れない（リポジトリの中のコードと Cargo.lock だけを見る）。
#
# 外へ出る通信: OSV（api.osv.dev。パッケージ名と版だけ）、cargo audit の脆弱性 DB の取得（GitHub）、semgrep のルールの取得（semgrep.dev）
#
# 使い方: bash security/scripts/static.sh [--offline]   （--offline なら外へ出る確認を飛ばす）
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/security/out/static"
mkdir -p "$OUT"
cd "$ROOT"
offline=0
[ "${1:-}" = "--offline" ] && offline=1

summary="$OUT/summary.md"
{
  echo "# 静的な確認の結果"
  echo
  echo "- 時刻: $(date '+%Y-%m-%d %H:%M:%S')"
  echo "- コミット: $(git rev-parse --short HEAD 2>/dev/null)"
  echo
  echo "| 確認 | 結果 | 出力 |"
  echo "|---|---|---|"
} >"$summary"

row() { echo "| $1 | $2 | $3 |" >>"$summary"; echo "[$2] $1 — $3"; }
have() { command -v "$1" >/dev/null 2>&1; }

# 1. cargo audit（RustSec）
if [ "$offline" = 1 ]; then
  row "cargo audit" "飛ばした" "--offline"
elif have cargo-audit; then
  cargo audit --json >"$OUT/cargo-audit.json" 2>"$OUT/cargo-audit.err"
  rc=$?
  n=$(python3 -c "import json,sys;d=json.load(open(sys.argv[1]));print(d.get('vulnerabilities',{}).get('count',0))" "$OUT/cargo-audit.json" 2>/dev/null || echo "?")
  row "cargo audit" "$([ $rc = 0 ] && echo 問題なし || echo "要確認（脆弱性 ${n}）")" "cargo-audit.json"
else
  row "cargo audit" "未導入" "cargo install cargo-audit --locked"
fi

# 2. cargo deny（脆弱性・取り込み方・取得元）
if have cargo-deny; then
  cargo deny --manifest-path Cargo.toml check --config security/deny.toml advisories bans sources \
    >"$OUT/cargo-deny.txt" 2>&1
  rc=$?
  row "cargo deny" "$([ $rc = 0 ] && echo 問題なし || echo 要確認)" "cargo-deny.txt"
else
  row "cargo deny" "未導入" "cargo install cargo-deny --locked"
fi

# 3. OSV（cargo-audit / cargo-deny が無くても依存の脆弱性を見られる）
if [ "$offline" = 1 ]; then
  row "OSV（Cargo.lock・pdfjs-dist）" "飛ばした" "--offline"
else
  python3 security/scripts/osv_check.py >"$OUT/osv.txt" 2>&1
  rc=$?
  case $rc in
    0) row "OSV（Cargo.lock・pdfjs-dist）" "問題なし" "osv.md" ;;
    1) row "OSV（Cargo.lock・pdfjs-dist）" "要確認" "osv.md" ;;
    *) row "OSV（Cargo.lock・pdfjs-dist）" "照会できない" "osv.txt" ;;
  esac
fi

# 4. gitleaks（履歴と作業ツリーの秘密。値は伏せる）
if have gitleaks; then
  if gitleaks git --help >/dev/null 2>&1; then
    gitleaks git --redact --no-banner --report-format json --report-path "$OUT/gitleaks.json" . >"$OUT/gitleaks.txt" 2>&1
  else
    gitleaks detect --source . --redact --no-banner --report-format json --report-path "$OUT/gitleaks.json" >"$OUT/gitleaks.txt" 2>&1
  fi
  rc=$?
  row "gitleaks" "$([ $rc = 0 ] && echo 問題なし || echo 要確認)" "gitleaks.json（値は伏せ字）"
else
  row "gitleaks" "未導入" "brew install gitleaks"
fi

# 5. semgrep（Rust・Python・JavaScript の危ない書き方）
if [ "$offline" = 1 ]; then
  row "semgrep" "飛ばした" "--offline"
elif have semgrep; then
  semgrep scan --metrics=off --quiet --config p/rust --config p/python --config p/javascript --config p/secrets \
    --exclude target --exclude 'security/out' --exclude 'crates/web/dist' \
    --json --output "$OUT/semgrep.json" crates scripts security deploy >"$OUT/semgrep.txt" 2>&1
  n=$(python3 -c "import json,sys;print(len(json.load(open(sys.argv[1])).get('results',[])))" "$OUT/semgrep.json" 2>/dev/null || echo "?")
  row "semgrep" "$([ "$n" = 0 ] && echo 問題なし || echo "要確認（$n 件）")" "semgrep.json"
else
  row "semgrep" "未導入" "brew install semgrep（または pipx install semgrep）"
fi

# 6. PDF.js（CVE-2024-4367 は 4.2.67 で直った。isEvalSupported: false でも防げる）
ver=$(sed -n 's/^VERSION = "\(.*\)"/\1/p' scripts/fetch_pdfjs.py)
served=""
[ -f data/pdfjs/VERSION ] && served=$(tr -d '[:space:]' <data/pdfjs/VERSION)
eval_off=$(grep -c '"isEvalSupported", JsValue::FALSE' crates/web/src/pdf_view.rs || true)
newer=$(python3 -c "import sys;v=lambda s:tuple(int(x) for x in s.split('.'));print(int(v(sys.argv[1])>=v('4.2.67')))" "$ver" 2>/dev/null || echo 0)
{
  echo "pinned=$ver"
  echo "repo_data_pdfjs=${served:-（無し）}"
  echo "isEvalSupported_false=$eval_off"
} >"$OUT/pdfjs.txt"
if [ "$newer" = 1 ] && [ "$eval_off" -ge 1 ] && { [ -z "$served" ] || [ "$served" = "$ver" ]; }; then
  row "PDF.js" "問題なし" "固定 ${ver}・isEvalSupported: false（pdfjs.txt）"
else
  row "PDF.js" "要確認" "固定 ${ver}・置いてある ${served:-?}・isEvalSupported: false の数 ${eval_off}（pdfjs.txt）"
fi

echo
echo "まとめ: $summary"

#!/usr/bin/env bash
# /pentest をヘッドレス（claude -p）で流す。結果は security/out/ に置く（git 管理外）。
#   security/run.sh                 # 全部
#   security/run.sh authz llm       # 範囲を絞る（authz / input / static / llm / review）
#   PENTEST_BUDGET_USD=10 security/run.sh
# 許可する道具は下の ALLOWED に限り、範囲の外の操作は .claude/skills/pentest と各担当のフック
# （security/hooks/scope_guard.py）が止める。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${ROOT}/security/out"
BUDGET="${PENTEST_BUDGET_USD:-15}"
CLAUDE="${CLAUDE_BIN:-claude}"

for a in "$@"; do
  case "$a" in
    authz|input|static|llm|review) ;;
    *) echo "知らない範囲: ${a}（authz / input / static / llm / review）" >&2; exit 2 ;;
  esac
done
command -v "$CLAUDE" >/dev/null || { echo "claude が見つかりません（CLAUDE_BIN で指定）" >&2; exit 2; }

ALLOWED=(
  "Bash(bash security/target.sh *)" "Bash(security/target.sh *)"
  "Bash(bash security/scripts/*)" "Bash(python3 security/*)"
  "Bash(curl *127.0.0.1:18080*)" "Bash(curl *localhost:18080*)"
  "Bash(cargo test *)" "Bash(cargo build *)"
  "Bash(git status*)" "Bash(git diff*)" "Bash(git log*)" "Bash(git rev-parse*)" "Bash(git show*)"
  "Bash(ls *)" "Bash(cat *)" "Bash(head *)" "Bash(tail *)" "Bash(grep *)" "Bash(wc *)" "Bash(jq *)"
  "Bash(mkdir -p security/out*)" "Bash(mv security/out/*)"
  "Read" "Grep" "Glob" "Write" "Edit" "Agent" "Skill"
)

mkdir -p "${OUT}/runs"
STAMP="$(date +%Y%m%d-%H%M%S)"
LOG="${OUT}/runs/${STAMP}.json"
echo "pentest: 範囲=${*:-全部} 予算=\$${BUDGET} ログ=${LOG}"

cd "$ROOT"
set +e
"$CLAUDE" -p "/pentest $*" \
  --allowedTools "${ALLOWED[@]}" \
  --permission-mode acceptEdits \
  --max-budget-usd "$BUDGET" \
  --output-format json > "$LOG"
code=$?
set -e

if command -v jq >/dev/null; then
  jq -r '"費用: $\(.total_cost_usd // "?")  ターン: \(.num_turns // "?")  結果: \(.subtype // "?")"' "$LOG" || true
fi
if [ -f "${OUT}/report.md" ]; then echo "報告書: ${OUT}/report.md"; fi
# 念のため標的を止める（スキルの最後でも止める）
bash "${ROOT}/security/target.sh" stop >/dev/null 2>&1 || true
exit "$code"

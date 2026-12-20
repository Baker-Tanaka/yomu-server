#!/bin/bash
# code-review-graph（github.com/tirth8205/code-review-graph）を入れて、このリポジトリの索引を作る。
#   - コードの関数・呼び出し・テストの関係を索引（.code-review-graph/。git 管理外）にし、MCP で Claude Code に渡す。
#     使い道は「この変更が何に響くか」（影響の範囲）。使い方は .claude/skills/{review-changes,explore-codebase,debug-issue,refactor-safely}
#   - Claude Code はリポジトリの .mcp.json で `serve --auto-watch` を起動する（ファイルの変更を索引に自動で反映する。git の hook は入れない）
#   - `code-review-graph install` は使わない（CLAUDE.md への追記と git の hook を入れ、ECC の hook と重なるため）
#   - 版は CRG_VERSION で固定。uv（brew install uv）で、索引を作る部品が対応している Python 3.12 に入れる
#
# 使い方: scripts/setup_code_review_graph.sh
set -euo pipefail

CRG_VERSION=2.4.0

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

command -v uv >/dev/null || { echo "uv がありません（brew install uv）" >&2; exit 1; }
uv tool install --python 3.12 "code-review-graph==$CRG_VERSION"
"$HOME/.local/bin/code-review-graph" build
"$HOME/.local/bin/code-review-graph" status
echo "入れました。Claude Code を起動し直し、.mcp.json の code-review-graph を許可してください。"

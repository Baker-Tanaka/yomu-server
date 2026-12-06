# ペネトレーションテスト（/pentest）

Claude Code の複数のサブエージェントで、paper-reader に対するペネトレーションテストを行う仕組みです。
**本番の Mac のサーバー（127.0.0.1:8080）・Ollama（11434）・DB・`.env` には一切触れません。** 標的は試験のたびに立てる別のサーバーで、結果は git 管理外の `security/out/` にだけ置きます。

## 構成

```mermaid
flowchart TD
  U[利用者: /pentest か security/run.sh] --> S[まとめ役: .claude/skills/pentest]
  S -->|1 起動| T[security/target.sh start<br/>127.0.0.1:18080 + 偽の LLM 18089<br/>DB は security/out/target/app.db]
  S -->|2| R[sec-recon<br/>攻撃面の一覧・OpenAPI]
  R --> P{3 並列}
  P --> A[sec-authz<br/>smoke.py + IDOR・セッション]
  P --> I[sec-input<br/>worktree で proptest + SSRF・アップロード]
  P --> C[sec-scanner haiku<br/>static.sh + ZAP]
  P --> L[sec-llm<br/>プロンプトの経路・閉じ込め]
  P --> V[sec-code-review<br/>Bash なし]
  A & I & C & L & V -->|1 件 1 ファイル| F[(security/out/findings/)]
  F -->|4 場所だけを渡す| Q[sec-verifier<br/>独立に再現]
  Q --> F
  F -->|5| REP[security/out/report.md]
  S -->|6| X[security/target.sh stop]
  G[[scope_guard.py<br/>PreToolUse フック]] -. すべての道具の呼び出しを検査 .- S & R & A & I & C & L & V & Q
```

| ファイル | 役割 |
|---|---|
| `security/target.sh start\|stop\|status` | 標的を立てる・止める。`.env` を読まない（`env -i` と `PAPER_READER_NO_DOTENV=1`）、DB は `security/out/target/`、Issue 実装機能は無効、外への取得は届かないプロキシ（127.0.0.1:9）と `ALLOWED_HOSTS=pentest.invalid` で止める |
| `security/mock_llm.py` | OpenAI 互換の偽の LLM（標準ライブラリだけ）。受け取ったプロンプトを `security/out/target/mock_llm.log` に書く |
| `security/scripts/smoke.py` | 全 API × 未ログイン・一般・管理者の認可の表、利用者の分離、既知の弱点の回帰（標準ライブラリだけ、127.0.0.1 だけ） |
| `security/scripts/static.sh` | cargo audit・cargo deny・OSV・gitleaks・semgrep・PDF.js の確認。無い道具は飛ばして入れ方を出す（`--offline` でネットを使わない） |
| `security/scripts/osv_check.py` | Cargo.lock と pdfjs-dist を OSV（api.osv.dev）に問い合わせる |
| `security/zap/plan.yaml`・`security/scripts/zap.sh` | OWASP ZAP の Automation Framework（Docker）。画面が canvas なので、クロールでなく OpenAPI から要求を作る |
| `security/hooks/scope_guard.py` | 範囲の外の操作を止める PreToolUse フック（テスト: `security/hooks/test_scope_guard.py`） |
| `security/FINDINGS.md` | findings の書き方（frontmatter: id・title・severity・category・location・status） |
| `.claude/agents/sec-*.md` | 担当のサブエージェント（7 つ）。どれも /pentest の中でだけ使う |
| `.claude/skills/pentest/SKILL.md` | 手順（`disable-model-invocation: true` なので、利用者が打ったときだけ動く） |
| `security/run.sh` | ヘッドレス（`claude -p "/pentest"`）で流す |

## 道具の選び方

| 道具 | 使うか | 理由 |
|---|---|---|
| アプリに合わせた認可の試験（smoke.py・sec-authz） | ◎ | 一番の危険は「他人のデータに届く」こと。汎用の道具は利用者ごとの絞り込みを知らない。全ルートを main.rs から読み、表に無いルートがあれば失敗する |
| エージェントの試験とコードレビュー（sec-*） | ◎ | 共有キャッシュ・共有公開・LLM の経路など、このアプリ固有の筋を読める |
| proptest（validate_url・sanitize・proxy_images） | ◎ | SSRF と XSS の要の純粋な関数。性質（https・許可ホストだけ、script が残らない、冪等）で大量に試せる |
| cargo audit・cargo deny（OSV） | ◎ | 依存の既知の脆弱性。道具が無くても osv_check.py で同じ OSV を引ける |
| OWASP ZAP（Automation Framework・OpenAPI） | ○ | 一般的な Web の弱点（ヘッダー・エラー・注入）を広く。Docker が要り、25 分ほどかかる |
| Semgrep・gitleaks | ○ | 危ない書き方・秘密の混入。誤検知が多いので sec-scanner がふるう |
| promptfoo | ○（本物の LLM が要る） | LLM がだまされるかは偽の LLM では試せない。本番とは別の Ollama を立てて試すときに使う（このしくみでは動かさない） |
| nuclei・sqlmap・nmap・TLS の検査 | × | 既知の CVE の型・SQL 注入（sqlx のバインド）・ポート（127.0.0.1 だけ）・TLS（tailscale serve の担当）は、このアプリでは効き目が薄い |

## 範囲の守り方

3 つの層で守ります。どれか 1 つが破れても本番に届かないようにしています。

1. **標的が別物**: ポート 18080・別の DB・別の静的ファイル、`.env` を読まない、秘密は空、外へは出られない。target.sh は本番の場所（`~/Library/Application Support/paper-reader`）の中では動かず、ポートが使われていれば止まる
2. **フック（scope_guard.py）**: スキルと全担当の frontmatter の `hooks` で、すべての道具の呼び出しの前に動く。止めたら終了コード 2（`onFailure: block` で、フック自体が落ちても止める。中の例外も 2 にする）
   - 通信: 127.0.0.1・localhost 以外（例外は api.osv.dev と、ZAP の Docker から標的への host.docker.internal:18080）と、ポート 8080・11434
   - 場所: 本番の DB・`.env`・インストール先（APP_HOME）・`~/.ssh` などの秘密の場所。security/out の外の `*.db`
   - コマンド: `git push`・`commit` など git の書き換え、`launchctl`・`sudo`・`ssh`・`kill`・`claude`・`open`、deploy/ と本番向けのスクリプト
   - 書き込み: `security/out/` と worktree（`.claude/worktrees/`）と一時領域の外へ書く Write・Edit・リダイレクト・cp・mv・rm など
   - WebFetch・WebSearch・MCP の道具
3. **許可**: run.sh は `--allowedTools` で道具を絞り、`--max-budget-usd` で費用の上限を付ける

フックは「うっかり」と「読んだ文章にだまされた」操作を止めるためのものです。Bash を許す以上、完全な檻ではありません
（例: `python3 security/...` の中身はフックからは見えない）。そのため 1 の層で、標的そのものが本番の資源を持たないようにしています。

## 準備

```bash
# 必須: Rust（cargo）・python3。標的は cargo build で作る
# あるとよい道具（無ければ飛ばす）
cargo install cargo-audit --locked
cargo install cargo-deny --locked
brew install gitleaks semgrep
# ZAP（Docker。Rancher Desktop など）
docker pull ghcr.io/zaproxy/zaproxy:stable
```

- ui-review の `scripts/ui_server.py` も 18080 を使います。同時には動かせません（target.sh が止まります）
- 確かめるだけなら、エージェントを使わずに手で流せます:

```bash
security/target.sh start
python3 security/scripts/smoke.py          # 全項目が通れば終了コード 0
bash security/scripts/static.sh             # --offline でネットを使わない
python3 security/hooks/test_scope_guard.py
security/target.sh stop
```

## 流し方

```bash
# 対話: Claude Code で
/pentest                 # 全部
/pentest authz llm       # 範囲を絞る（authz / input / static / llm / review）

# ヘッドレス
security/run.sh
PENTEST_BUDGET_USD=5 security/run.sh review
```

結果:

- `security/out/report.md` … 報告書（confirmed・needs-human・false-positive の表）
- `security/out/findings/*.md` … 1 件 1 ファイル（書き方は `security/FINDINGS.md`）
- `security/out/smoke/`・`static/`・`zap/`・`recon/`・`input/` … 各担当の出力、`runs/` … ヘッドレスの記録

**直すのは人が決めます。** /pentest は直しません。前回の findings は次の実行の初めに `security/out/archive/` へ移します。

## 費用の目安

実際の費用は、ヘッドレスなら `security/out/runs/*.json` の `total_cost_usd` で確かめてください。下は目安です。

| 範囲 | 担当 | 目安 |
|---|---|---|
| `review` | recon・code-review・verifier | 数 US$ |
| `authz` | recon・authz・verifier | 数 US$ |
| `static` | recon・scanner（haiku）・verifier | 1 US$ 前後（ZAP 自体は無料。時間がかかる） |
| 全部 | 7 担当 | 10〜20 US$ 程度。run.sh の既定の上限は 15 US$ |

- 一番効くのは findings の数（sec-verifier が 1 件ずつ再現する）と、担当がコードを読む量です
- smoke.py・static.sh は LLM を使わないので、毎回の確認はこちらを手で流すのが安上がりです

## agent teams（実験的）との違い

| | サブエージェント（このしくみ） | agent teams（`CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS=1`） |
|---|---|---|
| 担当どうしのやり取り | しない。まとめ役が結果を受け取り、findings のファイルで受け渡す | 仲間どうしでメッセージを送り合える |
| ヘッドレス（`-p`） | 動く（run.sh） | 対話の中だけ |
| 範囲の守り | 担当ごとの frontmatter の `hooks`・`tools`・`isolation` | 仲間の設定は共通になりやすい |
| 検証の独立性 | sec-verifier に要約を渡さないので、思い込みを引き継がない | やり取りの中で結論がそろいやすい |
| 費用 | 担当の数だけ | 仲間が常駐し、やり取りの分だけ多い |

/pentest の担当は互いの結果を待つ必要が少なく（recon のあとは独立）、検証は独立させたいので、サブエージェントを選んでいます。
1 つの穴を複数の担当で深掘りしたい（authz と llm が共有キャッシュを一緒に調べる など）ときは、agent teams を対話で試す価値があります。

## わかっている限界

- LLM がだまされるか（プロンプトインジェクションの成否）は偽の LLM では確かめない。sec-llm は経路と、だまされたときの被害の大きさを調べる
- 外部取得（arXiv など）・リダイレクトの実際の振る舞いは、外へ出られないので確かめない（URL の検証で止まるかだけ）
- 単語帳のランキングは辞書が無いので、付箋は一覧の API が無いので、smoke.py の利用者の分離では見ない
- Issue 実装機能・tailscale serve・launchd は標的では無効か無いので、コードを読むだけ

# UI レビュー（マルチエージェント）

UI の変更を、本番とは別のサーバーとヘッドレスブラウザ（Edge または Chrome）で変更前後を撮って確かめます。
Claude Code では `/ui-review`（[.claude/skills/ui-review](../.claude/skills/ui-review/SKILL.md)）で、仕事を 3 つのエージェントに分けます。

| エージェント | モデル | すること |
|---|---|---|
| [ui-capture](../.claude/agents/ui-capture.md) | haiku | サーバーの起動・撮影・DOM の点検・前後の差分の切り出し。画像は見ない |
| [ui-code-reviewer](../.claude/agents/ui-code-reviewer.md) | sonnet | `ui_lint.py` と UI のコードの差分を読む（撮影と並行して動く） |
| [ui-visual-reviewer](../.claude/agents/ui-visual-reviewer.md) | sonnet | 撮影係が選んだ画像（主に変わった所の切り出し）だけを見る |

まとめ役（呼び出したセッション）は画像もビルドの出力も読まず、3 つの要点だけをまとめます。

## トークンを減らす仕組み（scripts/）

すべて標準ライブラリ（と macOS の `sips`）だけで動きます。pip で入れるものはありません。

| スクリプト | すること | 減らすもの |
|---|---|---|
| `ui_server.py` | `target/ui-review/` に本番の DB のスナップショットを取り、そのコピーでサーバーを 18080（作業ツリー）・18081（`--ref main` を git worktree でビルド）に起動。管理者のセッションはコピーの DB に直接作る | ビルドの長い出力は log にだけ書き、失敗したときだけ末尾 40 行を出す |
| `ui_snap.py` | CDP でブラウザを操作し、シナリオ（JSON）どおりに撮る。撮る前に DB をスナップショットへ戻す（前の操作の跡で差が出ないように） | 見る用は幅 960 までの JPEG。DOM の点検（はみ出し・コントラスト・小さい文字・名前の無いボタン・小さいタップ領域・図の読み込み失敗）と console・HTTP のエラーを、問題のある項目だけ report.md に書く |
| `ui_diff.py` | 前後の PNG を画素で比べ、変わった範囲（16px の升目をまとめた矩形）だけを before / after の組で切り出す | 変わっていない画面は見せない。変わった所だけの小さい画像になる（例: ラベル 1 つの変更なら 128x72） |
| `ui_lint.py` | main からの差分で足した行だけを点検: 英語だけの文言、egui のフォントで描けない文字（□ になる）、theme.rs 以外での色の直書き、11 未満の文字、スマホではみ出す固定幅、wasm での unwrap | コードを広く読まずに、機械で分かることを先に拾う |

シナリオの書き方は `scripts/ui_snap.py` の先頭にあります。
egui のボタン・入力欄は、座標の代わりに役割と名前でも操作できます（`a11y_click`・`a11y_type`・`a11y_key`・`a11y_wait`・`a11y_outline`）。
画面を `?a11y=1` で開くと、egui の AccessKit の木を `window.__egui_a11y` に出します（[vendor/egui-web-skills](../vendor/egui-web-skills)。git submodule。使い方は `.claude/skills/egui-web-testing`）。
自前で描いた押せる部品は、`response.widget_info(...)` で役割と名前を付けてください（付けないと `Unknown` になり、名前で押せません）。
検索欄など DOM の `<input>` を重ねた入力欄は木に入らないので、ふつうのセレクターで操作します。既定は [scripts/ui_scenarios/basic.json](../scripts/ui_scenarios/basic.json)（ライブラリ・論文を開く・語の選択・文の選択を desktop と mobile で）。
ビューは desktop（1440×900）・laptop（1280×720）・mobile（390×844）と、iPhone 15 の Safari の縦の表示域に合わせた iphone15（393×659。ツールバーとアドレスバーを除いた高さ）。

## 手で使う

```sh
python3 scripts/ui_server.py start --build          # 作業ツリー → 127.0.0.1:18080
python3 scripts/ui_server.py start --ref main       # 比較元 → 18081（初回だけビルド、以後は差分だけ）
python3 scripts/ui_snap.py scripts/ui_scenarios/basic.json --port 18081 --label before
python3 scripts/ui_snap.py scripts/ui_scenarios/basic.json --label after --themes light,dark
python3 scripts/ui_diff.py                          # target/ui-review/diff/report.md
python3 scripts/ui_lint.py                          # main からの差分の点検（--all で全体）
python3 scripts/ui_server.py stop --all
```

- 本番（8080・`~/Library/Application Support/paper-reader`）には書きません。コピーの DB で動かし、GitHub・Web 検索・dev 機能の秘密は空にして起動します。
  LLM（Ollama）と arXiv への取得は本番と同じものを使います（キャッシュに無い論文は取りに行きます）
- 本番のデータを取り直すときは `start --refresh-db`。比較元の worktree とビルドを消すときは `ui_server.py clean`
- egui の画面の中は DOM に無いので、DOM の点検は論文のペインと周りの部品だけです。パネルの中は画像で見ます
- モバイルは幅 390・deviceScaleFactor 1（2 だと egui の canvas が崩れて描かれる）・タッチのエミュレーション
- 撮影の Python は自分の許可で動くので、エージェントが使うたびに確認が出ます。出さないようにするなら、
  `.claude/settings.local.json` の `permissions.allow` に `Bash(python3 scripts/ui_server.py:*)` などを足してください

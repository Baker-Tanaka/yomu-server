# TDD 記録: AccessKit のスキル（egui-web-skills）と code-review-graph

- 元の計画: なし（利用者の依頼「AccessKit を使えるか調査し、使えればスキルにし、OSS にできるよう git submodule で管理」「code-review-graph を入れて」から、この実行の中で決めた）
- ブランチ: `egui-a11y-skill`（Yomu）、`vendor/egui-web-skills` の `main`（別リポジトリ。submodule）

## 利用者の流れ

- 開発者・AI エージェントとして、egui の画面のボタンや入力欄を、座標ではなく役割と名前で押し・打ち・確かめたい（画面の配置が変わってもテストが壊れないように）
- egui で Web アプリを作る人として、同じ仕組みとスキルを OSS として使いたい
- 開発者として、大きな変更の影響の範囲を code-review-graph の索引で調べたい（別の Mac でも同じ準備ができるように）

## 調べたこと

- eframe 0.38 の web は AccessKit の更新を捨てる（`accesskit_update: _, // not currently implemented`）。egui 本体は `ctx.enable_accesskit()` で毎フレーム木全体を作る
- `egui::Plugin` の `output_hook` で木を受け取り、`input_hook` で `Event::AccessKitActionRequest` を差し込める。egui は Click（`clicked()` が真になる）・Focus・ScrollIntoView を自分で処理する
- 位置は egui の point（CSS px = point × zoom）。ID は u64 のハッシュなので JS では文字列にする（2^53 を超えると崩れる）
- 文字の入力は、Focus → 全選択（command + A）→ `Event::Text` をフレームを分けて送る

## 実行の記録

| 段階 | コマンド | 結果 |
|---|---|---|
| bridge（木の写し・問い合わせ・命令・実際の egui での押下と入力） | `cargo test`（vendor/egui-web-skills） | `ok. 16 passed` |
| テストが効いているかの確認（命令を input に渡す行を一時的に外す） | 同上 | `click_check_and_type_change_the_app_state ... FAILED`（戻して 16 passed） |
| RED（ラベルの文字を名前に・TextRun を外す・押せない文字は押せる親を押す） | 同上 | `the_tree_is_copied_... FAILED`、`clicking_text_presses_the_nearest_clickable_ancestor FAILED` |
| GREEN | 同上 | `ok. 17 passed` |
| RED（ボタン・タブの選択は toggled で来る。実際の Yomu で見つけた） | 同上 | `a_toggled_button_or_tab_reads_as_selected ... FAILED` |
| GREEN | 同上 | `ok. 18 passed`。clippy（ネイティブ・wasm32）も通過 |
| RED（パスワード欄に入力できない。本番のログイン画面で見つけた） | 同上 | `type_works_on_password_and_other_input_fields ... FAILED` |
| GREEN | 同上 | `ok. 19 passed` |
| RED（Yomu: `?a11y=1` の判定） | `cargo test -p paper-reader-shared a11y` | コンパイルの RED（`a11y_requested` が無い） |
| GREEN | 同上 | `ok. 1 passed` |
| 全体 | `cargo test --workspace --exclude paper-reader-web` | 519 passed（前は 518） |
| 静的検査 | `cargo fmt --all --check`、clippy（ネイティブ・wasm32）、`python3 scripts/ui_lint.py` | すべて通過、ui_lint の指摘 0 件 |

本番とは別のサーバー（18080。本番の DB の写し）とヘッドレスの Edge で確かめたこと:

| 対象 | 確かめたこと |
|---|---|
| `tools/egui_a11y.py outline` | Yomu の画面の木が読めた。サイドバーの項目が `Unknown`（自前で描いた部品に名前が無い）、検索欄は DOM の `<input>` なので木に無い、と分かった → theme.rs などで直した |
| `tools/egui_a11y.py run` | 名前だけで「マイライブラリ」→（選ばれていることを確認）→「論文グラフ」→「系統図」が出るのを待つ →「AI から取り込む」→ 置き文字「3D プリンター」の欄に「脚ロボットの調査」を入力（値とフォーカスを確認）。10 手順すべて成功し、プロンプトに入力が反映された画面を撮った |
| `scripts/ui_snap.py` の `a11y_*` | `a11y_click` で論文グラフ → 系統図、`a11y_type` で入力。報告の問題 0 件 |
| code-review-graph | `.mcp.json` の起動の仕方で MCP の initialize・tools/list（30 個）・`get_impact_radius_tool`（theme.rs → 30 ファイル）が応答した。`detect-changes --base main` も動いた |

## テストで守っていること

| # | 守ること | テスト | 種類 | 結果 |
|---|---|---|---|---|
| 1 | 木を根から順に写し、親・深さ・状態（無効・フォーカス・チェック）を持つ。根から届かない節も落とさない | `snapshot::tests::the_tree_is_copied_in_order_*` | unit | PASS |
| 2 | 位置は CSS px、ID は JSON で文字列（2^53 超でも崩れない） | `snapshot::tests::rects_are_in_css_pixels_and_ids_are_strings_in_json` | unit | PASS |
| 3 | 問い合わせ（役割・名前・値・置き文字・ID・何番目）は大文字小文字を区別しない。知らない項目は断る | `snapshot::tests::queries_*`・`unknown_query_fields_are_rejected` | unit | PASS |
| 4 | 該当なし・複数該当は、候補つきの理由を返す | `snapshot::tests::ambiguous_and_missing_queries_explain_themselves` | unit | PASS |
| 5 | ボタン・タブの選択（toggled）は selected として読める。チェックボックスは checked のまま | `snapshot::tests::a_toggled_button_or_tab_reads_as_selected` | unit | PASS |
| 6 | 押す・入力・キーの命令（入力は TextInput・PasswordInput など *Input の欄）。無効・押せない・テキスト欄でない・長すぎる文字は断る。押せない文字は押せる親を押す | `command::tests::*` | unit | PASS |
| 7 | 実際の egui の Context で、名前で押すとカウンタが増え、チェックが入り、文字が入りフォーカスが付く | `bridge::tests::click_check_and_type_change_the_app_state` | integration | PASS |
| 8 | 断った命令は何も積まない。積める数に上限がある | `bridge::tests::refused_commands_queue_nothing`・`the_queue_is_bounded` | integration | PASS |
| 9 | Yomu が木を出すのは URL に `a11y=1` があるときだけ | `share::tests::the_a11y_bridge_is_asked_for_only_by_a11y_1` | unit | PASS |

## 安全の確認

- 木を出すのは `?a11y=1` のとき（同じタブの sessionStorage で読み直しでも続く）だけ。ふだんの利用者には木を作らず、速さも変わらない
- 出すのは画面に見えている文字と状態だけで、新しい API・権限・外への通信は無い（同じページの JS から読める）。命令は egui のふつうの入力の道を通り、積める数（256）と文字の長さ（10,000 字）に上限がある
- code-review-graph の索引（.code-review-graph/）は git 管理外。`.mcp.json` にはこの Mac の絶対パスを書かない（`$HOME` から起動）。`install` は使わず、CLAUDE.md と git の hook は変えない
- submodule の URL（github.com/Baker-Tanaka/egui-web-skills）はまだ作っていない。公開する（リポジトリを作って push する）までは、このリポジトリを clone しても submodule は取れない

## カバレッジと残り

- カバレッジは測っていない（CLAUDE.md の方針で 80% は目標にしない）
- 確かめていないこと:
  - スマホの幅（タップ）と、ドラッグ・ホバー・複数の指（命令にまだ無い。必要なら `pointer_click` か座標で）
  - 論文の本文（DOM）と PDF のペイン（別の egui。今は窓口を付けていない）
  - code-review-graph の `--auto-watch` を長く動かしたときの重さ

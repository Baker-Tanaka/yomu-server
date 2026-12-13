# TDD の記録: Issue #78（ツリーの表示改善と名称の整理）

- 依頼: 「選択した論文以外をグレーアウト」「ツリーを PNG で保存」「『ツリー』と『今読んでいる論文のツリー』の呼び名を分ける」
- 計画: この作業の中で決めた（*.plan.md は無し）
- 解釈（記録）:
  - 2 つのツリーは、論文ライブラリの保存する親子の木（#以前から）と、読み進めた道すじ（#72・保存しない）を指すと読んだ
  - グレーアウトは、論文ツリーで「◎ 選ぶ」を押した論文と、その祖先・子孫（枝）を残してほかを薄くする（兄弟や別の木を薄くする）。
    選んだ論文だけを残すと親子のつながりが読めなくなるため。道すじは「いま読んでいる論文」を強調する既存の表示のまま
  - PNG は両方の木で保存できる（画面のテーマによらず白地。選んでいれば薄くした図）

## 利用者の流れ

- 論文ツリーで 1 本を選び、関係する親子だけを見て、その図を PNG で保存してメモや発表に貼る
- 🌿 の読み進めた道すじを PNG で保存する
- 画面・説明書で「🌳 論文ツリー（保存する）」と「🌿 読み進めた道すじ（保存しない）」の呼び名が混ざらない

## 単体テスト（crates/shared/src/tree_image.rs。行の組み立てと枝の判定。描くのは web の Canvas 2D）

RED: 関数を `todo!()` にしてテストを先に書き、`cargo test -p paper-reader-shared tree_image` → 0 passed / 9 failed（not yet implemented）
GREEN: 実装後、同じコマンドで 9 passed / 0 failed

| # | 守ること | テスト | 種類 | 結果 |
|---|---|---|---|---|
| 1 | 枝は自分・祖先・子孫だけ（兄弟・別の木は入らない） | `branch_of_contains_self_ancestors_and_descendants_only` | unit | PASS |
| 2 | 親子が輪になっていても止まる | `branch_of_survives_a_cycle` | unit | PASS |
| 3 | 知らない ID の枝は自分だけ | `branch_of_unknown_id_is_just_itself` | unit | PASS |
| 4 | 選んでいなければ何も薄くせず、ツリーの順・深さで並ぶ | `library_lines_without_focus_dims_nothing` | unit | PASS |
| 5 | 選ぶと枝の外だけ薄く、選んだ論文だけ強調 | `library_lines_with_focus_dims_outside_the_branch` | unit | PASS |
| 6 | 外した論文を選んだままでも、何も薄くしない | `library_lines_with_stale_focus_dims_nothing` | unit | PASS |
| 7 | 道すじは ● いま／📎 引用からの印と深さを保つ | `trail_lines_marks_current_and_citation_branches` | unit | PASS |
| 8 | 題名は文字数（バイトでない）で切る | `clip_title_counts_chars_not_bytes` | unit | PASS |
| 9 | ファイル名は種類と日付の .png | `file_name_is_safe_and_dated` | unit | PASS |

## 画面の確認（scripts/ui_server.py・ui_snap.py。本番 DB のコピーに論文ツリーを 4 本足して撮影）

| # | RED（main: 18081） | GREEN（変更後: 18080） |
|---|---|---|
| 1 | `m78-before/tree`: 見出し・サイドバーとも「ツリー」、選ぶ・PNG のボタンが無い | `m78-after/tree`: 「🌳 論文ツリー」、説明に「🌿 読み進めた道すじは保存しない別のもの」、「◎ 選ぶ」「🖼 PNG で保存」 |
| 2 | 選ぶ機能が無い | `m78-after/focus`: 2 段目を選ぶと青い枠、兄弟と別の木が薄くなり、上に「✕ やめる」 |
| 3 | PNG が無い | `m78-after/png`: 保存の a 要素を横取りして確認。`paper-tree-2026-12-14.png`（1152×616、data:image/png）。選んだ論文が青、枝の外が薄い |
| 4 | 🌿 のメニューに保存が無い | `m78-trail/trail-menu`・`trail-png`: 「🖼 PNG で保存」→ `reading-trail-2026-12-14.png`（● いまの論文が青） |
| 5 | — | `m78-m/tree`・`focus`（iPhone 15 の 393×659）: 切り替えは「論文ツリー 5」、選ぶと別の木だけ薄くなる |

## 自動の確認

- `cargo test --workspace --exclude paper-reader-web` → 345 passed / 0 failed
- `cargo fmt --all --check`・`cargo clippy --workspace --exclude paper-reader-web --all-targets -- -D warnings`・
  `cargo clippy -p paper-reader-web -p paper-reader-pdf-worker --target wasm32-unknown-unknown -- -D warnings` → 0 件
- `python3 scripts/ui_lint.py` → 指摘 0 件

## 抜けていること

- 実機の iPhone（Safari）での PNG の保存は確かめていない。data URL の a 要素（download 属性）で保存させるので、
  iOS では画像が開き、長押しで「写真に保存」になる場合がある
- 選んだ状態（◎）は保存しない（ページを開き直すと消える）
- PNG は 300 本まで描き、残りは「…ほか N 本」。Safari の canvas の上限に合わせて、大きいときは解像度を下げる
- 自動サーチ論文は PNG に入れない（論文ツリーに入れた論文だけ）

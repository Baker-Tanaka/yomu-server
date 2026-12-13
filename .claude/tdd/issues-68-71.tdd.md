# TDD の記録: Issue #68・#69・#70・#71

- 計画: `/ecc:tdd-workflow` の中で、Issue 本文と利用者の回答（#68 は「その論文 1 本を結果に出す」、#70 は「画面の端に固定＋左右の設定＋共通ヘッダー」）から決めた
- テストの実行: `cargo test -p paper-reader-shared` / `cargo test -p paper-reader-pdf-worker` / `cargo test --workspace --exclude paper-reader-web`（web は wasm 専用のため、純粋な計算は shared に置いてテストする）
- 画面の確認: `scripts/ui_server.py`（本番 DB のコピー）＋ `scripts/ui_snap.py`（ヘッドレス Edge）

## 利用者の流れ

- #68 論文ライブラリの「論文を探す」に arXiv の URL を入れたら、その論文が結果に出て、読む・後で読む・ツリーに足すができる
- #69 Issue のアカウントを登録するとき、権限を埋めた作成ページを開き、コピーしたトークンを 1 回の操作で登録できる
- #70 PC で、アイコンバーが画面の端に固定され（左右を選べる）、読む画面とライブラリで共通のヘッダーがある
- #71 論文（HTML・PDF）の図を押すと拡大して見られ、HTML の論文の文字を大きくできる

## 作業と証跡

| Issue | テスト | RED（実装前） | GREEN |
|---|---|---|---|
| #68 | `library::tests::arxiv_ids_from_urls_and_ids`・`non_arxiv_inputs_have_no_id` | `cannot find function arxiv_id_in_input`（コンパイルで失敗） | 2 passed |
| #68 | `library::tests::prompts_are_classified` | `cannot find function classify_prompt` / `PromptKind` | 7 passed（library） |
| #69 | `issue::tests::github_token_page_*`・`gitlab_token_page_*`・`query_values_are_percent_encoded` | `cannot find function token_create_url` | 10 passed（issue） |
| #70・#71 | `chrome::tests::*`（左右・ヘッダーに出すもの・文字の大きさの段階） | 4 failed（`todo!()` で panic） | 4 passed |
| #71 | `zoom::tests::zoom_at_*`・`fit_scale_*`・`crop_pixels_*`、`pdf_text::tests::image_at_*` | 4 failed（`todo!()`） | 8 passed |
| #71 | `engine::tests::extracts_image_boxes_in_page_points`（Worker） | `mismatched types`（text が画像の枠を返していない） | 6 passed（worker） |
| #71 | `pdf_text::tests::nearby_shapes_merge_*`・`thin_rules_are_not_figures`・`chained_shapes_merge_transitively` | 3 failed（`todo!()`） | 12 passed（pdf_text） |
| #71（レビュー後） | `pdf_text::tests::small_groups_of_shapes_are_not_figures`（枠だけの箱は図にしない） | `this function takes 3 arguments but 4 arguments were supplied` | 13 passed（pdf_text） |

最後の全体: `cargo test --workspace --exclude paper-reader-web` → 318 passed / 0 failed。fmt・clippy（`-D warnings`、wasm の web と Worker も）・`scripts/ui_lint.py` は 0 件。

## テストで守っていること

| # | 守っていること | テスト | 種類 |
|---|---|---|---|
| 1 | arXiv の abs・pdf・html の URL（版・`.pdf`・`?`・`#` 付きも）と `arXiv:`・ID から版なしの ID を取り出し、ほかのホスト・一覧のページは取り出さない | `library::tests::arxiv_ids_*` | 単体 |
| 2 | bioRxiv などの論文の URL は検索せず開く。文章は AI 検索 | `library::tests::prompts_are_classified` | 単体 |
| 3 | GitHub の作成ページは Issues の書き込み・90 日・送り先の持ち主を埋め、URL は ASCII だけ | `issue::tests::github_token_page_*` | 単体 |
| 4 | GitLab は設定したサーバーの作成ページで api スコープ | `issue::tests::gitlab_token_page_uses_the_configured_server` | 単体 |
| 5 | ヘッダーの論文の道具は読んでいるときだけ。PDF は付箋と文字の大きさを出さない | `chrome::tests::header_shows_paper_tools_only_while_reading` | 単体 |
| 6 | 文字の大きさは 85〜200% の段階で、保存した値は近い段階に寄せる | `chrome::tests::font_scale_*`・`saved_font_scale_*` | 単体 |
| 7 | 拡大ビューアはポインタの下の位置を保ち、上限・下限で止まる | `zoom::tests::zoom_at_keeps_the_point_under_the_pointer` | 単体 |
| 8 | PDF の切り出しはページの外を切り詰め、空なら出さない | `zoom::tests::crop_pixels_clips_to_the_page` | 単体 |
| 9 | Worker はページの画像の枠を点の座標で返す | `engine::tests::extracts_image_boxes_in_page_points` | 単体（hayro を実際に動かす） |
| 10 | 近い図形は 1 つの図にまとめ、離れた細い罫線は図にしない | `pdf_text::tests::*figure*`・`thin_rules_are_not_figures` | 単体 |

## 画面で確かめたこと（ui_snap）

- #68: ライブラリに `https://arxiv.org/abs/2511.14148v1` → AsyncVLA の論文 1 本が結果に出る
- #69: ⚙ →「不具合・要望」に「① トークンを作る ↗」「② 📋 クリップボードから登録」が出る
- #70: ヘッダー（題名・A−/A＋・📌・🔗・LLM）、アイコンバーの左（ライト）・右（ダーク、ライブラリ）、🔗 のメニューが解説ペインの右上に出る
- #71: A＋ 2 回で 130%（17px → 22.1px）。HTML の図のクリックで拡大ビューア（Esc で閉じる）。PDF の 5 ページ目の図 1（ベクター）を押すと 2316×796px で切り出して表示、ホイールで拡大

## 抜けていること

- web クレート（DOM・egui の操作）は wasm 専用で単体テストを置けないため、画面の撮影で確かめた。実機のスマホ・Mac の Safari では未確認
- GitHub の fine-grained token の作成ページの `issues=write` という引数名は資料で確かめられなかった（同じ形の `contents=read` からの推測）。外れていても、ページは開き、権限を手で選べば登録できる
- カバレッジの計測（cargo-llvm-cov）はしていない（CLAUDE.md の方針で 80% は目標にしない）

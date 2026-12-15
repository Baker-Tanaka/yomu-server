# TDD 記録: #93〜#95

- 元の計画: なし（Issue の本文から、この実行の中で利用者の流れを決めた）
- ブランチ: `issue-93-95`

## 利用者の流れ

- #93 利用者として、本文（HTML・PDF）で選んだ所を、Word・PowerPoint・Markdown に引用として貼れる形（引用文と、その所を開くリンク）でコピーしたい。資料からアプリの該当箇所へ直接戻るため
- #94 利用者として、ネット記事をアプリの中の枠ではなく、ブラウザーの新しいタブで開きたい
- #95 利用者として、HTML の arXiv 論文を QR で見せ、別の端末・別の Yomu サーバーでカメラで読んで開きたい

## Issue の解釈（本文があいまいだった所）

- #93: 「追加・見直し」は、今の「読んでいる位置のリンク」（段落・ページ）に選んだ文字（`&q=`。200 文字まで）を足し、
  開いたときにその文字に印を付ける（PDF ではその文字を選ぶ）ことにした。コピーの形は 3 つ（引用文とリンク・Markdown の引用・リンクだけ）。
  入口は 🔗 の「✂ 選んだ所を引用」と、選択のそばのメニューの「🔗 引用」（HTML・PDF の両方）
- #94: アプリの中の枠（web_viewer.rs と CSS）は消し、「↗ 開く」でブラウザーの新しいタブに開く（https の記事の URL だけ。登録のときと同じ確かめ方）
- #95: 「Issue の QR と似た形式」は、論文のリンク（`<origin>/?paper=…`）を 1 枚の QR にすることにした（リンクは短く、分ける必要が無い）。
  iPhone のカメラならそのまま開け、別のサーバーでは「論文」タブの「📷 QR で論文を開く」（Issue の取り込みと同じ読み取りの画面）で読むと、
  リンクから論文の URL を取り出してそのサーバーで開く。arXiv などの論文のページの QR も読む。PDF のリンクはそのサーバーにしか無いので読まない

## 実行の記録

| 段階 | コマンド | 結果 |
|---|---|---|
| RED（shared） | `cargo test -p paper-reader-shared` | `FAILED. 206 passed; 5 failed`（link_quote・citation・paper_from_scan・find_text が todo!、リンクに `q` を入れていない） |
| GREEN（shared） | 同上 | `ok. 211 passed; 0 failed` |
| 全体 | `cargo test --workspace --exclude paper-reader-web` | 4 + 8 + 205 + 211 = 428 passed（前は 423） |
| 静的検査 | `cargo fmt --all --check`、clippy（ネイティブ・wasm32）、`python3 scripts/ui_lint.py` | すべて通過、ui_lint の指摘 0 件（途中でフォントに無い「✓」を消した） |

web クレートは wasm 専用なので、画面は `scripts/ui_snap.py` で main（18081、ad8a94f）と変更後（18080）を撮って比べた。
クリップボードと `window.open` は撮影の中で差し替えて、渡された文字を記録した。

| Issue | シナリオ | 確かめたこと |
|---|---|---|
| #93 | `i93`（HTML） | 選択のそばに「🔗 引用」。押すと `“omni-modal vision-language-action model”`・`— 題名`・`…&b=78&h=43f21bb9&q=omni-modal%20vision-language-action%20model` をコピー。そのリンクを開くと結論の段落へ移り、その文字に 1 つ印（`<mark>`）が付く |
| #93 | `i95`（🔗 のメニュー） | 選んでいると「✂ 選んだ所を引用（リンクつき）」と 3 つのボタン。Markdown は `> 引用文`・`>`・`> — [題名](リンク)` |
| #93 | `i93pdf`・`i93pdf2`（PDF） | `?pdf=…&p=5&q=Overall architecture of OmniVLA-RL` で開くと 5 ページのその文字が選ばれる。PDF の選択のメニューの「🔗 引用」で `…&p=5&q=Methodology` をコピー |
| #94 | `i94`（マイライブラリの記事） | 変更前: 押すとアプリの中の枠（iframe）が開く。変更後: 「↗ 開く」で `window.open(url, "_blank")`、枠は出ない |
| #95 | `i95`・`i95b` | 🔗 の「📱 QR で見せる」で論文のリンクの QR とリンクの文字を出す。「論文」タブに「📷 QR で論文を開く」 |

途中で見つけて直したこと（撮影で気づいた）:

- HTML: 論文を開いたあとに解説ペインを片付ける処理が印を消していたので、片付けたあとに印を付けるようにした（`dom::highlight_shared_quote`）
- PDF: 文字を探す頼みが、PDF の表示ができる前（読み込みは非同期）に届いて捨てられていたので、PDF を開いたあとに頼むようにした

## テストで守っていること

| # | 守ること | テスト | 種類 | 結果 |
|---|---|---|---|---|
| 1 | 論文・PDF のリンクに選んだ文字が入り、記号（& = % 日本語）も壊れずに戻る | `share::tests::quote_round_trips_in_paper_and_pdf_links` | unit | PASS |
| 2 | リンクの文字は空白をまとめて 200 文字まで・位置が無いリンクの引用は使わない | `share::tests::quote_in_links_is_normalized_and_bounded` | unit | PASS |
| 3 | 3 つの引用の形（リンクだけ・Markdown（題名の [ ] は逃がす）・引用文と題名とリンク） | `share::tests::citation_formats` | unit | PASS |
| 4 | QR の文字から論文を取り出す: 別のサーバーのリンクでも論文と位置・論文の URL や ID・論文のサイト以外や PDF のリンクや Issue の QR は開かない | `share::tests::scanned_links_open_the_paper_on_this_server` | unit | PASS |
| 5 | PDF のページの文字から、空白と大文字・小文字の違いを無視して引用の範囲を探す | `pdf_text::tests::find_text_returns_the_glyph_range` | unit | PASS |
| 6 | 前からのリンクの形（`q` の無いもの）はそのまま読める | `share::tests::query_round_trips`・`pdf_query_*`・`parse_rejects_broken_links` | unit | PASS |

## 安全の確認

- リンクの `q` は文字として扱うだけ（本文の文字と比べて印を付ける・PDF の文字から探す）。HTML として入れない。サーバーには送らない（`/api/pdfs/shared` は `q` を使わない）
- QR で読んだ論文は、論文のサイト（arXiv・bioRxiv・medRxiv・ChemRxiv）の URL か、リンクの `paper` の値だけを開く（開くときはサーバーがいつもどおり ALLOWED_HOSTS で確かめる）。
  読み取りは端末の中だけで、外へは送らない
- ネット記事は登録のときと同じ `normalize_article_url`（https だけ）を通ったものだけを新しいタブで開く。アプリの中の iframe は無くなった
- PDF の引用リンクも、今の PDF のリンクと同じくリンクだけの共有として記録する（受け取った人が開けるように）

## カバレッジと残り

- カバレッジは測っていない（CLAUDE.md の方針で 80% は目標にしない）
- 確かめていないこと: 本物の iPhone のカメラで論文の QR を読む操作（ヘッドレスにはカメラが無い。読み取った後の処理は単体テストで、QR の作りと読み取りの道具は #80 と同じ）。
  Word・PowerPoint へ実際に貼った見た目（コピーする文字はプレーンテキスト）

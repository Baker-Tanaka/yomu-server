# TDD 記録: #86〜#92

- 元の計画: なし（Issue の本文から、この実行の中で利用者の流れを決めた）
- ブランチ: `issue-86-92`

## 利用者の流れ

- #86 利用者として、論文のメモを Markdown で書き、簡単なボタンで記号を入れ、見た目を確かめたい。要点を読みやすく残すため
- #87 利用者として、論文を読む画面のキーワード検索を無くしたい。検索は論文ライブラリにまとまっているため
- #88 利用者として、論文検索で LLM を使うかを選びたい。待たずに検索したいとき・LLM を使いたくないときのため
- #89 利用者として、読み進めた道すじの PNG 保存を無くしたい（使わない機能のため）
- #90 利用者として、論文グラフで選んだ論文のほかを灰色にし、複数選び、選んだものだけを PNG にしたい。関係を絞って見せるため
- #91 利用者として、PDF でも HTML の論文と同じく目次と残りの読書時間を見たい
- #92 利用者として、PDF を暗くしても中の写真・図の画像は元の色で見たい

## Issue の解釈（本文があいまいだった所）

- #86: 「簡易エディタ」は書く欄の上のボタン（太字・斜体・見出し・箇条書き・番号・引用・コード・リンク）と「✏ 書く／👁 プレビュー」の切り替えにした。
  メモはほかの人も読むので、表示のリンクは http・https だけ開く（`javascript:` などは開かない）。画像は読み込まない（Issue どおり見送り）
- #87: 「論文表示画面の検索機能」は読む画面の「検索」タブのキーワード検索（arXiv の結果一覧）とした。URL・ID で開く欄・後で読む・PDF は残し、
  タブの名前を「論文」にした。キーワードを入れたら論文ライブラリを開いてその語で探す（引用カードの「題名で探す」・コマンドパレットの検索も同じ）
- #88: 「LLM を使う機能」は論文ライブラリの AI 検索（キーワード作り）・自動サーチ・自動調査とした。設定は ⚙ の「機能」（アカウントに保存、既定はオン）。
  オフなら AI 検索は入力のまま探し、自動サーチは題名で探し、自動調査は使わない（ボタンを隠し、サーバーも 400 で断る）
- #89: 道すじの 🌿 メニューと論文ライブラリの道すじの両方の「🖼 PNG で保存」を消した（使わなくなった行の画像の描き方も消した）
- #90: 点を押すとその点を選び、ほかを灰色にする。Shift／⌘＋クリックか「☑ 複数選ぶ」で足す・外す。「🖼 選んだ N 本を PNG」は選んだ点とそのあいだの線だけを描く
- #91: PDF のしおりは使わず、本文の文字から見出し（番号つき・決まった見出し）を拾い、番号が順に進むものだけを目次にした。残り時間は HTML と同じペースの計算
- #92: 暗くするとき、ページの画像（ラスター）の枠の中は反転しない。線や文字で描いた図（ベクター）は紙と一緒に暗くなる

## 実行の記録

| 段階 | コマンド | 結果 |
|---|---|---|
| RED（shared） | `cargo test -p paper-reader-shared` | `FAILED. 187 passed; 20 failed`（apply_markdown・is_safe_link・note_preview・toggle_pick・picked_edges・pdf_outline・image_pixel_rects・darken_except が todo!、search_llm の既定が false） |
| GREEN（shared） | 同上 | `ok. 207 passed; 0 failed`。途中で 1 件、テストの期待値の数え間違い（語数 7 → 6。記号だけのまとまり「-」「,」「.」を数えていた）を直した。実装の挙動は変えていない |
| RED（pdf-worker） | `cargo test -p paper-reader-pdf-worker` | `FAILED. 6 passed; 2 failed`（render_dark・outline が todo!） |
| GREEN（pdf-worker） | 同上 | `ok. 8 passed` |
| RED（server） | `cargo test -p paper-reader-server -- settings:: library::` | `FAILED. 14 passed; 2 failed`（search_llm_enabled・title_queries が todo!） |
| GREEN（server） | 同上 | `ok. 16 passed` |
| 全体 | `cargo test --workspace --exclude paper-reader-web` | 4 + 8 + 205 + 206 = 423 passed（前は 400。道すじの PNG の行のテスト 1 件は機能ごと消した） |
| 静的検査 | `cargo fmt --all --check`、clippy（ネイティブ・wasm32）、`python3 scripts/ui_lint.py` | すべて通過、ui_lint の指摘 0 件（途中でフォントに無い「❝」を「引用」に直した） |
| 本物の PDF | `PDF_SAMPLE=… cargo test --release -p paper-reader-pdf-worker -- --ignored --nocapture`（16 ページの論文） | 目次 24 項目（ABSTRACT・1〜7 章・2.1〜5.3 節・5.2.1 など・References）・8,865 語を 33 ms |

web クレートは wasm 専用なので、画面は `scripts/ui_snap.py` で main（18081）と変更後（18080）を撮って比べた。

| Issue | シナリオ | 変更前（main） | 変更後 |
|---|---|---|---|
| #86 | `i86`（読んでいる論文のメモ） | 1 つの入力欄だけ | ボタンの行と「✏ 書く／👁 プレビュー」。B で `**太字**` が入り、プレビューで見出し・箇条書き・リンクを描く |
| #87 | `i87`（論文タブ・キーワード） | 「検索」タブに arXiv の結果一覧 | タブは「論文」（後で読む・PDF）。キーワードで「探す」と論文ライブラリが開き、その語で探す |
| #88 | `i88`（⚙ の機能） | 設定なし | 「🔎 論文検索で LLM を使う」。オフにすると API でも `search_llm=false`・queries 400・investigate 400 |
| #89 | `trail`（🌿 メニュー） | 「🖼 PNG で保存」あり | なし |
| #90 | `i90`（論文グラフ） | 選んでもほかは薄くならない | 選んだ点のほかを灰色。「☑ 複数選ぶ」で 2 本選び、PNG は 2 本と線だけ（`paper-graph-selected-….png`） |
| #91 | `i91`・`i92`・`i91m`（PDF） | 目次なし | 「☰ 目次」で章・節、押すと見出しへ移る。PC は右に「残り N 語／約 N 分」、スマホは目次の中（道具の行で重なったので直した） |
| #92 | `i92`（PDF 5 ページを暗く） | 熱分布の図と写真が反転して白っぽい | 図と写真は元の色のまま |

撮影の道具で気づいたこと: CDP の `Input.dispatchKeyEvent` の Enter（keyCode なし）は egui の複数行の欄で改行にならない（main でも同じ）。
keyCode 13 の KeyboardEvent を送ると改行になるので、アプリの不具合ではない。

## テストで守っていること

| # | 守ること | テスト | 種類 | 結果 |
|---|---|---|---|---|
| 1 | 選んだ文字を記号で囲み、囲んだ文字を選んだままにする・選んでいなければ仮の文字を入れて選ぶ | `note::tests::apply_markdown_wraps_*`・`*_inserts_a_placeholder_*`・`*_links_the_selected_text` | unit | PASS |
| 2 | 行の頭の記号は選んだ行すべてに付け、すべてに付いていれば外す・番号は 1 から | `note::tests::apply_markdown_prefixes_every_selected_line`・`*_removes_the_prefix_*` | unit | PASS |
| 3 | 末尾より後ろの選択は末尾にそろえる | `note::tests::apply_markdown_clamps_a_selection_past_the_end` | unit | PASS |
| 4 | メモのリンクは http・https だけ開く（`javascript:`・`data:`・相対は開かない） | `note::tests::only_http_links_are_safe` | unit | PASS |
| 5 | 閉じたメモの頭は Markdown の記号を落とした 1 行目 | `note::tests::note_preview_strips_markdown_marks` | unit | PASS |
| 6 | 論文検索の LLM は既定でオン・古い設定でもオン | `tests::search_llm_is_on_by_default_and_for_old_settings` | unit | PASS |
| 7 | 利用者ごとの設定で LLM を使うか決める | `settings::tests::search_llm_follows_each_users_setting` | integration（SQLite） | PASS |
| 8 | LLM を使わない自動サーチは題名（記号を除く）で探す | `library::tests::title_queries_use_the_title_without_llm` | unit | PASS |
| 9 | 複数選びは足す・外すで、もとの並びを変えない | `paper_graph::tests::toggle_pick_adds_and_removes_keeping_order` | unit | PASS |
| 10 | 選んだ点だけの PNG には、選んだ点どうしの線だけを入れる（ハブとの線は入れない） | `paper_graph::tests::picked_edges_keep_only_lines_between_picked_nodes` | unit | PASS |
| 11 | 暗くするときに画像の枠の中は元の色のまま・枠が無ければ前と同じ | `pdf_render::tests::darken_except_*`・`image_rects_are_scaled_and_clipped_to_the_pixmap` | unit | PASS |
| 12 | 本物の hayro で暗く描いても画像は反転しない | `engine::tests::dark_render_keeps_image_colors` | integration（hayro） | PASS |
| 13 | 見出しの行（番号つき・決まった見出し）を拾い、文・長い行・小さな文字は拾わない | `pdf_outline::tests::finds_*`・`ignores_*` | unit | PASS |
| 14 | 目次は章の番号が順に進むものと、その章の節だけ・同じ決まった見出しは 1 回・200 項目まで | `pdf_outline::tests::outline_*` | unit | PASS |
| 15 | 語数と、読んだ位置までの語数 | `pdf_outline::tests::counts_words_*`・`words_read_*`、`engine::tests::outline_counts_words_and_finds_headings` | unit・integration | PASS |

## 安全の確認

- メモの Markdown は egui_commonmark で描く（HTML として解釈しない・画像は読み込まない）。押されたリンクは描いたあとに `OutputCommand::OpenUrl` を
  確かめ、http・https 以外は捨てる（ほかの人が共有したメモの `javascript:` リンクを開かない）
- 論文検索の LLM のオフは画面だけでなく、サーバーも `/api/library/queries`・`/api/library/investigate` を 400 で断る（利用者の user_id の設定で）
- PDF の目次と語数は Worker の中で数える（外へは送らない）。数えるのは 400 ページまで

## カバレッジと残り

- カバレッジは測っていない（CLAUDE.md の方針で 80% は目標にしない）
- 確かめていないこと: 本物の iPhone での操作（撮影は 390 幅のヘッドレス）。見出しの拾い方は論文の書き方しだいで、番号の無い見出しの論文では目次が少ないことがある

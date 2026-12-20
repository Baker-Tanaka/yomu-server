# PDF の読み方を HTML の論文にそろえる（#112・#113 を含む）

- 元の依頼: 「PDF を読み込むときの動きが、HTML バージョンの方に対して全て対応してない。修正して。あと #112 と #113 の開発もして」
- 計画のファイルは無し（このセッションでコードを読んで、HTML の論文を開く流れ `state::open_paper` と PDF の流れ `state::open_pdf_at` を比べた）

## 解釈したこと

- #112「PDF での付箋機能のサポート」: HTML の付箋（段落の番号と文字の位置）は PDF の文字のレイヤーに無いので、同じ `Bookmark` に
  ページ（block）とページの上端からの位置（offset、点）を入れる。API とテーブルは HTML と共通
- #113「見た論文が PDF 一覧に表示されない」: 本文が PDF の論文（arXiv の HTML 版が無いもの・ChemRxiv・アップロード）を開いても
  見た論文（`paper_visits`）に残らなかった（サーバーは HTML のときだけ `record_visit` していた）。PDF を開いたら見た論文に残し、そこから開けるようにした
  - 題名の「PDF 一覧」は、開いた PDF の一覧（見た論文）のことと解釈した。PDF の一覧そのもの（アップロードした PDF）には前から出ている

## HTML と PDF で違っていたもの

| HTML の論文 | PDF（前） | 今回 |
|---|---|---|
| 付箋（貼る・移る・はがす・開くと付箋へ） | 出さない | ページと位置で貼る。開くと付箋へ移り、ページの左に印 |
| 見た論文に残る・付箋あり・回数 | 残らない | 残る（自分の PDF だけ。消したら見た論文と付箋も消す） |
| 見た論文・ホームの「続きから」から開く | ホームは押せない。見た論文の一覧は URL として開こうとして失敗 | `open_by_id` で自分の PDF から開く |
| 一覧の出どころ「arXiv:<ID>」 | 「arXiv:pdf-2」と出ていた | 「PDF」 |
| 右ペインのタグ・メモ | 出さない | 共有キー（`pdf:<SHA-256>`）に付ける（サーバーは前から対応） |
| 原文 ↗ | 出さない | 論文の URL から開いた PDF なら、その論文のページ |
| 見た論文を読み直す（`papers_stale`） | しない | する |

## RED → GREEN

| # | 守ること | テスト | RED | GREEN |
|---|---|---|---|---|
| 1 | 付箋はページと位置（点、整数に丸める）で保存し、負・NaN はページの頭、ページ 0 は 1 | `crates/shared/src/pdf_bookmark.rs: put_stores_page_and_rounded_position`・`put_clamps_negative_and_non_finite_positions_to_the_page_top` | `todo!` で失敗 | passed |
| 2 | 保存した付箋は同じ位置に戻り、無いページ（別の PDF）なら None | `spot_round_trips_through_a_saved_bookmark`・`spot_on_a_missing_page_is_none` | 同上 | passed |
| 3 | 書き出しはその位置の行の文字（語の間の空白を保つ・80 文字まで）、文字が無ければ「p. 3」 | `snippet_is_the_first_line_at_or_below_the_position`・`snippet_keeps_the_space_between_words`・`snippet_falls_back_to_the_page_number`・`snippet_is_trimmed_to_the_bookmark_limit` | 同上。空白の件は実機で「OmniVLA-RLAPREPRINT」と出たのでテストを足し、`pdf_text::text_of` で組み立てた | 8 passed |
| 4 | PDF でもヘッダーに付箋を出す | `chrome::tests::header_shows_paper_tools_only_while_reading`（期待を変えた） | `bookmark: false` で失敗 | passed |
| 5 | 一覧の出どころは PDF なら「PDF」 | `pdf::tests::labels_pdfs_as_pdf_and_others_by_id` | `todo!` で失敗 | passed |
| 6 | 開いた PDF は見た論文に残り、出どころを保ち、回数を数え、ほかの人には出ない | `crates/server/src/pdfs.rs: opening_a_pdf_records_it_in_visited_papers`・`an_uploaded_pdf_without_a_source_points_at_its_file` | `todo!` で 6 件失敗 | 13 passed |
| 7 | ほかの人の PDF は開けず、記録もしない（404） | `someone_elses_pdf_cannot_be_opened_or_recorded` | 同上 | passed |
| 8 | 開くとその PDF の自分の付箋を返す | `opening_returns_the_pdf_bookmark` | 同上 | passed |
| 9 | PDF を消すと見た論文と付箋も消す | `deleting_a_pdf_removes_its_visit_and_bookmark` | 同上 | passed |
| 10 | 見た論文に残す出どころは ALLOWED_HOSTS の https の論文の URL だけ（http・ほかのホスト・javascript: は捨てる） | `visit_source_keeps_only_allowed_https_paper_urls` | 同上 | passed |

コマンド: `cargo test -p paper-reader-shared -- pdf_bookmark pdf::tests chrome::`、`cargo test -p paper-reader-server pdfs::`

## 実機（テストサーバー 18080・本番 DB の写し・ヘッドレス Edge）

`target/ui-review/scenarios/pdf-parity.json`（git 管理外）:

- 共有キーで PDF の 3 ページを開き、ヘッダーの付箋 →「ここまで読んだ」: ヘッダーが「付箋（貼ってあります）」、
  `/api/papers` に `["pdf-2", true, …]`、`/api/pdfs/2/open` が `{"block":3,"offset":0,"snippet":"OmniVLA-RL A PREPRINT"}`
- 論文ライブラリのホーム →「続きから」の PDF を押す: PDF が開き、3 ページ目の頭に移り（道具の行「3 / 16」）、ページの左に付箋の印。開いた回数が数えられる
  - 最初は「2 / 16」になっていた（位置へ移るときに前のページの下端が見えていた）ので、ページの頭の近くはページへ移るときと同じ位置にした

## 確かめたコマンド

```bash
cargo fmt --check
cargo clippy -p paper-reader-web --target wasm32-unknown-unknown -- -D warnings
cargo clippy --workspace --exclude paper-reader-web --all-targets -- -D warnings
cargo test --workspace --exclude paper-reader-web
python3 scripts/ui_lint.py
```

## しなかったこと・残り

- 引用（[12] など）にカーソルを当てて参考文献を出す（cite_peek）と、数式を押して読み解くのは HTML の構造（リンク・MathML）を使うので、PDF では出していない
  （PDF の文字のレイヤーには参考文献のリンクも数式の構造も無い）。PDF では語・文の選択で解説する
- 文字の大きさの段階は HTML だけ（PDF は道具の行の拡大縮小）
- スマホの付箋は、PC と同じ `bookmark_menu` を使う（今回はスマホの撮影はしていない）

## 追記: 選択のメニューを HTML と PDF で同じにする

- 依頼: 「HTML 版と PDF で、右クリックしたときのポップアップの表示が違う。デザインを共通化して」
- 前: HTML は DOM の `#selection-menu`（濃い角丸・解説する／付箋／コピー／引用／発音／検索）、PDF は egui の白いカード（解説する／コピー／引用）。
  PDF は右クリックで何もしなかった
- 今: PDF でも同じ `#selection-menu` を出す（`selection_menu::show_pdf`・`place_pdf`。位置は pdf_ui.rs の `sync_menu` が選んだ範囲の枠を CSS px にして渡し、
  スクロール・拡大縮小で枠が変わったときだけ DOM に触る）。右クリックは HTML（ブラウザーが語を選ぶ）と同じく、その語を選んで（選択の中ならそのまま）メニューを出す。
  egui のメニューと、それだけが使っていた `Shortcut::Quote` は消した

| # | 守ること | テスト | RED | GREEN |
|---|---|---|---|---|
| 11 | メニューを寄せる枠は選んだ文字すべてを囲む（逆向き・行をまたぐ・範囲の外は丸める・文字が無ければ None） | `pdf_text::tests::bounds_cover_every_glyph_in_the_range_across_lines`・`bounds_clamp_to_the_glyphs_and_are_none_when_empty` | `todo!` で失敗 | passed |
| 12 | 右クリックは選択の中ならその選択のまま、外ならその語 | `right_click_inside_the_selection_keeps_it`・`right_click_outside_the_selection_picks_the_word` | 同上 | passed |

実機（テストサーバー・ヘッドレス Edge、`target/ui-review/scenarios/pdf-menu.json`、ライト・ダーク）: ドラッグで選ぶと `#selection-menu` が選択の上に出て（付箋・コピー・引用・発音・検索。
文は「選んだらすぐ解説」で解説するを隠すのも HTML と同じ）、何もない所を押すと閉じ、右クリックで語を選んで「解説する」から出る。ホイールでスクロールするとメニューが選択に付いて動く

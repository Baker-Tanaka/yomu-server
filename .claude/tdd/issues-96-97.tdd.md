# TDD 記録: #96・#97

- 元の計画: なし（Issue の本文から、この実行の中で利用者の流れを決めた）
- ブランチ: `issue-96-97`

## 利用者の流れ

- #96 利用者として、論文の情報（ID・題名・著者と自分のタグ・メモ）を QR にして、別の Yomu のアプリで読み取って写したい（Issue の QR と同じように）
- #97 利用者として、生成 AI が調べた論文を、どの AI がどんな調べもので入れたかの消えない印つきで Yomu に取り込みたい。
  Claude Code からは直接、ほかの生成 AI からは決まった形の JSON（PDF を添えるなら ZIP）で。生成 AI に形を守らせるプロンプトは画面に出したい

## Issue の解釈（本文があいまいだった所）

- #96: #95 の「論文のリンクの QR」をやめ、論文の情報そのものを Issue と同じ運び方（`YOMUP1:<ID>:<番号>/<枚数>:<中身>`。メモが長ければ何枚にも分ける）で QR にした。
  受け取る側は「論文」タブの「📷 QR で論文を開く」で読み、「📥 QR で受け取った論文」のカードから、マイライブラリに登録（タグは足す・メモはまだ無いときだけ自分だけのメモとして入れる）か、開くだけかを選ぶ。
  論文のページやリンクの QR も、今までどおり読んだらそのまま開く
- #97:
  - Claude Code との連携は、利用者ごとの「連携トークン」（DB にはハッシュだけ・中身は作ったときだけ見せる・`/api/import` にしか使えない・1 人 5 個まで）にした。
    Claude Code には環境変数 `YOMU_IMPORT_TOKEN` に入れてもらい、渡すプロンプトにはトークンの中身を書かない（curl で `/api/import` に送らせる）
  - ファイルの取り込みは、JSON か、`manifest.json` と PDF の ZIP。論文は arXiv などの ID でマイライブラリへ、ID の無いものは ZIP の PDF を自分の PDF へ
  - 「消えないタグ」は、タグ（`paper_tags`）とは別の `paper_origins`（AI・調べもの・時刻）にした。タグの編集では消えず、タグの欄の上に「✨ AI・調べもの」として出す
    （ロボットの絵文字は埋め込みのフォントに無いので ✨ にした）。利用者を消したときは一緒に消す
  - 画面は論文ライブラリの「✨ AI から取り込む」（探すの群）

## 実行の記録

| 段階 | コマンド | 結果 |
|---|---|---|
| 整理（Issue の QR の運び方を頭ごとに使えるようにした） | `cargo test -p paper-reader-shared issue_qr` | `ok. 11 passed`（前と同じテストのまま。中の数を見るテスト 1 件は、見る先を内側の組み立てに変えた） |
| RED（shared） | `cargo test -p paper-reader-shared` | `FAILED. 212 passed; 9 failed`（paper_packet・ai_import が todo!） |
| GREEN（shared） | 同上 | `ok. 221 passed` |
| RED（server） | `cargo test -p paper-reader-server -- ai_import::` | `FAILED. 0 passed; 7 failed`（トークン・ZIP・取り込みが todo!） |
| GREEN（server） | 同上 | `ok. 7 passed` |
| 撮影で見つけた不具合の RED/GREEN | `cargo test -p paper-reader-server -- auth::` | 連携トークンが本物でも 401 だった（ログインの確かめは `/api` の nest の中で動き、パスが `/import` で届く）。`is_import` を足してテスト（`only_the_import_path_accepts_tokens`）を書き、`ok. 11 passed` |
| 全体 | `cargo test --workspace --exclude paper-reader-web` | 4 + 8 + 213 + 221 = 446 passed（前は 428） |
| 静的検査 | `cargo fmt --all --check`、clippy（ネイティブ・wasm32）、`python3 scripts/ui_lint.py` | すべて通過、ui_lint の指摘 0 件 |

画面と API は本番とは別のサーバー（18080）で確かめた。

| Issue | 確かめたこと |
|---|---|
| #97 | 「✨ AI から取り込む」のページ（ファイルから・Claude Code と連携、トークンの一覧と消す、Claude Code 用のプロンプト）。 |
| #97 | 画面で作った連携トークンで `curl -H "Authorization: Bearer …" /api/import` に JSON を送ると `imported: 2`（読めない ID の 1 件は理由つきで断る）。違うトークンは 401、同じトークンでも `/api/my-library` は 401 |
| #97 | `manifest.json` と PDF の ZIP を送ると PDF が自分の PDF に入り（`pdf:<共有キー>`）、無いファイルは理由つきで断る。ZIP の中の `../evil.pdf` は読まない |
| #97 | マイライブラリに「✨ Claude Code・3D プリンターの技術調査」の印がタグとは別に出て、タグは足されている |
| #96 | 🔗 の「📱 QR で見せる」でタグとメモつきの論文の QR を出す。その画面のスクリーンショットを rqrr（アプリと同じ読み取り）で読み、`PaperAssembler` に入れると、ID・題名・タグ・メモがそろって戻った |

## テストで守っていること

| # | 守ること | テスト | 種類 | 結果 |
|---|---|---|---|---|
| 1 | 論文の QR は小分けにしても組み立て直せ、タグは整え、同じ QR は二度取り込まない | `paper_packet::tests::paper_round_trips_through_qr_chunks` | unit | PASS |
| 2 | Issue の QR と論文の QR は混ざらない（リンクの QR も論文の QR とは見なさない） | `paper_packet::tests::issue_codes_are_not_papers_and_vice_versa` | unit | PASS |
| 3 | 運ぶ論文の ID（版・URL はそろえる、PDF・ほかのサイトは断る）・題名・著者・タグ・メモ（表示の向きを変える文字は断る）を確かめる | `paper_packet::tests::packets_are_checked` | unit | PASS |
| 4 | 書き換えた QR は壊れているとして取り込まない | `paper_packet::tests::a_tampered_paper_is_corrupt` | unit | PASS |
| 5 | 取り込みの JSON を整え（AI・調べもの・ID・タグ・メモ）、論文ごとに誤りを返す・全体の誤り（空・長すぎ・制御文字・101 件以上） | `ai_import::tests::manifest_*`・`bad_papers_are_reported_one_by_one` | unit | PASS |
| 6 | ZIP の PDF 名はフォルダを含まない `.pdf` だけ | `ai_import::tests::pdf_names_must_be_plain_files` | unit | PASS |
| 7 | プロンプトに形・AI・調べもの・`/api/import`・環境変数名を書き、トークンの中身は書かない | `ai_import::tests::prompts_spell_out_the_format_and_never_the_token` | unit | PASS |
| 8 | 連携トークンはハッシュだけを置き、使った時刻を残し、本人だけが消せる・1 人 5 個まで | `ai_import::tests::tokens_are_*` | integration（SQLite） | PASS |
| 9 | `Authorization: Bearer` は連携トークンの形のものだけ読む・トークンが効くのは `/import` だけ | `ai_import::tests::bearer_tokens_are_read_only_in_our_shape`・`auth::tests::only_the_import_path_accepts_tokens` | unit | PASS |
| 10 | 取り込みは論文をマイライブラリに入れ、タグは足し、前からのメモは残し、経緯を残す。タグを外しても経緯は消えない。ほかの人には入らない | `ai_import::tests::import_adds_papers_merges_tags_keeps_notes_and_records_origin` | integration | PASS |
| 11 | ZIP の PDF は自分の PDF になり、無いファイル・PDF でないものは断る | `ai_import::tests::pdfs_from_the_zip_become_own_pdfs` | integration | PASS |
| 12 | ZIP から manifest.json とフォルダの外の PDF だけを読み、1 つ・合計の大きさの上限（展開した量で数える）を守る | `ai_import::tests::zip_*` | unit | PASS |
| 13 | Issue の QR の運び方はそのまま（整理の前後で同じテスト） | `issue_qr::tests::*`（11 件） | unit | PASS |

## 安全の確認

- 連携トークンは 32 バイトの乱数（`yomu_` + base64url）。DB には SHA-256 のハッシュだけを置き、中身は作った応答でだけ返す（画面も離れたら消す）。
  トークンで通るのは `/api/import` だけで、ほかの API は 401（ブラウザーは Bearer を勝手に付けないので CSRF にならない）
- Claude Code に渡すプロンプトにはトークンを書かず、環境変数から読ませる（会話の記録に残さないため）
- ZIP は本文 200 MB・中のファイル 120 個・展開して合計 300 MB・PDF 1 つは PDF_MAX_MB まで。書いてある大きさは信じず読んだ量で数える。
  フォルダの中のファイル（`../` を含む）と PDF 以外は読まない。PDF は中身の頭を確かめ、保存領域の上限（PDF_STORE_MAX_MB）も守る
- 取り込む文字はタグ・メモ・題名の今の決まり（長さ・制御文字・表示の向きを変える文字）で確かめる。メモは自分だけのメモとして入れる（共有しない）
- QR で受け取った論文は、arXiv などこのアプリで開ける ID だけを受け付け、組み立てたあとに ID（ハッシュ）を確かめる

## カバレッジと残り

- カバレッジは測っていない（CLAUDE.md の方針で 80% は目標にしない）
- 確かめていないこと:
  - 本物の iPhone のカメラで論文の QR を読み、「受け取った論文」のカードから登録する操作（ヘッドレスにはカメラが無い。QR の読み取りと組み立ては上のとおりスクリーンショットで確かめ、登録は今ある API を順に呼ぶだけ）
  - 本物の Claude Code に Claude Code 用のプロンプトを渡して登録させること（同じ curl を手で送って確かめた）
  - 画面のファイル選択からの取り込み（ヘッドレスではファイルを選べないので、同じ `/api/import` を curl で確かめた）

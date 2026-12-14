# TDD の記録: Issue #80（Issue の保存先を DB にし、QR で別の Yomu サーバーへ運んで送る）

- 依頼: Issue の保存先を DB にする設定。保存した Issue を別の Yomu サーバーの Web アプリから QR で読み取って取り込み、GitHub・GitLab に送る。
  Issue は適切に小分けにして出力する
- 決めたこと（利用者に確認）:
  - 「設定で選べるようにする」: 管理者の ⚙ に「DB に保存」を足し、既定は今までどおり保存しない。CLAUDE.md の「フィードバックはサーバーの DB に保存しない」を
    「既定では保存しない。管理者が選んだときだけ保存する」に直した
  - 「QR を小分けにする。スキャン側も連続で取り込めるようにして、二重認識を防ぐ。QR のスキャンは iPhone が前提」
- 計画: この作業の中で決めた（*.plan.md は無し）

## 設計

- QR の文字列: `YOMU1:<ID 8 桁>:<番号>/<枚数>:<中身>`。中身は Issue（題名・本文・ラベル）の JSON を base64url にして 300 文字ずつ（60 枚まで）。
  ID は JSON の FNV-1a（32 ビット）で、組み立てたあとに照合する（shared/issue_qr.rs、純粋な関数）
- 読み取りは `Assembler`: 同じ枚は数えない（Duplicate）、取り込んだ ID はもう取り込まない（AlreadyImported）、ほかの QR は無視（NotOurs）、
  ハッシュ違い・壊れた JSON・長すぎるものは Corrupt。読みかけは 4 件まで
- 書き出し: 💬 の下の「このサーバーに保存した Issue」→「📤 QR で書き出す」で、QR を 1.2 秒ごとに切り替える（◀ ▶ も）。qrcode（誤り訂正 M）
- 取り込み: 💬 の「📷 QR から取り込む」でカメラ（背面）を開き、0.2 秒ごとに映像を幅 640 に縮めて rqrr で読む（端末の中だけ）。
  そろったら止めて内容を見せ、「GitHub に送る」で `POST /api/issues/import`（押した利用者のアカウントで作る。本文に QR で運んだことを書き添える）
- サーバー: `issue_store`（設定）・`stored_issues`（上限 1,000 件）。一覧はログイン中の全員、削除は本人と管理者。取り込みもフィードバックと同じ 5 秒の間隔

## 単体テスト

RED:
- `cargo test -p paper-reader-shared issue_qr` → 0 passed / 9 failed（関数は `todo!()`）
- `cargo test -p paper-reader-server stored_issues` → 0 passed / 5 failed（`todo!()`）

GREEN:
- `cargo test -p paper-reader-shared issue_qr` → 11 passed（読み戻しと読みかけの上限を足した）
- `cargo test -p paper-reader-server stored_issues` → 5 passed

（途中で 1 件、テストの前提の誤り（JSON の分を数えず 4 枚と決めていた）を直した。振る舞いは変えていない）

| # | 守ること | テスト | 種類 | 結果 |
|---|---|---|---|---|
| 1 | base64url が 0〜69 バイトで往復し、`+` `=`・余る長さを断る | `issue_qr::base64url_round_trips_all_lengths` | unit | PASS |
| 2 | 小分けの QR に ID・番号・枚数が入り、逆順に読んでも組み立てられる | `chunks_carry_id_index_and_total_and_reassemble` | unit | PASS |
| 3 | 同じ QR を読んでも数えず、取り込んだ Issue は二度取り込まない | `duplicate_scans_are_not_counted` | unit | PASS |
| 4 | ほかの QR・壊れた形は無視 | `foreign_or_broken_codes_are_ignored` | unit | PASS |
| 5 | 中身を差し替えた QR は Corrupt | `tampered_content_is_reported_as_corrupt` | unit | PASS |
| 6 | 同じ ID で枚数が違えば読み直す | `a_different_total_for_the_same_id_restarts_that_issue` | unit | PASS |
| 7 | 題名・本文・ラベルの長さ・空・制御文字を確かめる | `packets_are_validated` | unit | PASS |
| 8 | 60 枚を超えるものは書き出さない | `too_many_chunks_are_refused` | unit | PASS |
| 9 | ID は FNV-1a の 8 桁 | `packet_id_is_eight_hex_digits` | unit | PASS |
| 10 | **作った QR（誤り訂正 M）を画像にして rqrr で読み戻し、2 回ずつ読んでも組み立てられる** | `generated_qr_codes_read_back_and_reassemble` | unit | PASS |
| 11 | 読みかけは 4 件まで | `pending_issues_are_capped` | unit | PASS |
| 12 | 保存の設定は既定でオフ、切り替えられる | `stored_issues::store_setting_defaults_off_and_can_be_switched` | DB | PASS |
| 13 | 新しい順・書いた人・ラベル・自分のもの | `issues_are_listed_newest_first_with_author_and_labels` | DB | PASS |
| 14 | 上限で止める | `insert_stops_at_the_limit` | DB | PASS |
| 15 | 消せるのは本人と管理者だけ | `only_the_author_or_an_admin_can_delete` | DB | PASS |
| 16 | 運んだ Issue の本文に出どころを書き添える | `imported_body_notes_where_it_came_from` | unit | PASS |

## 画面の確認（ui_server.py・ui_snap.py。本番 DB のコピーで「DB に保存」をオンにし、Issue を 1 件保存して撮影）

| # | 確かめたこと | 撮影 |
|---|---|---|
| 1 | `PUT /api/issue-tracker`（store_db）→ 200、`POST /api/feedback` → `{"number":1,"url":""}`（DB に保存） | `m80/panel` の eval |
| 2 | 💬 の頭が「このサーバーの DB に保存します」、下に「📷 QR から取り込む」と「このサーバーに保存した Issue」（#1・書いた人・ラベル・本文・書き出す・消す） | `m80/panel` |
| 3 | 「📤 QR で書き出す」で 1 / 11 枚の QR、1.3 秒後に 3 / 11 枚へ自動で切り替わる | `m80/qr`・`qr-next` |
| 4 | 「📷 QR から取り込む」でカメラの画面が開き、ヘッドレスでは「カメラの使用が許可されませんでした」と出る。✕ で閉じる | `m80/scan` |
| 5 | iPhone 15（393×659）で 💬 の下の一覧と、QR の画面が画面の幅に収まる（直す前は右端に付いていた） | `m80-m/panel-scrolled`・`qr` |

## 自動の確認

- `cargo test --workspace --exclude paper-reader-web` → 374 passed / 0 failed
- fmt・clippy（server・shared と wasm）→ 0 件、`python3 scripts/ui_lint.py` → 0 件
- 足した crate: qrcode 0.15（MIT/Apache-2.0）、rqrr 0.11（MIT/Apache-2.0 と ISC。g2p・lru が入る）。どちらも既定の機能を切り、画像の crate は入れない

## 抜けていること

- 実機の iPhone のカメラで、画面の QR を読む流れは確かめていない（ヘッドレスではカメラを使えない）。読み戻しは単体テスト 10 で、
  画面と同じ作り方の QR を rqrr が読めることまで確かめた
- 日本語の本文は UTF-8 で 3 バイトなので、1,000 文字ほどで 11 枚になる。枚数を減らす圧縮は入れていない
- 取り込んだ Issue を、取り込んだ側でも DB に保存する（送らずに置いておく）ことはできない。送り先に送るだけ

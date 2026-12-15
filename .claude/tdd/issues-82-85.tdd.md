# TDD 記録: #82〜#85

- 元の計画: なし（Issue の本文から、この実行の中で利用者の流れを決めた）
- ブランチ: `issue-82-85`

## 利用者の流れ

- #82 利用者として、「後で読む」と「見た論文」の一覧から論文をマイライブラリに登録したい。検索し直さずに整理するため
- #83 管理者として、利用者ごとのアクセス数と DB の使用量を 1 つの画面で見たい。使われ方と容量を把握するため
- #84 利用者として、論文にタグとは別のメモを書き、選べばほかの人と共有したい。読んだ要点を残し、仲間に伝えるため
- #85 利用者として、読み進めた道すじを図で見たい。どこから枝分かれしたか一目で分かるようにするため

## Issue の解釈（本文があいまいだった所）

- #82: 「閲覧した論文」は論文ライブラリと履歴タブの「見た論文」とした。後で読むは論文ライブラリと検索タブの両方に出る（同じ一覧の部品）
- #83: 「アクセス数」はログイン中の API の要求の数とし、アプリを開いた回数（`/api/auth/me`）も別に数える。日は日本時間で区切る。
  要求のたびに DB には書かず、メモリにためて 60 秒ごとにまとめて書く。画面は ⚙ の「📊 ダッシュボード」（管理者だけに出す）
- #84: 「共有」はログインしている全員に見せること（共有公開と同じ範囲）とした。直す・消すのは本人だけ。鍵はタグと同じ形
- #85: 道すじを線路の図にした（深さごとの線路、開いた順の番号の丸、親から子への曲線、引用からの枝は点線）

## 実行の記録

| 段階 | コマンド | 結果 |
|---|---|---|
| RED（shared） | `cargo test -p paper-reader-shared` | `FAILED. 173 passed; 14 failed`（contains・normalize_note・day_of・day_label・summarize・rail_rows が todo!） |
| GREEN（shared） | 同上 | `ok. 187 passed; 0 failed`（途中で 1 件、テストの準備の誤り（C から back すると B に戻る）を直した。実装の挙動は変えていない） |
| RED（server） | `cargo test -p paper-reader-server -- notes:: dashboard::` | `FAILED. 0 passed; 12 failed`（DB の関数が todo!） |
| GREEN（server） | 同上 | `ok. 12 passed; 0 failed`。dbstat でテーブルのバイト数が取れることもテストで確かめた |
| 全体 | `cargo test --workspace --exclude paper-reader-web` | 4 + 6 + 203 + 187 = 400 passed（前は 374） |
| 静的検査 | `cargo fmt --all --check`、clippy（ネイティブ・wasm32）、`python3 scripts/ui_lint.py` | すべて通過、ui_lint の指摘 0 件 |

web クレートは wasm 専用なので、画面は `scripts/ui_snap.py` で main（18081）と変更後（18080）を撮って比べた。

| Issue | シナリオ | 変更前（main） | 変更後 |
|---|---|---|---|
| #82 | `i82`（見た論文・後で読む） | 「読む」「全員に公開」「論文グラフに追加」だけ | 各カードに「⭐ マイライブラリ」 |
| #84 | `i84`・`i84b`（読んでいる論文） | メモの欄なし | 「📝 共有メモ 1」→ 開くと hanako の共有メモ。書いて「共有する」で保存すると「自分のメモ・共有中」。API でも `mine.shared = true` を確認 |
| #85 | `i85`（🌿 のメニュー） | ○・↳・📎 と字下げの文字だけ | 番号の丸と線路（1 の緑の根から 2・3 へ曲線、今の 3 は塗りと輪） |
| #83 | `i83`（PC）・`i83m`（スマホ） | ⚙ にダッシュボードなし | 利用者ごとの棒つきの表・DB の大きさとテーブルの棒。スマホでは表がはみ出したので、狭い画面では 1 人ずつのまとまりにした |

## テストで守っていること

| # | 守ること | テスト | 種類 | 結果 |
|---|---|---|---|---|
| 1 | マイライブラリにあるかを版の有無に関係なく判定する | `mylib::tests::contains_matches_versioned_and_bare_ids` | unit | PASS |
| 2 | メモの改行を LF にそろえ末尾の空白を落とす・空なら空 | `note::tests::normalize_note_*`（5 件） | unit | PASS |
| 3 | 制御文字と表示の向きを変える文字（U+202E など）を断る | `note::tests::normalize_note_rejects_control_characters` | unit | PASS |
| 4 | メモは 4,000 文字まで（文字数で数える） | `note::tests::normalize_note_limits_length_in_characters` | unit | PASS |
| 5 | 日本時間の 0 時で日を区切る・日付の表示（うるう年も） | `dashboard::tests::day_*` | unit | PASS |
| 6 | 今日・7 日・30 日・合計の集計と、直近 30 日の多い順（同じなら名前順） | `dashboard::tests::summarize_*`（3 件） | unit | PASS |
| 7 | 道すじの各行が親の行を指し、親は必ず上にある | `trail::tests::rail_rows_*`（3 件） | unit | PASS |
| 8 | 自分だけのメモはほかの人に見えない・共有したメモは全員に新しい順で見える | `notes::tests::private_notes_are_hidden_from_others`・`shared_notes_are_visible_to_others_newest_first` | integration（SQLite） | PASS |
| 9 | 共有をやめると見えなくなる・消すのは自分のメモだけ | `notes::tests::unsharing_hides_the_note_again`・`delete_removes_only_own_note` | integration | PASS |
| 10 | 件数の上限は新しいメモだけを止め、書き換えはできる・共有メモの一覧は 50 件まで | `notes::tests::limit_*`・`shared_list_is_capped` | integration | PASS |
| 11 | アクセス数は利用者・日ごとにまとまり、取り出すと空になる | `dashboard::tests::counter_groups_by_user_and_day_and_empties_on_take` | unit | PASS |
| 12 | 書くたびに数を足し、400 日より古い日は消す | `dashboard::tests::flush_*` | integration | PASS |
| 13 | ダッシュボードの集計と、テーブルごとの行数・バイト数（大きい順、sqlx の表は出さない） | `dashboard::tests::load_*`・`storage_*` | integration | PASS |

## 安全の確認

- `/api/dashboard` は `require_admin` で管理者だけが使える。画面も管理者にだけ出す
- メモは書いた人の `user_id` で読み書きを絞る。共有したメモで見えるのは利用者名・本文・日時だけ
- メモの鍵は `valid_tag_key` で確かめる。本文は egui の文字として描くので HTML として解釈されない
- 利用者を消すと `paper_notes`・`user_access` も消す（`PERSONAL_TABLES`）
- テーブルごとの数はテーブル名を `sqlite_master` から取り、外からの値は SQL に入らない

## カバレッジと残り

- カバレッジは測っていない（CLAUDE.md の方針で 80% は目標にしない）
- 確かめていないこと: 本物の iPhone での操作（撮影は 390 幅のヘッドレス）。アクセス数は本番に入れた時点から数え始める（それ以前の分は無い）

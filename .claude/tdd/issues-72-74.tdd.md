# TDD の記録: Issue #72・#73・#74

- 計画: `/ecc:tdd-workflow` の中で、Issue 本文と利用者の回答から決めた
  - #72: 開いた論文はすべて今の論文の枝にする／ツリー画面には（保存せず）重ねて見せる
  - #73: 新しい「マイライブラリ」一覧を作り、説明つきのタグで探せるようにする
  - #74: 図の拡大ビューアを画面の上に出し、下で論文を読めるようにする
- テストの実行: `cargo test -p paper-reader-shared` / `cargo test -p paper-reader-server my_library` / `cargo test --workspace --exclude paper-reader-web`
- 画面の確認: `scripts/ui_server.py`（本番 DB のコピー）＋ `scripts/ui_snap.py`（ヘッドレス Edge）

## 利用者の流れ

- #72 リンクなどで別の論文に移っても「←」で元の論文に戻れ、戻った先から読み進めると枝が増える。木はツリー画面でも見られ、引用から読み進めたことが分かる
- #73 共有しなくても論文をマイライブラリに登録し、タグ（前に使ったものが候補に出る。説明つき）を付け、タグで探すと説明と論文が読みやすく並ぶ
- #74 図を拡大しても、下で論文を読み続けられる

## 作業と証跡

| Issue | テスト | RED（実装前） | GREEN |
|---|---|---|---|
| #74 | `zoom::tests::viewer_layout_defaults_to_docked`・`dock_height_is_kept_in_range` | 2 failed（`todo!()`） | 9 passed（zoom） |
| #72 | `trail::tests::*`（枝の伸び方・戻って別の枝・重複しない・移動・版を除いた比較） | 5 failed（`todo!()`） | 5 passed |
| #73 | `mylib::tests::*`（タグの整え方・重複と上限・候補の順・タグの絞り込み） | 4 failed（`todo!()`） | 5 passed |
| #73 | `my_library::tests::items_are_per_user_newest_first_and_limited`・`tags_replace_count_and_stay_per_user`・`tag_keys_are_validated`（DB はメモリの SQLite にマイグレーションを流す） | 3 failed（`todo!()`） | 1 failed → 修正 → 3 passed |

#73 の DB のテストは、1 回目の GREEN で「同じ秒に登録し直すと一番上に来ない」ことで失敗した（`left: ["1111.00002", "1111.00001"]`）。
登録の時刻を、それまでの最大の時刻より必ず後にするよう直して通した。

レビュー（rust-reviewer）の指摘を直すときも、先にテストを足して RED（`cancel_pending` が無い・`set_tags`/`set_note` の上限の引数が無いでコンパイルが通らない）を確かめてから直した:
`trail::tests::cancelled_jump_does_not_capture_a_later_open`、`my_library::tests::tagged_items_and_notes_are_capped`・`notes_match_tags_case_insensitively_beyond_ascii` → GREEN（trail 6、my_library 5）。

最後の全体: `cargo test --workspace --exclude paper-reader-web` → 336 passed / 0 failed。fmt・clippy（`-D warnings`、wasm の web と Worker も）・`scripts/ui_lint.py` は 0 件。

## テストで守っていること

| # | 守っていること | テスト | 種類 |
|---|---|---|---|
| 1 | 拡大ビューアは既定で上に出し、高さは 25〜80% に収める（数でなければ 50%） | `zoom::tests::viewer_layout_*`・`dock_height_*` | 単体 |
| 2 | 開いた論文は今の論文の子になり、戻ってから開くと兄弟の枝になる | `trail::tests::opening_*`・`back_then_open_*` | 単体 |
| 3 | 今の論文や同じ親の同じ論文を開き直しても枝は増えない | `trail::tests::reopening_does_not_duplicate` | 単体 |
| 4 | 木の中を移っても枝は増えず、向かう途中で別の論文が開いたら今の論文の枝にする | `trail::tests::jumping_*` | 単体 |
| 5 | ツリーの論文との照合は版を除いて行い、引用から開いたかも分かる | `trail::tests::visited_compares_without_versions` | 単体 |
| 6 | タグは前後の空白・# を落として空白をまとめ、空・長すぎ・制御文字は断る。大文字・小文字の違いは同じタグ | `mylib::tests::tags_are_normalized`・`tag_lists_*` | 単体 |
| 7 | タグの候補は前方一致を先に、付けた数の多い順。付けたものは出さない | `mylib::tests::suggestions_prefer_prefix_then_count` | 単体 |
| 8 | マイライブラリは利用者ごと・新しい順・上限あり（登録済みの更新は上限に関係なくできる） | `my_library::tests::items_are_per_user_newest_first_and_limited` | DB |
| 9 | タグは置き換え・数え・利用者ごと。説明だけのタグも出し、空の説明は消す | `my_library::tests::tags_replace_count_and_stay_per_user` | DB |
| 10 | タグを付けるキーは論文の ID か `pdf:<64 桁の 16 進>` だけ | `my_library::tests::tag_keys_are_validated` | 単体 |
| 11 | 開けなかった論文へ向かっていた印は捨て、あとで同じ論文を開いても枝として足す | `trail::tests::cancelled_jump_does_not_capture_a_later_open` | 単体 |
| 12 | タグを付けた論文（5,000）・タグの説明（1,000）に上限。付け直し・外す・説明の書き直しはできる | `my_library::tests::tagged_items_and_notes_are_capped` | DB |
| 13 | タグの説明は ASCII 以外も大文字・小文字を区別せずタグに対応する（École / école / ÉCOLE は 1 つ） | `my_library::tests::notes_match_tags_case_insensitively_beyond_ascii` | DB |
| 14 | 新しい API はログインが要り、ほかの利用者のマイライブラリ・タグは見えない | `security/scripts/smoke.py`（認可の表と分離の確認に追加） | 結合（未実行） |

## 画面で確かめたこと（ui_snap）

- #74: 図のクリックで、ビューアが画面の上の帯に出て、下で論文が読める
- #72: A → B を開くとヘッダーに「←」「🌿 2」、「←」で A に戻り（根では「←」が消える）、C を開くと A の 2 本目の枝。🌿 のメニューとツリー画面の「👣 この作業で読み進めた道すじ（3 本）」に木、ツリーの論文に 👣
- #73: 共有された論文の「🏷 タグを付ける」で「VLA、ロボット、」→ 2 つのタグ、保存、「⭐ マイライブラリ」で登録（サイドバーの件数 1）。「🏷 タグで探す」で #VLA を選ぶと説明のカードと論文が出て、「📝 説明を書く」で書いた説明がカードに出る

## レビューで直した画面の側（撮影とコードで確認）

- マイライブラリの読み込みに失敗したら 10 秒は読み直さない（毎フレーム要求を出し続けない）
- タグの保存は応答を待ってから編集を閉じる（失敗したら入力を残し、理由を出す）。古い応答で新しい表示を上書きしない
- 論文を開けなかったら「引用から」の印を次の論文に持ち越さない
- 登録・タグの付け替え・説明は 1 つのトランザクションで数えて書く（同時の要求で上限を超えない）

## 抜けていること

- web クレートは wasm 専用で単体テストを置けないため、画面の撮影で確かめた。実機のスマホ・Mac の Safari は未確認
- 撮影では、egui の入力欄に送った Enter が届かなかった（区切りは「、」と「＋ 追加」で確かめた）。実際のブラウザの Enter は未確認
- 引用カード（📎）から開く流れは、撮影では試していない（引用カードの「この論文を開く」が印を付けることはコードで確認）
- `security/scripts/smoke.py` の追加分は、この作業では流していない

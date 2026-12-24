# 非同期の応答の取り違え（開く論文・付箋）

- 論文・PDF を開く要求は `Shared::open_seq` の 1 つの番号を共通に使い、応答は最新の番号のものだけを反映する
- 付箋は `Optimistic`（戻す先は「直前の画面の値」ではなく「サーバーにあると分かっている値」）で持つ

## RED → GREEN

`cargo test -p paper-reader-shared -- request::`（中身が空の実装で 8 件失敗・1 件成功 → 9 件とも成功）

| 守ること | テスト |
|---|---|
| 最後に始めた要求だけが最新 | `only_the_last_request_is_latest` |
| 失敗したら保存済みの値に戻す | `a_failed_edit_goes_back_to_the_saved_value` |
| 古い失敗は新しい操作を巻き戻さない | `an_old_failure_does_not_undo_a_newer_edit` |
| 続けて失敗しても、保存できていない途中の値に戻さない | `when_both_edits_fail_…` |
| 後の操作が失敗したあとで先の操作が保存できたら、それを出す | `the_first_edit_saved_after_…` |
| 遅れた成功は戻す先だけを変え、画面は変えない。さらに古い成功は無視 | `a_late_success_…`・`a_success_older_…` |
| 前の論文の応答は無視 | `answers_for_the_previous_paper_are_ignored` |
| 値に Default が無くても未読込から始まる | `load_starts_unloaded_…` |

## 確かめていないこと

web は wasm 専用で単体テストが無い。state.rs・pdf_app.rs のつなぎは clippy とコードの読み直しだけで、ブラウザで応答を遅らせた確認はしていない

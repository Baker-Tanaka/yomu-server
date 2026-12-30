# 動作確認の報告（中 11 件・低 22 件）への対応

- 元の依頼: 本番の動作確認の報告書（yomu-check-report.md）の「すべて修正および対応して」

| 守ること | テスト | RED | GREEN |
|---|---|---|---|
| 450万と 4.5 million、12 と twelve を同じ数とみる | `shared/src/passage.rs` | コンパイルできない | passed |
| まとめて書かれた作業を 12 秒までに縮める・止めた作業を仕上がりと呼ばない・外の AI の知らせが消える | `shared/src/agent_run_tests.rs` | 同上 | passed |
| 根拠の番号が、その文の論文の抜粋を指す | `shared/src/sheaf_chat.rs` | 同上 | passed |
| 系統図の線が、間の箱の後ろを通らない | `shared/src/lineage.rs` | 同上 | passed |
| 自分で書いたマスでも、合わない引用を知らせる・引用の TeX を読める字にする | `shared/src/sheaf_body_tests.rs`・`note.rs` | 同上 | passed |
| ページの画像だけの HTML を読めないとみなす・著者を手元から探す | `server/src/sanitize.rs`・`biblio.rs` | 同上 | passed |
| 直しは、変わった値だけ・頼まれた列だけ | `server/src/agent_local.rs` | 同上 | passed |

実機（テストサーバー、Edge）: PDF のドラッグ、画像だけの論文が PDF で開く、開けない URL、元の位置へ戻る、パレットの単語帳、系統図の線、直しの依頼（本物のローカル LLM）。

画面で見ていないもの（コードと型の点検だけ）: 利用者を替えたときの「最近の単語」、隅の知らせの ✕ と時間、メモの数式、図の呼び名、論文グラフの題名、新着の失敗の文、「渡したもの」の折り返し。

# 動作確認レポート 2 件の指摘と、Issue #121・#122

- 元の依頼: 別の PC の Claude による動作確認の結果（Sheaf / WebMCP と全 UI の 2 つ）の不具合を直し、Issue #122・#121 を解決する
- 計画のファイルは無し（方針は会話で伝えてから実装）

## RED → GREEN

| 守ること | テスト | RED | GREEN |
|---|---|---|---|
| 利用者が書いた欄は既定で上書きしない・社外秘の本文で照合しない・戻すと Sheaf とマイライブラリがそろう・AI に伏せたことを伝える・単位つきの数 | `sheaf_body_tests.rs`・`sheaf_draft_tests.rs`・`agent_tools_tests.rs` | コンパイルできない | passed |
| 社外秘の文書を Issue に添付しない・外した記事のタグを出さない | `feedback.rs`・`my_library.rs` | コンパイルできない | passed |
| 形容詞の語尾の訳・取り込みエラーの日本語・残り時間の下限・論文グラフの著者・見えない文字 | `pos.rs`・`ai_import.rs`・`reading.rs`・`library.rs`・`passages.rs` | 失敗 | passed |
| 送り返す会話の範囲・数式の切り出し・見出しの「対訳」・会話の順 | `passage.rs`・`chrome.rs`・`ask.rs` | コンパイルできない | passed |
| 指した段落の訳は 1 回だけ作る・長さの上限 | `translation.rs` | コンパイルできない | passed |

コマンド: `cargo test -p paper-reader-shared -p paper-reader-server`、`node --test scripts/js_tests/`

## 画面で確かめたこと（テストサーバー、ヘッドレス Edge）

- 対訳: 段落にカーソルを合わせると訳が出る。スマホ幅・ダークではタップで出る
- 質問・図: 図の一覧から選ぶ → 説明 → 続けて質問
- 用語集の 3 つの欄が別々に入力できる

## 確かめていないこと

- Sheaf の指摘の直しは、画面では撮り直していない（サーバーと共有のテストまで）
- カバレッジは測っていない（CLAUDE.md で目標にしていない）

# TDD の記録: Issue #79（マイライブラリにネット記事を登録して表示する）

- 依頼: マイライブラリにネット記事を登録し、そのまま表示する。検索は URL だけで十分
- 決めたこと（利用者に確認）: 「web アプリ内でブラウザーとして表示するだけ。キャッシュとして保存したりはしない」
  - サーバーは記事を取得も保存もしない（SSRF の規則 ALLOWED_HOSTS には触れない）。覚えるのは URL と題名だけ
  - 画面は sandbox の iframe（top-navigation は許さない・referrer を送らない）でサイトを直接開く。https だけ（http は混在コンテンツで出せない）
  - 「検索は URL のみ」は、URL を入れて登録する（記事を探す検索機能は作らない）と読んだ
- 計画: この作業の中で決めた（*.plan.md は無し）

## 利用者の流れ

- 「⭐ マイライブラリ」の「🌐 ネット記事を登録」に URL（題名は任意）を入れて登録 → 一覧に 🌐 付きで並ぶ → タグも付けられる
- 「読む」でアプリの中に記事を開き、✕ か Esc で戻る（論文ライブラリは開いたまま）。表示を断るサイトは「↗ 新しいタブで開く」

## 単体テスト

RED: shared は関数を `todo!()` にして `cargo test -p paper-reader-shared mylib` → 5 passed / 4 failed（not yet implemented）。
server は `put_article` が無くコンパイルできない（compile-time RED）
GREEN: `cargo test -p paper-reader-shared mylib` → 9 passed、`cargo test -p paper-reader-server my_library` → 6 passed

| # | 守ること | テスト | 種類 | 結果 |
|---|---|---|---|---|
| 1 | https の URL を受け付け、スキームとホストを小文字にする（パスは変えない） | `shared mylib::article_url_accepts_https_and_normalizes_scheme_and_host` | unit | PASS |
| 2 | 空・http・javascript:・data:・利用者名入り・空白・制御文字・ホスト無し・長すぎるものを断る | `article_url_rejects_unsafe_or_broken_input` | unit | PASS |
| 3 | 記事の鍵は URL ごとに決まり、`web:` + 16 桁 | `article_key_is_stable_and_distinct` | unit | PASS |
| 4 | 題名を書かなければホスト + パス | `article_fallback_title_is_host_and_path` | unit | PASS |
| 5 | 記事を URL 付きで論文と同じ一覧に保存し、タグの鍵として通し、外せる | `server my_library::articles_are_stored_with_their_url_next_to_papers` | DB | PASS |

## 画面の確認（ui_server.py・ui_snap.py）

| # | RED（main） | GREEN（変更後） |
|---|---|---|
| 1 | `m79-before/mine`: 記事を登録する場所が無い | `m79-after/mine`: 「🌐 ネット記事を登録」の欄 |
| 2 | — | `m79-after/bad-url`: http の URL は「https:// の記事だけ登録できます」 |
| 3 | — | `m79-after/saved`: 一覧に `example.com`（🌐 ホスト・登録時刻・タグ・読む・新しいタブ・外す） |
| 4 | — | `m79-after/viewer`: 「読む」で枠が開き、iframe の src=https://example.com/、sandbox を確認。`closed`: Esc で閉じて src=about:blank、ライブラリは開いたまま |
| 5 | — | `m79-m/mine`・`viewer`・`closed`（iPhone 15 の 393×659）: 欄・一覧・枠・✕ で閉じる |

## 自動の確認

- `cargo test --workspace --exclude paper-reader-web` → 350 passed / 0 failed
- fmt・clippy（server・shared と wasm）→ 0 件、`python3 scripts/ui_lint.py` → 0 件

## 抜けていること

- 実機の iPhone の Safari では確かめていない。多くのニュースサイトは X-Frame-Options・CSP で枠の中での表示を断るので白くなる（案内を常に出す）
- 枠の中の記事では、英文の選択・解説は使えない（ほかのサイトのページなので）
- ヘッドレスでは Enter が egui に届かず、登録は「＋ 登録」のボタンで撮った

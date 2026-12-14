# TDD の記録: Issue #81（論文ツリーと引用グラフを「論文グラフ」にまとめる）

- 依頼: 論文ツリーと引用グラフを「論文グラフ」という 1 つの機能にまとめ、UX がよくなる UI にする
- 決めたこと（利用者に確認）: 「グラフだけにする」（一覧の表示はやめ、グラフの上で親子・引用・自動サーチ・PNG などの操作を全部行う）
- 計画: この作業の中で決めた（*.plan.md は無し）

## 設計

- 1 枚のグラフに 3 種類の線: 保存した親子（緑の太線）・引用（灰の細線）・自動サーチ（点線）。見えないハブ（0 番）に
  いちばん上の論文をつなぎ、力学モデルでばらばらの塊が流れないようにする（ハブとの線は描かない）
- 組み立ては shared の `paper_graph::build_paper_graph`（純粋な関数・単体テスト）。同じ arXiv の論文は 1 点にまとめる
- 点を選ぶと下にカード: 保存した論文は論文ライブラリの同じカード（読む・◎ 選ぶ・自動サーチ・親を変える・外す・自動サーチ論文の調査）、
  自動サーチ論文は検索結果と同じカード（調査・＋ この論文の下に追加・後で読む）、参考文献の論文は情報と「＋ 論文グラフに追加」。
  どの点でも「🕸 引用を広げる／畳む」
- #78 の「◎ 選ぶ」はグラフでも効く（祖先・子孫とつながる点のほかを薄く）。PNG は今の配置のままの図にした
- 「中心を変える」はやめ、読んでいる論文は「＋ 読んでいる論文を出す」（保存しない）。ツリーが空なら開いたときに読んでいる論文と引用を出す
- 呼び名: サイドバー・ボタン・説明の「論文ツリー」「引用グラフ」を「🕸 論文グラフ」にそろえた（「🌿 読み進めた道すじ」はそのまま）

## 単体テスト（crates/shared/src/paper_graph.rs）

RED: 関数を `todo!()` にして `cargo test -p paper-reader-shared paper_graph` → 0 passed / 8 failed（not yet implemented）
GREEN: 実装後、同じコマンドで 8 passed / 0 failed

| # | 守ること | テスト | 種類 | 結果 |
|---|---|---|---|---|
| 1 | 何も無ければハブだけ | `empty_input_has_only_the_hub` | unit | PASS |
| 2 | いちばん上の論文はハブに、子は親に（配置の木も同じ） | `tree_roots_hang_from_the_hub_and_children_from_parents` | unit | PASS |
| 3 | 引用はツリーの点にまとめ、新しい論文・ID の無い参考文献を足す | `citations_merge_into_existing_tree_nodes` | unit | PASS |
| 4 | 引用した論文の引用をさらに外へ広げ、逆向きの引用も線にする | `citations_of_cited_papers_expand_further_out` | unit | PASS |
| 5 | 自動サーチ論文はもとの論文から点線。ツリーの論文は増やさず線だけ、ID 無しは別キー、もとが無いものは出さない | `suggestions_hang_from_their_tree_paper_and_merge_with_known_papers` | unit | PASS |
| 6 | 出した論文は 1 回だけ、版を除く、ツリーにあればツリーの点 | `seeds_are_added_once_and_versions_are_dropped` | unit | PASS |
| 7 | 点の上限で止める | `graph_stops_at_the_node_limit` | unit | PASS |
| 8 | 配置に渡す線・隣の点（ハブを除く）・キーの引き | `helpers_expose_layout_edges_and_neighbors_without_the_hub` | unit | PASS |

## 画面の確認（ui_server.py・ui_snap.py。本番 DB のコピーに論文ツリーを 4 本足して撮影）

| # | RED（main） | GREEN（変更後） |
|---|---|---|
| 1 | `m81-before/graph`: サイドバーに「論文ツリー」と「引用グラフ」が別々 | `m81-a/graph`: 「🕸 論文グラフ 5」1 つ。保存した親子が緑の線でつながり、全体が収まる |
| 2 | — | `m81-after/selected`: 点を選ぶと下に「保存した論文」のカード（読む・◎ 選ぶ・親を変える・外す）と「🕸 引用を広げる」 |
| 3 | — | `m81-after/expanded`: 引用 46 本を表示（うち arXiv 19 本）、51 本のグラフ |
| 4 | — | `m81-after/focus`: ◎ 選ぶで、つながらない保存した論文（Survey）が薄くなり、上に「✕ やめる」 |
| 5 | — | `m81-after/png`: `paper-graph-2026-12-14.png`（1395×1659）。緑の親子・灰の引用・薄くした点 |
| 6 | — | `m81-m/graph`・`selected`（iPhone 15）: 切り替え「論文グラフ 5」、グラフとカード。スマホは操作の説明を省いてグラフを広く |

## 自動の確認

- `cargo test --workspace --exclude paper-reader-web` → 358 passed / 0 failed
- fmt・clippy（server・shared と wasm）→ 0 件、`python3 scripts/ui_lint.py` → 0 件
- web の paper_graph_view は 3 つ（本体 788 行・カード 309 行・描画 144 行）に分けた

## 抜けていること

- 自動サーチ論文の点は、LLM を使う自動サーチを撮影では動かしていないので画面では確かめていない（組み立ては単体テスト 5）
- 一覧（字下げのツリー）の表示はやめた。親子の入れ子は「🔗 コピー（Markdown）」で得られる
- 実機の iPhone では確かめていない。撮影の「scroll」がグラフの上でホイール（縮小）になるので、スマホの下のカードは撮り方に注意

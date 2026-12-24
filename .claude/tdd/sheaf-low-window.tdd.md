# Sheaf・低い画面のグラフ・AI から取り込んだ論文の一括選択（#119・#120）

- 元の依頼: 「残りの issue も対応して。あと一括削除は、AI で取り込んだものを選択する機能もつけて」。計画のファイルは無し
- 解釈: Sheaf は自分だけのもので、ツリー・系統図を紐づける（中身は動かさない・写さない）。共有は書かれていないので付けていない

## RED → GREEN

`cargo test -p paper-reader-shared -- cleanup:: sheaf:: chrome::`（7 件失敗 → 26 passed）、`cargo test -p paper-reader-server sheaves::`（5 件失敗 → 全体で 259 passed）

| 守ること | テスト |
|---|---|
| ツリー・系統図を複数の Sheaf に紐づけ・外せる。Sheaf を消しても元は残る | `trees_and_charts_are_linked_to_several_sheaves_and_unlinked` |
| ほかの人の Sheaf は見えず、変えられない | `sheaves_belong_to_their_owner` |
| 見られるものだけ紐づけられ、共有が止まったら題名も返さない | `only_visible_things_are_linked_and_shown` |
| ツリー・系統図を消すと紐づけも消える | `deleting_a_tree_or_chart_removes_the_link` |
| 断られた要求では何も変えない・数の上限 | `bad_requests_change_nothing_and_counts_are_capped` |
| 高いウィンドウは図を動かさず、低ければページごとスクロール | `a_tall_window_…`・`a_low_window_…` |
| 取り込みのまとまりで、版違いも含めて選ぶ | `imported_papers_are_found_by_batch_and_any_version` |

## 画面（ヘッドレス Edge、本番 DB の写し）

1100×560: 図が先に出て、図の上のホイールでページが動く。左のメニューもスクロールする。Sheaf を作る・3 件紐づける・外す・開く・消す。
AI から取り込んだものを選ぶ（171 件）。スマホの幅は表示だけ。Windows・iPhone の実機では確かめていない

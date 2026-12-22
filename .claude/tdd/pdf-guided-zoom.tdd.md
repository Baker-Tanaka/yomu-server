# PDF のダブルタップの拡大（#114）

- 元の依頼: 「#114 を実装して、マージ、デプロイして」。計画のファイルは無し
- 利用者として: iPhone で PDF を読むとき、ダブルタップで読みやすい大きさにし、ページをめくる動きで次の位置（左上 → 左下 → 右上 → 右下）へ進みたい

## 解釈したこと

- Issue に付いていた PDF（pdf-5）は 2 段組の論文ではなく横長のスライド。両方で動くようにした
- 画面の高さに枠が収まるときは上下に分けない（左 → 右だけ）。1 段の縦長のページは、行が切れないよう左右に分けず、余白を除いた幅に合わせる
- 指のダブルタップで語を選ぶ動きはやめた（語は長押しで選ぶ）。マウスのダブルクリックは今までどおり語を選ぶ
- 指で図を押したときの拡大は、ダブルタップと区別するため約 0.3 秒待ってから開く

## RED → GREEN（`cargo test -p paper-reader-shared pdf_panels`）

| 段階 | RED | GREEN |
|---|---|---|
| 枠の順・止まる位置・払う動き | `todo!` で 15 件失敗 | 15 passed |
| 回した arXiv の印・段をまたぐ表・横長のスライド（本物の PDF で見つけた） | 4 件失敗 | 19 passed |
| 片方の段が図だけのページ（ResNet の 4 ページ目） | 1 件失敗 | 20 passed |
| 順に進む・戻る・押した所から始める・スライドは 2 つだけ | 4 件失敗 | 24 passed |

守ること（テスト名）: `two_columns_go_top_left_bottom_left_top_right_bottom_right`・`advancing_walks_every_stop_and_back`・
`advancing_still_works_after_the_view_changed_height`・`a_wide_title_comes_before_the_columns`・`a_slide_is_split_into_left_and_right_on_a_phone`・
`stops_always_advance_past_a_tall_figure`・`a_page_without_text_is_split_into_halves` など

## 実機に近い確認（テストサーバー・ヘッドレス Edge・390×844・指の入力）

- 本物の PDF 5 本（スライド 81 ページ、1 段 2 本、2 段組 2 本）の枠を `PDF_SAMPLE=… cargo test -p paper-reader-pdf-worker -- --ignored` で見た
- スライド（シート半分）で 左上 → 左下 → 右上 → 右下、ResNet で 左上 → 左下 → 右上 → 右下 → 次のページの左上、右へ払うと前へ
- ダブルタップで元の大きさ、道具の行の「次 ›」、2 本指で抜ける、長押しで語を選ぶ、図を 1 回押すと拡大ビューア
- 見つけて直したもの: 移ったあとも egui の慣性スクロールで横に 18px ずれていた（指を離しているあいだ位置を保つ）

## 残り

- iPhone の実機では未確認。文字の無いスキャンの PDF は、実物では未確認（左右の半分に分ける計算のテストだけ）

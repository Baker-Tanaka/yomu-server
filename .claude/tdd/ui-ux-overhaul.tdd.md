# UI/UX の改善（設計レビューの 10 項目と、スマホの指摘）

- 元の計画: このセッションの `/plan`（会話の中。ファイルにはしていない）。デザイナーの観点のレビュー 10 項目と、`/ui-review`（デスクトップ 40 画面・iPhone の幅 30 画面）の指摘
- 決めたこと（利用者の確認なしで既定にしたもの。計画で示して「実装して」で進めた）: 名前は Yomu、英文・数式は選んだらすぐ解説（LLM がつながらないと分かっているときは始めない。単語は辞書だけ）

## 利用者の流れ

1. 英文を選ぶと、押さなくても和訳が流れ始める（最初の文字までは骨組みを出す）
2. 補足の文字・アイコン・ボタンが、どの画面でも同じ決まりで並ぶ（文字 5 段、単色のアイコン、主・副・控えめ・破壊的）
3. スマホで右が切れず、つまみが押しやすく、設定は画面いっぱいで透けない
4. 画面の説明は初めてのときだけで、空の画面は次にすることを示す

## RED → GREEN

| # | 守ること | テスト | RED | GREEN |
|---|---|---|---|---|
| 1 | 文字の色（text・strong・weak・accent・error・ok・warn）は、背景とカードの両方に 4.5:1 以上（ライト・ダーク） | `crates/shared/src/design.rs: text_colors_meet_aa_on_bg_and_card_in_both_themes` | `todo!` で 9 件失敗。実装後も「light: ok on bg = 4.41」で失敗 → ok の緑を #1f7543 に濃くした | 9 passed |
| 2 | 前の補足の灰色（#7a7f88）は背景で 4.5:1 未満、新しい weak は以上 | `old_weak_gray_fails_and_new_one_passes_on_light_bg` | 同上 | passed |
| 3 | 色付きの文字（単語・英文・注意など）は、自分の薄い地に 4.5:1 以上 | `colored_labels_meet_aa_on_their_soft_backgrounds` | 同上 | passed |
| 4 | 文字は 5 段で増えていき（12・14・16・20・26）、スマホは各段 +1px、12px 未満は無い | `type_scale_has_five_increasing_steps` ほか 2 件 | 同上 | passed |
| 5 | 押せる高さの下限は PC 32px・スマホ 44px | `touch_targets_are_32_on_pc_and_44_on_mobile` | 同上 | passed |
| 6 | 自動解説の初期値は「英文・数式はする、単語はしない」。補助輪モードは単語も | `crates/shared/src/auto_explain.rs: default_explains_sentences_but_not_words`・`guided_mode_starts_words_too` | `todo!` で 10 件失敗 | 10 passed |
| 7 | LLM がつながらない・機能がオフ・利用者がオフなら、自動で始めない。未確認なら始める | `unavailable_llm_never_starts`・`feature_turned_off_never_starts`・`turned_off_by_user_never_starts`・`unknown_llm_state_still_starts` | 同上 | passed |
| 8 | 自動解説の設定は端末に保存して読み戻せる。知らない文字列は初期値にする | `encode_decode_round_trips`・`decode_rejects_unknown_text` | 同上 | passed |
| 9 | 機能の優先順のドラッグ: 下へ・上へ動かすと間がずれ、範囲外や同じ位置は変えず、ほかの設定を保つ | `crates/shared/src/lib.rs: moving_priority_*`（4 件） | `todo!` で 4 件失敗 | 4 passed |
| 10 | アイコンのフォントの文字（私用領域）は、AccessKit の名前から外す（「アイコン 論文を探す」は「論文を探す」で見つかる） | `vendor/egui-web-skills: snapshot::tests::icon_font_glyphs_are_dropped_from_names` | `left: "\u{e30c} 論文を探す"` で失敗 | 20 passed（ブリッジ全体） |

コマンド: `cargo test -p paper-reader-shared design::`・`auto_explain::`・`moving_priority`、`cd vendor/egui-web-skills && cargo test`

## 画面（テストでは確かめられないもの。撮影で確かめた）

- `scripts/ui_server.py start --build`（本番 DB の写し・18080）と `scripts/ui_snap.py`（ヘッドレス Edge）で、変更の各段階を撮って目で確かめた（target/ui-review/shots/p2・p3・p45・final）
  - 英文を選ぶと、押さずに解説が始まり（PC・スマホ）、浮かぶメニューに「解説する」が出ない
  - 右ペインの論文の情報が 1 行の帯になり、タグ・メモは「タグ・メモ ▾」で開く
  - マイライブラリ（スマホ）で右が切れない。履歴（スマホ）で「保存済み」と「…」がはみ出さない
  - アイコンが単色の線になり、DOM（左の列・浮かぶメニュー）も同じアイコン
  - 設定はスイッチの行と見出し。スマホは画面いっぱい
- アイコンだけのボタン（⚙・付箋・共有・道すじ・発音・ライブラリ・…）は、名前が空になったので `theme::named` で名前を付けた（撮影の手順で「設定」で押せることを確かめた）
- 機械の点検: `scripts/ui_lint.py` に「theme の外での文字の大きさの直書き」「絵文字のアイコン」を足し、指摘 0 件

## 確かめたコマンド

```bash
cargo fmt --check
cargo clippy -p paper-reader-web --target wasm32-unknown-unknown -- -D warnings
cargo clippy --workspace --exclude paper-reader-web --all-targets -- -D warnings   # web は wasm 専用（ネイティブでは前から通らない）
cargo test --workspace --exclude paper-reader-web
python3 scripts/ui_lint.py
```

## しなかったこと・残り

- 広い画面（1200px 以上）の右のプレビューのペイン: 一覧に「選んでいる論文」の状態が無く、5 つの一覧に足すと大きくなるので今回は入れていない
- スマホの下のタブを 4 つ（読む・探す・ライブラリ・その他）にする構成の作り替え: 読む画面のシートの下のタブ（解説・論文・履歴…）と衝突するので、ライブラリの 2 段の切り替えと見出しの整理にとどめた
- 和訳を解説の中で大きく（display）する: 解説は Markdown で描いているので、見出しごとの大きさを変えるのは別の作業
- 最初の文字までの時間（TTFT）は測っていない（サーバー側は変えていない。押す手間が 1 回減っただけ）
- web クレートの画面のコードには単体テストが無い（wasm 専用）。判定・並べ替え・色と大きさの決まりは shared に出してテストした

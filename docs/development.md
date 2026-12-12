# 開発

設計と守るべきルールは [CLAUDE.md](../CLAUDE.md) にまとめています。起動の手順は [セットアップ](setup.md#開発時の起動) を参照してください。

## 構成

| パス | 内容 |
| --- | --- |
| `crates/shared` | API の型（server と web で共有） |
| `crates/server` | axum サーバー（静的配信、`/api/paper`、`/api/search`、`/api/dict`、`/api/words`、`/api/explain`、`/api/history`、`/api/health`） |
| `crates/web` | eframe アプリ（wasm32-unknown-unknown）、`index.html`、`Trunk.toml`、`assets/` |
| `scripts/import_dict` | 辞書データを SQLite に投入するツール |
| `scripts/subset_font.sh` | 日本語フォントを使う文字だけに絞るスクリプト |
| `deploy/` | 本番ビルド、launchd の plist、インストール用スクリプト |
| `data/` | 辞書の元データ、SQLite ファイル（git 管理外） |

## テストと静的解析

```sh
cargo test
# 実際の LLM で例文に期待するタグが付くか（Ollama などが必要）
cargo test -p paper-reader-server -- --ignored --nocapture tagging_examples
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p paper-reader-web --target wasm32-unknown-unknown -- -D warnings
```

## フォント

`crates/web/assets/fonts/NotoSansJP-Regular.otf` は [Noto CJK](https://github.com/notofonts/noto-cjk)（SIL Open Font License 1.1）の
Noto Sans JP を、使う文字だけに絞ったものです（4.5MB → 1.9MB）。wasm に埋め込むので、小さいほど読み込みが速くなります。

含める文字は [scripts/font_chars.py](../scripts/font_chars.py) で決めています: JIS X 0208（第1・第2水準漢字、かな、記号）、CP932 の拡張（①、㈱、NEC/IBM 拡張漢字など）、
ASCII・Latin-1・ギリシャ文字・一般句読点・矢印・数学記号・全角形など約 1.1 万字。これ以外の文字（JIS 第3・第4水準の漢字など）は豆腐（□）になります。

作り直す手順:

```sh
pip install fonttools                      # または brew install fonttools
mkdir -p data/fonts
curl -L -o data/fonts/NotoSansJP-Regular.otf \
  https://github.com/notofonts/noto-cjk/raw/main/Sans/SubsetOTF/JP/NotoSansJP-Regular.otf
scripts/subset_font.sh                     # → crates/web/assets/fonts/NotoSansJP-Regular.otf
# 文字を増やすときは scripts/font_chars.py の RANGES を編集して再実行する
```

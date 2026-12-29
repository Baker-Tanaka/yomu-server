<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/logo-dark.svg">
  <img src="docs/images/logo.svg" alt="Yomu" width="320">
</picture>

### 論文は、原文で読む。

選んだ一文だけを、その場で解き明かす。<br>
自分の Mac で LLM まで動く、セルフホスト型の論文リーダー。

<sub>A self-hosted paper reader with a local LLM, built in Rust and WebAssembly.</sub>

[![License: MIT](https://img.shields.io/badge/license-MIT-4f5bd5?style=flat-square)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024-14171c?style=flat-square&logo=rust)](https://www.rust-lang.org)
[![UI: egui + WebAssembly](https://img.shields.io/badge/UI-egui%20%2B%20WebAssembly-14171c?style=flat-square&logo=webassembly&logoColor=white)](https://github.com/emilk/egui)
[![LLM: Ollama](https://img.shields.io/badge/LLM-Ollama-e08a00?style=flat-square&logo=ollama)](https://ollama.com)

[はじめる](#はじめる) ・ [機能](#機能) ・ [仕組み](#仕組み) ・ [ドキュメント](#ドキュメント)

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/reader-dark.png">
  <img src="docs/images/reader-light.png" alt="論文の一文を選ぶと、右のペインに和訳と文の区切りが表示される">
</picture>

## なぜ Yomu か

全文翻訳は速い。ただ、著者がどう論を組み立てたかは訳文に残りません。<br>
Yomu は原文を主役に置き、知りたい所だけを横で解説します。

- **読む手が止まらない** — 選んだ瞬間に辞書が引け、解説は書けた所から流れてきます。別のタブへ移る必要はありません
- **LLM は手元で動く** — 解説も質問もローカル LLM が答えます。API キーも従量課金も不要です
- **読んだ論文が資産になる** — 付箋、メモ、タグ、論文グラフ。読んだあとも、論文どうしのつながりから辿れます

## 機能

### 読む

| できること | 内容 |
|:--|:--|
| **一文を解剖する** | 和訳、スラッシュリーディング、構文、文法、語句。知りたい深さまで |
| **数式を読み解く** | 記号の意味から、式が本文で果たす役割まで |
| **背景をつかむ** | 「学術」に切り替えると、概念や論文の中での位置づけを解説 |
| **そのまま質問する** | 解説の続きから LLM と対話。必要なら Web 検索の結果を出典つきで添付（要設定） |
| **単語は即答** | 約 4.6 万語のローカル辞書。載っていない語は文脈から LLM が訳します |
| **引用を覗く** | 引用番号を押すと、読んでいる場所のまま参考文献を表示 |
| **要点をつかむ** | 目的・手法・結果・限界を、本文のどこに書いてあるかを付けてまとめます |
| **図表を読み解く** | 図を押して「読み解く」。軸、比べ方、読み取れることを画像から説明 |
| **原文と訳を並べる** | 段落ごとの対訳。[BabelDOC](https://github.com/funstory-ai/BabelDOC) を入れれば、組版を保った対訳 PDF も |
| **特許の請求項を分解する** | 引用関係と構成要件を並べ、請求項ごとに解説 |

### 集める・つなげる

![Transformer から GPT-3、ViT、CLIP などへの派生を年代順に並べた系統図](docs/images/lineage.png)

- **まとめて検索** — arXiv と OpenAlex を横断。DOI からも引けます。J-STAGE と CiNii にも対応（要設定）
- **ライブラリに質問する** — 手元の論文と PDF から根拠を探し、文書と場所を付けて答えます
- **新着を追う** — テーマを登録すると、毎週月曜に新しい論文を探します。Teams への通知も
- **論文グラフと系統図** — 引用と派生を可視化。系統図はローカル LLM での自動生成にも対応
- **ライブラリ** — 後で読む、付箋、タグ、Markdown のメモ。次に開けば、続きから始まります
- **文献管理とつながる** — BibTeX・RIS の書き出しと読み込み。Zotero・Mendeley・EndNote と行き来できます
- **チームで読む** — 論文、論文グラフ、系統図をグループ単位で公開。抄読会のコメントと、訳語をそろえる用語集も
- **組織の決まりを守る** — 情報の区分、共有の期限、PDF の中身を渡さない共有、操作の記録（CSV）
- **Sheaf** — テーマごとに、問い・結論・比較表・論文をひとまとめに。[WebMCP](docs/usage.md) で AI に調べさせ、下書きを見て、直しを頼み、選んで反映できます。表の値は、根拠の引用を原文と照らします。この Mac の LLM だけにも任せられ、まとめは Obsidian に書き出せます

### どこでも

<table>
<tr>
<td width="25%"><img src="docs/images/phone-select.png" alt="スマホで論文の一文を選んだ画面"></td>
<td width="25%"><img src="docs/images/phone-explain.png" alt="スマホで解説を開いた画面"></td>
<td valign="middle">

**スマホでも、PC と同じ体験を。**

[Tailscale](https://tailscale.com) を使えば、インターネットに公開せずに外出先の iPhone から自分の Mac へ。

PDF は本文の列を検出し、余白を除いて画面幅いっぱいに表示します。二段組も、上から下へ読むだけ。

</td>
</tr>
</table>

## はじめる

Mac、[rustup](https://rustup.rs)、[Homebrew](https://brew.sh) と、モデル用に約 7 GB の空き容量を用意してください。開発と動作確認は MacBook Air（M2 / 16 GB）で行っています。

**1. ソースとモデルを用意する**

```sh
git clone --recurse-submodules https://github.com/Baker-Tanaka/yomu-server.git
cd yomu-server

brew install trunk ollama
brew services start ollama
ollama pull gemma4:e4b-it-qat     # 解説
ollama pull embeddinggemma        # 知識の検索（RAG）
```

**2. 辞書を入れてビルドする**

```sh
git clone --depth 1 https://github.com/kujirahand/EJDict data/EJDict
cargo run -p import-dict --release
(cd crates/web && trunk build --release)
```

**3. 起動する**

```sh
cargo run -p paper-reader-server --release
```

<http://127.0.0.1:8080> を開いて管理者アカウントを作り、論文の URL を貼れば準備完了です。最初の一本には [Attention Is All You Need](https://arxiv.org/abs/1706.03762) をどうぞ。

モデルの変更や設定は[セットアップ](docs/setup.md)、Linux サーバーで動かす場合は [Docker](docs/docker.md)、自動起動と iPhone からの接続は[常時稼働](docs/operations.md)へ。

## 仕組み

```mermaid
flowchart LR
    phone["iPhone・ほかの端末"]
    browser["Mac のブラウザ"]

    subgraph mac["あなたの Mac"]
        ts["Tailscale Serve<br>（任意）"]
        server["Yomu サーバー<br>axum"]
        llm["ローカル LLM<br>Ollama / llama.cpp"]
        db[("SQLite<br>辞書・論文・記録")]
    end

    papers["arXiv・bioRxiv<br>medRxiv・ChemRxiv<br>OpenAlex など"]

    phone -->|"HTTPS / tailnet"| ts --> server
    browser --> server
    server <--> llm
    server <--> db
    server -->|"論文の取得・検索"| papers
```

- **Rust で一貫** — サーバーは axum、UI は egui。PDF の描画も Rust 製の [hayro](https://github.com/LaurenzV/hayro) を WebAssembly で動かしています
- **待たせない** — 解説は SSE で逐次表示。一度取得した論文と生成した解説は SQLite から返します
- **外へ出るものを絞る** — サーバーと LLM は既定で `127.0.0.1` だけで待ち受け、解説のために本文をクラウドへ送ることはありません

外部との通信は、論文の取得・検索と、自分で有効にした機能（Web 検索、J-STAGE・CiNii・Unpaywall、Teams への通知、GitHub / GitLab への Issue 作成、GitHub Copilot に任せる調べもの）に使います。

> [!NOTE]
> LLM の訳と解説には誤りが含まれることがあります。辞書の訳と区別できるよう、「AI 訳」「AI 解説」と表示しています。

## ドキュメント

| 使う | 動かす | 開発する |
|:--|:--|:--|
| [使い方](docs/usage.md) | [セットアップ](docs/setup.md) | [開発ガイド](docs/development.md) |
| [文法タグ](docs/grammar.md) | [常時稼働](docs/operations.md) | [コードの規約](docs/conventions.md) |
| [フィードバック](docs/feedback.md) | [Docker](docs/docker.md) | [API](docs/api.md) |
| [実験: 端末の GPU で LLM](docs/webllm.md) | | [セキュリティテスト](docs/security-testing.md) |

## コントリビュート

バグ報告、機能の提案、プルリクエストを歓迎します。まずは [Issue](https://github.com/Baker-Tanaka/yomu-server/issues) へ。ビルドとテストの手順は[開発ガイド](docs/development.md)にあります。

## ライセンス

[MIT License](LICENSE)

辞書データは [EJDict-hand](https://github.com/kujirahand/EJDict)（CC0 1.0）、日本語フォントとロゴの「読」の字形は [Noto Sans JP](https://github.com/notofonts/noto-cjk)（SIL OFL 1.1）です。スクリーンショットの論文は Vaswani et al., [“Attention Is All You Need”](https://arxiv.org/abs/1706.03762)、解説は `gemma4:e4b-it-qat` の出力です。

# セットアップ

## 必要なもの

- Rust（`rust-toolchain.toml` で 1.100.0 を指定しています。初回の `cargo` 実行時に rustup が自動でインストールします。eframe 0.38 は rustc 1.95 以上が必要です）
- wasm ターゲット（`rust-toolchain.toml` に記載済みのため通常は自動で入ります）

  ```sh
  rustup target add wasm32-unknown-unknown
  ```

- trunk

  ```sh
  cargo install --locked trunk
  # または: brew install trunk
  ```

  trunk は対応する `wasm-bindgen` CLI を自動でダウンロードします。

## 辞書データ（EJDict-hand）

単語訳には [EJDict-hand](https://github.com/kujirahand/EJDict)（くじらはんど）を使います。
**パブリックドメイン（CC0 1.0）** の英和辞書で、約 4.6 万語を収録しています。データはリポジトリに含めていないので、各自で入手してください。

```sh
# どちらか一方
git clone --depth 1 https://github.com/kujirahand/EJDict data/EJDict        # → data/EJDict/src/*.txt
# または https://kujirahand.com/web-tools/EJDictFreeDL.php から
#   テキスト版をダウンロードし、data/ejdict-hand-utf8.txt として置く

# SQLite（DATABASE_URL、既定は data/app.db）の dict テーブルへ投入
cargo run -p import-dict --release
# パスを明示する場合: cargo run -p import-dict --release -- path/to/file_or_dir ...
```

- 形式は「見出し語\t訳」のタブ区切りです。`A,a,an` のようにカンマで並んだ見出し語は、それぞれの語として登録します
- 見出し語は小文字化します。`ACT`（略語）と `act` のように大文字小文字だけが違う項目は 1 つにまとめ、元から小文字の項目の訳を先に並べます
- 再実行すると dict テーブルを入れ替えます（サーバーを動かしたままでも実行できます）

## LLM（Ollama）

解説の生成には [Ollama](https://ollama.com) の OpenAI 互換 API を使います（llama.cpp の llama-server でも可）。

```sh
brew install ollama
ollama pull gemma4:e4b-it-qat
ollama pull embeddinggemma   # 知識（RAG）の埋め込み（約 600MB。EMBED_MODEL を空にすれば不要）
ollama serve          # 127.0.0.1:11434 で待ち受け（外部には公開しない）
```

### モデルの選定（MacBook Air M2 / 16GB）

既定のモデルは **`gemma4:e4b-it-qat`**（6.1GB）です。2026-11 時点で 16GB の Mac に載る候補を、このアプリの実際のプロンプト
（`/api/explain` 経由、単語 1 件・英文 2 件）で比較して選びました。

| モデル | 最初の文字まで | 生成速度 | 品質 | メモリ |
| --- | --- | --- | --- | --- |
| **gemma4:e4b-it-qat** | **0.1〜1.2 秒** | 約 45〜50 字/秒 | 良い（細かな文法用語の揺れは時々ある） | 6.1GB |
| gemma4:e4b（MLX 版） | 0.2〜1.0 秒 | 約 50〜60 字/秒 | 上と同程度 | 9.4GB |
| qwen3.5:9b | 3〜5 秒 | 約 30 字/秒 | 和訳に誤りがあった | 7.6GB |
| gemma4:12b-it-qat | 約 6 秒 | 約 15 字/秒 | 最も良い（関係詞の先行詞なども正確） | 7.2GB |

- 「1〜2 秒以内に解説が流れ始める」を満たすのは e4b 系だけでした。品質を優先して待ち時間を許容するなら `gemma4:12b-it-qat` も選べます（`LLM_MODEL` を変えるだけ）
- MLX 版はわずかに速いものの 3GB 多くメモリを使うため、ブラウザやサーバーと同居する 16GB 機では QAT 版を既定にしました
- thinking に対応したモデルでは最初の文字が遅れないよう、`LLM_DISABLE_THINKING=true`（既定）で `reasoning_effort: "none"` を送ります
- 計測時、Mac のスリープで生成が 15 分止まりました。常時稼働させる場合はスリープ防止が必要です（[運用](operations.md) を参照）

## 開発時の起動

ターミナルを 2 つ使います。

```sh
# 1. サーバー（127.0.0.1:8080）
scripts/setup_env.sh   # .env を作る（Issue のトークンを暗号化する ISSUE_TOKEN_KEY も作る）
cargo run -p paper-reader-server
```

```sh
# 2. フロントエンド（127.0.0.1:8000。/api/ は 8080 へ proxy されます）
cd crates/web
trunk serve
```

ブラウザで http://127.0.0.1:8000 を開き、右上の欄に arXiv の URL（例: `https://arxiv.org/abs/1706.03762`）を入れて「開く」を押します。
本文の単語をダブルクリックするか英文をドラッグで選択すると、右ペインに選択文字列・mode（word / sentence）・段落が表示されます。

## サーバーだけで配信する

```sh
(cd crates/web && trunk build)
cargo run -p paper-reader-server   # http://127.0.0.1:8080 で UI も配信
```

## 設定（環境変数 / `.env`）

| 変数 | 既定値 | 説明 |
| --- | --- | --- |
| `BIND_ADDR` | `127.0.0.1:8080` | サーバーの待ち受けアドレス |
| `LLM_BASE_URL` | `http://127.0.0.1:11434/v1` | OpenAI 互換 API（`/api/health` で疎通確認） |
| `LLM_MODEL` | `gemma4:e4b-it-qat` | 解説に使うモデル |
| `LLM_DISABLE_THINKING` | `true` | thinking 対応モデルで推論を無効にする |
| `DATABASE_URL` | `sqlite://data/app.db` | SQLite（無ければ作成） |
| `STATIC_DIR` | `crates/web/dist` | `trunk build` の出力先 |
| `WEBLLM_DIR` | `data/webllm` | 実験モード（端末の LLM）の WebLLM とモデル。`/webllm/` で配信する（`scripts/fetch_webllm.py` が置く） |
| `ALLOWED_HOSTS` | `arxiv.org,www.arxiv.org,biorxiv.org,www.biorxiv.org,medrxiv.org,www.medrxiv.org,api.biorxiv.org,chemrxiv.org,www.chemrxiv.org` | 論文取得を許可するホスト（https のみ）。`.env` で arXiv だけにしている場合、bioRxiv・medRxiv・ChemRxiv を使うにはこれらのホストを足す |
| `GRAMMAR_TAGS_PATH` | `data/grammar_tags.yaml` | 文法タグのマスター |
| `SERVER_HOSTNAMES` | `localhost,127.0.0.1,[::1],*.ts.net` | 受け付ける Host（DNS リバインディング対策。ほかは 421）。`*.example.com` はそのサブドメイン、`*` はすべて。社内のホスト名・IP でつなぐなら足す |
| `FEEDBACK_ENABLED` | `false` | 不具合・要望（フィードバック）を GitHub・GitLab の Issue にする機能と Issue の一覧。`true` のときだけ有効で、どの画面にも 💬 のボタンを出す。それ以外なら `/api/feedback*`・`/api/issue*` は 404・画面にも出さない（[feedback.md](feedback.md)） |
| `ISSUE_TOKEN_KEY` | （空） | 利用者が登録した GitHub・GitLab のトークン（Issue を作る）を DB に暗号化して置く鍵（64 桁の 16 進）。空なら登録できない。失うと登録し直し（[feedback.md](feedback.md#issue-にするgithubgitlab)） |
| `OLLAMA_API_KEY` | （空） | チャットの Web 検索に使う ollama.com の API キー（[作成](https://ollama.com/settings/keys)）。未設定なら Web 検索は出さない。ブラウザ・LLM・ログには出さない |
| `COPILOT_BIN` | （空） | GitHub Copilot CLI のコマンドの場所。空なら Yomu の中では Copilot を使わない（[GitHub Copilot を Yomu の中で使う](#github-copilot-を-yomu-の中で使う)） |
| `WORD_STORE_MAX` | `20000` | 単語帳に残す語数の上限（100〜1,000,000）。超えたら検索回数の少ない語から消す |

`.env` の作成・更新は `scripts/setup_env.sh` で行えます。`.env.example` に増えた設定は既定値で足し、既にある値は変えません。
`ISSUE_TOKEN_KEY` が空なら作ります（配置先の `.env` に鍵があればそれを使います）。

## GitHub Copilot を Yomu の中で使う

任意です。Copilot CLI を Mac に入れて場所を `.env` に書くと、Sheaf の調べものを、利用者それぞれの Copilot に任せられます。

```sh
npm install -g @github/copilot
which copilot      # この場所を .env の COPILOT_BIN に書いて、サーバーを起動し直す
```

- `ISSUE_TOKEN_KEY` も要ります（利用者のトークンを暗号化して置く鍵）
- 利用者は、GitHub の Fine-grained token を「Copilot Requests」を許可して作り、「LLM 連携」で登録します。使うのは本人の Copilot の契約と利用枠です
- 任せると、Sheaf の内容が社外の GitHub に送られます。送る前に、毎回、送る内容を出して承認を求めます。社外秘・極秘の論文は送りません。会社で認められているかを先に確かめてください
- `COPILOT_BIN` が空なら、この機能は画面に出ません

## 組版を保った対訳 PDF（BabelDOC）

任意です。[BabelDOC](https://github.com/funstory-ai/BabelDOC)（AGPL-3.0）を別に入れると、図・数式・段組みを残した対訳 PDF を作れます。

```sh
uv tool install --python 3.12 BabelDOC
which babeldoc     # この場所を .env の BABELDOC_BIN に書いて、サーバーを起動し直す
```

- 初めて動かすとき、BabelDOC がレイアウトを読むモデルとフォントをインターネットから取ります（文書は送りません）
- 翻訳の問い合わせは Yomu のサーバーを通り、ほかの解説と順番に処理します。MacBook Air（M2）で試したときは 1 ページに 2 分ほどかかりました

# Docker で動かす（Ubuntu などの Linux サーバー）

Mac では今までどおり [常時稼働](operations.md) の launchd で動かします。Docker は **任意** で、Linux のサーバーで使いたいときのためのものです。
Mac の手順・ファイルは何も変わりません。

- ファイル: `deploy/docker/Dockerfile`（ビルドと実行のイメージ）、`deploy/docker/compose.yaml`、`.dockerignore`
- Linux の Docker Engine（compose v2.24 以降）を前提にしています。Docker Desktop（Mac・Windows）では試していません

## 仕組み

- サーバーのコンテナは `network_mode: host` で、Mac と同じく **127.0.0.1:8080** だけで待ち受けます。
  外からは、ホストの `tailscale serve` が転送します（[tailnet 内に HTTPS で公開](operations.md#4-tailnet-内に-https-で公開tailscale-serve)と同じ）
- LLM は、ホストで動かす Ollama（127.0.0.1:11434）を使います。`--profile ollama` を付けると Ollama もコンテナで動かします（これも 127.0.0.1 だけ）。
  **LLM ランタイムを外部に公開しないでください**（`OLLAMA_HOST=0.0.0.0` にしない）
- データ（SQLite・辞書の元データ・PDF.js・WebLLM）はリポジトリの `data/` をコンテナの `/app/data` につなぎます。コンテナは uid 1000 で動くので、
  `data/` はその利用者が書けるようにしておきます（`sudo chown -R 1000:1000 data`）
- 設定は、リポジトリのルートに `.env` があれば読みます（[セットアップ](setup.md) と同じ項目）。秘密の値はイメージには入りません。
  イメージの中の配置に関わる `STATIC_DIR`・`GRAMMAR_TAGS_PATH`・`DATABASE_URL`・`BIND_ADDR` などは compose.yaml の値が優先します
- サーバーは `SERVER_HOSTNAMES`（既定 `localhost,127.0.0.1,[::1],*.ts.net`）に無い Host を 421 で断ります。tailscale serve 以外のホスト名
  （社内の DNS 名・IP）でつなぐなら、`.env` の `SERVER_HOSTNAMES` に足してください
- アプリから Claude Code で Issue を実装する機能（[docs/dev-runner.md](dev-runner.md)）と、GitHub の main からの自動更新はコンテナでは使いません

## 始め方

```sh
git clone <このリポジトリ> paper-reader && cd paper-reader
mkdir -p data && sudo chown -R 1000:1000 data

# 1. ビルドして起動（初回は Rust のビルドに時間がかかります）
docker compose -f deploy/docker/compose.yaml up -d --build
#    Ollama もコンテナで動かすとき
docker compose -f deploy/docker/compose.yaml --profile ollama up -d --build
docker compose -f deploy/docker/compose.yaml exec ollama ollama pull gemma4:e4b-it-qat
docker compose -f deploy/docker/compose.yaml exec ollama ollama pull embeddinggemma

# 2. 辞書（EJDict-hand）を data/ に置いて取り込む（セットアップの「辞書データ」と同じデータ）
git clone --depth 1 https://github.com/kujirahand/EJDict data/EJDict
docker compose -f deploy/docker/compose.yaml run --rm server import-dict

# 3. PDF の表示を使うなら PDF.js を置く（ホストの python3 で。data/pdfjs に入る）
python3 scripts/fetch_pdfjs.py

# 4. 確かめる
curl -s http://127.0.0.1:8080/api/health

# 5. tailnet に公開する（ホストで）
sudo tailscale serve --bg 8080
```

最初の管理者は、tailnet の利用者として開いた画面で作ります（Mac のときと同じ。利用者が 0 人のときだけ）。

## 更新・停止

```sh
git pull --ff-only
docker compose -f deploy/docker/compose.yaml up -d --build   # 作り直して入れ替える
docker compose -f deploy/docker/compose.yaml logs -f server  # ログ
docker compose -f deploy/docker/compose.yaml down            # 止める（data/ と Ollama のモデルは残る）
```

画面の ⚙ に出るサーバーの Git ハッシュは、ビルドのときに `.git` から読みます。
`.git` の無いところでビルドするときは `--build-arg PAPER_READER_GIT_HASH=$(git rev-parse --short=7 HEAD)` で渡せます。

## GPU

Ollama のコンテナで NVIDIA の GPU を使うには、ホストに NVIDIA Container Toolkit を入れ、compose.yaml の `ollama` の `deploy:` のコメントを外します。
GPU が無いと CPU で動くので、解説が出はじめるまでの時間が Mac（M2）より長くなります。モデルの選び方は [セットアップ](setup.md#モデルの選定macbook-air-m2--16gb) を参考にしてください。

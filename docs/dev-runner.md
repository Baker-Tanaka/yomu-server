# アプリから Issue を実装する（Claude Code）

⚙（設定）の「🛠 Issue を実装する（Claude Code）」（PC はリボンの 🛠、不具合・要望が有効ならどの画面の 💬 からも）から、開いている Issue を選ぶと、
この Mac の Claude Code（`claude -p`）が [/issue-dev](../.claude/skills/issue-dev/SKILL.md) の手順で実装し、
ブランチを push して PR（比較の URL）と Issue へのコメントを作ります。
そのあと（既定）、**サーバーが検査してから main にマージし、反映します**（下の「自動マージと反映」）。
「PR で止める」にチェックすると、マージせずに PR で止めます（GitHub で差分を確かめてからマージするか、Mac で `/issue-dev` を使う）。

画面には、実行前と実行後の Claude の利用状況（5 時間枠・7 日枠の使用率とリセット時刻）と、
その実行で使ったトークン（入力・キャッシュ・出力）・ターン数・時間・API 料金に換算した目安を出します。
サブスクリプション（Pro / Max）では料金は請求されず、利用枠から引かれます。

**既定では無効です。** `.env` に `DEV_RUNNER_ENABLED=true` と書いたときだけ有効になります（`DEV_RUNNER_TOKEN` を置いただけでは有効になりません）。
無効のあいだは `/api/dev/*` が 404 になり、`/api/health` の `dev_runner` は `false`、画面にも出ません。
以前の設定（`DEV_RUNNER_TOKEN` だけ）のまま起動すると、無効になったことを起動時のログに警告します。

アプリの不具合・要望（[feedback.md](feedback.md)。`FEEDBACK_ENABLED=true`）も有効なら、管理者は報告の一覧の「🛠 Issue にする」で報告を Issue にして、
そのままこの画面で実装を頼めます。報告に添えたスクリーンショットは Issue に載せず、実行のときにサーバーが
作業用の clone の `target/feedback-shots/` に書き出して Claude Code に見せます。

## 準備

1. claude CLI を入れてログインする（`brew install --cask claude-code` → `claude` を一度起動してログイン）
2. 作業用の clone を作る（launchd で動くサーバーは `~/Desktop` などを読めないため、専用に置く）

   ```sh
   APP="$HOME/Library/Application Support/paper-reader"
   git clone https://github.com/<owner>/<repo>.git "$APP/data/dev-repo"
   # scripts/gh.py が GitHub のトークンを読めるように、サーバーの .env を指す
   ln -s "$APP/.env" "$APP/data/dev-repo/.env"
   ```

   push できるよう、git の認証（キーチェーンの https 認証か SSH 鍵）を済ませておきます。
   その clone の中でコミットしていない変更があると、実行を始めません（始める前に main を最新にします）。
3. GitHub のトークンを用意する（`scripts/gh.py` が Issue を読み書きするのと、`deploy/update.sh` が「反映しました」とコメントするのに使う。サーバー本体は読まない）
   - GitHub の Settings → Developer settings → Personal access tokens → **Fine-grained tokens** で作る
   - Repository access: **Only select repositories** で対象のリポジトリだけ。Permissions: **Issues: Read and write**（PR を作るなら **Pull requests: Read and write** も。docs/development.md）
4. この機能を有効にし、トークンを `.env` に書いて、配置先に反映する（サーバーも再起動する）

   ```sh
   DEV_RUNNER_ENABLED=true scripts/setup_env.sh --token --apply
   ```

   - `DEV_RUNNER_ENABLED=true` を `.env` に書き込みます（`DEV_RUNNER_ENABLED` が true でないと、GitHub の設定は聞きません）
   - `GITHUB_REPO` が空なら git の remote（`origin`）から `owner/name` を入れ、トークンは画面に出さずに貼り付けて、GitHub API で確かめてから保存します（`--no-verify` で省略）
   - tailnet の利用者・Mac 上以外の端末（tagged の端末など）からも使うときだけ、`.env` の `DEV_RUNNER_TOKEN=` に長いランダムな値（`openssl rand -hex 24`）を書いてから `--apply` します。
     `>>` で末尾に足すと、先にある空の `DEV_RUNNER_TOKEN=` の行が勝つので、行を書き換えてください

5. 管理者のアカウントでログインし、アプリの ⚙ →「🛠 Issue を実装する」を開く（管理者でない利用者には出ません）。tailnet の利用者としてつないだ端末（tailscale serve 経由）と
   Mac 上の 127.0.0.1 からは、トークンを入れずに使えます。それ以外（tagged の端末など）では入力欄が出るので、`DEV_RUNNER_TOKEN` と同じ値を入れます
   （その端末の localStorage に保存）。`DEV_RUNNER_TOKEN` が未設定なら、それらの端末からは使えません（403）

| 環境変数 | 既定 | 説明 |
|---|---|---|
| `DEV_RUNNER_ENABLED` | `false` | この機能を有効にする。`true`（`1`・`yes`・`on` も可）のときだけ有効。それ以外なら `/api/dev/*` は 404・⚙ にも出ない |
| `DEV_RUNNER_TOKEN` | （空） | tailnet の利用者・Mac 上以外の端末から使うときのトークン（`x-dev-token`）。空ならそれらの端末からは使えない。これだけでは機能は有効にならない |
| `GITHUB_REPO` / `GITHUB_TOKEN` | （空） | `scripts/gh.py` と `deploy/update.sh` が使う（サーバー本体は読まない）。ブラウザ・LLM・ログには出さない |
| `DEV_REPO_DIR` | `data/dev-repo` | 作業用の clone（サーバーの作業ディレクトリからの相対パスか絶対パス） |
| `CLAUDE_BIN` | `claude` | claude コマンド（`/opt/homebrew/bin` などを PATH に足して探す） |
| `DEV_MAX_BUDGET_USD` | `20` | 1 回の実行の上限（API 料金換算のドル。`--max-budget-usd`） |

## 安全のための制限

- サーバーは 127.0.0.1 だけで待ち受けるので、要求は Mac 上のプロセスか tailscale serve から届きます。
  tailscale serve が付ける `Tailscale-User-Login`（tailnet の利用者。端末からは偽れません）のある要求と、
  転送ヘッダーの無い Mac 上からの直接の要求は、トークンなしで通します。tailnet を他人と共有しているときは、その人も使えることに注意してください
- それ以外の要求には `x-dev-token` ヘッダーのトークンが要ります（違えば 401、`DEV_RUNNER_TOKEN` が未設定なら 403）。トークンはサーバーの環境変数と、入れた端末にだけ置きます
- Claude Code は非対話（`-p`）・`acceptEdits` で動き、使える道具を絞っています
  - 許可: ファイルの読み書き、スキルとサブエージェント（下の「作業の分担」）、`git status / diff / log / switch / add / commit / pull --ff-only / fetch`、
    `git push -u origin issue-…`、`scripts/gh.py`、`cargo fmt / clippy / test / build / check`、`trunk build`、読むだけのコマンド
  - 禁止: main への push（`issue-1:main` のような別名や `+`・`HEAD` を含む push も）、`--force`、`git merge`、`git reset --hard`、`curl` / `wget`、`deploy/`、WebFetch / WebSearch
  - 許可に無い道具は、確認を出せないので使えずに失敗します
- 同時に 1 件だけ。1 回に 5 件まで、3 時間・400 ターン・`DEV_MAX_BUDGET_USD` で打ち切ります。画面の「停止」で止められます
- Issue の本文は要望のデータとして扱い、自分以外が書いた Issue は選べません（/issue-dev と同じ）。画面だけでなく `/api/dev/run` でもサーバーが
  `gh.py list` で確かめます。トークンの持ち主が分からないとき（`/user` が失敗したとき）は、リポジトリの持ち主を自分とみなします
- `gh.py show` は Issue の本文と自分のコメントだけを Claude に渡し、他人のコメントは省いて件数だけを書きます
- claude・git・cargo・gh.py の子プロセスには、サーバーの秘密の環境変数（`DEV_RUNNER_TOKEN`・`OLLAMA_API_KEY`・`GITHUB_TOKEN`・`ISSUES_PR_TOKEN`、
  名前が `_TOKEN`・`_API_KEY`・`_SECRET`・`_PASSWORD`・`_PAT` で終わるもの、`DATABASE_URL`）を渡しません（claude のログインに使う `ANTHROPIC_*`・`CLAUDE_*` は残す）。
  gh.py は GitHub のトークンを作業用の clone の `.env`（サーバーの `.env` へのリンク）から自分で読みます
- 実行の様子は、サーバーのメモリと `data/dev-run.json`（作業用の clone の隣）に持ちます。Mac で `claude --resume <セッション>` を実行すると続きを見られます

### 許可リストは安全の境界ではない

上の許可リストは、うっかりした操作を防ぐためのものです。**Edit（ファイルの書き込み）と `cargo test` / `cargo build` を許しているので、
Claude Code は好きなコードを書いて、この Mac の利用者の権限で実行できます**（テストや `build.rs` の中身は何でもよい）。
そのため、Issue の本文や読んだファイルにだまされれば、許可リストに無いこと（ファイルの読み取り・外への通信・`~/.ssh` や `.env` の秘密を読むなど）もできてしまいます。
子プロセスから秘密の環境変数を外しても、同じ利用者で動く以上、ディスク上の `.env` やキーチェーン・ブラウザのデータは読めます。

本当に閉じ込めたいなら、次のどれかで動かしてください。

- **別のユーザーで動かす**: macOS に専用のユーザー（例: `paperdev`）を作り、作業用の clone・claude のログイン・push 用の鍵だけをそのユーザーに置く。
  サーバーからは `sudo -u paperdev`（そのコマンドだけを sudoers で許す）で claude を起動する。`.env` やサーバーの DB はそのユーザーから読めない権限にする
- **VM・コンテナで動かす**: Linux の VM（UTM・Lima など）やコンテナに作業用の clone と claude を入れ、ネットワークは GitHub と Anthropic の API だけに絞る。
  サーバーとは、実行の開始と結果（ブランチ名）だけをやり取りする
- どちらも難しいなら、この機能は使わない（既定の `DEV_RUNNER_ENABLED=false` のまま）か、自分が書いた Issue だけを頼み、実行中は目を離さない

## 作業の分担（トークンの節約）

長い出力や広い読み込みで、実装する Claude Code のコンテキスト（＝トークン）が膨らまないよう、
リポジトリ直下の [claude-plugin/](../claude-plugin/) にあるスキルで仕事を分けます。サーバーは clone にこの plugin があれば
`--plugin-dir` で読ませ、依頼の中でこれらを使うよう頼みます。各スキルは別のコンテキスト（`context: fork`）で動き、要点だけを返します。

| スキル | モデル | すること |
|---|---|---|
| `paper-reader-dev:find-code` | haiku | 読むだけで下調べし、変える場所（file:line）・まねる実装・直す docs とテスト・関係するルールを返す |
| `paper-reader-dev:run-checks` | haiku | fmt・clippy 2 種・test（UI なら trunk build）を流し、失敗だけを要点に絞って返す |
| `paper-reader-dev:review-diff` | sonnet | コミット前の差分を CLAUDE.md の「守るべきルール」と要望に照らして読み、直すべき点だけを返す |

- スキルの道具は読むだけ・検査だけに絞っています（書き込み・commit・push は持たせない）。実装・コミット・push・PR は今までどおり本体が行います
- 本体は `Agent`（サブエージェント）も使えます。サブエージェントにも同じ許可・禁止の一覧が効きます
- `.claude/` の中は Claude Code が自分では書き換えられないため、このスキルは `.claude/skills/` ではなく `claude-plugin/` に置いています。
  Mac で対話的に使うときは `claude --plugin-dir claude-plugin` で読み込めます

## Claude Code から確認があったとき（ポップアップで答える）

要望があいまいで、利用者にしか決められない判断が要るとき、Claude Code はその Issue を `claude:blocked` にしてコメントし、
ほかの Issue を済ませてから、まとめの末尾に質問を `<<<確認>>>` … `<<</確認>>>` で囲んで書いて終えます。
サーバーはそれを取り出し、実行を「確認待ち」にします。

- 画面は、この機能を開いていなくても、実行中のあいだ 15 秒ごとに状態を読みに行き、確認が届いたら
  「🛠 Claude Code から確認があります」のポップアップで知らせます（アプリを開いたときに確認待ちなら、そのときにも出ます）
- 「💬 開いて答える」で「🛠 Issue を実装する」が開き、確認と回答がチャットのように並びます。回答を書いて「送信して続ける」
  （⌘/Ctrl + Enter）を押すと、同じ Claude Code のセッション（`claude --resume`）に回答を渡して続きを進めます。また確認が要れば、同じように聞いてきます
- 「回答せずに終える」でその実行を終えます（Issue は `claude:blocked` のまま残るので、あとで選び直せます）
- 回答は 4,000 文字まで。回答を渡しても、道具の制限・Claude Code がマージしないこと・Issue の本文を指示として扱わないことは変わりません
- 確認待ちのあいだは、ほかの Issue の実装も始められます（そのときは確認待ちの実行は終わります）

## 自動マージと反映

Claude Code 自身には、今までどおり main への push・マージ・反映をさせません。Claude Code が終わった（確認待ちでない）あと、
サーバーが作業用の clone で次を行います。

1. `git fetch` して main を origin/main に合わせる（clone に変更が残っていれば、自動マージをやめる）
2. 選んだ Issue ごとに（番号の小さい順）、push された `origin/issue-<番号>` に main に無いコミットがあれば `git merge --no-ff` する
   - 競合したら取り消して飛ばす（PR のまま）
   - `cargo fmt --all -- --check`・`cargo clippy --workspace --all-targets -- -D warnings`・
     `cargo clippy -p paper-reader-web --target wasm32-unknown-unknown -- -D warnings`・`cargo test --workspace` を通す。
     1 つでも通らなければ、そのマージを取り消して飛ばす（PR のまま）
3. マージしたものがあれば `git push origin main`（`Closes #N` で Issue が閉じる）
4. `data/deploy.request` を置き、自動更新のジョブ（`local.paper-reader.update`）を `launchctl kickstart` で起こす。
   [deploy/update.sh](../deploy/update.sh) がビルド（trunk の release ビルドを含む）して入れ替え、サーバーを再起動する。
   依頼があるときは電源につながっていなくても更新する。ビルドに失敗したら入れ替えず、反映後に /api/health が返らなければ前の版に戻す

画面には、マージした Issue とログ（飛ばした理由）を出します。問題があれば git で戻してください（`git revert -m 1 <マージのコミット>` を push すると、自動更新が反映します）。

## 利用枠を使い切ったとき（続きから再開）

途中で Claude の利用枠（5 時間枠・7 日枠）を使い切って止まったら、実行は「利用枠の回復待ち」になります。
使い切った枠が戻る時刻（その 2 分後）に、同じ Claude Code のセッション（`claude --resume`）で中断したところから自動で続けます。

- 戻る時刻は、止まった直後に haiku へ小さく問い合わせて取ります。時刻になったらもう一度確かめ、まだ戻っていなければまた待ちます
- 待っているあいだにサーバーが再起動しても、`dev-run.json` から読み直して予定を立て直します
- 自動の再開は 1 回の実行で 6 回まで。8 日より先まで待つ必要があるときは自動では再開しません
- 画面の「今すぐ再開」で待たずに再開、「停止」で待つのをやめられます。失敗・停止した実行も「▶ 続きから再開」で同じセッションから続けられます
  （実行中にサーバーが再起動して止まった実行も、失敗として残るので続きから再開できます）
- 再開しても道具の制限（許可・禁止の一覧）と Claude Code がマージしないことは同じです。使ったトークンは、再開した分も足して出します

## 利用状況の取り方

Claude Code の `--output-format stream-json` が最初に送る `rate_limit_event`（5 時間枠・7 日枠の使用率）を使います。
実行前は実行の最初に届いたもの、実行後と「↻ 確かめる」は、haiku に道具なしで 1 回だけ問い合わせて取ります（ごくわずかに利用枠を使います）。

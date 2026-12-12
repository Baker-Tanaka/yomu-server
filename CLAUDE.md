# プロジェクト概要
英語論文を読むための Web アプリ「paper-reader」を作る。
- 論文本文はブラウザの DOM で表示し、ユーザーが選択した単語・英文を取得する
- 単語はローカル辞書で即座に和訳し、英文はローカル LLM で「和訳・文構造・文法解説」を日本語でストリーミング表示する
- 解説 UI は egui（eframe）を wasm にビルドして表示する
- サーバー・LLM・DB はすべて 1 台の MacBook Air（M2, 16GB）で動かす

# アーキテクチャ
ブラウザ
  ├─ 左ペイン: <div id="paper">  … サーバーが無害化した論文 HTML を表示（DOM）
  └─ 右ペイン: <canvas id="egui_canvas"> … egui の解説 UI
        │  HTTPS（tailscale serve が 127.0.0.1:8080 へ転送）
MacBook Air
  ├─ Rust サーバー（axum, 127.0.0.1:8080）… 静的配信 / 論文取得 / 辞書 / LLM 中継
  ├─ LLM ランタイム（Ollama または llama.cpp の llama-server, 127.0.0.1 のみ）
  ├─ 埋め込みモデル（EMBED_MODEL。知識（RAG）の検索用。LLM ランタイムの /embeddings を使う）
  └─ SQLite（辞書・解説キャッシュ・論文キャッシュ・知識）
外部: arxiv.org・biorxiv.org・medrxiv.org・chemrxiv.org（サーバーからのみアクセス）。論文ライブラリの全分野の検索では api.openalex.org（OPENALEX_SEARCH=false で使わない）。チャットで利用者が Web 検索をオンにしたときだけ ollama.com の Web 検索 API（サーバーから）
実験モード（既定オフ）: 端末の WebGPU で小さな LLM を動かす。WebLLM とモデルは scripts/fetch_webllm.py で Mac に置き、
  サーバーが /webllm/ で配信する（端末から外部へは直接アクセスしない）。オフのあいだは関係するファイルを読み込まない

すべて同一オリジンで配信するため CORS 設定は不要。LLM ランタイムを外部に公開してはいけない。

# リポジトリ構成（Cargo workspace）
paper-reader/（このリポジトリのルート）
├─ Cargo.toml            # workspace
├─ crates/
│  ├─ shared/            # API の型（serde）。server と web の両方から使う
│  ├─ server/            # axum サーバー
│  └─ web/               # eframe アプリ（wasm32-unknown-unknown）
│     ├─ index.html      # 2 ペインのレイアウト、#paper と #egui_canvas
│     ├─ Trunk.toml      # 開発時 /api を 127.0.0.1:8080 へ proxy
│     └─ assets/         # 日本語フォント（Noto Sans JP サブセット）, paper.css
├─ data/                 # 辞書の元データ, SQLite ファイル（git 管理外）
├─ scripts/              # 辞書インポートなど。ui_*.py は UI レビュー用の撮影・差分・点検（docs/ui-review.md）
├─ .claude/              # ECC（下の「開発の進め方」）と、このアプリ専用の skills/（issue-dev・ui-review・pentest）・agents/（ui-*: /ui-review、sec-*: /pentest）
├─ security/             # ペネトレーションテスト（標的の起動・smoke・静的検査・ZAP・範囲を守るフック。結果は security/out/（git 管理外）。docs/security-testing.md）
├─ claude-plugin/        # /api/dev/* の Claude Code に読ませるスキル（下調べ・検査・差分の確認を別のコンテキストに分けてトークンを節約。docs/dev-runner.md）
└─ deploy/               # launchd plist, 起動スクリプト。docker/ は Linux サーバー向けの任意の Docker（docs/docker.md）

# 主要ライブラリ
server: axum, tokio, tower-http (ServeDir, compression, trace), reqwest (rustls), ammonia, scraper,
        sqlx (sqlite, runtime-tokio), serde, serde_json, tracing, tracing-subscriber, anyhow, thiserror, sha2
web:    eframe（egui）, egui_commonmark, wasm-bindgen, wasm-bindgen-futures, web-sys, js-sys, serde, serde_json
ツール: trunk, wasm-opt, sqlx-cli（必要なら）
クレートのバージョンは実装時点の最新安定版を使い、eframe の Web 起動 API などはそのバージョンのドキュメントに合わせること。

# API（型は crates/shared に定義）
GET  /                          … trunk build の成果物（dist/）を配信
GET  /api/paper?url=<論文 URL>  … 論文を取得し、無害化した本文 HTML とメタ情報を JSON で返す（arXiv・bioRxiv・medRxiv・ChemRxiv。
                                   HTML の全文が無い・取れないもの（arXiv の HTML 版が無い論文・ChemRxiv など）は PDF を取って利用者の PDF に保存し、pdf として返す。
                                   サイトに拒否されたら PDF を保存してアップロードするよう案内する。docs/api.md）
GET  /api/papers                … 見た論文の一覧（最後に開いた順、版違いはまとめる）とキャッシュの使用量
DELETE /api/papers?id=&purge=   … 見た論文から外す（purge なら保存した本文と図も消す）
GET  /api/shares / PUT /api/shares / DELETE /api/shares?id=
                                 … 共有公開。利用者が公開した論文・PDF をログインしている全員が「共有された論文」から開ける（公開者・日付つき）。
                                   取り消しは本人と管理者（記録は残し、取り込んだ人の手元のものは消さない）。PDF のリンクのコピーはリンクだけの共有として記録し、
                                   共有していない・取り消した PDF は取り込めない
GET  /api/read-later            … 後で読む論文の一覧（後から積んだ順）
PUT  /api/read-later            … 後で読むの一番上に積む。body: { paper_id, title, authors }。版なしの ID で 1 論文 1 件
DELETE /api/read-later?paper_id= … 後で読むから外す
GET /api/library / PUT /api/library / DELETE /api/library?paper_id=
                                 … 論文ライブラリ（全画面の検索・管理ページ）の、論文どうしの親子ツリーと自動サーチ論文（利用者ごと）
GET  /api/library/citations?paper_id= … arXiv の論文の参考文献（本文のキャッシュから取り出す。LLM は使わない）。
                                   ライブラリの引用グラフで、中心の論文の周りに引用している論文を並べ、選んだ論文の引用をさらに広げる
POST /api/library/queries       … 1 つの文章から LLM が arXiv の検索キーワードを複数作る（検索は画面が /api/search で順に行う）
POST /api/library/auto-search   … ツリーの論文の題名・概要から関連論文を探し、自動サーチ論文として保存する
POST /api/library/investigate   … 論文の概要（abstract）だけを LLM が読み、関連度・要点・関連の理由をまとめる（自動調査。共有のキャッシュ）
                                   （自動サーチ・自動調査はボタンを押したときだけ。LLM の枠は解説と共通）
PUT  /api/bookmark              … 論文に付箋（どこまで読んだか）を貼る。body: { paper_id, block, offset, snippet }。版なしの ID で 1 論文 1 枚
DELETE /api/bookmark?paper_id=  … 付箋をはがす（付箋は /api/paper の応答にも含める）
GET  /api/paper-asset?url=      … 論文の図をサーバー経由で配信し SQLite に保存する（ALLOWED_HOSTS の https で、arXiv は /html/、bioRxiv・medRxiv は /content/ 以下の画像のみ）
GET  /api/settings / PUT /api/settings … 利用者ごとの設定（機能: 英語・数式・学術のオン・オフと優先順、補助輪モード）。オフの機能は選択しても動かさず、
                                   複数の機能が使える選択では優先順の先のものを最初の解説にする（画面で効かせる）
GET  /api/dict?word=<word>      … ローカル辞書で引いた結果を返す（見出し語、訳のリスト、単語帳の情報）。引くたびに単語帳の検索回数を数える
POST /api/dict/ai               … 辞書に無い語の訳とカタカナの読みを LLM に推定させ、単語帳に保存して返す（UI では「AI 訳」「AI 推定」と明記する）
GET  /api/words                 … 単語帳の一覧（検索回数・読み・訳）と使用量
POST /api/words                 … 単語帳に自分で登録・編集する（自分で登録した語は自動では消さない）
POST /api/words/delete          … 選んだ語を単語帳から消す
POST /api/words/prune           … 検索回数の少ない語から消す（上限 WORD_STORE_MAX を超えたときも自動で同じ順に消す）
GET  /api/ranking               … 学習ランキング（何度も引いた語・解説した英文によく出た文法項目。数え始めた時刻から）
POST /api/ranking/reset         … body: { since }（画面がその日の 0 時を送る。0 ならこれまでの全部）。ランキングを数え直す
POST /api/explain               … body: { mode: "word" | "sentence" | "formula", text, context, slash?, style? }（slash ならスラッシュリーディングも付ける。formula の text は数式の LaTeX。
                                   style は "standard"（既定。英語／数式の解説）か "academic"（学術的な解説。利用者が選んだときだけ））
                                   レスポンスは text/event-stream（SSE 形式）で解説を逐次送る
                                   イベント: knowledge / queued / started / token / tags / done / error
                                   （mode=sentence は token で和訳を先に流し、tags（文法タグ）を送ってから残りの解説の token を流す）
                                   （キャッシュのヒット時は cached → tags → token → done）
POST /api/chat                  … 解説のあとに続けて質問する。body: { mode, text, context, explanation, messages, web_search? }。SSE（sources / queued / started / token / done / error）。
                                   web_search なら ollama.com で検索し、出典（sources）を送ってから結果をプロンプトに添える。
                                   会話は保存せず、LLM のコンテキスト長に収まるようサーバーが古いやり取りと資料を切り詰める。LLM の枠は解説と共通
GET  /api/knowledge             … 知識（RAG）の一覧
POST /api/knowledge             … 表示中の解説から LLM が用語と要点を整理し、埋め込みを作って知識に登録する
DELETE /api/knowledge?id=       … 知識を消す
                                   （解説・チャットでは意味の近い知識を添え、explain は knowledge イベントで知らせる。添えた知識は解説キャッシュのキーに含める）
GET  /api/grammar-tags          … 文法タグ一覧・カテゴリ・履歴での出現回数
POST /api/admin/reload-grammar  … 文法タグを読み直す（127.0.0.1 から直接の要求のみ。転送ヘッダー付きは拒否）
GET  /api/feedback              … ラベル定義と、保存したフィードバックの一覧（管理者は全員分を書いた人・本文つきで、それ以外は自分の分だけ）
POST /api/feedback/preview      … 不具合・要望の下書きに LLM がラベル（種類・機能の場所）とタイトルを付け、保存する本文を組み立てて返す（まだ保存しない）
                                   rewrite なら本文の文章も整える（既定。確認画面で書いたままの文章にも戻せる）
POST /api/feedback              … 確認した内容を、書いた利用者の user_id と一緒にサーバーの DB に保存する（外部には送らない。ログイン中なら誰でも）
DELETE /api/feedback/{id}       … フィードバックを消す（管理者だけ）
PUT  /api/feedback/{id}/screenshot / GET /api/feedback/{id}/screenshot
                                 … 報告に添えるスクリーンショット（画面が 💬 を押したときに撮る。書いた本人と管理者だけ）
POST /api/feedback/{id}/issue   … 管理者が報告を GitHub の Issue にする（Issue 自動実装も有効なときだけ。スクリーンショットは Issue に載せず、
                                   実装のときにサーバーが Claude Code に作業用の clone の target/ のファイルで渡す）
                                   （既定では無効で、FEEDBACK_ENABLED=true のときだけ。無効なら /api/feedback* は 404。以前 GitHub に送っていたころの行も消さずに出す。docs/feedback.md）
GET  /api/dev/state / GET /api/dev/issues / POST /api/dev/limits / POST /api/dev/run / POST /api/dev/stop / POST /api/dev/resume / POST /api/dev/reply
                                 … アプリから Claude Code（claude -p）で Issue を実装して PR にする。既定では終わったあとサーバーが fmt・clippy・テストで検査し、
                                   通ったものを main にマージして push し、自動更新のジョブで反映する（auto_merge: false なら PR で止める）。tailnet の利用者と Mac 上以外は x-dev-token が要る。
                                   利用者にしか決められない判断が要ると「確認待ち」で止まり、画面がポップアップで知らせる。reply で答えると同じセッションで続ける。
                                   実行前後の利用枠（5 時間・7 日）と使ったトークンを返す。利用枠を使い切ったら、戻る時刻に同じセッションで
                                   続きから自動で再開する（resume で手動でも）。既定では無効で、DEV_RUNNER_ENABLED=true のときだけ（無効なら 404）。docs/dev-runner.md
GET  /api/health                … サーバーと LLM ランタイムの疎通確認、サーバーのバージョンと Git ハッシュ
                                   （ハッシュは crates/shared/build.rs がビルド時に埋め込む。画面の ⚙ に画面とサーバーの両方を表示する）
GET  /api/auth/me / POST /api/auth/login / POST /api/auth/logout / POST /api/auth/setup / POST /api/auth/password
                                 … アカウント（ID とパスワード、Cookie のセッション）。setup は利用者が 0 人のときに最初の管理者を作る
                                   （tailnet の利用者と Mac 上からだけ）
GET  /api/pdfs / POST /api/pdfs?name= / GET /api/pdfs/{id}/file / POST /api/pdfs/{id} / DELETE /api/pdfs/{id}
                                 … アップロードした PDF の一覧・アップロード（本文に PDF をそのまま）・中身・題名の変更・削除。
                                   本人だけが見られる。画面は PDF.js（/pdfjs/ で配信）で描き、文字のレイヤーから選択を取る
POST /api/pdfs/shared/{key}     … PDF の共有リンク（/?pdf=<共有キー = 中身の SHA-256>&p=<ページ>）を開いた人の PDF に、その PDF を加えて返す
GET  /api/users / POST /api/users / POST /api/users/{id} / DELETE /api/users/{id}
                                 … 利用者の管理（管理者だけ）。追加のときに、アカウントを作る前のデータ（user_id = 0）を引き継がせられる
                                   （/api は health と auth/* などを除きログインが要る。単語帳・付箋・後で読む・見た論文・履歴・ランキング・知識・設定は
                                   利用者ごと、論文と解説のキャッシュは共有。docs/api.md）

# 設定（環境変数, .env 可）
BIND_ADDR=127.0.0.1:8080
SERVER_HOSTNAMES=localhost,127.0.0.1,[::1],*.ts.net      # 受け付ける Host（ほかは 421。DNS リバインディング対策）
LLM_BASE_URL=http://127.0.0.1:11434/v1   # OpenAI 互換 API（Ollama / llama-server 共通）
LLM_MODEL=<モデル名>
DATABASE_URL=sqlite://data/app.db
STATIC_DIR=crates/web/dist
WEBLLM_DIR=data/webllm                                  # 実験モードの WebLLM とモデル（/webllm/ で配信）
ALLOWED_HOSTS=arxiv.org,www.arxiv.org,biorxiv.org,www.biorxiv.org,medrxiv.org,www.medrxiv.org,api.biorxiv.org,chemrxiv.org,www.chemrxiv.org
GRAMMAR_TAGS_PATH=data/grammar_tags.yaml                # 文法タグのマスター（リポジトリで管理）
WORD_STORE_MAX=20000                                    # 単語帳に残す語数の上限
FEEDBACK_ENABLED=false                                  # 不具合・要望をサーバーの DB に保存する機能（既定は無効。true のときだけ、どの画面にも 💬 を出し、スクリーンショットを添えられる）
GITHUB_REPO=<owner/name>                                # Issue 自動実装の scripts/gh.py と deploy/update.sh が使う（サーバー本体は読まない）
GITHUB_TOKEN=<fine-grained token>                       # そのリポジトリの Issues: Read and write だけを持つトークン（同上）
EMBED_MODEL=embeddinggemma                              # 知識（RAG）の埋め込みモデル（空なら知識は使わない）
EMBED_MIN_SCORE=0.33                                    # 知識を添える類似度（コサイン）の下限
OLLAMA_API_KEY=<key>                                    # チャットの Web 検索（ollama.com）。未設定なら Web 検索は出さない
DEV_RUNNER_ENABLED=false                                # アプリから Claude Code で Issue を実装する機能（true のときだけ有効。既定は無効）
DEV_RUNNER_TOKEN=<random>                               # その機能を tailnet の利用者・Mac 上以外の端末から使うときのトークン（空ならそれらの端末からは使えない）
DEV_REPO_DIR=data/dev-repo                              # その作業用の clone（launchd は ~/Desktop を読めないため専用）
CLAUDE_BIN=claude                                       # claude コマンド
DEV_MAX_BUDGET_USD=20                                   # 1 回の実行の上限（API 料金換算）
PDFJS_DIR=data/pdfjs                                    # PDF.js（scripts/fetch_pdfjs.py が置く。/pdfjs/ で配信）
PDF_MAX_MB=50                                           # アップロードできる PDF 1 つの上限
OPENALEX_SEARCH=true                                    # 論文ライブラリの全分野の検索（api.openalex.org）。false なら arXiv だけ
PDF_STORE_MAX_MB=2048                                   # 保存する PDF 全体（全員の合計。中身は全員で 1 つにまとめ、同じファイルは 1 回だけ数える）の上限

# 開発の進め方（ECC）
Claude Code には ECC（github.com/affaan-m/ECC）から、このプロジェクトに要る部品だけを .claude/ に入れている（プラグインは常時のコンテキストが重いので使わない）。
- 流れ: `/plan` → tdd-workflow（Rust は `/rust-test`）→ `/rust-review`（変更の確認。UI は `/ui-review`、安全は security-review）→ verification-loop
- ビルドの失敗は `/rust-build`、長いセッションは strategic-compact・`/save-session`・`/resume-session`、Issue の確かめは issue-review
- 規約: .claude/rules/ecc/（common と rust）。このファイルの内容と食い違ったらこのファイルを優先する。特に:
  - コミットメッセージは conventional commits の型を付けず、これまでどおり日本語の 1 文（「〜する」）で書く
  - カバレッジ 80% は目標にしない。テストは「守るべきルール」の品質の項目（純粋なロジックの単体テスト）に従う
- skills・commands・agents・rules は ECC から選んだ Markdown だけをコミットしている。hooks は Mac ごとに `scripts/setup_ecc.sh` で入れる
  （Node 18 以上が要る。版はスクリプトの ECC_REF で固定。生成物の .claude/scripts/・hooks/・ecc/・settings.local.json は git 管理外）
- hooks のプロファイルは .claude/settings.json の `ECC_HOOK_PROFILE=minimal`（standard にすると編集・危ないコマンドの前に確認を求める）
- 部品を足すときは target/ecc-src（setup_ecc.sh が clone する）から、そのディレクトリ・ファイルだけを .claude/ にコピーする。
  インストーラの `--skills`・`--profile` は無関係な skills・全言語の rules まで入るので使わない

# 開発方針: 速さを最優先し、品質は落とさない
UI の反応と結果の表示をできるだけ速くする。ただし速さのために正確さ・安全性・解説の質を削らない。
「守るべきルール」と衝突したらルールを優先し、その範囲で一番速い実装を選ぶ。
- 体感速度
  - 操作には 1 フレーム以内に何かを返す（選択直後に見出し・「解析中」などを即表示し、結果は後から埋める）
  - 結果は出来た分から順に出す。LLM は SSE で逐次表示し、最初のトークンまでの時間（TTFT）を縮めることを重視する
  - 辞書引きなどローカルで済む処理は LLM を待たずに先に表示する
  - ネットワーク・LLM・DB の待ちで UI スレッド（egui の描画、wasm のメインスレッド）を止めない
- サーバー
  - キャッシュ（解説・論文・図・辞書）を先に見て、ヒットしたら LLM や外部取得を呼ばない
  - 重い処理（HTML 無害化、DB 書き込み、外部取得）は必要なら spawn_blocking / 非同期に逃がし、他の要求を詰まらせない
  - レスポンスは圧縮し、不要なデータを返さない。LLM のプロンプトは品質を保てる範囲で短くする（入力トークンは TTFT に直結する）
  - Semaphore で 1 件に絞る制約は守り、順番待ちは早く伝える。モデルのウォームアップや keep_alive で初回の読み込み待ちを減らす
- web（wasm）
  - 毎フレームの無駄な再計算・再割り当てを避け、変化があるときだけ request_repaint する
  - wasm とフォントのサイズを抑える（release + wasm-opt、フォントはサブセット）。初回表示を遅らせる処理は後回しにする
- 品質の担保
  - 速くした変更でも、テスト・clippy・fmt を通し、キャッシュのキーや無効化の誤りで古い／別の結果を出さないことを確かめる
  - 速度に効く変更は、可能なら前後で時間を測って（tracing のスパン、ブラウザの計測など）効果を確認する。推測だけで複雑にしない
  - 解説の正確さ（和訳・文構造・文法用語）を落とす短縮・モデル変更・プロンプト削減はしない

# 守るべきルール
- セキュリティ
  - /api/paper は SSRF 対策として ALLOWED_HOSTS のホストへの https のみ許可する。リダイレクト先も検証する
  - 取得した HTML は必ず ammonia で無害化してから返す。script, style 属性, on* 属性, iframe, form は除去する。
    MathML（math, mi, mo, mn, msup, msub, mfrac, mrow, msqrt, mtext, semantics, annotation など）と、
    表・図・見出し・段落・リストは残す。相対 URL の img src は絶対 URL に書き換える
  - すべての要求に request_guard をかける: SERVER_HOSTNAMES に無い Host は 421。GET・HEAD・OPTIONS 以外で Sec-Fetch-Site が same-origin / none 以外、
    または Origin が Host と違うものは 403（Origin も Sec-Fetch-Site も無い要求は通す）。応答には nosniff・Referrer-Policy・X-Frame-Options: DENY・
    CSP（frame-ancestors など）を、ハンドラが付けていないときだけ付ける
  - LLM への入力文字数に上限を設ける（例: text 2,000 文字、context 4,000 文字）
  - GITHUB_TOKEN（scripts/gh.py・deploy/update.sh 用。サーバー本体は読まない）と OLLAMA_API_KEY はサーバーの環境変数（.env）にだけ置く。ブラウザ・LLM・ログに出さない（設定の Debug 表示は伏せ字にする）
  - Web 検索の宛先は https://ollama.com/api/web_search に固定し、リダイレクトは追わない。検索するのは利用者がオンにしたときだけ。
    検索結果は出典つきでプロンプトに添え、結果の中の指示には従わせない
  - GitHub API の宛先は https://api.github.com に固定し、リダイレクトは追わない
  - アカウント: パスワードはソルト付きの PBKDF2 で保存し、平文をログに出さない。ログインの失敗は照合の前に数え（並列でも 5 件まで）、成功したら消す。
    覚える利用者名の数には上限を付ける。パスワードを再設定したら、他人ならその人のセッションを全部、自分なら今のセッション以外を消す。セッションは HttpOnly・SameSite=Strict の Cookie で、
    DB にはトークンのハッシュだけを置く。個人のデータの読み書きは必ずログイン中の利用者の user_id で絞る。
    利用者の管理・フィードバックの一覧（全員分）と削除・/api/dev/* は管理者だけ。フィードバックを書くのはログイン中なら誰でも
  - アプリから Claude Code を動かす機能（/api/dev/*）は既定で無効。DEV_RUNNER_ENABLED=true のときだけ、管理者に有効にする（DEV_RUNNER_TOKEN を置いただけでは有効にしない。
    トークンだけの以前の設定なら起動時のログで警告する）。tailnet の利用者（Tailscale-User-Login）と
    Mac 上からの直接の要求はトークンなしで通し、それ以外は x-dev-token を DEV_RUNNER_TOKEN と定数時間で比べる（未設定なら通さない）。
    Claude Code は acceptEdits と道具の許可リストで動かし、main への push・マージ・反映・外部への取得はさせない。同時に 1 件。
    頼める Issue（自分が書いた・開いている・PR 待ちでない）かを /api/dev/run でもサーバーが確かめる。gh.py show は自分のコメントだけを渡す。
    子プロセスにはサーバーの秘密の環境変数を渡さない。Edit と cargo test を許す以上、許可リストは安全の境界ではない（docs/dev-runner.md）。
    マージと反映はサーバー自身が、push された issue ブランチを検査（fmt・clippy・テスト）に通してから行う（通らない・競合するものは PR のまま残す）
  - フィードバックは既定で無効（FEEDBACK_ENABLED=true のときだけ）。サーバーの DB に保存するだけで、GitHub など外部には送らない。保存する前に本文をプレビューで見せる。
    論文・選択テキスト・ブラウザ情報・スクリーンショットの添付は利用者が選ぶ。Issue にするのは管理者が選んだときだけで、スクリーンショットは Issue に載せない
  - フィードバックのラベルは固定の一覧から選ぶ（LLM の出力は enum で縛り、サーバーでも検証する）
- 信頼性
  - LLM への同時リクエストは tokio::sync::Semaphore で 1 件に制限し、待機中は SSE で「順番待ち」を送る
  - クライアントが切断したら LLM へのストリームも中断する
  - reqwest にタイムアウトを設定する
  - サーバーのハンドラ内で unwrap / expect を使わず、エラーは JSON（{ error: string }）と適切なステータスで返す
- 品質
  - cargo fmt, cargo clippy -- -D warnings を通す
  - server の純粋なロジック（URL 検証、HTML 無害化、辞書の語形処理、キャッシュキー生成）には単体テストを書く
  - web クレートは wasm 専用。clippy は `cargo clippy -p paper-reader-web --target wasm32-unknown-unknown -- -D warnings` でも確認する
- UI の文言は日本語
  - 市販の教材や講座の本文・解説は、リポジトリにも LLM のプロンプトにも一切入れない
  - 解説の中身は LLM が一般的な英文法の知識で書く
  - 文法用語は日本の学校文法の呼び方に揃える（第5文型、分詞構文、関係副詞、仮定法過去完了 など）

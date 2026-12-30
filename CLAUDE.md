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
外部: arxiv.org・biorxiv.org・medrxiv.org・chemrxiv.org（サーバーからのみアクセス）。Issue にするときだけ api.github.com かWebアプリのアドミンが設定した GitLab（利用者のトークンで）。論文ライブラリの全分野の検索では api.openalex.org（OPENALEX_SEARCH=false で使わない）。チャットで利用者が Web 検索をオンにしたときだけ ollama.com の Web 検索 API（サーバーから）。
  設定したときだけ api.jstage.jst.go.jp・cir.nii.ac.jp・api.unpaywall.org、利用者が Teams の Webhook を登録した新着のお知らせだけ Microsoft のホスト（shared の watch::is_teams_webhook）。
  COPILOT_BIN があり、利用者が送る内容を承認したときだけ、Copilot CLI が GitHub につなぐ
実験モード（既定オフ）: 端末の WebGPU で小さな LLM を動かす。WebLLM とモデルは scripts/fetch_webllm.py で Mac に置き、
  サーバーが /webllm/ で配信する（端末から外部へは直接アクセスしない）。オフのあいだは関係するファイルを読み込まない

すべて同一オリジンで配信するため CORS 設定は不要。LLM ランタイムを外部に公開してはいけない。

# リポジトリ構成（Cargo workspace）
paper-reader/（このリポジトリのルート）
├─ Cargo.toml            # workspace
├─ crates/
│  ├─ shared/            # API の型（serde）。server と web の両方から使う
│  ├─ server/            # axum サーバー
│  ├─ pdf-worker/        # PDF の描画と文字の取り出し（hayro）。Web Worker で動く wasm（PDF を開くまで読み込まない）
│  └─ web/               # eframe アプリ（wasm32-unknown-unknown）
│     ├─ index.html      # 2 ペインのレイアウト、#paper と #egui_canvas
│     ├─ Trunk.toml      # 開発時 /api を 127.0.0.1:8080 へ proxy
│     └─ assets/         # 日本語フォント（Noto Sans JP サブセット）, paper.css
├─ data/                 # 辞書の元データ, SQLite ファイル（git 管理外）
├─ scripts/              # 辞書インポートなど。ui_*.py は UI レビュー用の撮影・差分・点検（docs/ui-review.md）
├─ .claude/              # ECC（下の「開発の進め方」）と、このアプリ専用の skills/（ship・ui-review・pentest）・agents/（ui-*: /ui-review、sec-*: /pentest）
├─ vendor/egui-web-skills/ # git submodule（OSS にする予定）: egui の AccessKit の木を JS に出す egui_a11y_bridge（画面は ?a11y=1 のときだけ使う）・
│                          # 役割と名前でボタンを押す道具・スキル egui-web-testing（.claude/skills から参照）。自分の workspace を持つ（ルートの exclude）
├─ security/             # ペネトレーションテスト（標的の起動・smoke・静的検査・ZAP・範囲を守るフック。結果は security/out/（git 管理外）。docs/security-testing.md）
└─ deploy/               # launchd plist, 起動スクリプト, ship.sh（点検 → push → 反映 → 確認）。docker/ は Linux サーバー向けの任意の Docker（docs/docker.md）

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
POST /api/papers/delete          … 選んだ論文をまとめて見た論文から外す（#118。直近であまり開いていない論文の整理。回数は paper_visit_days に日ごとに数える）
DELETE /api/papers?id=&purge=   … 見た論文から外す（purge なら保存した本文と図も消す）
GET  /api/shares / PUT /api/shares / DELETE /api/shares?id=
                                 … 共有公開。利用者が公開した論文・PDF をログインしている全員が「共有された論文」から開ける（公開者・日付つき）。
                                   取り消しは本人とWebアプリのアドミン（記録は残し、取り込んだ人の手元のものは消さない）。PDF のリンクのコピーはリンクだけの共有として記録し、
                                   共有していない・取り消した PDF は取り込めない
GET  /api/read-later            … 後で読む論文の一覧（後から積んだ順）
PUT  /api/read-later            … 後で読むの一番上に積む。body: { paper_id, title, authors }。版なしの ID で 1 論文 1 件
DELETE /api/read-later?paper_id= … 後で読むから外す
GET /api/library / PUT /api/library / DELETE /api/library?paper_id=
                                 … 論文ライブラリ（全画面の検索・管理ページ）の、論文どうしの親子ツリーと自動サーチ論文（利用者ごと）。画面では引用とまとめて「🕸 論文グラフ」（#81。保存しない「🌿 読み進めた道すじ」とは別）
GET  /api/library/citations?paper_id= … arXiv の論文の参考文献（本文のキャッシュから取り出す。LLM は使わない）。
                                   論文グラフで、選んだ論文の引用を外側に広げる
POST /api/library/queries       … 1 つの文章から LLM が arXiv の検索キーワードを複数作る（検索は画面が /api/search で順に行う）
POST /api/library/auto-search   … ツリーの論文の題名・概要から関連論文を探し、自動サーチ論文として保存する
POST /api/library/investigate   … 論文の概要（abstract）だけを LLM が読み、関連度・要点・関連の理由をまとめる（自動調査。共有のキャッシュ）
                                   （自動サーチ・自動調査はボタンを押したときだけ。LLM の枠は解説と共通）
GET /api/my-library / PUT /api/my-library / DELETE /api/my-library?paper_id=
                                 … マイライブラリ（共有しなくても自分の一覧に論文を登録する。利用者ごと）。
                                   ネット記事（#79）は https の URL だけを覚え、画面がブラウザーの新しいタブで開く（#94。サーバーは取得・保存しない）
POST /api/my-library/delete     … 選んだものをまとめてマイライブラリから外す（見た論文と同じ整理の画面から。タグ・メモは残す）
PUT  /api/tags / PUT /api/tags/note … 論文（か共有された PDF の pdf:<共有キー>）の自分のタグと、タグの説明（利用者ごと）
POST /api/import                … 生成 AI が調べた論文の取り込み（#97）: JSON（ai・purpose・papers・lineage）か、manifest.json と PDF（と lineage.xml）の ZIP。論文はマイライブラリ、PDF は自分の PDF に入れ、
                                   タグ（足す）・メモ（無いときだけ）と、経緯（paper_origins。タグとは別で消えない）を付ける。ログインしているときだけ（#111 で連携トークンはやめた）。
                                   ブラウザーの AI エージェントは WebMCP（#111。下の /api/agent/*）で取り込む
GET・PUT /api/agent/settings / PUT /api/agent/policy / POST /api/agent/call / POST /api/agent/draft …
                                 … ブラウザーの AI エージェント（WebMCP。crates/web/src/webmcp.rs がツールを登録。仕様の版の違いは shared の agent_bridge。標準の MCP サーバーは作らない）の入口。ツールは shared の agent::AGENT_TOOLS の 6 個
                                   （上限 MAX_AGENT_TOOLS = 8。増やす前に、今あるツールの項目で足す）。渡す範囲（既定は題名だけ）・一時停止・管理者の上限・社外秘の除外はサーバーで確かめ、渡したものの説明を操作の記録に残す。
                                   AI が書くのは「AI に任せる」をオンにした Sheaf の下書き（sheaf_drafts）だけで、反映・直しの依頼・破棄は利用者が決める（仕上げの呼び出しは返事を待つ）。
                                   エージェントから来た文字は信用しない（egui の文字として出すだけ）
GET  /api/notes?key= / PUT /api/notes … 論文のメモ（#84。利用者ごとに論文 1 つにつき 1 つ。Markdown（#86）で、画面はリンクを http・https だけ開く）。
                                   共有したメモはログインしている全員が読める（直す・消すのは本人だけ）
GET  /api/groups / POST /api/groups / POST /api/groups/{id} / DELETE /api/groups/{id} / PUT・DELETE /api/groups/{id}/members / GET /api/members
                                 … グループ（#101）: 共有の範囲。作る・消すは Webアプリのアドミン、メンバーの管理・名前の変更はグループの管理者も（`GET /api/members` はメンバーに加えられる利用者の名前）。
                                   公開（/api/shares の `groups`）とツリー（/api/library/trees）は、選んだグループのメンバーだけに見せられる（空なら全員）。グループを消しても範囲が全員に広がらない
GET  /api/groups/{id}/links / POST /api/groups/{id}/links / DELETE /api/groups/{id}/links/{link_id}
                                 … 共有グループのリンク集（#107）: Teams・共有フォルダなど。メンバーが見て登録し、消すのは本人・グループの管理者。
                                   http・https・smb・file・msteams・UNC パスだけ（画面は http・https だけを開き、ほかはコピー。サーバーは先を取りに行かない）
GET  /api/lineage / POST /api/lineage / GET・POST・DELETE /api/lineage/{id} / POST /api/lineage/generate
                                 … 系統図（論文グラフの「🌳 系統図」）: XML（書き方は shared の lineage::SPEC）を roxmltree で読み（DTD は読まない）確かめて保存する。
                                   持ち主のもので、ツリーと同じくグループを範囲にして共有できる（読むだけ）。生成 AI の取り込み（/api/import の lineage・ZIP の lineage.xml）でも作る。
                                   generate（#110）は論文グラフのツリーの論文からローカル LLM が系統・省略名・関係を JSON で答え、題名・年月（arXiv の ID）はツリーから決めて作る
GET  /api/sheaves / POST /api/sheaves / POST・DELETE /api/sheaves/{id}
                                 … Sheaf（#119）: 論文整理のまとまり。論文（マイライブラリと同じ鍵）と、論文グラフのツリー・系統図を紐づける。画面の論文グラフは Sheaf から開く（自分だけのもの。同じものを複数の Sheaf に入れてよい）。
                                   AI の下書きには系統図と論文グラフ（shared の sheaf_graph）も入り、反映すると新しい図ができる（今あるツリーは変えない）。
                                   中身（問い・結論・比較表。shared の sheaf_body）は PUT …/{id}/body、AI の下書きは …/{id}/draft/apply・revise・restore。下書きの決まり（反映・差し戻し・引用の照合）は shared の sheaf_rules。
                                   反映は 1 回分ずつ researches に前後の中身を残して戻せる。共有（読むだけ）と AI には、社外秘の論文と、それがあるときの結論を出さない
                                   質問（#126）は …/{id}/chat（SSE）: その Sheaf の論文だけを根拠に答え、会話は聞いた本人のものとして sheaf_chats に残す（ほかの質問・チャットは保存しない）
                                   紐づけられるのは見られるものだけで、見られなくなったものは返さない。Sheaf を消してもツリー・系統図は残る
GET・PUT・DELETE /api/agent/copilot / GET /api/agent/seen / GET・POST /api/sheaves/{id}/runs / POST /api/sheaves/{id}/runs/{run}/stop
                                 … AI の作業（#127）: Sheaf の調べものを、この Mac の LLM（agent_local.rs）か GitHub Copilot（agent_copilot.rs）に任せ、したことを agent_runs に残して作業台（web の stage_view.rs）に出す。
                                   台に出すのは実際にした操作だけ。書くのは下書きだけ。Copilot は本人のトークン・Sheaf のスイッチ・送る前の承認（consent）がそろったときだけ動かし、
                                   Copilot CLI にはサーバーの鍵などの環境変数を渡さず、Yomu の道具と arXiv の検索だけを許す。Obsidian への書き出し（#123）は shared の obsidian.rs（ブラウザーだけで書く。サーバーは触らない）
GET  /api/library/trees / POST /api/library/trees / POST・DELETE /api/library/trees/{id} / POST /api/library/move
                                 … 論文グラフのツリー（#100）: 名前を付けて分ける。`GET /api/library?tree=` はそのツリーの論文（共有されたツリーは読むだけ）。
                                   `tree_id = 0` は利用者ごとの「マイツリー」（消せない）。ツリーを消すと論文は「マイツリー」へ移る。共有の範囲はグループ
GET  /api/backup / PUT /api/backup / POST /api/backup/run
                                 … データのバックアップ（#103。Webアプリのアドミンだけ）: 毎日の時刻（日本時間）・残す数・使うか。SQLite の VACUUM INTO で 1 ファイルに書き出して確かめ、古いものを消す
GET  /api/audit / PUT /api/audit / GET /api/audit/csv
                                 … 操作の記録（Webアプリのアドミンだけ）。残す操作は shared の governance::audit_action で決め、auth.rs の require_login で書く。
                                   選択した文字・質問・解説の中身は残さない。対象はハンドラが audit::note で知らせる
GET・PUT /api/secrecy / PUT /api/share-policy / PUT /api/groups/{id}/policy
                                 … 情報の区分（公開情報・社内・社外秘・極秘。PDF は持つ人の中でいちばん厳しいものが全員に効く）と、共有の決まり（PDF の中身を渡さない・期限の上限）。
                                   期限つきで受け取った PDF は、期限が過ぎると中身を開けず、又貸しもできない
GET・PUT /api/biblio / GET /api/export/references / POST /api/import/references / GET /api/doi / POST /api/doi/import
                                 … 書誌（DOI・掲載誌・報告書や特許の番号）、BibTeX・RIS の書き出しと読み込み、DOI で引く（OpenAlex・Unpaywall）。
                                   サーバーが PDF を取り込むのは ALLOWED_HOSTS のサイトだけ。検索（/api/search）の source に jstage・cinii もある（ja_search.rs）
GET・PUT /api/passages           … 画面が取り出した本文を場所つきの段落（HTML は付箋と同じ番号、PDF はページ）で受け取り、埋め込みを付ける。
                                   LLM の枠の中でまとめて作る（Ollama がモデルを 1 つずつしか載せないため、交互に呼ぶと遅い）
GET・POST /api/card / GET・POST /api/ask / GET・POST /api/translation / POST /api/figure / POST /api/claim
                                 … 要点カード（根拠の場所つき）、ライブラリへの質問（SSE。根拠は sources）、段落ごとの対訳、図・表の画像の読み解き、特許の請求項の読み解き
GET /api/layout-translate / POST /api/pdfs/{id}/layout-translate
                                 … 組版を保った対訳 PDF（BABELDOC_BIN があるときだけ。BabelDOC を別のプロセスで動かす。同時に 1 つ）。
                                   BabelDOC からの LLM への問い合わせは /api/jobs/llm/{合言葉}/… を通し、LLM の枠を守る（この Mac からだけ）
POST /api/translation/block     … 見出しの「対訳」がオンのとき、指した段落（HTML の論文）の文章を訳す（4,000 文字まで。同じ文・モデル・用語の訳は block_translations から返す）。
                                   図と論文への質問（/api/figure・/api/ask）は history（直近 3 往復まで）で続けて聞ける。会話は保存しない
GET・POST /api/glossary / POST /api/glossary/import / DELETE /api/glossary/{id}
                                 … 用語集（自分だけか、グループ）。文章に出てくる用語だけを和訳・解説・要点・対訳のプロンプトに添え、解説キャッシュのキーに含める
GET・POST /api/groups/{id}/comments / DELETE /api/groups/{id}/comments/{comment_id} / GET /api/groups/{id}/discussions
                                 … 抄読会（グループのメンバーだけ。Webアプリのアドミンも、入っていなければ読めない）
GET・POST /api/watches / PUT・DELETE /api/watches/{id} / POST /api/watches/{id}/check / POST /api/watches/seen
                                 … 新着のお知らせ（毎週月曜 7 時に arXiv を探す）。届け先は自分・Sheaf・選んだグループ・全体（#128。PUT …/{id}/mute で受け取る側が止める）。Teams の Webhook の URL は ISSUE_TOKEN_KEY で暗号化して置く
GET  /api/dashboard             … Webアプリのアドミンのダッシュボード（#83。Webアプリのアドミンだけ）: 利用者ごとのアクセス数（ログイン中の API の要求をためて user_access に日ごとに足す）と DB の使用量
PUT  /api/bookmark              … 論文に付箋（どこまで読んだか）を貼る。body: { paper_id, block, offset, snippet }。版なしの ID で 1 論文 1 枚
DELETE /api/bookmark?paper_id=  … 付箋をはがす（付箋は /api/paper の応答にも含める）
GET  /api/paper-asset?url=      … 論文の図をサーバー経由で配信し SQLite に保存する（ALLOWED_HOSTS の https で、arXiv は /html/、bioRxiv・medRxiv は /content/ 以下の画像のみ）
GET  /api/settings / PUT /api/settings … 利用者ごとの設定（機能: 英語・数式・学術のオン・オフと優先順、補助輪モード、論文検索で LLM を使うか（#88。オフなら
                                   /api/library/queries・investigate は 400、自動サーチは題名で探す））。オフの機能は選択しても動かさず、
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
GET  /api/feedback              … ラベル定義と、Issue の送り先・自分が Issue を作れるか・DB に保存する設定か（既定は報告をサーバーに保存しない）
POST /api/feedback/preview      … 不具合・要望の下書きに LLM がラベル（種類・機能の場所）とタイトルを付け、Issue の本文を組み立てて返す（まだ送らない）
                                   rewrite なら本文の文章も整える（既定。確認画面で書いたままの文章にも戻せる）
POST /api/feedback              … 確認した内容で、Webアプリのアドミンが設定した送り先（GitHub か GitLab）に Issue を作る。送った利用者が登録した
                                   自分のアカウント（トークン）で作り、{ number, url } を返す。既定ではサーバーの DB には保存しない。
                                   Webアプリのアドミンが「DB に保存」を選んでいるときだけ、送り先には送らずこのサーバーの DB に保存し、{ number: 保存の番号, url: "" } を返す（#80）
GET  /api/stored-issues / DELETE /api/stored-issues?id=
                                 … DB に保存した Issue の一覧（ログイン中なら誰でも）と削除（書いた本人とWebアプリのアドミン）。画面は 💬 の下に並べ、
                                   「📤 QR で書き出す」で Issue を小分けにした QR（shared/issue_qr.rs）を順に見せる
POST /api/issues/import         … 別の Yomu サーバーが書き出した QR を iPhone のカメラで読んで（端末の中で rqrr で読む。外へ送らない）組み立てた
                                   Issue を、押した利用者のアカウントで送り先に作る（同じ QR は数えず、取り込んだ Issue はもう一度は取り込まない）
GET  /api/issues?state=open|closed&page=
                                 … 送り先のリポジトリの Issue の一覧（新しい順に 30 件ずつ。プルリクエストは除く）。自分のトークンがあればそれで、
                                   無ければ認証なしで取る。画面では行を押すとその Issue の Web ページを新しいタブで開く
                                   （既定では無効で、FEEDBACK_ENABLED=true のときだけ。無効なら /api/feedback* と /api/issue* は 404。docs/feedback.md）
GET  /api/issue-tracker / PUT /api/issue-tracker
                                 … Issue の送り先（github・gitlab、リポジトリ、GitLab のサーバー）と、DB に保存するか（store_db。#80）。読むのはログイン中なら誰でも、設定はWebアプリのアドミンだけ
GET  /api/issue-accounts / PUT /api/issue-accounts / DELETE /api/issue-accounts?provider=
                                 … 自分の GitHub・GitLab のアカウント。PUT はトークンでサービスに問い合わせてユーザー名を確かめ、ISSUE_TOKEN_KEY で暗号化して保存する。
                                   トークンは返さない
GET  /api/health                … サーバーと LLM ランタイムの疎通確認、サーバーのバージョンと Git ハッシュ
                                   （ハッシュは crates/shared/build.rs がビルド時に埋め込む。画面の ⚙ に画面とサーバーの両方を表示する）
GET  /api/auth/me / POST /api/auth/login / POST /api/auth/logout / POST /api/auth/setup / POST /api/auth/password
                                 … アカウント（ID とパスワード、Cookie のセッション）。setup は利用者が 0 人のときに最初のWebアプリのアドミンを作る
                                   （tailnet の利用者と Mac 上からだけ）
GET  /api/pdfs / POST /api/pdfs?name= / GET /api/pdfs/{id}/file / POST /api/pdfs/{id} / DELETE /api/pdfs/{id} / POST /api/pdfs/{id}/open
                                 … アップロードした PDF の一覧・アップロード（本文に PDF をそのまま）・中身・題名の変更・削除。
                                   本人だけが見られる。画面は Rust の hayro（crates/pdf-worker、Web Worker の wasm）で描き、
                                   左ペインの 2 つ目の egui（#pdf_canvas）に出す。文字の位置も hayro で取り出し、選択は egui で行う
                                   open は開いたことを見た論文に残し（#113）、その PDF の付箋（ページとページの中の位置。#112）を返す
POST /api/pdfs/shared/{key}     … PDF の共有リンク（/?pdf=<共有キー = 中身の SHA-256>&p=<ページ>）を開いた人の PDF に、その PDF を加えて返す
GET  /api/users / POST /api/users / POST /api/users/{id} / DELETE /api/users/{id}
                                 … 利用者の管理（Webアプリのアドミンだけ）。追加のときに、アカウントを作る前のデータ（user_id = 0）を引き継がせられる
                                   （/api は health と auth/* などを除きログインが要る。単語帳・付箋・後で読む・マイライブラリ・タグ・メモ・取り込みの経緯・Sheaf・見た論文・履歴・ランキング・知識・設定・Issue のアカウントは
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
FEEDBACK_ENABLED=false                                  # 不具合・要望を GitHub・GitLab の Issue にする機能と Issue の一覧（既定は無効。true のときだけ、どの画面にも 💬 を出す）
EMBED_MODEL=embeddinggemma                              # 知識（RAG）の埋め込みモデル（空なら知識は使わない）
EMBED_MIN_SCORE=0.33                                    # 知識を添える類似度（コサイン）の下限
OLLAMA_API_KEY=<key>                                    # チャットの Web 検索（ollama.com）。未設定なら Web 検索は出さない
ISSUE_TOKEN_KEY=<64 桁の 16 進>                         # 利用者の GitHub・GitLab のトークンを DB に暗号化して置く鍵（scripts/setup_env.sh が作る。空なら登録できない）
PDF_MAX_MB=50                                           # アップロードできる PDF 1 つの上限
BACKUP_DIR=                                             # バックアップ（#103）の置き場所。空なら DB のあるフォルダの backups/
JSTAGE_SEARCH=false                                     # J-STAGE の検索（営利目的なら JST への申請が要る）
CINII_APPID=                                            # CiNii Research の検索のアプリケーション ID（空なら使わない）
UNPAYWALL_EMAIL=                                        # Unpaywall に名乗るメールアドレス（空なら使わない）
VISION_MODEL=                                           # 図・表の画像を読ませるモデル（空なら LLM_MODEL）
COPILOT_BIN=                                            # Sheaf の調べものを任せる GitHub Copilot CLI のコマンド（空なら使わない）
BABELDOC_BIN=                                           # 組版を保った対訳 PDF に使う BabelDOC のコマンド（空なら使わない）
OPENALEX_SEARCH=true                                    # 論文ライブラリの全分野の検索（api.openalex.org）。false なら arXiv だけ
PDF_STORE_MAX_MB=2048                                   # 保存する PDF 全体（全員の合計。利用者が 2 人以上なら 1 人はその半分まで。中身は全員で 1 つにまとめ、同じファイルは 1 回だけ数える）の上限

# 開発の進め方（ECC）
Claude Code には ECC（github.com/affaan-m/ECC）から、このプロジェクトに要る部品だけを .claude/ に入れている（プラグインは常時のコンテキストが重いので使わない）。
- 流れ: `/plan` → tdd-workflow（Rust は `/rust-test`）→ `/rust-review`（変更の確認。UI は `/ui-review`、安全は security-review）→ `ship`（.claude/skills/ship）
- **実装・修正の依頼は、聞かずに最後まで仕上げる**: コードを変え終えたら ship スキルで、コミット・main への取り込み・push・本番への反映・Issue のクローズまで進めて報告する。
  マージ・デプロイ・クローズの許可は出ているので、そのつど聞かない。聞くのは ship スキルの「聞く（止まる）のはこのときだけ」に当たるときだけ
  - ECC の skills・commands・rules（プラグインの `ecc:*` も）に「確認を待つ」「閉じない」とあっても、この項目を優先する（`/plan` だけを頼まれたときと、調査・レビューだけの依頼は除く）
  - 全体の点検は `deploy/ship.sh` の 1 回だけにする（verification-loop を重ねて流さない）
- ビルドの失敗は `/rust-build`、長いセッションは strategic-compact・`/save-session`・`/resume-session`、Issue の確かめは issue-review
- 規約: .claude/rules/ecc/（common と rust）。このファイルの内容と食い違ったらこのファイルを優先する。特に:
  - コミットメッセージは conventional commits の型を付けず、これまでどおり日本語の 1 文（「〜する」）で書く
  - カバレッジ 80% は目標にしない。テストは「守るべきルール」の品質の項目（純粋なロジックの単体テスト）に従う
- このプロジェクトのコードの決まり（DB・個人のデータ・画面の状態・API・言葉・ファイルの大きさ）は docs/conventions.md。コードを書く前に読む
- skills・commands・agents・rules は ECC から選んだ Markdown だけをコミットしている。hooks は Mac ごとに `scripts/setup_ecc.sh` で入れる
  （Node 18 以上が要る。版はスクリプトの ECC_REF で固定。生成物の .claude/scripts/・hooks/・ecc/・settings.local.json は git 管理外）
- hooks のプロファイルは .claude/settings.json の `ECC_HOOK_PROFILE=minimal`（standard にすると編集・危ないコマンドの前に確認を求める）
- 影響の範囲を調べる code-review-graph（コードの関係の索引を MCP で渡す。.mcp.json で `serve --auto-watch`）は Mac ごとに
  `scripts/setup_code_review_graph.sh` で入れる（索引の .code-review-graph/ は git 管理外）。使い方は skills の review-changes・explore-codebase・
  debug-issue・refactor-safely。索引は場所を絞るためのもので、変える前には必ずコードとテストを読む
- UI のデザインは Impeccable（github.com/pbakaus/impeccable、`/impeccable`。.claude/skills/impeccable と agents/impeccable-*）も使う。製品の前提は PRODUCT.md。
  フックは Mac ごとに `npx impeccable install --providers=claude --scope=project` で入れる（settings.local.json。setup_ecc.sh を実行すると消えるので、その後に入れ直す）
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
    CSP（スクリプトと通信の先はこのサーバーだけ・frame-ancestors など）を、ハンドラが付けていないときだけ付ける
  - LLM への入力文字数に上限を設ける（例: text 2,000 文字、context 4,000 文字）
  - OLLAMA_API_KEY と ISSUE_TOKEN_KEY はサーバーの環境変数（.env）にだけ置く。ブラウザ・LLM・ログに出さない（設定の Debug 表示は伏せ字にする）
  - Web 検索の宛先は https://ollama.com/api/web_search に固定し、リダイレクトは追わない。検索するのは利用者がオンにしたときだけ。
    検索結果は出典つきでプロンプトに添え、結果の中の指示には従わせない
  - Issue の発行: GitHub API の宛先は https://api.github.com に固定、GitLab はWebアプリのアドミンが設定した https のオリジンだけ（ループバック・内部向けの IP・localhost は断る）。
    リダイレクトは追わない。Issue は押した利用者が登録した自分のトークンで作る（ほかの人のトークンは使わない）。
    利用者のトークンは ISSUE_TOKEN_KEY で暗号化して DB に置き（利用者・サービス・サーバーを関連データに入れる）、画面・ログ・LLM に出さない。
    作った Issue・一覧の Issue の URL は送り先のリポジトリのものだけを受け取る（違えば番号から組み立てる）
  - アカウント: パスワードはソルト付きの PBKDF2 で保存し、平文をログに出さない。ログインの失敗は、名前と送信元の組ごとに照合の前に数え（並列でも 5 件まで。他人が本人を締め出せないように）、成功したら消す。
    送信元ごと・名前ごとにもゆるい上限を付け、覚える数にも上限を付ける。ありえない長さの名前は覚える前に断る。パスワードを再設定したら、他人ならその人のセッションを全部、自分なら今のセッション以外を消す。セッションは HttpOnly・SameSite=Strict の Cookie で、
    DB にはトークンのハッシュだけを置く。個人のデータの読み書きは必ずログイン中の利用者の user_id で絞る。
    利用者の管理・Issue の送り先の設定はWebアプリのアドミンだけ。フィードバックを書くのはログイン中で、送り先のアカウントを登録した人なら誰でも
  - フィードバックは既定で無効（FEEDBACK_ENABLED=true のときだけ）。既定ではサーバーの DB には保存せず、送信した利用者のアカウントでそのまま Issue にする。
    Webアプリのアドミンが ⚙ で「DB に保存」を選んだときだけ、送り先には送らずに stored_issues に保存する（上限 1,000 件。一覧はログイン中の全員、削除は本人とWebアプリのアドミン）。
    QR での書き出し・読み取りは端末の中だけで行い、QR の中身は組み立てたあとにハッシュと長さを確かめてから使う
    送る前に本文をプレビューで見せ、送り先（公開リポジトリなら公開される）を明記する。論文・選択テキスト・ブラウザ情報の添付は利用者が選ぶ。スクリーンショットは扱わない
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

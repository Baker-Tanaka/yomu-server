# API

型は [crates/shared](../crates/shared) に定義しています。

## すべての要求にかける確認

- **Host の検証（DNS リバインディング対策）**: Host（HTTP/2 は URI の authority）が `SERVER_HOSTNAMES`（既定 `localhost,127.0.0.1,[::1],*.ts.net`）に無ければ 421。
  ポートは見ない。`*.example.com` はそのサブドメイン（`example.com` 自身は含まない）、`*` はすべて。社内のホスト名や IP でつなぐなら足す
- **別サイトからの書き込みを断る（CSRF 対策）**: GET・HEAD・OPTIONS 以外で、`Sec-Fetch-Site` が `same-origin` / `none` 以外か、
  `Origin` が Host と違う（scheme の既定ポートは無視して比べる。`Origin: null` も）ものは 403。`Origin` も `Sec-Fetch-Site` も無い要求（curl・スクリプト）は通す。
  Cookie の要らない `POST /api/admin/reload-grammar` もこれで守る
- **防御用のヘッダー**: ハンドラが付けていなければ `X-Content-Type-Options: nosniff`・`Referrer-Policy: same-origin`・`X-Frame-Options: DENY`・
  `Content-Security-Policy: frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'` を付ける（断った応答にも）。
  script-src は wasm（画面と PDF の描画の Worker）・WebLLM の確認が要るので、まだ絞っていない

## アカウント

`/api` は、下の「ログインせずに使える」もの以外はログインが要ります（無ければ 401 と `{ "error": "ログインしてください" }`）。
ログインすると `pr_session` の Cookie（HttpOnly・Secure・SameSite=Strict、30 日）が付き、以降の要求はその利用者として扱います。

- 利用者ごとに分けるデータ: 単語帳（検索回数・読み・訳）、付箋、後で読む、見た論文、履歴、学習ランキング、知識（RAG）、設定（機能のオン・オフと優先順）、Issue 用の GitHub・GitLab のアカウント
- 全員で共有するデータ: 論文・図のキャッシュ、解説のキャッシュ、辞書、文法タグ、PDF の中身（`pdf_blobs`。同じファイルは 1 回だけ保存する。
  一覧・題名など利用者ごとの部分は `pdf_docs` で、見られるのは持っている人だけ）。サーバーが論文のサイトから取ってきた PDF は、ほかの利用者が同じ論文を開いたときにも使う
- Webアプリのアドミンだけ: 利用者の管理（`/api/users`）、Issue の送り先の設定（`PUT /api/issue-tracker`）。文法タグの読み直しは今までどおり Mac 上から直接の要求だけ

ログインせずに使える: `GET /api/health`、`GET /api/auth/me`、`POST /api/auth/login`、`POST /api/auth/logout`、`POST /api/auth/setup`、`POST /api/admin/reload-grammar`

- `GET /api/auth/me` → `{ user: { id, name, admin } | null, setup_required }`（`setup_required` は利用者が 1 人もいないとき true）
- `POST /api/auth/login` body: `{ name, password }` → `/api/auth/me` と同じ形と Cookie。違えば 401。
  同じ送信元から同じ利用者名で 5 回続けて失敗すると 1 分間はログインできない（401）。照合（PBKDF2）の前に失敗 1 回分を数え、成功したら消すので、
  並列に大量に送っても照合まで進むのは 5 件まで。失敗を覚える利用者名は 1 万件までで、いっぱいのあいだは新しい名前のログインを 503 で断る
  （古い記録を追い出すと、狙った名前の記録も消せてしまうため）
- `POST /api/auth/logout` → セッションを消し、Cookie を消す
- `POST /api/auth/setup` body: `{ name, password }` → 最初のWebアプリのアドミンを作ってログインする。利用者がいれば 409。
  tailnet の利用者（`Tailscale-User-Login`）か Mac 上からの直接の要求だけ（それ以外は 403）
- `POST /api/auth/password` body: `{ current, new }` → 自分のパスワードを変える（ほかの端末のセッションは切る）
- `GET /api/users`（Webアプリのアドミン）→ `{ users: [{ id, name, admin, created_at }], legacy_data }`（`legacy_data` はアカウントを作る前のデータがまだ誰にも引き継がれていないか）
- `POST /api/users`（Webアプリのアドミン）body: `{ name, password, admin, inherit_legacy }` → 追加した 1 人。
  `inherit_legacy` ならアカウントを作る前のデータ（`user_id = 0`）をこの利用者に付け替える。同じ名前（大文字小文字は区別しない）は 409
- `POST /api/users/<id>`（Webアプリのアドミン）body: `{ password?, admin? }` → パスワードの再設定・権限の変更。最後のWebアプリのアドミンは外せない。
  パスワードを再設定したら、他人ならその人のセッションをすべて、自分なら今の Cookie のセッション以外を消す
- `DELETE /api/users/<id>`（Webアプリのアドミン）→ 利用者と、その人の個人のデータを消す（自分は消せない）

利用者名は半角英数字と `._-` の 1〜32 文字、パスワードは 8〜128 文字。パスワードは PBKDF2-HMAC-SHA256（60 万回・ソルト付き）で保存し、
セッションは Cookie のトークンの sha256 だけを `sessions` に保存します。

## PDF

ログインしていれば誰でもアップロードできます。見られるのはアップロードした本人と、本人が共有リンクを渡した相手、
本人が「全員に公開」したときはログインしている全員です（共有公開を参照）。
中身は `pdf_blobs` に SHA-256 ごとに 1 つだけ置き（全員で共通）、利用者ごとの一覧・題名・開いた時刻は `pdf_docs` に置いて中身を指します。
誰も持たなくなった中身は、`pdf_docs` の削除のトリガーで消えます。

- `GET /api/pdfs` → `{ items: [{ id, title, filename, size, created_at, last_opened_at, share_key }], used_bytes, store_max_bytes, file_max_bytes }`（最近開いた順、500 件まで。`used_bytes` は全員の中身の合計で、同じファイルは 1 回だけ数える。`share_key` は中身の SHA-256 の 16 進 64 桁）
- `POST /api/pdfs?name=<ファイル名>` 本文に PDF の中身をそのまま（`Content-Type: application/pdf`）→ 保存した 1 件
  - 先頭 1KB に `%PDF-` が無ければ 400。1 つ `PDF_MAX_MB`（既定 50）まで、全員の合計 `PDF_STORE_MAX_MB`（既定 2048）まで。利用者が 2 人以上なら 1 人はその半分まで（超えたら 400）
  - 同じ人が同じファイル（sha256 が同じ）を上げたら、前のものを返す。ほかの人が同じファイルを持っていれば中身は増やさない（上限にも数えない）。題名はファイル名から拡張子を除いたもの
- `GET /api/pdfs/<id>/file` → PDF の中身（`Content-Security-Policy: sandbox`、`nosniff`。開いた時刻を記録する）
- `POST /api/pdfs/<id>` body: `{ title }` → 題名を変えた 1 件（200 文字まで）
- `DELETE /api/pdfs/<id>` → `{ deleted }`（その PDF の公開・リンクの共有も取り消す。取り込んだ人の手元の PDF は消さない）。
  題名を変えると、公開中の題名もそろえる
- `POST /api/pdfs/shared/<共有キー>` → 共有リンク（`/?pdf=<共有キー>&p=<ページ>`。選んだ範囲のリンク（#93）は `&q=<選んだ文字>` も付く。
  サーバーは `q` を使わず、画面がそのページでその文字を探して選ぶ）の PDF を、開いた人の PDF に加えた 1 件
  （すでに持っていればそれ。共有した人の題名・ファイル名で加え、中身は写さない）。キーの形が違えば 400、誰も持っていなければ 404。
  共有キーは中身の SHA-256 なので、PDF を持っている人かリンクを受け取った人にしか分からない。
  取り込めるのは、取り消していない共有（`shares`。リンクのコピーでも記録する）がある PDF か、論文のサイトから取ってきた PDF（fetched）だけ

## 共有公開

利用者が公開した論文・PDF を、ログインしている全員が論文ライブラリの「共有された論文」から開けます。
論文の本文と解説のキャッシュはもともと共有なので、論文は ID を知らせるだけです。単語帳・付箋・履歴・知識は共有しません。

- `GET /api/shares` → `{ items: [{ id, kind: "paper"|"pdf", ref_id, title, authors, note, owner, mine, listed, created_at }] }`
  （全員に公開されているもの（listed）と、自分のリンクだけの共有。新しい順に 500 件まで）
- `PUT /api/shares` body: `{ kind, ref_id, title, authors?, note?, listed? }` → `{ id }`
  - paper の `ref_id` は arXiv・bioRxiv・medRxiv・ChemRxiv の論文 ID（版なしで保存）。pdf は自分の PDF の共有キー
  - 同じものをもう一度公開したら題名などを更新する。`listed: false`（PDF のリンクのコピー）で、公開済みのものを一覧から外さない。1 人 1000 件まで
- `DELETE /api/shares?id=` → 204（取り消し。本人かWebアプリのアドミン。行は消さず `revoked_at`・`revoked_by` を残す）
  - 取り消した PDF は新しく取り込めない。すでに取り込んだ人の手元の PDF・見た論文は消さない
  - 利用者を消すと、その人の公開は取り消す（記録は残す）

画面は Rust の hayro（`crates/pdf-worker`。Web Worker で動く wasm で、PDF を開くまで読み込まない）でページを描き、
左ペインの 2 つ目の egui（`#pdf_canvas`）に出します。文字と位置も hayro で取り出し、語・文の選択は egui で行います（選んだものは本文の選択と同じく解説ペインへ）。
表示中の論文の ID は `pdf-<id>` で、履歴・見た論文・付箋にもこの ID で残ります。
- `POST /api/pdfs/{id}/open` body: `{ source_url? }` → `{ bookmark? }`（#112・#113。画面が PDF を開いたときに呼ぶ。自分の PDF でなければ 404）
  - 見た論文（`paper_visits`）に `pdf-<id>` を残す（HTML の論文と同じ一覧に出て、そこから開ける）。`source_url` は論文の URL から開いたときのその URL で、
    ALLOWED_HOSTS の https の論文の URL だけを使い、ほかは捨てる（無ければ前に残した URL を保ち、初めてなら `/api/pdfs/{id}/file`）
  - その PDF の付箋を返す。PDF の付箋は `block` = ページ（1 から）、`offset` = ページの上端からの位置（点）で、画面はページの左に印を出し、開くとそこへ移る
    （`crates/shared/src/pdf_bookmark.rs`。共有リンクのページがあればそちらへ移り、付箋は印だけ）
  - PDF を消すと、その PDF の見た論文と付箋も消す
- PDF のタグ・メモは共有キー（`pdf:<共有キー>`）に付ける（HTML の論文の右ペインと同じ「タグ・メモ」）
目次と残りの読書時間（#91）は、最初のページを描いたあとに Worker が全ページ（400 ページまで）の文字から見出しとページごとの語数を数えて作ります
（`WorkerRequest::Outline`。`crates/shared/src/pdf_outline.rs`）。暗くして描くときは、ページの中の画像の枠を除いて明るさを反転します（#92。`darken_except`）。

## 論文・辞書・解説

- `GET /api/paper?url=<論文 URL>` → `{ id, title, html, source_url, bookmark?, pdf? }`（bookmark は付箋 `{ block, offset, snippet, updated_at }`）
  - arXiv: abs / pdf / html の URL から論文 ID を取り出し、`https://arxiv.org/html/<id>` を取得します
  - bioRxiv・medRxiv（`https://www.biorxiv.org/content/10.1101/<DOI>v<版>` など。`.full` `.full.pdf` が付いていてもよい）:
    版が無ければ `api.biorxiv.org` で最新の版を引き、全文の HTML（`.full`）を取って arXiv と同じく無害化して返します。
    論文 ID は `biorxiv-<DOI の 10.1101/ の後>v<版>`（medRxiv は `medrxiv-`）
    - 全文の HTML が無い・取れないときは PDF（`.full.pdf`）を取り、利用者の PDF（`pdf_docs`、ファイル名 `<論文 ID>.pdf`）に保存して
      `pdf: PdfItem` を返します（`html` は空。画面は PDF 表示で開く）。次からは保存済みの PDF を返し、サイトにはアクセスしません。
      ほかの利用者が取ってきた同じ論文の PDF があれば、それを開いた人の PDF に加えて返します（`pdf_docs.fetched = 1` のものだけ。アップロードした PDF は使わない）
  - arXiv で HTML 版が無い（404）論文は、`https://arxiv.org/pdf/<id>` を取って同じく `pdf` で返します（ファイル名 `arxiv-<id>.pdf`。
    題名は abs ページの `citation_title`）。論文グラフの引用（参考文献）は HTML 版が無い論文では使えません
  - ChemRxiv（`https://chemrxiv.org/engage/chemrxiv/article-details/<記事 ID>`）: 本文は PDF だけなので、公開 API
    （`/engage/chemrxiv/public-api/v1/items/<記事 ID>`）で PDF の URL と題名を引き、PDF を取って同じく `pdf` で返します（ファイル名 `chemrxiv-<記事 ID>.pdf`）
  - 取得先・リダイレクト先・API が返した PDF の URL は、すべて ALLOWED_HOSTS の https に限ります。PDF は `PDF_MAX_MB`・`PDF_STORE_MAX_MB` の範囲で保存します
  - サイトが自動アクセスを防ぐ仕組みで拒否したとき（HTTP 403 / 429 / 503、確認のページ）は 502 で、ブラウザで PDF を保存して
    論文ライブラリの「手元の論文」の「PDF」からアップロードするよう案内します。SSRN は扱いません
  - HTML の結果は SQLite の `paper_cache` に論文 ID をキーとして保存します
- `GET /api/dict?word=<単語>` → `{ query, headword, meanings: [string], related: [{ headword, meanings }] }`
  - 前後の記号と所有格の 's を除いて小文字化し、完全一致で検索します
  - 見つからなければ語形変化を還元して順に試します（-ies→-y, -s, -es, -ves→-f/-fe, -ied→-y, -ed/-ing→e/なし,
    子音重ね（running→run）, -ier/-iest→-y, -er/-est）
  - 入力した語そのものが見出し語にある場合（running, used など）も、動詞の原形（run, use）を `related` に入れます。
    辞書の「goの過去」「childの複数形」のような記述からも原形（go, child）を取り出します
  - 見つからない場合は `headword: null`。辞書が未投入なら 503
  - 引くたびに単語帳（word_notes）の検索回数を 1 増やします（見出し語があればその語、無ければ検索語）。
    応答の `note` に単語帳の情報（`kana`, `meanings`, `kana_source` / `meanings_source`: `llm` | `user`, `lookup_count`, `ai_checked`）、
    `store` に使用量 `{ count, max }` を付けます
- `POST /api/dict/ai` body: `{ word, context }` → `/api/dict` と同じ形
  - 辞書に無い語の訳（`meanings`）と、カタカナの読み（`kana`）をローカル LLM に推定させ、単語帳に保存して返します（保存済みなら LLM を呼ばない）
  - 構造化出力（JSON）で受け取り、読みはカタカナだけのとき、訳は 4 個・1 つ 80 文字までを使います。自分で登録した訳・読みは上書きしません
  - LLM への同時リクエストは解説と同じ 1 件の枠を使い、90 秒待っても空かなければ 503。context は 600 文字に切り詰めます
- `GET /api/words?q=<前方一致>&sort=count|recent|alpha&offset=<0〜>` → `{ items: [単語帳の 1 語（dict_summary に辞書の最初の訳）], total, store }`（100 語ずつ）
- `POST /api/words` body: `{ word, kana, meanings }` → 保存した 1 語（自分で登録。空の項目は変えない。meanings は改行・「、」区切り）
- `POST /api/words/delete` body: `{ words: [string] }` → `{ deleted, store }`（1,000 語まで）
- `POST /api/words/prune` body: `{ count }` → `{ deleted, store }`（検索回数の少ない順・同じなら古い順に消す。自分で登録した語は残す）
- `GET /api/ranking` → `{ since, words: [{ word, count, meaning, kana }], grammar: [{ tag_id, name, category, hint, count }], lookups, sentences }`
  - 学習ランキング。単語は期間中に辞書で引いた回数の多い順（同じなら最近）に 30 語。ごく基本的な機能語（the, of, for, we など）と 1 文字の語は出さない
  - 文法は期間中に解説した英文（履歴）の文法タグの数の多い順に 20 項目
  - `since` は数え始めた時刻（UNIX 秒）。0 ならこれまでの全部で、単語は単語帳の累計の検索回数を使う。
    期間を区切るため、`/api/dict` で引くたびに `word_lookups` に 1 件残す（新しい 10 万件まで）
- `POST /api/ranking/reset` body: `{ since }` → `GET /api/ranking` と同じ形（`since` は 0 か、今から 2 日前までの時刻。web はその日の 0 時を送る。記録は消さない）
- `POST /api/explain` body: `{ mode: "word" | "sentence" | "formula", text, context, regenerate?, slash?, style? }`（`formula` の `text` は数式の LaTeX。単語と同じく 1 回の生成で、`tags` は送らない） → `text/event-stream`
  - `style`: `"standard"`（省略時。単語・英文は英語の解説、数式は数式の解説）か `"academic"`（学術的な解説: ひとことで・背景となる概念・論文の中での位置づけ・読むときのポイント）。
    `academic` は対象によらず 1 回の生成で、和訳の先出し・`tags`・スラッシュリーディングは無い。キャッシュは `standard` と別に持つ
  - `slash: true` なら英文の解説の先頭（和訳の次）に「## スラッシュリーディング」を入れる。キャッシュのキーには有無を含めるが、
    片方しか無ければそれを返す（web は設定に合わせて節を隠すか、「付けて解説し直す」を出す）
  - `event: queued`（ほかの解説の生成待ち）→ `event: started` → `event: token`（data は追記する文字列）… → `event: done`
  - 登録した知識（RAG）が対象に近ければ、最初に `event: knowledge`（data は `[{ id, term }]`）を送る（キャッシュのヒット時も同じ）。
    知識は解説のユーザーメッセージに添え（英文の和訳には添えない）、キャッシュのキーに内容ごと含める
  - 英文は `token`（「## 和訳」と和訳）… → `event: tags` → `token`（文構造・文法ポイント・語句）… の順。キャッシュのヒット時は `cached` → `tags` → `token`（全文）
  - `tags` の data: `[{ tag_id, name, category, span, hint, guide }]`（`guide` は `{ summary, form, examples: [{ en, ja }], toeic, caution }`）
  - 失敗時は `event: error`（data はエラーメッセージ）。入力の検証エラーは 400 と `{ "error": "..." }`
  - text は 2,000 文字、context は 4,000 文字まで。LLM への同時リクエストは 1 件で、クライアントが切断すると生成も止めます
  - 最後まで生成できた解説は `explain_cache` に保存します。キーは `sha256(LLM_MODEL, mode, text, context, プロンプトのバージョン)`。
    次に同じ解説を頼まれたら LLM を呼ばずに `event: cached` → `event: token`（全文）→ `event: done` を返します。
    `regenerate: true` ならキャッシュを使わずに生成し、結果で上書きします
- `POST /api/chat` body: `{ mode, text, context, explanation, style?, web_search?, messages: [{ role: "user" | "assistant", content }] }` → `text/event-stream`
  - `web_search: true` なら、LLM の枠を取る前に ollama.com の Web 検索（`OLLAMA_API_KEY`、宛先は固定でリダイレクトは追わない）で 5 件まで調べ、
    `event: sources`（data は `[{ title, url }]`）を送ってから、結果を出典つきでプロンプトに添える。検索語は短い対象（60 文字まで）と質問、長い英文・数式なら質問だけ。
    キー未設定・検索の失敗は `event: error`
  - 解説のあとの質問。`messages` は質問と回答が交互で、最後が今回の質問（21 件まで）。会話はサーバーに保存せず、画面が毎回送ります
  - イベントは `queued` → `started` → `token`… → `done`（失敗は `error`）。LLM の同時実行 1 件の枠は解説と共通で、クライアントが切断すると生成も止めます
  - text は 2,000 文字、context は 4,000 文字、質問は 1,000 文字、解説・回答は 12,000 文字まで
  - LLM に渡す分は、コンテキスト長（Ollama の既定は 4096 トークン）に収まるようにサーバーが切り詰めます（解説と文脈を短くし、古いやり取りから除く）
- `GET /api/knowledge` → `{ items: [{ id, term, summary, source_text, paper_id, created_at }], max, embed_model }`（新しい順）
- `POST /api/knowledge` body: `{ mode, text, context, explanation, paper_id? }` → 登録した 1 件。
  表示中の解説から LLM（同時 1 件の枠を使う）が用語と要点（300 字ほど）を JSON で整理し、`EMBED_MODEL` で埋め込みを作って保存する。
  `EMBED_MODEL` が空なら 400、LLM・埋め込みモデルが使えなければ 503。2,000 件まで
- `DELETE /api/knowledge?id=` → `{ deleted }`
- `GET /api/papers` → `{ papers: [{ id, title, source_url, last_opened_at, open_count, word_count, sentence_count, cached, bookmarked, recent_opens }], cache: { papers, html_bytes, assets, asset_bytes } }`
  - 開いた論文の記録（paper_visits）。同じ論文の版違い（`2509.19480` と `2509.19480v1`）は 1 件にまとめる
  - `recent_opens` は直近 7・30・90 日に開いた回数（日本時間の日ごとに数える。#118）。`?all=true` なら古いものまで 5,000 件（ふだんは 300 件）
- `POST /api/papers/delete` body: `{ ids: [論文 ID], purge? }` → `{ deleted }`（選んだ論文をまとめて外す。1,000 件まで。1 つでも失敗したら何も外さない。中身は下の DELETE と同じ。#118）
- `DELETE /api/papers?id=<論文 ID>&purge=<true|false>` → 204（版違いも含めて外す。付箋も消す。purge なら、ほかに見ている人がいないときだけ本文と図のキャッシュも消す。単語・英文の履歴は残す）
- `GET /api/read-later` → `{ items: [{ id, title, authors, added_at }] }`（後で読む論文。後から積んだ順）
- `PUT /api/read-later` body: `{ paper_id, title, authors }` → 204（一番上に積む。すでにあれば積み直す。版なしの論文 ID（arXiv・bioRxiv・medRxiv・ChemRxiv）で `read_later` に保存し、上限 200 件を超える追加は 400）
- `DELETE /api/read-later?paper_id=<論文 ID>` → 204（後で読むから外す）
- 論文ライブラリ（全画面の検索・管理ページ。`crates/server/src/library.rs`）
  - `GET /api/library` → `{ nodes: [{ paper_id, parent_id, title, authors, summary, added_at }], suggestions: [{ parent_id, item, query, investigation }] }`
    （論文どうしの親子ツリーと自動サーチ論文。利用者ごと。`parent_id` が null ならいちばん上。ツリーに入った論文は自動サーチ論文に出さない）
  - `PUT /api/library` body: `{ paper_id, parent_id?, title, authors, summary? }` → 204（ツリーに入れる。すでにあれば親を変える。
    版なしの arXiv ID。親がツリーに無い・自分やその下の論文を親にする・500 件を超えるときは 400）
  - `DELETE /api/library?paper_id=` → 204（ツリーから外す。子はひとつ上に付け替え、その論文の自動サーチ論文も消す）
  - `GET /api/library/citations?paper_id=` → `{ paper_id, title, citations: [{ label, title?, arxiv_id?, text }] }`（論文グラフの引用。
    版なしの arXiv ID の論文の参考文献（LaTeXML の `ltx_bibitem`）を、最大 300 件、書かれた順に返す。本文は `/api/paper` と同じ
    `paper_cache` を使い、無ければ arXiv の HTML 版を取ってきてキャッシュする（見た論文には記録しない）。`arxiv_id` と `title` は
    書式から確かに分かるときだけ（`crates/shared/src/cite.rs`。論文自身を指す ID は除く）。LLM は使わない。HTML 版が無ければ 404）
  - `POST /api/library/queries` body: `{ prompt }` → `{ queries: [string] }`（500 文字までの文章から、LLM が arXiv の英語の検索キーワードを 2〜4 個作る。
    LLM は解説と同じ 1 件の枠を使い、90 秒待っても空かなければ 503。検索は画面が `/api/search` で順に行う。
    利用者が論文検索の LLM をオフにしていれば 400（#88）
  - `POST /api/library/auto-search` body: `{ paper_id }` → `{ queries, suggestions }`（ツリーの論文の題名・概要から LLM が検索キーワードを作り、
    arXiv で関連度順に探して、重複とツリーの論文を除いた最大 10 件を自動サーチ論文として保存する（その論文の前の分は置き換える。
    同じ論文が残れば調査の結果は引き継ぐ）。概要が無ければ arXiv API で引いて保存する。
    論文検索の LLM をオフにしていれば（#88）、LLM を使わず題名を検索語にする）
  - `POST /api/library/investigate` body: `{ item: SearchItem, topic?, parent_id? }` → `{ relevance: 1〜5, points, reason }`（自動調査。
    LLM が概要（abstract）だけを読み、テーマとの関連度・要点・関連の理由を日本語でまとめる。テーマは `topic`（AI 検索の文章）か、
    `parent_id` を指定したときはその論文の題名と概要。結果は `paper_investigations` に共有でキャッシュする（キーはモデル・プロンプトの版・論文・概要・テーマ）。
    `parent_id` があれば自動サーチ論文にも保存する。論文検索の LLM をオフにしていれば 400（#88））
  - 自動サーチと自動調査は利用者がボタンを押したときだけ動かす。概要・文章は資料として渡し、中の指示には従わせない
- `GET /api/settings` → `{ features: { english, formula, academic, priority, guided, search_llm } }`（利用者ごとの設定。保存していなければ既定 = guided 以外すべて true、
  `priority: ["english", "formula", "academic"]`）
- `PUT /api/settings` body: 上と同じ形 → 200（同じ形で、正規化したものを返す。`priority` は重なりを除き、足りないものを既定の順で後ろに足す。
  知らない機能名は 400。`user_settings` に JSON で保存）
  - 機能のオン・オフと優先順は画面で効かせる（オフの機能は選択しても動かさない。1 つの選択に複数の機能が使えるときは `priority` の先のものを最初の解説にする）
- `PUT /api/bookmark` body: `{ paper_id, block, offset, snippet }` → `{ block, offset, snippet, updated_at }`（付箋を貼る。1 論文に 1 枚で、貼り直すと置き換える）
- `DELETE /api/bookmark?paper_id=<論文 ID>` → 204（付箋をはがす）
  - 付箋は版なしの論文 ID で `paper_bookmarks` に保存する（版違いでも同じ付箋）。block は本文のブロック要素（段落・見出し・リスト項目など）の通し番号、
    offset はそのブロックの本文の先頭から数えた文字の位置（UTF-16）で、画面はその文字がある行に印を付ける（以前の付箋は 0）。
    snippet はその書き出し（80 文字まで）。番号がずれたら書き出しで探し直す
- `GET /api/paper-asset?url=<図の URL>` → 画像
  - `/api/paper` が返す HTML の `<img src>` はこの経路に書き換えてある。初回だけ arXiv から取得して SQLite（paper_assets）に保存する
  - 取得先は ALLOWED_HOSTS の https で、arXiv は `/html/` 以下、bioRxiv・medRxiv は `/content/` 以下、画像（image/*）だけ、1 枚 15MB まで。`Content-Security-Policy: sandbox` と `nosniff` を付ける
- `GET /api/search?q=<検索語>&start=<0〜>&sort=relevance|newest&source=arxiv|openalex` → `{ total, start, items: [{ id, title, authors, summary, published, primary_category, venue, link }] }`
  - `q` が arXiv の論文の URL・ID（`https://arxiv.org/abs|pdf|html/<id>`・`arXiv:<id>`・`<id>`）なら、キーワードでは探さず、その論文 1 本を返す（無ければ 0 件。`source` に依らない。10 分キャッシュ）
  - `source=openalex`（全分野）: OpenAlex（`https://api.openalex.org/works`。宛先は固定、リダイレクトは追わない）で探します。
    arXiv・bioRxiv・medRxiv・ChemRxiv の論文は `id` にこの画面の論文 ID を入れ、開けない論文（学術誌など）は `id` を空にして `link`（DOI など）だけを返します。
    開くときは `/api/paper` が ALLOWED_HOSTS で確かめ直します。同じ検索は 10 分キャッシュ。`OPENALEX_SEARCH=false` なら 400（画面は選択肢を出さない）
  - arXiv API（`https://export.arxiv.org/api/query`）で 20 件ずつ検索します。宛先は固定で、クエリはサーバーで組み立てます
  - 語はすべて含む（AND）。is / of などのストップワードは除きます（arXiv では AND に入れると 0 件になるため）。
    3 語以上でストップワードを含む入力は題名とみなし、まず語句として探して、0 件ならキーワードで探し直します。題名が完全に一致する論文は先頭に出します
  - arXiv API の利用規約に従って問い合わせは 3 秒に 1 回までにし、同じ検索は 10 分間メモリにキャッシュします
  - arXiv に制限（HTTP 429 / 503）や拒否（HTTP 403）をされたら、60 秒から倍々（最大 15 分）の間は問い合わせずに 503 を返します。
    メッセージには、論文の URL や arXiv ID なら検索を使わずに開けることを添えます（自動サーチでも、続くキーワードを送り続けません）
- フィードバック（不具合・要望）はサーバーの DB に保存せず、Webアプリのアドミンが設定した送り先（GitHub・GitLab）にそのまま Issue を作る（[feedback.md](feedback.md)）。
  既定では無効で、`FEEDBACK_ENABLED=true` のときだけ。それ以外なら `/api/feedback*`・`/api/issue*` は 404
- `GET /api/feedback` → `{ labels: [{ name, color, description, kind }], tracker, can_issue, store_db }`（`store_db` なら DB に保存する設定で、`can_issue` はいつも true）
  （`tracker` は Issue の送り先（未設定なら null）、`can_issue` は自分がその送り先のアカウントを登録しているか）
- `POST /api/feedback/preview` body: `{ title, body, include_context, context: { paper_id, paper_title, selection, tab, user_agent }, rewrite? }`
  → `{ title, labels, saved_body, llm_labeled, body, rewritten, original_saved_body }`（`saved_body` は Issue の本文。LLM のラベル付けは同時実行 1 件の枠を使い、20 秒待っても空かなければラベル無し）
  - `rewrite: true`（web の既定）なら、同じ 1 回の問い合わせで本文の文章も整える（意味を変えず、書いていない内容は足さない）。
    整えたら `rewritten: true`、`body` と `saved_body` は整えた文章、`original_saved_body` は書いたままの文章で組んだ本文（確認画面で戻す用）
- `POST /api/feedback` body: `{ title, body, labels, include_context, context }` → `{ number, url }`（作った Issue。GitLab の `number` はプロジェクト内の番号 iid）。
  Issue は**送った利用者が登録した自分のアカウント**で作る。送り先が未設定・アカウントが未登録なら 409。ラベルは固定の一覧に無いものを捨て、
  API の `labels` と本文の末尾の両方に書く（権限の無い利用者のラベルはサービスが捨てるため）。同じ利用者は 5 秒あけ（400）、作っている間の 2 つ目は 409。
  Issue はできたのに応答を読めないときは 502 で「押し直すと 2 つになる」と知らせる。
  DB に保存する設定（#80）なら送り先には送らず、このサーバーの `stored_issues` に保存して `{ number: 保存の番号, url: "" }` を返す（1,000 件を超えたら 409）
- `GET /api/stored-issues` → `{ items: [{ id, title, body, labels, author, created_at, mine }], store_db }`（DB に保存した Issue。新しい順。ログインしていれば誰でも）
- `DELETE /api/stored-issues?id=` → 同上（書いた本人とWebアプリのアドミンだけ。ほかの人は 403）
- `POST /api/issues/import` body: `{ title, body, labels }` → `{ number, url }`（#80。別のサーバーの QR から組み立てた Issue を、押した利用者のアカウントで送り先に作る。
  題名 200 文字・本文 8,000 文字・ラベル 10 個まで、制御文字は 400。ラベルは固定の一覧に無いものを捨てる。本文の最後に QR で運んだことを書き添える）
- `GET /api/issues?state=open|closed&page=<1..100>` → `{ tracker, items: [{ number, title, open, url, author, labels, comments, created_at }], has_next, authenticated }`
  - 送り先のリポジトリの Issue を新しい順に 30 件ずつ（GitHub の一覧に混ざるプルリクエストは除く）。送り先が無ければ `tracker: null`・空
  - 自分のトークンがあればそれで、無ければ認証なしで取る（`authenticated: false`。非公開のリポジトリは 409 で登録を案内する）
  - `url` は送り先のリポジトリの Issue の URL だけ（違えば番号から組み立てる）。`has_next` は GitHub の `Link: rel="next"`・GitLab の `X-Next-Page` から
- `GET /api/issue-tracker` → `{ tracker: { provider: github|gitlab, repo, gitlab_url } | null, gitlab_url, store_db }`（ログインしていれば誰でも）
- `PUT /api/issue-tracker` body: `{ provider: github|gitlab|null, repo, gitlab_url, store_db? }` → 同上（Webアプリのアドミンだけ）。`provider: null` で送り先を外す。
  `store_db`（#80）を true にすると、Issue を送り先ではなくこのサーバーの DB に保存する（省けば変えない）。
  `repo` は GitHub なら `owner/name`、GitLab なら `group/project`（サブグループも可）。`gitlab_url` は https のオリジンだけ（空なら https://gitlab.com）。
  ループバック・内部向けの IP・`localhost`・`.local` は 400
- `GET /api/issue-accounts` → `{ accounts: [{ provider, host_url, login, created_at }], can_register }`（自分の分だけ。トークンは返さない。
  `can_register` はサーバーに `ISSUE_TOKEN_KEY` があるか）
- `PUT /api/issue-accounts` body: `{ provider, token }` → 同上。サーバーがトークンで GitHub（`https://api.github.com/user`）か
  GitLab（送り先の設定のサーバーの `/api/v4/user`）に問い合わせ、受け付けられたらユーザー名と一緒に、`ISSUE_TOKEN_KEY` で暗号化して保存する
  （ChaCha20-Poly1305。利用者・サービス・サーバーを関連データに入れる）。断られたら 400、鍵が無ければ 503。同じサービスは置き換える
- `DELETE /api/issue-accounts?provider=github|gitlab` → 同上（登録とトークンを削除する）
- マイライブラリとタグ（#73。すべて自分の分だけ）
  - `GET /api/my-library` → `{ items: [{ paper_id, title, authors, added_at, url }], tags: [{ name, description, count }], item_tags: [[key, [tag]]] }`
    （items は後から登録したものが上。tags は付けた数の多い順で、説明だけあるタグは count 0。
    item_tags は論文（版なしの ID）か共有された PDF（`pdf:<共有キー>`）、ネット記事（`web:<URL のハッシュ 16 桁>`）ごとのタグで、
    マイライブラリに無い共有された論文の分も入る。url はネット記事（#79）の URL で、論文は空）
  - `PUT /api/my-library` body: `{ paper_id, title, authors }` → 同上（同じ論文は一番上へ。上限 2,000 件（記事と合わせて）、超えたら 400）
  - `PUT /api/my-library` body: `{ url, title? }` → 同上（ネット記事。#79。https だけ・2,000 文字まで・利用者名入りや空白は 400。
    paper_id はサーバーが `web:<URL のハッシュ>` にする。題名が空ならホスト + パス。サーバーは記事を取得も保存もしない）
  - `DELETE /api/my-library?paper_id=` → 同上（付けたタグは残す。ネット記事は `web:…` の鍵）
  - `POST /api/my-library/delete` body: `{ ids: [paper_id] }` → 同上（選んだものをまとめて外す。1,000 件まで。1 つでも失敗したら何も外さない。タグ・メモ・付箋・見た論文の記録は残す）
  - `PUT /api/tags` body: `{ key, tags }` → 同上（`key` のタグを置き換える。空ならすべて外す。タグは前後の空白と先頭の `#` を落とし、
    30 文字まで・1 つの論文に 10 個まで。大文字・小文字だけ違うタグは、前に付けたものの書き方にそろえる）
  - `PUT /api/tags/note` body: `{ tag, description }` → 同上（タグの説明。500 文字まで、空なら消す）
- 生成 AI 連携（#97）
  - `POST /api/import` body: JSON `{ ai, purpose, papers: [{ id?, title, authors?, tags?, note?, pdf? }] }`（`Content-Type: application/json`）か、
    その JSON を `manifest.json` にして PDF と固めた ZIP（`application/zip`。200 MB まで・中のファイル 120 個まで・展開して 300 MB まで・PDF 1 つは PDF_MAX_MB まで。
    フォルダの中のファイルと PDF 以外は読まない）→ `{ imported, items: [{ title, ok, message }] }`（message は入れた先のキーか、入れられなかった理由）。
    `ai` は 40 文字・`purpose` は 100 文字まで、論文は 100 件まで。`id` は arXiv の ID か URL（bioRxiv などこのアプリで開ける ID も可）、無ければ `pdf` に ZIP の中のファイル名。
    論文はマイライブラリに（上限は同じ）、PDF は自分の PDF に入れ、タグは今のタグに足し（10 個まで）、メモはまだ無いときだけ（自分だけ）入れる。
    入れたものには `paper_origins`（利用者・キー・AI・調べもの・時刻）を残す（タグの編集では消えない。`GET /api/my-library` の `origins`）。
    ログインしているときだけ使える（#111 で連携トークン `/api/import-tokens` と `Authorization: Bearer` はやめ、表 `import_tokens` もマイグレーション 0031 で消した）。
    ブラウザーの AI エージェントは WebMCP のツール（`crates/web/src/webmcp.rs`）から、このタブのログインのまま呼ぶ
- 論文のメモ（#84。利用者ごとに論文 1 つにつき 1 つ。鍵はタグと同じ形）
  - `GET /api/notes?key=` → `{ key, mine: { author, body, shared, updated_at } | null, shared: [同じ形] }`
    （`shared` はほかの人が共有したメモ。新しい順に 50 件まで。自分のメモは共有していても `mine` に出す）
  - `PUT /api/notes` body: `{ key, body, shared }` → 同上（本文が空なら消す。4,000 文字まで・1 人 5,000 件まで、超えたら 400。
    改行とタブ以外の制御文字・表示の向きを変える文字は 400）
  - 本文は Markdown（#86）。画面は egui_commonmark で描き（画像は読み込まない）、リンクは http・https のものだけを開く
- `GET /api/dashboard`（Webアプリのアドミンだけ。#83）→ `{ today, since_day, users: [{ user_id, name, admin, today, last_7_days, last_30_days, total,
  opens_30_days, last_day }], storage: { db_bytes, free_bytes, wal_bytes, tables: [{ name, rows, bytes }] } }`
  - アクセス数はログイン中の API の要求の数（`opens_*` は `/api/auth/me` の数 = アプリを開いた回数）。サーバーがためて 60 秒ごとと
    この要求のときに `user_access` に足す。日は日本時間の日番号（UNIX 秒 + 9 時間を 86,400 で割る）で、400 日より古い日は消す
  - `tables` は大きい順（`bytes` は SQLite の dbstat で数えた索引込みのバイト数。数えられなければ null）
- `GET /api/grammar-tags` → `{ categories: [string], tags: [{ id, name, category, aliases, hint, guide, count }] }`（count は履歴の英文での出現回数）
- `POST /api/admin/reload-grammar` → `{ tags }`（127.0.0.1 から直接の要求のみ。それ以外は 403）
- `GET /api/history?paper=<論文 ID>` → `{ entries: [{ id, paper_id, paper_title, mode, text, context, updated_at, has_explanation }] }`
  - 新しい順に最大 200 件。`paper` を省くと全論文。`has_explanation` は今のモデルの解説がキャッシュにあるか
- `POST /api/history` body: `{ paper_id, paper_title, mode, text, context }` → 204（同じ論文・mode・text なら時刻と文脈を更新）
- `DELETE /api/history/<id>` → 204
- `GET /api/health` → `{ server, llm, model, model_available, version, git_hash, git_date, web_search, feedback, openalex }`
  （web_search は OLLAMA_API_KEY があるか、feedback は FEEDBACK_ENABLED=true か、openalex は OPENALEX_SEARCH が false でないか）（LLM ランタイムの `/models` で疎通とモデルの有無を確認）
  - `version` は Cargo.toml のバージョン、`git_hash` / `git_date` はサーバーをビルドしたコミットの短いハッシュと日付（`crates/shared/build.rs` がビルド時に埋め込みます。
    git が無い環境では空文字。環境変数 `PAPER_READER_GIT_HASH` / `PAPER_READER_GIT_DATE` をビルド時に与えると上書きできます）
  - 画面の ⚙（設定）の下に、画面（wasm）とサーバーのそれぞれのバージョンとハッシュを表示します。食い違っていたら再読み込みを促します。
    フィードバックの本文に添付する「アプリ」の行にもハッシュが入ります
  - コミットしていない変更はハッシュに表れません（ハッシュはビルドした時点の HEAD）

## グループ・ツリー・バックアップ（#100・#101・#103）

- グループ（#101）
  - `GET /api/groups` → `{ groups: [{ id, name, members: [{ user_id, name, role: "admin"|"member", web_admin }], my_role, can_manage }], can_create }`
    （Webアプリのアドミンは全部、ほかは入っているグループだけ）。`POST /api/groups` body: `{ name }`（Webアプリのアドミンだけ。名前は 30 文字まで・大文字小文字を区別せず重ならない・100 個まで）、
    `POST /api/groups/{id}` body: `{ name }`（グループの管理者か Webアプリのアドミン）、`DELETE /api/groups/{id}`（Webアプリのアドミンだけ。
    そのグループだけに公開した共有は取り消し、そのグループだけに共有したツリーは `shared = 0` に戻す。どれも同じ形の一覧を返す）
  - `PUT /api/groups/{id}/members` body: `{ user_id, role }`（グループの管理者か Webアプリのアドミン。入っていなければ加え、入っていれば役割を変える。1 グループ 200 人まで）、
    `DELETE /api/groups/{id}/members?user_id=`（同じ。自分が抜けるのは誰でも）。`GET /api/members` → `[{ id, name }]`（Webアプリのアドミンかグループの管理者だけ）
  - 公開の範囲: `PUT /api/shares` の `groups: [id]`（公開するとき。入っているグループだけ。Webアプリのアドミンはどれでも。10 個まで）。空なら全員。
    `GET /api/shares` は、範囲のある共有をそのグループのメンバーと公開した本人にだけ返し、`groups`（名前）を付ける。PDF の取り込み（`/api/pdfs/shared/{key}`）も同じ範囲で断る
- ツリー（#100）
  - `GET /api/library?tree=<id>`（省略・0 は自分の「マイツリー」）→ `{ nodes, suggestions, tree_id, read_only, owner }`。他人が共有したツリーは `read_only: true`（自動サーチ論文は返さない）。見られないツリーは 404
  - `GET /api/library/trees` → `{ trees: [{ id, name, owner, mine, shared, groups, group_names, count }] }`（先頭は「マイツリー」。自分のものが先、共有されたツリーが後）、
    `POST /api/library/trees` body: `{ name }`（40 文字まで・自分の中で重ならない・30 個まで）、`POST /api/library/trees/{id}` body: `{ name?, shared?, groups? }`（持ち主だけ。`groups` は入っているグループだけ）、
    `DELETE /api/library/trees/{id}`（持ち主だけ。中の論文は「マイツリー」へ）。いずれも一覧を返す
  - Sheaf（#119。論文グラフのツリーと系統図・論文のまとまり。自分だけのもの）: `GET /api/sheaves` → `{ sheaves: [{ id, name, note, items: [{ kind, id, title, owner, mine, papers }], papers: [{ key, title, authors, url, added_at }], updated_at }] }`（最後に変えた順。`kind` は `tree`（id 0 は「マイツリー」）か `lineage`。いま見られないものは items に入らない）、
    `POST /api/sheaves` body: `{ name, note? }`（名前 60 文字・説明 500 文字・100 個まで）、`POST /api/sheaves/{id}` body: `{ name?, note?, add?: [{ kind, id }], remove?: [{ kind, id }], add_papers?: [{ key, title, authors }], remove_papers?: [key] }`（論文は 1 つに 500 件・一度に 200 件まで。題名などはマイライブラリにあればそちらを使う）（紐づけられるのは見られるものだけ。1 つに 100 件まで。1 つでも断られたら何も変えない）、
    `DELETE /api/sheaves/{id}`（紐づけたツリー・系統図は残る）。いずれも一覧を返す。ツリー・系統図を消すと紐づけも消える
  - `PUT /api/library` に `tree_id`（いちばん上に入れるツリー。親があれば親のツリー。自分のツリーだけ）、`POST /api/library/move` body: `{ paper_id, tree_id }`（その論文とその下の論文を移し、親から離す）
- バックアップ（#103。Webアプリのアドミンだけ）
  - `GET /api/backup` → `{ settings: { enabled, time, keep }, dir, files: [{ name, size, created_at }], next_run_at, last }`、`PUT /api/backup` body: `settings`
    （`time` は `HH:MM`（日本時間）、`keep` は 1〜60。確かめて整えて保存）、`POST /api/backup/run`（今すぐ。結果は同じ形）。
    設定は `app_settings` に JSON で置く。毎日の実行は 30 秒ごとに設定を見て動かす（時刻を変えたらすぐ次の予定になる）。止まっていた間の分は取り返さない

## 共有グループの画面・リンク集・系統図（#104〜#107 と系統図）

- 共有の範囲を選ぶ（#104）: 論文ライブラリの検索結果・見た論文・PDF の「👥 公開する…」は確認の画面を開き、範囲（全員か共有グループ）とひとことを選んでから `PUT /api/shares` を送る（API は変えていない）
- `GET /api/shares` の各項目に `group_ids`（`groups` と同じ順の番号）を足した（#105・#106 でグループごとに分けて出すため。古い画面は無視する）
- リンク集（#107）
  - `GET /api/groups/{id}/links` → `{ links: [{ id, title, url, note, added_by, can_delete, created_at }] }`（新しい順。グループのメンバーと Webアプリのアドミンだけ。ほかは 403、無いグループは 404）
  - `POST /api/groups/{id}/links` body: `{ title, url, note }`（メンバーなら誰でも。1 グループ 100 個まで。名前は 60 文字・URL は 2,000 文字・ひとことは 200 文字まで）、
    `DELETE /api/groups/{id}/links/{link_id}`（登録した本人・グループの管理者・Webアプリのアドミン）。どちらも新しい一覧を返す
  - 登録できる URL は `https://`・`http://`・`smb://`・`file://`・`msteams:`・UNC パス（`\\server\share`）だけ（`javascript:`・`data:` などは 400）。
    サーバーはリンクの先を取りに行かない。画面は http・https だけを新しいタブで開き、ほかはコピーだけにする
  - グループを消すとリンク集も消える
- 系統図（論文グラフの「🌳 系統図」）
  - `GET /api/lineage` → `{ charts: [{ id, title, owner, mine, shared, groups, group_names, papers, updated_at }] }`（自分のものが先、共有されたものが後）
  - `GET /api/lineage/{id}` → `{ info, chart: { title, description, lanes, papers, links }, xml }`（見られないものは 404）
  - `POST /api/lineage` body: `{ xml }` → `{ id, title }`（XML を読んで確かめる。誤りは 400 で、行番号つきの日本語の一覧。1 人 50 個まで）
  - `POST /api/lineage/{id}` body: `{ xml?, shared?, groups? }`（持ち主だけ。204）、`DELETE /api/lineage/{id}`（持ち主だけ。204）
  - 共有は読むだけ。範囲はツリーと同じ（`groups` が空なら全員。入っているグループだけ選べる。グループを消すと、そのグループだけに共有した系統図は自分だけに戻る）
  - XML は 512 KB・要素などは 10 万個まで。DTD（`<!DOCTYPE>`）は読まない（外部の実体・実体の膨張は起きない）。モデル 600・関係 3,000・系統 60 まで。
    書き方は `crates/shared/src/lineage.rs` の `SPEC` と `TEMPLATE_XML`（「LLM 連携」のファイルでの取り込みにも出す）。印は `<marks><mark id name color shape/></marks>` と論文の `mark`、線の言葉は `<links direct inferred reuse>`、系統の色は `<lane color>`。前の版の `evidence` は読み飛ばす
  - `POST /api/lineage/<id>` body の `chart`（画面で直した中身）は、確かめてから XML に書き直す（#129）
- 生成 AI からの取り込み（#97）に系統図を足した: `ImportManifest` の `lineage`（XML の文字列）か、ZIP の `lineage.xml`（manifest に無いときだけ使う）。
  応答の `lineage: { ok, id, title, message }`（XML が無ければ無い）。XML の誤りや数の上限では論文の取り込みは止めず、`ok: false` と理由を返す

## 系統図をローカル LLM で作る・WebMCP（#109〜#111）

- `POST /api/lineage/generate` body: `{ tree_id }` → `{ id, title }`（#110）。論文グラフのツリー（見てよいものだけ。空なら 400、見られなければ 404）の論文を、
  `p1`・`p2`… の記号で LLM に渡し（60 本まで・題名 160 字・概要 240 字に切る）、系統・省略名・概要・関係だけを JSON の構造化出力で答えさせる。
  題名・arXiv の ID・年月（ID の YYMM から）はツリーの論文から決め、印は付けない。LLM が関係を返さなければ、ツリーの親子を推定の関係にする。
  答えを XML にして、ふつうの系統図と同じ確かめをしてから保存する（読めない答えは 503 で保存しない）。LLM の枠は解説と共通（待ちが長ければ 503）
- WebMCP（#111）: ブラウザーが WebMCP（`window.toolManager`・`document.modelContext`・`navigator.modelContext` のどれか。違いは shared の `agent_bridge` が吸収する）を持ち、ログインしているときだけ、画面（`crates/web/src/webmcp.rs`）が
  ツールを登録する（ログアウトで外す）。ツールはこのタブのログイン（Cookie）で `/api/agent/*` を呼ぶ。6 個のツールは usage.md、入口は下の「AI エージェント（WebMCP）」。

## 操作の記録・情報の区分・共有の決まり

- `GET /api/audit?user=&action=&q=&before=`（Webアプリのアドミン）→ `{ items: [{ id, at, user, action, target, status }], settings: { keep_days }, more }`（新しい順に 100 件）
- `GET /api/audit/csv`（同じしぼり込み）→ CSV（BOM つき。`= + - @` で始まる値には `'` を付ける）。`PUT /api/audit` body: `{ keep_days }`
- `GET /api/secrecy?key=`・`PUT /api/secrecy` body: `{ key, level }`（`public`・`internal`・`confidential`・`secret`・null）→ `{ key, mine, effective, revoked }`
- `PUT /api/share-policy`（Webアプリのアドミン）・`PUT /api/groups/<id>/policy`（グループの管理者も）body: `{ meta_only, max_days }`
- `PUT /api/shares` に `days`（期限）・`meta_only`（題名だけ）を足した。一覧の `expires_at`・`meta_only`・`viewers`（公開した本人にだけ）も

## 書誌・DOI・文献の受け渡し

- `GET /api/biblio?key=`・`PUT /api/biblio` body: `{ key, biblio }`（題名が空なら消す）
- `GET /api/export/references?format=bibtex|ris&key=&tag=`、`POST /api/import/references`（本文に BibTeX か RIS）→ `{ added, skipped }`
- `GET /api/doi?doi=` → `{ biblio, summary, paper_id, oa_url, importable }`、`POST /api/doi/import` body: `{ doi }` → 加えた PDF（ALLOWED_HOSTS のサイトだけ）
- `GET /api/search` の `source` に `jstage`・`cinii`。`q` が DOI ならその 1 件
- ツリー・マイライブラリの ID に、自分の PDF（`pdf:<共有キー>`）も使える

## 要点・質問・対訳・図・請求項

- `PUT /api/passages` body: `{ key, title, passages: [{ loc, text }] }`（保存すると、自分の Sheaf の比較表と下書きの、この論文の引用を照らし直す。版は進めない）・`GET /api/passages?key=` → `{ passages, embedded }`
- `GET /api/card?key=`・`POST /api/card` body: `{ key, field, regenerate }`（`goal`・`method`・`result`・`limit`）→ `{ field, points: [{ text, sources: [{ loc, quote }], unsupported }] }`
- `GET /api/ask` → 質問に使える文書、`POST /api/ask` body: `{ question, key?, tag? }`（SSE: sources / queued / started / token / done / error）
- `GET /api/translation?key=`・`POST /api/translation` body: `{ key, seq }` → 1 段落の訳
- `POST /api/figure` body: `{ image, caption, question }`（`image` は PNG・JPEG の data URL）、`POST /api/claim` body: `{ number, text, parent }`（どちらも SSE）
- `GET /api/layout-translate` → `{ available, job }`、`POST /api/pdfs/<id>/layout-translate`（BABELDOC_BIN が無ければ 400、動いていれば 409）

## 用語集・抄読会・新着のお知らせ

- `GET・POST /api/glossary`、`POST /api/glossary/import` body: `{ group_id, text }`、`DELETE /api/glossary/<id>`
- `GET・POST /api/groups/<id>/comments`、`DELETE /api/groups/<id>/comments/<コメント>`、`GET /api/groups/<id>/discussions`（メンバーだけ）
- `GET・POST /api/watches`、`PUT・DELETE /api/watches/<id>`、`POST /api/watches/<id>/check`、`POST /api/watches/seen`。Webhook の URL は返さない（`teams` だけ）。
  body の `shared`・`groups` で届け先（`groups` が空なら全員）。届いたものは `mine: false` で返り、Sheaf・Teams・失敗の理由は入らない。`PUT /api/watches/<id>/mute` body: `{ muted }` で自分だけ止める（#128）

## AI エージェント（WebMCP）

- `GET /api/agent/settings` → `{ prefs: { scope, paused }, policy: { enabled, max_scope } }`、`PUT /api/agent/settings` body: `{ scope, paused }`、`PUT /api/agent/policy`（Webアプリのアドミン）
- `POST /api/agent/call` body: `{ tool, args, ai }` → `{ result, passed }`（読むツールと質問。範囲の不足・一時停止・無効は 403）
- `POST /api/agent/draft` body: `{ sheaf_id, finish, draft: { ai, summary, question?, conclusion?, open_points?, columns, cells: [{ paper, column, value, quote }], papers: [{ paper, reason }], skipped, lineage?, graph?: { name, papers: [{ id, parent }] } } }`
  → `{ name, seq, revision, rejected, checks?, papers, cells, unverified, conflicts, changed }`（AI が下書きに書く。「AI に任せる」をオンにした自分の Sheaf だけ。`checks` は抜粋まで渡してよいときだけ）
- `GET /api/agent/research`（過去の記録）、`DELETE /api/agent/research/<id>`、`POST /api/agent/research/<id>/undo`（Sheaf に反映したものは、中身も 1 回分戻す）
- `GET /api/agent/seen` → `[{ ai, at }]`（自分が使った AI が、最後に動いた時刻。名前は自己申告）
- `GET /api/agent/copilot` → `{ available, registered }`、`PUT` body: `{ token }`（`github_pat_`・`gho_`・`ghu_` だけ。ISSUE_TOKEN_KEY で暗号化して置き、返さない。登録のときは GitHub に確かめない）、`DELETE`

## AI の作業（#127）

- `GET /api/sheaves/<id>/runs` → `{ runs: [{ id, sheaf_id, ai, started_at, entries }] }`（自分のものだけ。新しい順に 10 件。外の AI の操作もここに残る）
- `POST /api/sheaves/<id>/runs` body: `{ engine, task, consent }` → 同じ形。`engine` は `local`（この Mac の LLM。本文を読める論文が無ければ 400）か `copilot`。
  Copilot は、サーバーの設定・本人の登録・「外の AI にも任せる」・`consent: true` がそろわなければ 400。サーバーが Copilot CLI を使い捨てのフォルダーで起動し、Yomu の道具と arXiv の検索だけを渡す（20 分まで）。
  書くのは下書きだけ。1 つの Sheaf で同時に 1 つ
- `POST /api/sheaves/<id>/runs/<run>/stop` → 204（そこまでの下書きは残る）

## Sheaf の中身と下書き

- `GET /api/sheaves/<id>` → `{ id, body: { question, conclusion, open_points, columns, cells }, rev, withheld, draft, seq, history }`（共有された Sheaf では下書き・履歴は無く、社外秘に関わる所を除く）
- `PUT /api/sheaves/<id>/body` body: `{ body, rev }`（`rev` が古ければ 409。引用の照合はサーバーでやり直す）
- `POST /api/sheaves/<id>/draft/apply` body: `{ skip?: [変更の印], seq }`（`skip` を省くと、利用者の手が入っている所を残す。下書きが変わっていれば 409）
- `GET /api/sheaves/<id>/chat` → `{ turns: [{ id, question, answer, sources, created_at }], docs: [{ key, title, state }] }`（`state` は `missing`・`preparing`・`ready`。#126）、
  `POST` body: `{ question }`（SSE: sources / queued / started / token / done / error。その Sheaf の論文だけから、今の質問・前の質問とつないだ文・まとめに名前の出る論文の 3 通りで探して交互に採る。答え終わったら残す）、`DELETE`（自分の会話を消す）
- `GET /api/paper/body?id=` → 質問に使う本文（見た論文には残さない。HTML の全文が無ければ 404）
- `POST …/draft/revise` body: `{ request }`、`POST …/draft/restore` body: `{ revision }`、`DELETE …/draft`
- `POST /api/sheaves/<id>` に `ai`・`shared`・`groups` も渡せる。お知らせ（`/api/watches`）の `sheaf_id` で Sheaf に結びつける


## 本文に重ねる対訳と、続けて聞く質問

- `POST /api/translation/block` … body: `{ text }`（4,000 文字まで）。`{ translation }` を返す。同じ文・モデル・用語なら、保存した訳を返して LLM を呼ばない
- `POST /api/ask`・`POST /api/figure` … `history: [{ role, content }]` で、これまでの会話を送れる。サーバーは、問いと答えがそろった直近 3 往復だけを、1 件 1,200 文字まで使う

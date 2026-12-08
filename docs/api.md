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
  script-src は wasm・WebLLM・PDF.js の確認が要るので、まだ絞っていない

## アカウント

`/api` は、下の「ログインせずに使える」もの以外はログインが要ります（無ければ 401 と `{ "error": "ログインしてください" }`）。
ログインすると `pr_session` の Cookie（HttpOnly・Secure・SameSite=Strict、30 日）が付き、以降の要求はその利用者として扱います。

- 利用者ごとに分けるデータ: 単語帳（検索回数・読み・訳）、付箋、後で読む、見た論文、履歴、学習ランキング、知識（RAG）、設定（機能のオン・オフと優先順）
- 全員で共有するデータ: 論文・図のキャッシュ、解説のキャッシュ、辞書、文法タグ、PDF の中身（`pdf_blobs`。同じファイルは 1 回だけ保存する。
  一覧・題名など利用者ごとの部分は `pdf_docs` で、見られるのは持っている人だけ）。サーバーが論文のサイトから取ってきた PDF は、ほかの利用者が同じ論文を開いたときにも使う
- 管理者だけ: 利用者の管理（`/api/users`）、フィードバックの削除（`DELETE /api/feedback/<id>`）、アプリから実装（`/api/dev/*`）。文法タグの読み直しは今までどおり Mac 上から直接の要求だけ

ログインせずに使える: `GET /api/health`、`GET /api/auth/me`、`POST /api/auth/login`、`POST /api/auth/logout`、`POST /api/auth/setup`、`POST /api/admin/reload-grammar`

- `GET /api/auth/me` → `{ user: { id, name, admin } | null, setup_required }`（`setup_required` は利用者が 1 人もいないとき true）
- `POST /api/auth/login` body: `{ name, password }` → `/api/auth/me` と同じ形と Cookie。違えば 401。
  同じ利用者名で 5 回続けて失敗すると 1 分間はログインできない（401）。照合（PBKDF2）の前に失敗 1 回分を数え、成功したら消すので、
  並列に大量に送っても照合まで進むのは 5 件まで。失敗を覚える利用者名は 1 万件までで、いっぱいのあいだは新しい名前のログインを 503 で断る
  （古い記録を追い出すと、狙った名前の記録も消せてしまうため）
- `POST /api/auth/logout` → セッションを消し、Cookie を消す
- `POST /api/auth/setup` body: `{ name, password }` → 最初の管理者を作ってログインする。利用者がいれば 409。
  tailnet の利用者（`Tailscale-User-Login`）か Mac 上からの直接の要求だけ（それ以外は 403）
- `POST /api/auth/password` body: `{ current, new }` → 自分のパスワードを変える（ほかの端末のセッションは切る）
- `GET /api/users`（管理者）→ `{ users: [{ id, name, admin, created_at }], legacy_data }`（`legacy_data` はアカウントを作る前のデータがまだ誰にも引き継がれていないか）
- `POST /api/users`（管理者）body: `{ name, password, admin, inherit_legacy }` → 追加した 1 人。
  `inherit_legacy` ならアカウントを作る前のデータ（`user_id = 0`）をこの利用者に付け替える。同じ名前（大文字小文字は区別しない）は 409
- `POST /api/users/<id>`（管理者）body: `{ password?, admin? }` → パスワードの再設定・権限の変更。最後の管理者は外せない。
  パスワードを再設定したら、他人ならその人のセッションをすべて、自分なら今の Cookie のセッション以外を消す
- `DELETE /api/users/<id>`（管理者）→ 利用者と、その人の個人のデータを消す（自分は消せない）

利用者名は半角英数字と `._-` の 1〜32 文字、パスワードは 8〜128 文字。パスワードは PBKDF2-HMAC-SHA256（60 万回・ソルト付き）で保存し、
セッションは Cookie のトークンの sha256 だけを `sessions` に保存します。

## PDF

ログインしていれば誰でもアップロードできます。見られるのはアップロードした本人と、本人が共有リンクを渡した相手、
本人が「全員に公開」したときはログインしている全員です（共有公開を参照）。
中身は `pdf_blobs` に SHA-256 ごとに 1 つだけ置き（全員で共通）、利用者ごとの一覧・題名・開いた時刻は `pdf_docs` に置いて中身を指します。
誰も持たなくなった中身は、`pdf_docs` の削除のトリガーで消えます。

- `GET /api/pdfs` → `{ items: [{ id, title, filename, size, created_at, last_opened_at, share_key }], used_bytes, store_max_bytes, file_max_bytes }`（最近開いた順、500 件まで。`used_bytes` は全員の中身の合計で、同じファイルは 1 回だけ数える。`share_key` は中身の SHA-256 の 16 進 64 桁）
- `POST /api/pdfs?name=<ファイル名>` 本文に PDF の中身をそのまま（`Content-Type: application/pdf`）→ 保存した 1 件
  - 先頭 1KB に `%PDF-` が無ければ 400。1 つ `PDF_MAX_MB`（既定 50）まで、全員の合計 `PDF_STORE_MAX_MB`（既定 2048）まで（超えたら 400）
  - 同じ人が同じファイル（sha256 が同じ）を上げたら、前のものを返す。ほかの人が同じファイルを持っていれば中身は増やさない（上限にも数えない）。題名はファイル名から拡張子を除いたもの
- `GET /api/pdfs/<id>/file` → PDF の中身（`Content-Security-Policy: sandbox`、`nosniff`。開いた時刻を記録する）
- `POST /api/pdfs/<id>` body: `{ title }` → 題名を変えた 1 件（200 文字まで）
- `DELETE /api/pdfs/<id>` → `{ deleted }`（その PDF の公開・リンクの共有も取り消す。取り込んだ人の手元の PDF は消さない）。
  題名を変えると、公開中の題名もそろえる
- `POST /api/pdfs/shared/<共有キー>` → 共有リンク（`/?pdf=<共有キー>&p=<ページ>`）の PDF を、開いた人の PDF に加えた 1 件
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
- `DELETE /api/shares?id=` → 204（取り消し。本人か管理者。行は消さず `revoked_at`・`revoked_by` を残す）
  - 取り消した PDF は新しく取り込めない。すでに取り込んだ人の手元の PDF・見た論文は消さない
  - 利用者を消すと、その人の公開は取り消す（記録は残す）

画面は PDF.js（`scripts/fetch_pdfjs.py` が `PDFJS_DIR` に置き、サーバーが `/pdfjs/` で配信）で左ペインに描き、文字のレイヤーで語・文を選べます。
表示中の論文の ID は `pdf-<id>` で、履歴にもこの ID で残ります。付箋と目次は PDF では使えません。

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
    題名は abs ページの `citation_title`）。引用グラフ（参考文献）は HTML 版が無い論文では使えません
  - ChemRxiv（`https://chemrxiv.org/engage/chemrxiv/article-details/<記事 ID>`）: 本文は PDF だけなので、公開 API
    （`/engage/chemrxiv/public-api/v1/items/<記事 ID>`）で PDF の URL と題名を引き、PDF を取って同じく `pdf` で返します（ファイル名 `chemrxiv-<記事 ID>.pdf`）
  - 取得先・リダイレクト先・API が返した PDF の URL は、すべて ALLOWED_HOSTS の https に限ります。PDF は `PDF_MAX_MB`・`PDF_STORE_MAX_MB` の範囲で保存します
  - サイトが自動アクセスを防ぐ仕組みで拒否したとき（HTTP 403 / 429 / 503、確認のページ）は 502 で、ブラウザで PDF を保存して
    論文ライブラリの「📄 PDF」からアップロードするよう案内します。SSRN は扱いません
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
- `GET /api/papers` → `{ papers: [{ id, title, source_url, last_opened_at, open_count, word_count, sentence_count, cached, bookmarked }], cache: { papers, html_bytes, assets, asset_bytes } }`
  - 開いた論文の記録（paper_visits）。同じ論文の版違い（`2509.19480` と `2509.19480v1`）は 1 件にまとめる
- `DELETE /api/papers?id=<論文 ID>&purge=<true|false>` → 204（版違いも含めて外す。付箋も消す。purge なら本文と図のキャッシュも消す。単語・英文の履歴は残す）
- `GET /api/read-later` → `{ items: [{ id, title, authors, added_at }] }`（後で読む論文。後から積んだ順）
- `PUT /api/read-later` body: `{ paper_id, title, authors }` → 204（一番上に積む。すでにあれば積み直す。版なしの論文 ID（arXiv・bioRxiv・medRxiv・ChemRxiv）で `read_later` に保存し、上限 200 件を超える追加は 400）
- `DELETE /api/read-later?paper_id=<論文 ID>` → 204（後で読むから外す）
- 論文ライブラリ（全画面の検索・管理ページ。`crates/server/src/library.rs`）
  - `GET /api/library` → `{ nodes: [{ paper_id, parent_id, title, authors, summary, added_at }], suggestions: [{ parent_id, item, query, investigation }] }`
    （論文どうしの親子ツリーと自動サーチ論文。利用者ごと。`parent_id` が null ならいちばん上。ツリーに入った論文は自動サーチ論文に出さない）
  - `PUT /api/library` body: `{ paper_id, parent_id?, title, authors, summary? }` → 204（ツリーに入れる。すでにあれば親を変える。
    版なしの arXiv ID。親がツリーに無い・自分やその下の論文を親にする・500 件を超えるときは 400）
  - `DELETE /api/library?paper_id=` → 204（ツリーから外す。子はひとつ上に付け替え、その論文の自動サーチ論文も消す）
  - `GET /api/library/citations?paper_id=` → `{ paper_id, title, citations: [{ label, title?, arxiv_id?, text }] }`（引用グラフ。
    版なしの arXiv ID の論文の参考文献（LaTeXML の `ltx_bibitem`）を、最大 300 件、書かれた順に返す。本文は `/api/paper` と同じ
    `paper_cache` を使い、無ければ arXiv の HTML 版を取ってきてキャッシュする（見た論文には記録しない）。`arxiv_id` と `title` は
    書式から確かに分かるときだけ（`crates/shared/src/cite.rs`。論文自身を指す ID は除く）。LLM は使わない。HTML 版が無ければ 404）
  - `POST /api/library/queries` body: `{ prompt }` → `{ queries: [string] }`（500 文字までの文章から、LLM が arXiv の英語の検索キーワードを 2〜4 個作る。
    LLM は解説と同じ 1 件の枠を使い、90 秒待っても空かなければ 503。検索は画面が `/api/search` で順に行う）
  - `POST /api/library/auto-search` body: `{ paper_id }` → `{ queries, suggestions }`（ツリーの論文の題名・概要から LLM が検索キーワードを作り、
    arXiv で関連度順に探して、重複とツリーの論文を除いた最大 10 件を自動サーチ論文として保存する（その論文の前の分は置き換える。
    同じ論文が残れば調査の結果は引き継ぐ）。概要が無ければ arXiv API で引いて保存する）
  - `POST /api/library/investigate` body: `{ item: SearchItem, topic?, parent_id? }` → `{ relevance: 1〜5, points, reason }`（自動調査。
    LLM が概要（abstract）だけを読み、テーマとの関連度・要点・関連の理由を日本語でまとめる。テーマは `topic`（AI 検索の文章）か、
    `parent_id` を指定したときはその論文の題名と概要。結果は `paper_investigations` に共有でキャッシュする（キーはモデル・プロンプトの版・論文・概要・テーマ）。
    `parent_id` があれば自動サーチ論文にも保存する）
  - 自動サーチと自動調査は利用者がボタンを押したときだけ動かす。概要・文章は資料として渡し、中の指示には従わせない
- `GET /api/settings` → `{ features: { english, formula, academic, priority } }`（利用者ごとの設定。保存していなければ既定 = すべて true、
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
  - `source=openalex`（全分野）: OpenAlex（`https://api.openalex.org/works`。宛先は固定、リダイレクトは追わない）で探します。
    arXiv・bioRxiv・medRxiv・ChemRxiv の論文は `id` にこの画面の論文 ID を入れ、開けない論文（学術誌など）は `id` を空にして `link`（DOI など）だけを返します。
    開くときは `/api/paper` が ALLOWED_HOSTS で確かめ直します。同じ検索は 10 分キャッシュ。`OPENALEX_SEARCH=false` なら 400（画面は選択肢を出さない）
  - arXiv API（`https://export.arxiv.org/api/query`）で 20 件ずつ検索します。宛先は固定で、クエリはサーバーで組み立てます
  - 語はすべて含む（AND）。is / of などのストップワードは除きます（arXiv では AND に入れると 0 件になるため）。
    3 語以上でストップワードを含む入力は題名とみなし、まず語句として探して、0 件ならキーワードで探し直します。題名が完全に一致する論文は先頭に出します
  - arXiv API の利用規約に従って問い合わせは 3 秒に 1 回までにし、同じ検索は 10 分間メモリにキャッシュします
  - arXiv に制限（HTTP 429 / 503）や拒否（HTTP 403）をされたら、60 秒から倍々（最大 15 分）の間は問い合わせずに 503 を返します。
    メッセージには、論文の URL や arXiv ID なら検索を使わずに開けることを添えます（自動サーチでも、続くキーワードを送り続けません）
- フィードバック（不具合・要望）はサーバーの DB に保存するだけで、外部には送らない（[feedback.md](feedback.md)）。ログインしていれば誰でも書ける。
  既定では無効で、`FEEDBACK_ENABLED=true` のときだけ。それ以外なら `/api/feedback*` は 404
- `GET /api/feedback` → `{ labels: [{ name, color, description, kind }], items: [{ id, created_at, title, labels, status, author, body, mine, has_screenshot, issue_number, issue_url }], all_users }`
  （管理者は全員分（`all_users: true`）、それ以外は自分の分だけ。新しい順に 200 件。`status` は `saved`、以前 GitHub に送っていたころの行は `created` / `pending` のまま。
  書いた人が分からない以前の行の `author` は「（以前の記録）」）
- `POST /api/feedback/preview` body: `{ title, body, include_context, context: { paper_id, paper_title, selection, tab, user_agent }, rewrite? }`
  → `{ title, labels, saved_body, llm_labeled, body, rewritten, original_saved_body }`（LLM のラベル付けは同時実行 1 件の枠を使い、20 秒待っても空かなければラベル無し）
  - `rewrite: true`（web の既定）なら、同じ 1 回の問い合わせで本文の文章も整える（意味を変えず、書いていない内容は足さない）。
    整えたら `rewritten: true`、`body` と `saved_body` は整えた文章、`original_saved_body` は書いたままの文章で組んだ本文（確認画面で戻す用）
- `POST /api/feedback` body: `{ title, body, labels, include_context, context }` → 保存した 1 件（`status` は `saved`。書いた利用者の user_id と一緒に保存する。
  ラベルは固定の一覧に無いものを捨てる。同じ利用者は 5 秒あける（400）。管理者でない利用者は 1 人 500 件まで（409））
- `DELETE /api/feedback/<id>` → `{ id }`（管理者だけ。無ければ 404）
- `PUT /api/feedback/<id>/screenshot` 本文に画像（JPEG・PNG・WebP をそのまま。8 MB まで）→ その 1 件（`has_screenshot: true`）。
  画面は保存した直後に、開く前に撮った画面を送る。書いた本人と管理者だけ（ほかは 404）。画像でなければ 400。もう一度送ると置き換える
- `GET /api/feedback/<id>/screenshot` → 画像（書いた本人と管理者だけ。`Cache-Control: private, no-cache`、`CSP: sandbox`）
- `POST /api/feedback/<id>/issue` → その 1 件（`issue_number`・`issue_url` が入る）。管理者が GitHub の Issue にする（作業用の clone の `scripts/gh.py create`）。
  Issue 自動実装も有効なとき（`DEV_RUNNER_ENABLED=true`）だけルートがあり、`/api/dev/*` と同じ条件（管理者で、tailnet・Mac 上か `x-dev-token`）で通す。
  本文には保存した本文・ラベル・元のフィードバックの番号を書き、スクリーンショットは載せない（あることだけを書く）。もう Issue にしていれば 409
- `GET /api/grammar-tags` → `{ categories: [string], tags: [{ id, name, category, aliases, hint, guide, count }] }`（count は履歴の英文での出現回数）
- `POST /api/admin/reload-grammar` → `{ tags }`（127.0.0.1 から直接の要求のみ。それ以外は 403）
- `GET /api/dev/state` → `{ run, limits }`（アプリから Claude Code で Issue を実装する。[dev-runner.md](dev-runner.md)。`/api/dev/*` は管理者のアカウントだけ（違えば 403）。
  そのうえで、tailnet の利用者（`Tailscale-User-Login`）と Mac 上からの直接の要求以外は `x-dev-token` ヘッダーが要る。
  `DEV_RUNNER_ENABLED` が true でなければルートが無く 404。トークンが要る要求で `DEV_RUNNER_TOKEN` が未設定なら 403、違えば 401）
  - `run`: `{ id, issues, status: running|waiting|done|failed|stopped|asking, started_at, finished_at, log: [{ at, kind: text|tool|info|error, text }], before, after, usage, summary, session_id, resume_at, resumes, messages: [{ at, from: claude|user, text }] }`
    （waiting は利用枠の回復待ち。`resume_at` に同じセッションで続きから再開する。`usage` は再開した分も足す。
    asking は Claude Code が利用者に確認を求めて止まった状態。`messages` は確認と回答のやり取り）
  - `before` / `after` / `limits`: `{ five_hour: { utilization, resets_at }, seven_day: {…}, status, checked_at }`。`usage`: `{ input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, cost_usd, turns, duration_ms }`
- `GET /api/dev/issues` → `{ items: [{ number, title, labels, status, excluded }] }`（作業用の clone で `scripts/gh.py list`。excluded は選べない理由）
- `POST /api/dev/limits` → 利用状況（haiku に 1 回問い合わせる）
- `POST /api/dev/run` body: `{ issues: [番号], auto_merge?: bool }` → `run`（1〜5 件。実行中・回復待ちなら 409。clone に変更があれば 409。始める前に main を最新にする）。
  選んだ Issue が `gh.py list` で頼めるもの（開いていて、自分が書いた・PR 待ちでも実装中でもない）かをサーバーでも確かめ、違えば 400。
  `auto_merge`（既定 true）なら、Claude Code が終わったあとサーバーが push された `issue-<番号>` を 1 つずつ main にマージし、
  fmt・clippy（全体と wasm）・テストに通ったものだけを残して main を push し、自動更新のジョブを起こして反映する。マージした Issue は `run.merged`
- `POST /api/dev/stop` → `{ run, limits }`（回復待ちなら待つのをやめる。確認待ちなら回答せずに終える）
- `POST /api/dev/resume` → `run`（失敗・停止・回復待ちの実行を、同じ Claude Code のセッションで続きから再開する。実行中なら 409、確認待ちなら 400）
- `POST /api/dev/reply` body: `{ message }` → `run`（確認待ちの実行に答え、同じセッションで続ける。1〜4,000 文字。確認待ちでなければ 409）
- `GET /api/history?paper=<論文 ID>` → `{ entries: [{ id, paper_id, paper_title, mode, text, context, updated_at, has_explanation }] }`
  - 新しい順に最大 200 件。`paper` を省くと全論文。`has_explanation` は今のモデルの解説がキャッシュにあるか
- `POST /api/history` body: `{ paper_id, paper_title, mode, text, context }` → 204（同じ論文・mode・text なら時刻と文脈を更新）
- `DELETE /api/history/<id>` → 204
- `GET /api/health` → `{ server, llm, model, model_available, version, git_hash, git_date, web_search, dev_runner, feedback, openalex }`
  （web_search は OLLAMA_API_KEY があるか、dev_runner は DEV_RUNNER_ENABLED=true か、feedback は FEEDBACK_ENABLED=true か、openalex は OPENALEX_SEARCH が false でないか）（LLM ランタイムの `/models` で疎通とモデルの有無を確認）
  - `version` は Cargo.toml のバージョン、`git_hash` / `git_date` はサーバーをビルドしたコミットの短いハッシュと日付（`crates/shared/build.rs` がビルド時に埋め込みます。
    git が無い環境では空文字。環境変数 `PAPER_READER_GIT_HASH` / `PAPER_READER_GIT_DATE` をビルド時に与えると上書きできます）
  - 画面の ⚙（設定）の下に、画面（wasm）とサーバーのそれぞれのバージョンとハッシュを表示します。食い違っていたら再読み込みを促します。
    フィードバックの本文に添付する「アプリ」の行にもハッシュが入ります
  - コミットしていない変更はハッシュに表れません（ハッシュはビルドした時点の HEAD）

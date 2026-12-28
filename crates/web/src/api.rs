//! サーバー API の呼び出し（fetch）。

mod governance;
pub use governance::*;

use paper_reader_shared::{
    ChatRequest, DictResponse, ErrorResponse, ExplainRequest, FeedbackDraft, FeedbackMeta,
    FeedbackPreview, FeedbackSubmit, GrammarTagsResponse, HealthResponse, HistoryRecord,
    HistoryResponse, PaperResponse, SearchResponse, SearchSort, SseEvent, SseParser, WordDelete,
    WordDeleteResult, WordListResponse, WordNote, WordPrune, WordSort, WordUpsert,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortSignal, Headers, ReadableStreamDefaultReader, Request, RequestInit, Response,
    TextDecodeOptions, TextDecoder,
};

pub async fn fetch_paper(url: &str) -> Result<PaperResponse, String> {
    let encoded = String::from(js_sys::encode_uri_component(url));
    get_json(&format!("/api/paper?url={encoded}")).await
}

pub async fn fetch_dict(word: &str) -> Result<DictResponse, String> {
    let encoded = String::from(js_sys::encode_uri_component(word));
    get_json(&format!("/api/dict?word={encoded}")).await
}

/// 辞書に無い語の訳と、カタカナの読みを AI に推定させる（単語帳に保存される）。
pub async fn fetch_dict_ai(
    req: &paper_reader_shared::DictAiRequest,
    signal: &AbortSignal,
) -> Result<DictResponse, String> {
    post_json_with_signal("/api/dict/ai", Some(req), Some(signal)).await
}

pub async fn fetch_words(q: &str, sort: WordSort, offset: i64) -> Result<WordListResponse, String> {
    let encoded = String::from(js_sys::encode_uri_component(q));
    let sort = match sort {
        WordSort::Count => "count",
        WordSort::Recent => "recent",
        WordSort::Alpha => "alpha",
    };
    get_json(&format!(
        "/api/words?q={encoded}&sort={sort}&offset={offset}"
    ))
    .await
}

pub async fn save_word(u: &WordUpsert) -> Result<WordNote, String> {
    post_json("/api/words", Some(u)).await
}

pub async fn delete_words(words: Vec<String>) -> Result<WordDeleteResult, String> {
    post_json("/api/words/delete", Some(&WordDelete { words })).await
}

pub async fn prune_words(count: i64) -> Result<WordDeleteResult, String> {
    post_json("/api/words/prune", Some(&WordPrune { count })).await
}

pub async fn fetch_search(
    q: &str,
    start: u32,
    sort: SearchSort,
    source: paper_reader_shared::SearchSource,
) -> Result<SearchResponse, String> {
    let encoded = String::from(js_sys::encode_uri_component(q));
    let sort = match sort {
        SearchSort::Relevance => "relevance",
        SearchSort::Newest => "newest",
    };
    let source = match source {
        paper_reader_shared::SearchSource::Arxiv => "arxiv",
        paper_reader_shared::SearchSource::Openalex => "openalex",
    };
    get_json(&format!(
        "/api/search?q={encoded}&start={start}&sort={sort}&source={source}"
    ))
    .await
}

pub async fn fetch_feedback() -> Result<FeedbackMeta, String> {
    get_json("/api/feedback").await
}

pub async fn preview_feedback(draft: &FeedbackDraft) -> Result<FeedbackPreview, String> {
    post_json("/api/feedback/preview", Some(draft)).await
}

/// 確認した報告を、設定した送り先（GitHub・GitLab）の Issue にする（自分のアカウントで作る）。
pub async fn submit_feedback(sub: &FeedbackSubmit) -> Result<IssueCreated, String> {
    post_json("/api/feedback", Some(sub)).await
}

// ───────────── Issue（GitHub・GitLab） ─────────────

use paper_reader_shared::issue::{
    IssueAccountPut, IssueAccountsResponse, IssueCreated, IssueListResponse, IssueProvider,
    IssueStateFilter, IssueTrackerResponse,
};

/// 送り先のリポジトリの Issue の一覧（新しい順の 1 ページ）。
pub async fn fetch_issues(state: IssueStateFilter, page: u32) -> Result<IssueListResponse, String> {
    let state = match state {
        IssueStateFilter::Open => "open",
        IssueStateFilter::Closed => "closed",
    };
    get_json(&format!("/api/issues?state={state}&page={page}")).await
}

/// `PUT /api/issue-tracker` の body（管理者）。
#[derive(Debug, Clone, Serialize)]
pub struct IssueTrackerPut {
    pub provider: Option<IssueProvider>,
    pub repo: String,
    pub gitlab_url: String,
    /// 送り先ではなく、このサーバーの DB に保存する（#80）
    pub store_db: Option<bool>,
}

/// このサーバーの DB に保存した Issue（#80）。
pub async fn fetch_stored_issues()
-> Result<paper_reader_shared::issue::StoredIssuesResponse, String> {
    get_json("/api/stored-issues").await
}

/// 保存した Issue を消す（書いた本人か管理者）。
pub async fn delete_stored_issue(
    id: i64,
) -> Result<paper_reader_shared::issue::StoredIssuesResponse, String> {
    request_json::<_, ()>("DELETE", &format!("/api/stored-issues?id={id}"), None, None).await
}

/// QR で運んできた Issue を、自分のアカウントで送り先に作る（#80）。
pub async fn import_issue(
    packet: &paper_reader_shared::issue_qr::IssuePacket,
) -> Result<IssueCreated, String> {
    post_json("/api/issues/import", Some(packet)).await
}

pub async fn fetch_issue_tracker() -> Result<IssueTrackerResponse, String> {
    get_json("/api/issue-tracker").await
}

pub async fn put_issue_tracker(req: &IssueTrackerPut) -> Result<IssueTrackerResponse, String> {
    send_json("PUT", "/api/issue-tracker", req).await
}

pub async fn fetch_issue_accounts() -> Result<IssueAccountsResponse, String> {
    get_json("/api/issue-accounts").await
}

/// 自分のアカウントを登録する（サーバーがトークンを確かめて暗号化して保存する）。
pub async fn put_issue_account(req: &IssueAccountPut) -> Result<IssueAccountsResponse, String> {
    send_json("PUT", "/api/issue-accounts", req).await
}

pub async fn delete_issue_account(
    provider: IssueProvider,
) -> Result<IssueAccountsResponse, String> {
    request_json::<_, ()>(
        "DELETE",
        &format!("/api/issue-accounts?provider={}", provider.as_str()),
        None,
        None,
    )
    .await
}

pub async fn fetch_knowledge() -> Result<paper_reader_shared::KnowledgeListResponse, String> {
    get_json("/api/knowledge").await
}

pub async fn add_knowledge(
    req: &paper_reader_shared::KnowledgeAdd,
) -> Result<paper_reader_shared::KnowledgeItem, String> {
    post_json("/api/knowledge", Some(req)).await
}

pub async fn fetch_ranking() -> Result<paper_reader_shared::RankingResponse, String> {
    get_json("/api/ranking").await
}

pub async fn reset_ranking(since: i64) -> Result<paper_reader_shared::RankingResponse, String> {
    post_json(
        "/api/ranking/reset",
        Some(&paper_reader_shared::RankingReset { since }),
    )
    .await
}

pub async fn delete_knowledge(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/knowledge?id={id}"), None).await
}

/// JSON を POST して JSON を受け取る。
async fn post_json<T: DeserializeOwned, B: Serialize>(
    path: &str,
    body: Option<&B>,
) -> Result<T, String> {
    post_json_with_signal(path, body, None).await
}

/// JSON を POST して JSON を受け取る（`signal` で中止できる）。
async fn post_json_with_signal<T: DeserializeOwned, B: Serialize>(
    path: &str,
    body: Option<&B>,
    signal: Option<&AbortSignal>,
) -> Result<T, String> {
    request_json("POST", path, body, signal).await
}

/// JSON を PUT・DELETE などで送って JSON を受け取る。
async fn send_json<T: DeserializeOwned, B: Serialize>(
    method: &str,
    path: &str,
    body: &B,
) -> Result<T, String> {
    request_json(method, path, Some(body), None).await
}

async fn request_json<T: DeserializeOwned, B: Serialize>(
    method: &str,
    path: &str,
    body: Option<&B>,
    signal: Option<&AbortSignal>,
) -> Result<T, String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let init = RequestInit::new();
    init.set_method(method);
    if let Some(signal) = signal {
        init.set_signal(Some(signal));
    }
    if let Some(body) = body {
        let json = serde_json::to_string(body).map_err(|e| e.to_string())?;
        let headers = Headers::new().map_err(|e| js_error(&e))?;
        headers
            .set("Content-Type", "application/json")
            .map_err(|e| js_error(&e))?;
        init.set_headers(&headers);
        init.set_body(&JsValue::from_str(&json));
    }
    let request = Request::new_with_str_and_init(path, &init).map_err(|e| js_error(&e))?;
    let resp: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| format!("サーバーに接続できません（{}）", js_error(&e)))?
        .dyn_into()
        .map_err(|_| "不正な応答です".to_string())?;
    // ログインの失敗（401）はログインが切れたのではないので数えない
    if path != "/api/auth/login" {
        note_status(&resp);
    }
    let text = JsFuture::from(resp.text().map_err(|e| js_error(&e))?)
        .await
        .map_err(|e| js_error(&e))?
        .as_string()
        .unwrap_or_default();
    if resp.ok() {
        serde_json::from_str(&text).map_err(|e| format!("応答を解釈できません: {e}"))
    } else {
        match serde_json::from_str::<ErrorResponse>(&text) {
            Ok(err) => Err(err.error),
            Err(_) => Err(format!("サーバーエラー（HTTP {}）", resp.status())),
        }
    }
}

pub async fn fetch_papers() -> Result<paper_reader_shared::RecentPapersResponse, String> {
    get_json("/api/papers").await
}

/// 見た論文を古いものまですべて（整理の画面。#118）。
pub async fn fetch_all_papers() -> Result<paper_reader_shared::RecentPapersResponse, String> {
    get_json("/api/papers?all=true").await
}

/// 選んだ論文をまとめて見た論文から外す（#118）。
pub async fn delete_papers(
    req: &paper_reader_shared::cleanup::DeletePapersRequest,
) -> Result<paper_reader_shared::cleanup::DeletePapersResponse, String> {
    post_json("/api/papers/delete", Some(req)).await
}

/// 見た論文から外す。`purge` なら本文と図のキャッシュも消す。
pub async fn delete_paper(id: &str, purge: bool) -> Result<(), String> {
    let encoded = String::from(js_sys::encode_uri_component(id));
    send_without_body(
        "DELETE",
        &format!("/api/papers?id={encoded}&purge={purge}"),
        None,
    )
    .await
}

/// 付箋を貼る（貼り直したら置き換える）。
pub async fn put_bookmark(req: &paper_reader_shared::BookmarkPut) -> Result<(), String> {
    let body = serde_json::to_string(req).map_err(|e| e.to_string())?;
    send_without_body("PUT", "/api/bookmark", Some(&body)).await
}

pub async fn delete_bookmark(paper_id: &str) -> Result<(), String> {
    let encoded = String::from(js_sys::encode_uri_component(paper_id));
    send_without_body("DELETE", &format!("/api/bookmark?paper_id={encoded}"), None).await
}

pub async fn fetch_read_later() -> Result<paper_reader_shared::ReadLaterResponse, String> {
    get_json("/api/read-later").await
}

/// 後で読むに積む（すでにあれば一番上に移す）。
pub async fn put_read_later(req: &paper_reader_shared::ReadLaterPut) -> Result<(), String> {
    let body = serde_json::to_string(req).map_err(|e| e.to_string())?;
    send_without_body("PUT", "/api/read-later", Some(&body)).await
}

pub async fn delete_read_later(paper_id: &str) -> Result<(), String> {
    let encoded = String::from(js_sys::encode_uri_component(paper_id));
    send_without_body(
        "DELETE",
        &format!("/api/read-later?paper_id={encoded}"),
        None,
    )
    .await
}

/// 共有された論文（全員に公開されているもの + 自分のリンクだけの共有）。
pub async fn fetch_shares() -> Result<paper_reader_shared::publish::SharesResponse, String> {
    get_json("/api/shares").await
}

/// 公開する（PDF のリンクのコピーでは listed = false）。
pub async fn put_share(req: &paper_reader_shared::publish::SharePut) -> Result<(), String> {
    let body = serde_json::to_string(req).map_err(|e| e.to_string())?;
    send_without_body("PUT", "/api/shares", Some(&body)).await
}

/// 公開を取り消す。
pub async fn delete_share(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/shares?id={id}"), None).await
}

/// 論文グラフの論文（`tree` は見るツリー。0 は自分の「マイツリー」。#100）。
pub async fn fetch_library(
    tree: i64,
) -> Result<paper_reader_shared::library::LibraryResponse, String> {
    get_json(&format!("/api/library?tree={tree}")).await
}

pub async fn fetch_trees() -> Result<paper_reader_shared::library::TreesResponse, String> {
    get_json("/api/library/trees").await
}

pub async fn create_tree(
    name: &str,
) -> Result<paper_reader_shared::library::TreesResponse, String> {
    let req = paper_reader_shared::library::TreePut { name: name.into() };
    post_json("/api/library/trees", Some(&req)).await
}

pub async fn update_tree(
    id: i64,
    req: &paper_reader_shared::library::TreeUpdate,
) -> Result<paper_reader_shared::library::TreesResponse, String> {
    post_json(&format!("/api/library/trees/{id}"), Some(req)).await
}

pub async fn delete_tree(id: i64) -> Result<paper_reader_shared::library::TreesResponse, String> {
    request_json::<_, ()>("DELETE", &format!("/api/library/trees/{id}"), None, None).await
}

/// 論文とその下の論文を別のツリーへ移す。
pub async fn move_to_tree(paper_id: &str, tree_id: i64) -> Result<(), String> {
    let body = serde_json::to_string(&paper_reader_shared::library::MoveRequest {
        paper_id: paper_id.into(),
        tree_id,
    })
    .map_err(|e| e.to_string())?;
    send_without_body("POST", "/api/library/move", Some(&body)).await
}

// ───────────── Sheaf（#119） ─────────────

pub async fn fetch_sheaves() -> Result<paper_reader_shared::sheaf::SheavesResponse, String> {
    get_json("/api/sheaves").await
}

pub async fn create_sheaf(
    req: &paper_reader_shared::sheaf::SheafPut,
) -> Result<paper_reader_shared::sheaf::SheavesResponse, String> {
    post_json("/api/sheaves", Some(req)).await
}

pub async fn update_sheaf(
    id: i64,
    req: &paper_reader_shared::sheaf::SheafUpdate,
) -> Result<paper_reader_shared::sheaf::SheavesResponse, String> {
    post_json(&format!("/api/sheaves/{id}"), Some(req)).await
}

pub async fn delete_sheaf(id: i64) -> Result<paper_reader_shared::sheaf::SheavesResponse, String> {
    request_json::<_, ()>("DELETE", &format!("/api/sheaves/{id}"), None, None).await
}

// ───────────── 共有グループのリンク集（#107）・系統図 ─────────────

pub async fn fetch_group_links(
    group: i64,
) -> Result<paper_reader_shared::group_link::GroupLinksResponse, String> {
    get_json(&format!("/api/groups/{group}/links")).await
}

pub async fn add_group_link(
    group: i64,
    req: &paper_reader_shared::group_link::GroupLinkPut,
) -> Result<paper_reader_shared::group_link::GroupLinksResponse, String> {
    post_json(&format!("/api/groups/{group}/links"), Some(req)).await
}

pub async fn delete_group_link(
    group: i64,
    link: i64,
) -> Result<paper_reader_shared::group_link::GroupLinksResponse, String> {
    request_json::<_, ()>(
        "DELETE",
        &format!("/api/groups/{group}/links/{link}"),
        None,
        None,
    )
    .await
}

pub async fn fetch_lineage_list() -> Result<paper_reader_shared::lineage::LineageList, String> {
    get_json("/api/lineage").await
}

pub async fn fetch_lineage(id: i64) -> Result<paper_reader_shared::lineage::LineageDetail, String> {
    get_json(&format!("/api/lineage/{id}")).await
}

pub async fn create_lineage(
    xml: String,
) -> Result<paper_reader_shared::lineage::LineageCreated, String> {
    let req = paper_reader_shared::lineage::LineagePut {
        xml: Some(xml),
        ..Default::default()
    };
    post_json("/api/lineage", Some(&req)).await
}

pub async fn update_lineage(
    id: i64,
    req: &paper_reader_shared::lineage::LineagePut,
) -> Result<(), String> {
    let body = serde_json::to_string(req).map_err(|e| e.to_string())?;
    send_without_body("POST", &format!("/api/lineage/{id}"), Some(&body)).await
}

pub async fn delete_lineage(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/lineage/{id}"), None).await
}

// ───────────── グループ（#101）・バックアップ（#103） ─────────────

pub async fn fetch_groups() -> Result<paper_reader_shared::group::GroupsResponse, String> {
    get_json("/api/groups").await
}

pub async fn create_group(
    name: &str,
) -> Result<paper_reader_shared::group::GroupsResponse, String> {
    let req = paper_reader_shared::group::GroupPut { name: name.into() };
    post_json("/api/groups", Some(&req)).await
}

pub async fn rename_group(
    id: i64,
    name: &str,
) -> Result<paper_reader_shared::group::GroupsResponse, String> {
    let req = paper_reader_shared::group::GroupPut { name: name.into() };
    post_json(&format!("/api/groups/{id}"), Some(&req)).await
}

pub async fn delete_group(id: i64) -> Result<paper_reader_shared::group::GroupsResponse, String> {
    request_json::<_, ()>("DELETE", &format!("/api/groups/{id}"), None, None).await
}

pub async fn put_group_member(
    id: i64,
    req: &paper_reader_shared::group::MemberPut,
) -> Result<paper_reader_shared::group::GroupsResponse, String> {
    send_json("PUT", &format!("/api/groups/{id}/members"), req).await
}

pub async fn delete_group_member(
    id: i64,
    user_id: i64,
) -> Result<paper_reader_shared::group::GroupsResponse, String> {
    request_json::<_, ()>(
        "DELETE",
        &format!("/api/groups/{id}/members?user_id={user_id}"),
        None,
        None,
    )
    .await
}

pub async fn fetch_member_candidates()
-> Result<Vec<paper_reader_shared::group::MemberCandidate>, String> {
    get_json("/api/members").await
}

pub async fn fetch_backup() -> Result<paper_reader_shared::backup::BackupStatus, String> {
    get_json("/api/backup").await
}

pub async fn put_backup(
    req: &paper_reader_shared::backup::BackupSettings,
) -> Result<paper_reader_shared::backup::BackupStatus, String> {
    send_json("PUT", "/api/backup", req).await
}

pub async fn run_backup() -> Result<paper_reader_shared::backup::BackupStatus, String> {
    post_json::<_, ()>("/api/backup/run", None).await
}

/// ツリーに入れる（すでにあれば親を変える）。
pub async fn put_library(req: &paper_reader_shared::library::LibraryPut) -> Result<(), String> {
    let body = serde_json::to_string(req).map_err(|e| e.to_string())?;
    send_without_body("PUT", "/api/library", Some(&body)).await
}

pub async fn delete_library(paper_id: &str) -> Result<(), String> {
    let encoded = String::from(js_sys::encode_uri_component(paper_id));
    send_without_body("DELETE", &format!("/api/library?paper_id={encoded}"), None).await
}

/// 論文の参考文献（引用グラフ。版なしの arXiv ID）。
pub async fn fetch_citations(
    paper_id: &str,
) -> Result<paper_reader_shared::citations::CitationsResponse, String> {
    let encoded = String::from(js_sys::encode_uri_component(paper_id));
    get_json(&format!("/api/library/citations?paper_id={encoded}")).await
}

/// 文章から LLM が検索キーワードを作る。
pub async fn library_queries(
    req: &paper_reader_shared::library::QueriesRequest,
) -> Result<paper_reader_shared::library::QueriesResponse, String> {
    post_json("/api/library/queries", Some(req)).await
}

/// ツリーの論文から関連論文を探す（自動サーチ）。
pub async fn library_auto_search(
    req: &paper_reader_shared::library::AutoSearchRequest,
) -> Result<paper_reader_shared::library::AutoSearchResponse, String> {
    post_json("/api/library/auto-search", Some(req)).await
}

/// 論文の概要を LLM が読み、関連度・要点をまとめる（自動調査）。
pub async fn library_investigate(
    req: &paper_reader_shared::library::InvestigateRequest,
) -> Result<paper_reader_shared::library::Investigation, String> {
    post_json("/api/library/investigate", Some(req)).await
}

pub async fn fetch_settings() -> Result<paper_reader_shared::UserSettings, String> {
    get_json("/api/settings").await
}

/// 利用者の設定を保存する（アカウントごと）。
pub async fn put_settings(s: &paper_reader_shared::UserSettings) -> Result<(), String> {
    let body = serde_json::to_string(s).map_err(|e| e.to_string())?;
    send_without_body("PUT", "/api/settings", Some(&body)).await
}

pub async fn fetch_grammar_tags() -> Result<GrammarTagsResponse, String> {
    get_json("/api/grammar-tags").await
}

pub async fn fetch_health() -> Result<HealthResponse, String> {
    get_json("/api/health").await
}

/// 履歴を取得する。`paper` が `None` なら全論文。
pub async fn fetch_history(paper: Option<&str>) -> Result<HistoryResponse, String> {
    match paper {
        Some(p) => {
            let encoded = String::from(js_sys::encode_uri_component(p));
            get_json(&format!("/api/history?paper={encoded}")).await
        }
        None => get_json("/api/history").await,
    }
}

pub async fn post_history(record: &HistoryRecord) -> Result<(), String> {
    let body = serde_json::to_string(record).map_err(|e| e.to_string())?;
    send_without_body("POST", "/api/history", Some(&body)).await
}

pub async fn delete_history(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/history/{id}"), None).await
}

/// 応答の本文を使わないリクエスト（成功なら `Ok(())`）。
async fn send_without_body(method: &str, path: &str, json: Option<&str>) -> Result<(), String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let init = RequestInit::new();
    init.set_method(method);
    if let Some(json) = json {
        let headers = Headers::new().map_err(|e| js_error(&e))?;
        headers
            .set("Content-Type", "application/json")
            .map_err(|e| js_error(&e))?;
        init.set_headers(&headers);
        init.set_body(&JsValue::from_str(json));
    }
    let request = Request::new_with_str_and_init(path, &init).map_err(|e| js_error(&e))?;
    let resp: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| format!("サーバーに接続できません（{}）", js_error(&e)))?
        .dyn_into()
        .map_err(|_| "不正な応答です".to_string())?;
    note_status(&resp);
    if resp.ok() {
        return Ok(());
    }
    let text = match resp.text() {
        Ok(p) => JsFuture::from(p)
            .await
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default(),
        Err(_) => String::new(),
    };
    Err(match serde_json::from_str::<ErrorResponse>(&text) {
        Ok(err) => err.error,
        Err(_) => format!("サーバーエラー（HTTP {}）", resp.status()),
    })
}

/// `POST /api/explain` を呼び、SSE のイベントを受け取るたびに `on_event` を呼ぶ。
pub async fn stream_explain(
    req: &ExplainRequest,
    signal: &AbortSignal,
    on_event: impl FnMut(SseEvent),
) -> Result<(), String> {
    stream_sse("/api/explain", req, signal, on_event).await
}

/// `POST /api/chat`（解説のあとの質問）。受け取り方は解説と同じ。
pub async fn stream_chat(
    req: &ChatRequest,
    signal: &AbortSignal,
    on_event: impl FnMut(SseEvent),
) -> Result<(), String> {
    stream_sse("/api/chat", req, signal, on_event).await
}

/// JSON を POST して、SSE のイベントを受け取るたびに `on_event` を呼ぶ。
/// EventSource は GET しか使えないため、fetch + ReadableStream で読む。
/// `signal` が中止されると Err で戻る（呼び出し側で `signal.aborted()` を確認すること）。
async fn stream_sse<B: Serialize>(
    path: &str,
    req: &B,
    signal: &AbortSignal,
    mut on_event: impl FnMut(SseEvent),
) -> Result<(), String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let body = serde_json::to_string(req).map_err(|e| e.to_string())?;

    let headers = Headers::new().map_err(|e| js_error(&e))?;
    headers
        .set("Content-Type", "application/json")
        .map_err(|e| js_error(&e))?;
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&body));
    init.set_signal(Some(signal));
    let request = Request::new_with_str_and_init(path, &init).map_err(|e| js_error(&e))?;

    let resp: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| format!("サーバーに接続できません（{}）", js_error(&e)))?
        .dyn_into()
        .map_err(|_| "不正な応答です".to_string())?;
    note_status(&resp);

    if !resp.ok() {
        let text = match resp.text() {
            Ok(p) => JsFuture::from(p)
                .await
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default(),
            Err(_) => String::new(),
        };
        return Err(match serde_json::from_str::<ErrorResponse>(&text) {
            Ok(err) => err.error,
            Err(_) => format!("サーバーエラー（HTTP {}）", resp.status()),
        });
    }

    let stream = resp.body().ok_or("応答の本文がありません")?;
    let reader: ReadableStreamDefaultReader = stream
        .get_reader()
        .dyn_into()
        .map_err(|_| "ストリームを読み込めません".to_string())?;
    let decoder = TextDecoder::new_with_label("utf-8").map_err(|e| js_error(&e))?;
    let opts = TextDecodeOptions::new();
    opts.set_stream(true);
    let mut parser = SseParser::default();

    loop {
        let chunk = JsFuture::from(reader.read())
            .await
            .map_err(|e| format!("受信に失敗しました（{}）", js_error(&e)))?;
        let done = js_sys::Reflect::get(&chunk, &JsValue::from_str("done"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if done {
            break;
        }
        let value: js_sys::Uint8Array = js_sys::Reflect::get(&chunk, &JsValue::from_str("value"))
            .map_err(|e| js_error(&e))?
            .dyn_into()
            .map_err(|_| "不正なデータを受信しました".to_string())?;
        let text = decoder
            .decode_with_js_u8_array_and_options(&value, &opts)
            .map_err(|e| js_error(&e))?;
        for ev in parser.push(&text) {
            on_event(ev);
        }
    }
    Ok(())
}

async fn get_json<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let resp: Response = JsFuture::from(window.fetch_with_str(path))
        .await
        .map_err(|e| format!("サーバーに接続できません（{}）", js_error(&e)))?
        .dyn_into()
        .map_err(|_| "不正な応答です".to_string())?;
    note_status(&resp);
    let text_promise = resp.text().map_err(|e| js_error(&e))?;
    let text = JsFuture::from(text_promise)
        .await
        .map_err(|e| js_error(&e))?
        .as_string()
        .unwrap_or_default();

    if resp.ok() {
        serde_json::from_str(&text).map_err(|e| format!("応答を解釈できません: {e}"))
    } else {
        match serde_json::from_str::<ErrorResponse>(&text) {
            Ok(err) => Err(err.error),
            Err(_) => Err(format!("サーバーエラー（HTTP {}）", resp.status())),
        }
    }
}

thread_local! {
    /// ログインが切れた（API が 401 を返した）。画面がログインの画面に切り替える
    static AUTH_LOST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// API が 401 を返したことがあれば true を返し、印を消す。
pub fn take_auth_lost() -> bool {
    AUTH_LOST.with(|c| c.replace(false))
}

fn note_status(resp: &Response) {
    if resp.status() == 401 {
        AUTH_LOST.with(|c| c.set(true));
    }
}

// ───────────── アカウント ─────────────

use paper_reader_shared::account::{
    AuthStatus, ChangePasswordRequest, LoginRequest, NewUserRequest, UpdateUserRequest,
    UserListItem, UserListResponse,
};

pub async fn fetch_me() -> Result<AuthStatus, String> {
    get_json("/api/auth/me").await
}

pub async fn login(req: &LoginRequest) -> Result<AuthStatus, String> {
    post_json("/api/auth/login", Some(req)).await
}

pub async fn setup(req: &LoginRequest) -> Result<AuthStatus, String> {
    post_json("/api/auth/setup", Some(req)).await
}

pub async fn logout() -> Result<AuthStatus, String> {
    post_json::<_, ()>("/api/auth/logout", None).await
}

pub async fn change_password(req: &ChangePasswordRequest) -> Result<serde_json::Value, String> {
    post_json("/api/auth/password", Some(req)).await
}

pub async fn fetch_users() -> Result<UserListResponse, String> {
    get_json("/api/users").await
}

pub async fn add_user(req: &NewUserRequest) -> Result<UserListItem, String> {
    post_json("/api/users", Some(req)).await
}

pub async fn update_user(id: i64, req: &UpdateUserRequest) -> Result<serde_json::Value, String> {
    post_json(&format!("/api/users/{id}"), Some(req)).await
}

pub async fn delete_user(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/users/{id}"), None).await
}

// ───────────── PDF ─────────────

pub async fn fetch_pdfs() -> Result<paper_reader_shared::pdf::PdfListResponse, String> {
    get_json("/api/pdfs").await
}

/// PDF を開いたことを見た論文に残し（#113）、その PDF の付箋を受け取る（#112）。
pub async fn record_pdf_open(
    id: i64,
    source_url: Option<String>,
) -> Result<paper_reader_shared::pdf::PdfOpenResponse, String> {
    let body = serde_json::json!({ "source_url": source_url });
    post_json(&format!("/api/pdfs/{id}/open"), Some(&body)).await
}

pub async fn rename_pdf(id: i64, title: &str) -> Result<paper_reader_shared::pdf::PdfItem, String> {
    let req = paper_reader_shared::pdf::PdfRename {
        title: title.to_string(),
    };
    post_json(&format!("/api/pdfs/{id}"), Some(&req)).await
}

/// 共有リンクの PDF を自分の PDF に加えて、その 1 件を返す（キーは確かめ済みのもの）。
pub async fn import_shared_pdf(key: &str) -> Result<paper_reader_shared::pdf::PdfItem, String> {
    post_json::<_, ()>(&format!("/api/pdfs/shared/{key}"), None).await
}

pub async fn delete_pdf(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/pdfs/{id}"), None).await
}

/// PDF の中身を取得する（描画の Worker に渡す。pdf_engine.rs）。
pub async fn fetch_pdf_bytes(url: &str) -> Result<js_sys::Uint8Array, String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let resp: Response = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(|e| format!("PDF を取得できません（{}）", js_error(&e)))?
        .dyn_into()
        .map_err(|_| "不正な応答です".to_string())?;
    note_status(&resp);
    if !resp.ok() {
        return Err(error_of(
            &resp,
            &format!("PDF を取得できません（HTTP {}）", resp.status()),
        )
        .await);
    }
    let buf = JsFuture::from(resp.array_buffer().map_err(|e| js_error(&e))?)
        .await
        .map_err(|e| format!("PDF を読めません（{}）", js_error(&e)))?;
    Ok(js_sys::Uint8Array::new(&buf))
}

/// 選んだ PDF ファイルをアップロードする（本文に PDF をそのまま送る）。
pub async fn upload_pdf(file: &web_sys::File) -> Result<paper_reader_shared::pdf::PdfItem, String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let name = String::from(js_sys::encode_uri_component(&file.name()));
    let init = RequestInit::new();
    init.set_method("POST");
    let headers = Headers::new().map_err(|e| js_error(&e))?;
    headers
        .set("Content-Type", "application/pdf")
        .map_err(|e| js_error(&e))?;
    init.set_headers(&headers);
    init.set_body(file);
    let request = Request::new_with_str_and_init(&format!("/api/pdfs?name={name}"), &init)
        .map_err(|e| js_error(&e))?;
    let resp: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| format!("アップロードできません（{}）", js_error(&e)))?
        .dyn_into()
        .map_err(|_| "不正な応答です".to_string())?;
    note_status(&resp);
    if !resp.ok() {
        let fallback = if resp.status() == 413 {
            "PDF が大きすぎます".to_string()
        } else {
            format!("アップロードできません（HTTP {}）", resp.status())
        };
        return Err(error_of(&resp, &fallback).await);
    }
    let text = JsFuture::from(resp.text().map_err(|e| js_error(&e))?)
        .await
        .map_err(|e| js_error(&e))?
        .as_string()
        .unwrap_or_default();
    serde_json::from_str(&text).map_err(|e| format!("応答を解釈できません: {e}"))
}

/// 失敗した応答の `{ error }` を取り出す（無ければ `fallback`）。
async fn error_of(resp: &Response, fallback: &str) -> String {
    let text = match resp.text() {
        Ok(p) => JsFuture::from(p)
            .await
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default(),
        Err(_) => String::new(),
    };
    serde_json::from_str::<ErrorResponse>(&text)
        .map(|e| e.error)
        .unwrap_or_else(|_| fallback.to_string())
}

fn js_error(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            e.dyn_ref::<js_sys::Error>()
                .map(|err| String::from(err.message()))
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

// ───────────── マイライブラリとタグ（#73） ─────────────

pub async fn fetch_my_library() -> Result<paper_reader_shared::mylib::MyLibraryResponse, String> {
    get_json("/api/my-library").await
}

pub async fn put_my_library(
    req: &paper_reader_shared::mylib::MyLibraryPut,
) -> Result<paper_reader_shared::mylib::MyLibraryResponse, String> {
    send_json("PUT", "/api/my-library", req).await
}

pub async fn delete_my_library(
    paper_id: &str,
) -> Result<paper_reader_shared::mylib::MyLibraryResponse, String> {
    let id = String::from(js_sys::encode_uri_component(paper_id));
    request_json::<_, ()>(
        "DELETE",
        &format!("/api/my-library?paper_id={id}"),
        None,
        None,
    )
    .await
}

/// 選んだものをまとめてマイライブラリから外す。
pub async fn delete_my_library_items(
    req: &paper_reader_shared::mylib::MyLibraryDelete,
) -> Result<paper_reader_shared::mylib::MyLibraryResponse, String> {
    send_json("POST", "/api/my-library/delete", req).await
}

pub async fn put_tags(
    req: &paper_reader_shared::mylib::TagsPut,
) -> Result<paper_reader_shared::mylib::MyLibraryResponse, String> {
    send_json("PUT", "/api/tags", req).await
}

pub async fn put_tag_note(
    req: &paper_reader_shared::mylib::TagNotePut,
) -> Result<paper_reader_shared::mylib::MyLibraryResponse, String> {
    send_json("PUT", "/api/tags/note", req).await
}

// ───────────── 生成 AI 連携（#97） ─────────────

/// 選んだ JSON・ZIP を取り込む（本文にファイルをそのまま送る）。
pub async fn post_import(
    file: &web_sys::File,
) -> Result<paper_reader_shared::ai_import::ImportResult, String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let zip = file.name().to_lowercase().ends_with(".zip");
    let init = RequestInit::new();
    init.set_method("POST");
    let headers = Headers::new().map_err(|e| js_error(&e))?;
    headers
        .set(
            "Content-Type",
            if zip {
                "application/zip"
            } else {
                "application/json"
            },
        )
        .map_err(|e| js_error(&e))?;
    init.set_headers(&headers);
    init.set_body(file);
    let request = Request::new_with_str_and_init("/api/import", &init).map_err(|e| js_error(&e))?;
    let resp: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| format!("取り込めません（{}）", js_error(&e)))?
        .dyn_into()
        .map_err(|_| "不正な応答です".to_string())?;
    note_status(&resp);
    if !resp.ok() {
        let fallback = if resp.status() == 413 {
            "ファイルが大きすぎます".to_string()
        } else {
            format!("取り込めません（HTTP {}）", resp.status())
        };
        return Err(error_of(&resp, &fallback).await);
    }
    let text = JsFuture::from(resp.text().map_err(|e| js_error(&e))?)
        .await
        .map_err(|e| js_error(&e))?
        .as_string()
        .unwrap_or_default();
    serde_json::from_str(&text).map_err(|e| format!("応答を解釈できません: {e}"))
}

/// 論文グラフのツリーから、ローカル LLM で系統図を作る（#110）。
pub async fn generate_lineage(
    tree_id: i64,
) -> Result<paper_reader_shared::lineage::LineageCreated, String> {
    let req = paper_reader_shared::lineage_gen::LineageGenerate { tree_id };
    post_json("/api/lineage/generate", Some(&req)).await
}

// ───────────── 論文のメモ（#84）・ダッシュボード（#83） ─────────────

pub async fn fetch_notes(key: &str) -> Result<paper_reader_shared::note::NotesResponse, String> {
    let key = String::from(js_sys::encode_uri_component(key));
    get_json(&format!("/api/notes?key={key}")).await
}

pub async fn put_note(
    req: &paper_reader_shared::note::NotePut,
) -> Result<paper_reader_shared::note::NotesResponse, String> {
    send_json("PUT", "/api/notes", req).await
}

pub async fn fetch_dashboard() -> Result<paper_reader_shared::dashboard::DashboardResponse, String>
{
    get_json("/api/dashboard").await
}

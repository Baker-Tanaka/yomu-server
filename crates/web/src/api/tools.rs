//! 要点カード・対訳・質問・用語集・抄読会・新着のお知らせの API。

use paper_reader_shared::SseEvent;
use paper_reader_shared::discussion::{CommentPut, CommentsResponse, Discussion};
use paper_reader_shared::glossary::{GlossaryImport, GlossaryResponse, TermPut};
use paper_reader_shared::passage::{
    AskScope, CardEntry, CardRequest, CardResponse, IndexState, PassagesPut, TranslateRequest,
    TranslatedPassage, TranslationResponse,
};
use paper_reader_shared::passage::{BlockRequest, BlockTranslation};
use paper_reader_shared::pdf::LayoutStatus;
use paper_reader_shared::watch::{WatchPut, WatchesResponse};
use web_sys::AbortSignal;

use super::{get_json, post_json, send_json, send_without_body, stream_sse};

fn enc(s: &str) -> String {
    String::from(js_sys::encode_uri_component(s))
}

pub async fn put_passages(req: &PassagesPut) -> Result<IndexState, String> {
    send_json("PUT", "/api/passages", req).await
}

pub async fn fetch_index_state(key: &str) -> Result<IndexState, String> {
    get_json(&format!("/api/passages?key={}", enc(key))).await
}

pub async fn fetch_card(key: &str) -> Result<CardResponse, String> {
    get_json(&format!("/api/card?key={}", enc(key))).await
}

pub async fn make_card(req: &CardRequest) -> Result<CardEntry, String> {
    post_json("/api/card", Some(req)).await
}

pub async fn fetch_translation(key: &str) -> Result<TranslationResponse, String> {
    get_json(&format!("/api/translation?key={}", enc(key))).await
}

pub async fn translate_block(text: &str) -> Result<BlockTranslation, String> {
    let req = BlockRequest {
        text: text.to_string(),
    };
    post_json("/api/translation/block", Some(&req)).await
}

pub async fn translate_passage(req: &TranslateRequest) -> Result<TranslatedPassage, String> {
    post_json("/api/translation", Some(req)).await
}

pub async fn fetch_ask_scope() -> Result<AskScope, String> {
    get_json("/api/ask").await
}

/// 質問・図・請求項の答えを、届いた分から受け取る（`json` は要求の本文）。
pub async fn stream_assist(
    path: &str,
    json: &serde_json::Value,
    signal: &AbortSignal,
    on_event: impl FnMut(SseEvent),
) -> Result<(), String> {
    stream_sse(path, json, signal, on_event).await
}

pub async fn fetch_layout_status() -> Result<LayoutStatus, String> {
    get_json("/api/layout-translate").await
}

pub async fn start_layout_translate(id: i64) -> Result<LayoutStatus, String> {
    post_json::<_, ()>(&format!("/api/pdfs/{id}/layout-translate"), None).await
}

pub async fn fetch_glossary() -> Result<GlossaryResponse, String> {
    get_json("/api/glossary").await
}

pub async fn put_term(t: &TermPut) -> Result<GlossaryResponse, String> {
    post_json("/api/glossary", Some(t)).await
}

pub async fn import_glossary(g: &GlossaryImport) -> Result<GlossaryResponse, String> {
    post_json("/api/glossary/import", Some(g)).await
}

pub async fn delete_term(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/glossary/{id}"), None).await
}

pub async fn fetch_comments(group: i64, key: &str) -> Result<CommentsResponse, String> {
    get_json(&format!("/api/groups/{group}/comments?key={}", enc(key))).await
}

pub async fn post_comment(group: i64, c: &CommentPut) -> Result<CommentsResponse, String> {
    post_json(&format!("/api/groups/{group}/comments"), Some(c)).await
}

pub async fn delete_comment(group: i64, id: i64) -> Result<(), String> {
    send_without_body(
        "DELETE",
        &format!("/api/groups/{group}/comments/{id}"),
        None,
    )
    .await
}

pub async fn fetch_discussions(group: i64) -> Result<Vec<Discussion>, String> {
    get_json(&format!("/api/groups/{group}/discussions")).await
}

pub async fn fetch_watches() -> Result<WatchesResponse, String> {
    get_json("/api/watches").await
}

/// 作る（`id` が無いとき）・直す。
pub async fn save_watch(id: Option<i64>, w: &WatchPut) -> Result<WatchesResponse, String> {
    match id {
        Some(id) => send_json("PUT", &format!("/api/watches/{id}"), w).await,
        None => post_json("/api/watches", Some(w)).await,
    }
}

pub async fn check_watch(id: i64) -> Result<WatchesResponse, String> {
    post_json::<_, ()>(&format!("/api/watches/{id}/check"), None).await
}

pub async fn delete_watch(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/watches/{id}"), None).await
}

/// 届いたお知らせを止める・また受け取る。
pub async fn mute_watch(id: i64, muted: bool) -> Result<WatchesResponse, String> {
    let req = paper_reader_shared::watch::WatchMute { muted };
    send_json("PUT", &format!("/api/watches/{id}/mute"), &req).await
}

pub async fn mark_watches_seen() -> Result<(), String> {
    send_without_body("POST", "/api/watches/seen", None).await
}

/// Sheaf の会話と、どの論文に聞けるか。
pub async fn fetch_sheaf_chat(
    id: i64,
) -> Result<paper_reader_shared::sheaf_chat::SheafChat, String> {
    get_json(&format!("/api/sheaves/{id}/chat")).await
}

pub async fn delete_sheaf_chat(id: i64) -> Result<(), String> {
    send_without_body("DELETE", &format!("/api/sheaves/{id}/chat"), None).await
}

/// 質問に使う本文だけを取る（見た論文には残らない）。
pub async fn fetch_paper_body(id: &str) -> Result<paper_reader_shared::PaperResponse, String> {
    let id = String::from(js_sys::encode_uri_component(id));
    get_json(&format!("/api/paper/body?id={id}")).await
}

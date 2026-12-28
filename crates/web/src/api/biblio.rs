//! 書誌・DOI・文献管理ソフトとの受け渡しの API。

use paper_reader_shared::biblio::{Biblio, BiblioPut, DoiInfo, DoiQuery, ReferencesResult};
use paper_reader_shared::pdf::PdfItem;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

use super::{get_json, js_error, note_status, post_json, send_json};

fn enc(s: &str) -> String {
    String::from(js_sys::encode_uri_component(s))
}

pub async fn fetch_biblio(key: &str) -> Result<Biblio, String> {
    get_json(&format!("/api/biblio?key={}", enc(key))).await
}

pub async fn put_biblio(req: &BiblioPut) -> Result<Biblio, String> {
    send_json("PUT", "/api/biblio", req).await
}

pub async fn fetch_doi(doi: &str) -> Result<DoiInfo, String> {
    get_json(&format!("/api/doi?doi={}", enc(doi))).await
}

/// 無料で読める版の PDF を自分の PDF に加える。
pub async fn import_doi(doi: &str) -> Result<PdfItem, String> {
    let req = DoiQuery {
        doi: doi.to_string(),
    };
    post_json("/api/doi/import", Some(&req)).await
}

/// BibTeX・RIS の書き出しの場所。`key` が空ならマイライブラリ全部（`tag` で絞る）。
pub fn references_url(format: &str, key: &str, tag: &str) -> String {
    format!(
        "/api/export/references?format={format}&key={}&tag={}",
        enc(key),
        enc(tag)
    )
}

/// BibTeX・RIS のファイルをそのまま送る。
pub async fn import_references(file: &web_sys::File) -> Result<ReferencesResult, String> {
    let window = web_sys::window().ok_or("window が取得できません")?;
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    let headers = web_sys::Headers::new().map_err(|e| js_error(&e))?;
    headers
        .set("Content-Type", "text/plain; charset=utf-8")
        .map_err(|e| js_error(&e))?;
    init.set_headers(&headers);
    init.set_body(file);
    let request = web_sys::Request::new_with_str_and_init("/api/import/references", &init)
        .map_err(|e| js_error(&e))?;
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e: JsValue| format!("読み込めません（{}）", js_error(&e)))?
        .dyn_into()
        .map_err(|_| "不正な応答です".to_string())?;
    note_status(&resp);
    if !resp.ok() {
        let fallback = format!("読み込めません（HTTP {}）", resp.status());
        return Err(super::error_of(&resp, &fallback).await);
    }
    let text = JsFuture::from(resp.text().map_err(|e| js_error(&e))?)
        .await
        .map_err(|e| js_error(&e))?
        .as_string()
        .unwrap_or_default();
    serde_json::from_str(&text).map_err(|e| format!("応答を解釈できません: {e}"))
}

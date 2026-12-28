//! Sheaf の中身と、AI の下書きの API（紐づけは api.rs の `update_sheaf`）。

use paper_reader_shared::sheaf::{
    DraftApplied, DraftApply, DraftRestore, DraftRevise, SheafBodyPut, SheafDetail,
};
use paper_reader_shared::sheaf_body::SheafBody;

use super::{get_json, post_json, send_json, send_without_body};

pub async fn fetch_sheaf(id: i64) -> Result<SheafDetail, String> {
    get_json(&format!("/api/sheaves/{id}")).await
}

pub async fn put_sheaf_body(id: i64, body: SheafBody, rev: i64) -> Result<SheafDetail, String> {
    let req = SheafBodyPut { body, rev };
    send_json("PUT", &format!("/api/sheaves/{id}/body"), &req).await
}

pub async fn apply_draft(id: i64, req: &DraftApply) -> Result<DraftApplied, String> {
    post_json(&format!("/api/sheaves/{id}/draft/apply"), Some(req)).await
}

pub async fn revise_draft(id: i64, request: &str) -> Result<SheafDetail, String> {
    let req = DraftRevise {
        request: request.to_string(),
    };
    post_json(&format!("/api/sheaves/{id}/draft/revise"), Some(&req)).await
}

pub async fn restore_draft(id: i64, revision: u32) -> Result<SheafDetail, String> {
    let req = DraftRestore { revision };
    post_json(&format!("/api/sheaves/{id}/draft/restore"), Some(&req)).await
}

pub async fn discard_draft(id: i64) -> Result<SheafDetail, String> {
    send_without_body("DELETE", &format!("/api/sheaves/{id}/draft"), None).await?;
    fetch_sheaf(id).await
}

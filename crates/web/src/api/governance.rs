//! 操作の記録・情報の区分・共有の決まりの API。

use paper_reader_shared::governance::{
    AuditQuery, AuditResponse, AuditSettings, Secrecy, SecrecyPut, SecrecyState, SharePolicy,
};
use paper_reader_shared::group::GroupsResponse;

use super::{get_json, send_json};

fn enc(s: &str) -> String {
    String::from(js_sys::encode_uri_component(s))
}

fn audit_params(q: &AuditQuery) -> String {
    format!(
        "user={}&action={}&q={}&before={}",
        enc(&q.user),
        enc(&q.action),
        enc(&q.q),
        q.before
    )
}

pub async fn fetch_audit(q: &AuditQuery) -> Result<AuditResponse, String> {
    get_json(&format!("/api/audit?{}", audit_params(q))).await
}

/// 同じしぼり込みの CSV の場所。
pub fn audit_csv_url(q: &AuditQuery) -> String {
    format!("/api/audit/csv?{}", audit_params(q))
}

pub async fn put_audit_settings(s: &AuditSettings) -> Result<AuditSettings, String> {
    send_json("PUT", "/api/audit", s).await
}

pub async fn fetch_secrecy(key: &str) -> Result<SecrecyState, String> {
    get_json(&format!(
        "/api/secrecy?key={}",
        String::from(js_sys::encode_uri_component(key))
    ))
    .await
}

pub async fn put_secrecy(key: &str, level: Option<Secrecy>) -> Result<SecrecyState, String> {
    let req = SecrecyPut {
        key: key.to_string(),
        level,
    };
    send_json("PUT", "/api/secrecy", &req).await
}

/// 共有の決まりを変える（`group` が無ければ全員への共有）。
pub async fn put_share_policy(
    group: Option<i64>,
    p: &SharePolicy,
) -> Result<GroupsResponse, String> {
    let path = match group {
        Some(id) => format!("/api/groups/{id}/policy"),
        None => "/api/share-policy".to_string(),
    };
    send_json("PUT", &path, p).await
}

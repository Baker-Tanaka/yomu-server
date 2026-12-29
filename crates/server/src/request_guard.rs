//! すべての要求にかける防御（静的ファイル・/api・/webllm のどれにも）。
//!
//! - Host ヘッダーの検証（DNS リバインディング対策）: `SERVER_HOSTNAMES` に無い Host は 421
//! - 別サイトからの書き込みを断る（CSRF 対策）: GET・HEAD・OPTIONS 以外で、`Sec-Fetch-Site` が `same-origin` / `none` 以外か、
//!   `Origin` が Host と違うものは 403。`Origin` も `Sec-Fetch-Site` も無い要求（curl やスクリプト）は通す
//! - 応答に防御用のヘッダーを付ける（ハンドラが付けていないときだけ）

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use paper_reader_shared::ErrorResponse;

use crate::AppState;

/// `SERVER_HOSTNAMES` の既定（Mac 上と tailscale serve の `*.ts.net`）
pub const DEFAULT_SERVER_HOSTNAMES: &str = "localhost,127.0.0.1,[::1],*.ts.net";

/// 付ける CSP。スクリプトと通信の先を、このサーバーだけにする（画面は外へ直接つながない。もし XSS があっても、
/// 外のスクリプトを読み込めず、読んだものを外へ送りにくい）。wasm・起動のインラインのスクリプト・WebLLM のために inline と eval は残す
const CSP: &str = "script-src 'self' 'unsafe-inline' 'unsafe-eval' blob:; connect-src 'self' blob: data:; frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'";

/// `SERVER_HOSTNAMES` を読む（カンマ区切り。`*.example.com` はそのサブドメイン、`*` はすべて）。
pub fn parse_hostnames(s: &str) -> Vec<String> {
    s.split(',')
        .map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect()
}

/// Host（や Origin の authority）からポートを外し、小文字にする。`[::1]:8080` → `[::1]`。
fn host_without_port(authority: &str) -> String {
    let a = authority.trim().to_ascii_lowercase();
    let host = if a.starts_with('[') {
        match a.find(']') {
            Some(end) => &a[..=end],
            None => a.as_str(),
        }
    } else {
        a.split(':').next().unwrap_or("")
    };
    host.trim_end_matches('.').to_string()
}

/// Host が許可した名前のどれかに合うか。
pub fn host_allowed(authority: &str, allowed: &[String]) -> bool {
    let host = host_without_port(authority);
    if host.is_empty() {
        return false;
    }
    allowed.iter().any(|p| {
        if p == "*" {
            true
        } else if let Some(suffix) = p.strip_prefix("*.") {
            host.len() > suffix.len() + 1
                && host.ends_with(suffix)
                && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
        } else {
            host == *p
        }
    })
}

/// 既定のポート（https の 443・http の 80）を外した authority（小文字）。
fn normalize_authority(a: &str, scheme: Option<&str>) -> String {
    let a = a.trim().to_ascii_lowercase();
    let default = match scheme {
        Some("https") => Some(":443"),
        Some("http") => Some(":80"),
        _ => None,
    };
    match default {
        Some(port) => a.strip_suffix(port).map(str::to_string).unwrap_or(a),
        // Host だけでは scheme が分からないので、どちらの既定ポートも外す
        None => a
            .strip_suffix(":443")
            .or_else(|| a.strip_suffix(":80"))
            .map(str::to_string)
            .unwrap_or(a),
    }
}

/// 別サイトからの書き込みか（断るなら理由を返す）。
pub fn cross_site_write(method: &Method, headers: &HeaderMap, host: &str) -> Option<&'static str> {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return None;
    }
    if let Some(site) = headers.get("sec-fetch-site") {
        let site = site.to_str().unwrap_or("").trim().to_ascii_lowercase();
        if site != "same-origin" && site != "none" {
            return Some("別のサイトからの書き込みは受け付けません");
        }
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let origin = origin.to_str().unwrap_or("").trim();
        let Some((scheme, rest)) = origin.split_once("://") else {
            // "null"（サンドボックスの iframe やファイル）など
            return Some("送信元（Origin）が不明な書き込みは受け付けません");
        };
        let scheme = scheme.to_ascii_lowercase();
        let authority = rest.split('/').next().unwrap_or("");
        if normalize_authority(authority, Some(&scheme)) != normalize_authority(host, None) {
            return Some("別のサイトからの書き込みは受け付けません");
        }
    }
    None
}

fn reject(status: StatusCode, msg: &str) -> Response {
    (
        status,
        axum::Json(ErrorResponse {
            error: msg.to_string(),
        }),
    )
        .into_response()
}

/// 要求の Host（HTTP/1.1 は Host ヘッダー、HTTP/2 は URI の authority）。
fn request_host(req: &Request) -> Option<String> {
    req.headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| req.uri().authority().map(|a| a.as_str().to_string()))
}

/// Host と送信元を確かめるミドルウェア。
pub async fn check_request(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let Some(host) = request_host(&req) else {
        return reject(StatusCode::MISDIRECTED_REQUEST, "Host がありません");
    };
    if !host_allowed(&host, &state.config.server_hostnames) {
        tracing::warn!(host = %host_without_port(&host), "rejected: host is not in SERVER_HOSTNAMES");
        return reject(
            StatusCode::MISDIRECTED_REQUEST,
            "このホスト名では使えません（サーバーの SERVER_HOSTNAMES に足してください）",
        );
    }
    if let Some(msg) = cross_site_write(req.method(), req.headers(), &host) {
        tracing::warn!(method = %req.method(), path = %req.uri().path(), "rejected: cross-site write");
        return reject(StatusCode::FORBIDDEN, msg);
    }
    next.run(req).await
}

/// 防御用のヘッダーを、ハンドラが付けていないときだけ付ける。
pub async fn security_headers(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    add_security_headers(resp.headers_mut());
    resp
}

pub fn add_security_headers(h: &mut HeaderMap) {
    let defaults: [(HeaderName, &'static str); 4] = [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "same-origin"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::CONTENT_SECURITY_POLICY, CSP),
    ];
    for (name, value) in defaults {
        if !h.contains_key(&name) {
            h.insert(name, HeaderValue::from_static(value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed() -> Vec<String> {
        parse_hostnames(DEFAULT_SERVER_HOSTNAMES)
    }

    #[test]
    fn hosts() {
        let a = allowed();
        for ok in [
            "localhost",
            "localhost:8080",
            "127.0.0.1:18080",
            "[::1]:8080",
            "[::1]",
            "mac.tail1234.ts.net",
            "MAC.tail1234.TS.NET:443",
            "mac.tail1234.ts.net.",
        ] {
            assert!(host_allowed(ok, &a), "{ok}");
        }
        for bad in [
            "",
            "evil.example",
            "attacker.com:8080",
            "ts.net",
            "evilts.net",
            "ts.net.evil.com",
            "127.0.0.2",
            "localhost.evil.com",
            "[::2]:8080",
        ] {
            assert!(!host_allowed(bad, &a), "{bad}");
        }
        assert!(host_allowed("anything", &parse_hostnames("*")));
        assert!(host_allowed(
            "paper.corp.local:8443",
            &parse_hostnames(" paper.corp.local , localhost")
        ));
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn cross_site_writes() {
        let post = Method::POST;
        let host = "127.0.0.1:8080";
        // curl など（Origin も Sec-Fetch-Site も無い）は通す
        assert!(cross_site_write(&post, &HeaderMap::new(), host).is_none());
        // 同じオリジン
        let same = headers(&[
            ("sec-fetch-site", "same-origin"),
            ("origin", "http://127.0.0.1:8080"),
        ]);
        assert!(cross_site_write(&post, &same, host).is_none());
        assert!(cross_site_write(&post, &headers(&[("sec-fetch-site", "none")]), host).is_none());
        // tailscale serve（https・既定ポート）
        let ts = headers(&[("origin", "https://mac.tail1.ts.net")]);
        assert!(cross_site_write(&post, &ts, "mac.tail1.ts.net").is_none());
        assert!(cross_site_write(&post, &ts, "mac.tail1.ts.net:443").is_none());
        // 別サイト
        for h in [
            headers(&[("sec-fetch-site", "cross-site")]),
            headers(&[("sec-fetch-site", "same-site")]),
            headers(&[("origin", "http://evil.example")]),
            headers(&[("origin", "http://127.0.0.1:9999")]),
            headers(&[("origin", "null")]),
            headers(&[
                ("sec-fetch-site", "same-origin"),
                ("origin", "https://evil.example"),
            ]),
        ] {
            assert!(cross_site_write(&post, &h, host).is_some(), "{h:?}");
            assert!(cross_site_write(&Method::DELETE, &h, host).is_some());
            assert!(cross_site_write(&Method::PUT, &h, host).is_some());
            // 読むだけの要求は通す
            assert!(cross_site_write(&Method::GET, &h, host).is_none());
            assert!(cross_site_write(&Method::HEAD, &h, host).is_none());
            assert!(cross_site_write(&Method::OPTIONS, &h, host).is_none());
        }
    }

    #[test]
    fn security_headers_do_not_override() {
        let mut h = HeaderMap::new();
        h.insert(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("SAMEORIGIN"),
        );
        add_security_headers(&mut h);
        assert_eq!(h[header::X_FRAME_OPTIONS], "SAMEORIGIN");
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(h[header::REFERRER_POLICY], "same-origin");
        assert!(
            h[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("frame-ancestors 'none'")
        );
    }
}

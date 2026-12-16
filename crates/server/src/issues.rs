//! Issue の発行（GitHub・GitLab）。
//!
//! - 送り先（サービス・リポジトリ・GitLab のサーバー）は管理者が設定し、DB に 1 行だけ置く
//! - Issue は、作る利用者が自分で登録した GitHub・GitLab のアカウント（トークン）で作る
//! - トークンは ISSUE_TOKEN_KEY で暗号化して DB に置き、画面・ログ・LLM には出さない
//! - 宛先は GitHub は https://api.github.com に固定、GitLab は管理者が設定した https のサーバー。リダイレクトは追わない

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use paper_reader_shared::issue::{
    GITHUB_API, GITHUB_WEB, GITLAB_DEFAULT_URL, ISSUE_PAGE_SIZE, IssueAccount, IssueAccountPut,
    IssueAccountsResponse, IssueCreated, IssueListResponse, IssueProvider, IssueStateFilter,
    IssueSummary, IssueTracker, IssueTrackerResponse, MAX_ISSUE_PAGE, is_internal_ip,
    normalize_gitlab_url, normalize_repo, validate_token,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::config::Secret;
use crate::error::{AppError, AppResult};

/// サービスのユーザー名の長さの上限（それより長い応答は受け付けない）
const MAX_LOGIN_CHARS: usize = 100;
/// Issue の題名の上限（GitHub は 256 文字まで）
const MAX_ISSUE_TITLE_CHARS: usize = 250;
/// 同じ利用者がアカウントの登録（サービスへの問い合わせ）をあける間隔
const REGISTER_INTERVAL: Duration = Duration::from_secs(5);
/// Issue の一覧の応答の上限（30 件なら数百 KB。管理者の設定した GitLab でも読み過ぎない）
const MAX_LIST_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// 登録の間隔を覚える利用者の数の上限（超えたら古いものを捨てる）
const MAX_THROTTLED_USERS: usize = 1_000;

/// GitHub・GitLab の API 用のクライアント。名前を引いた結果が内部のアドレスならつながない
/// （管理者が設定した GitLab の名前が内部を指していても、トークンを内部へ送らない）。プロキシは使わない。
pub fn client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .no_proxy()
        .dns_resolver(Arc::new(PublicOnlyResolver))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("paper-reader/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

/// 名前を引き、外のアドレスだけを返す（1 つも無ければ失敗にする）。
struct PublicOnlyResolver;

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| !is_internal_ip(a.ip()))
                .collect();
            if addrs.is_empty() {
                tracing::warn!(%host, "issue api host resolves only to internal addresses");
                return Err("内部のアドレスにはつなぎません".into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Issue の発行の状態（AppState で共有する）。
#[derive(Default)]
pub struct IssueState {
    /// Issue を作っている最中の利用者（続けて押しても 2 つ作らない）
    in_flight: Mutex<HashSet<i64>>,
    /// 利用者ごとの、最後にアカウントを登録しようとした時刻
    last_register: Mutex<HashMap<i64, Instant>>,
}

/// Issue を作っている間だけ利用者を押さえる（落ちたら外す）。
pub struct UserClaim<'a> {
    state: &'a IssueState,
    id: i64,
}

impl Drop for UserClaim<'_> {
    fn drop(&mut self) {
        if let Ok(mut set) = self.state.in_flight.lock() {
            set.remove(&self.id);
        }
    }
}

impl IssueState {
    /// 利用者を押さえる。同じ利用者のほかの要求が Issue を作っている最中なら None。
    pub fn claim(&self, user_id: i64) -> Option<UserClaim<'_>> {
        let mut set = self.in_flight.lock().ok()?;
        // then_some だと、押さえられなかったときも UserClaim を作って捨て、ロック中に Drop が走る
        set.insert(user_id).then(|| UserClaim {
            state: self,
            id: user_id,
        })
    }

    /// 登録を受け付けてよいか（同じ利用者は REGISTER_INTERVAL あける）。
    fn allow_register(&self, user_id: i64, now: Instant) -> bool {
        let Ok(mut map) = self.last_register.lock() else {
            return false;
        };
        if map
            .get(&user_id)
            .is_some_and(|t| now.duration_since(*t) < REGISTER_INTERVAL)
        {
            return false;
        }
        if map.len() >= MAX_THROTTLED_USERS {
            map.retain(|_, t| now.duration_since(*t) < REGISTER_INTERVAL);
        }
        map.insert(user_id, now);
        true
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ───────────── トークンの暗号化 ─────────────

/// ISSUE_TOKEN_KEY（32 バイトの 16 進）から作る暗号器。
pub struct TokenCipher(ChaCha20Poly1305);

impl TokenCipher {
    pub fn from_hex(key: &str) -> Option<Self> {
        let key = key.trim();
        if !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let bytes = crate::auth::unhex(key)?;
        (bytes.len() == 32)
            .then(|| ChaCha20Poly1305::new_from_slice(&bytes).ok().map(Self))
            .flatten()
    }

    /// (nonce, 暗号文)。`aad` は行の持ち主を表す値（ほかの行へ写しても復号できない）
    pub fn seal(&self, plain: &str, aad: &str) -> AppResult<(Vec<u8>, Vec<u8>)> {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|e| AppError::Internal(anyhow::anyhow!("{e}")))?;
        let sealed = self
            .0
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: plain.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| AppError::Internal(anyhow::anyhow!("トークンを暗号化できません")))?;
        Ok((nonce.to_vec(), sealed))
    }

    pub fn open(&self, nonce: &[u8], sealed: &[u8], aad: &str) -> Option<Secret> {
        let nonce: [u8; 12] = nonce.try_into().ok()?;
        let plain = self
            .0
            .decrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: aad.as_bytes(),
                },
            )
            .ok()?;
        String::from_utf8(plain).ok().map(Secret::new)
    }
}

/// 暗号文に結び付ける関連データ（利用者・サービス・サーバー）。
fn token_aad(user_id: i64, provider: IssueProvider, host_url: &str) -> String {
    format!(
        "paper-reader-issue-token:{user_id}:{}:{host_url}",
        provider.as_str()
    )
}

fn cipher(state: &AppState) -> AppResult<TokenCipher> {
    let key = state.config.issue_token_key.as_ref().ok_or_else(|| {
        AppError::ServiceUnavailable(
            "サーバーに ISSUE_TOKEN_KEY が設定されていないため、アカウントを登録・利用できません（Webアプリのアドミンに伝えてください）"
                .into(),
        )
    })?;
    TokenCipher::from_hex(key.expose()).ok_or_else(|| {
        AppError::ServiceUnavailable(
            "サーバーの ISSUE_TOKEN_KEY の形が正しくありません（64 桁の 16 進）".into(),
        )
    })
}

// ───────────── 送り先（DB） ─────────────

#[derive(sqlx::FromRow)]
struct TrackerRow {
    provider: Option<String>,
    repo: String,
    gitlab_url: String,
}

/// (送り先, GitLab の URL)。送り先が未設定なら None。
async fn load_tracker(pool: &SqlitePool) -> sqlx::Result<(Option<IssueTracker>, String)> {
    let row: Option<TrackerRow> =
        sqlx::query_as("SELECT provider, repo, gitlab_url FROM issue_tracker WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    let Some(row) = row else {
        return Ok((None, GITLAB_DEFAULT_URL.into()));
    };
    let tracker = row
        .provider
        .as_deref()
        .and_then(IssueProvider::parse)
        .map(|provider| IssueTracker {
            provider,
            repo: row.repo.clone(),
            gitlab_url: row.gitlab_url.clone(),
        });
    Ok((tracker, row.gitlab_url))
}

async fn save_tracker(
    pool: &SqlitePool,
    provider: Option<IssueProvider>,
    repo: &str,
    gitlab_url: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO issue_tracker (id, provider, repo, gitlab_url, updated_at) VALUES (1, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET provider = excluded.provider, repo = excluded.repo,
           gitlab_url = excluded.gitlab_url, updated_at = excluded.updated_at",
    )
    .bind(provider.map(IssueProvider::as_str))
    .bind(repo)
    .bind(gitlab_url)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(())
}

// ───────────── アカウント（DB） ─────────────

#[derive(sqlx::FromRow)]
struct AccountRow {
    provider: String,
    host_url: String,
    login: String,
    created_at: i64,
}

async fn list_accounts(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<IssueAccount>> {
    let rows: Vec<AccountRow> = sqlx::query_as(
        "SELECT provider, host_url, login, created_at FROM issue_accounts
         WHERE user_id = ? ORDER BY provider",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            Some(IssueAccount {
                provider: IssueProvider::parse(&r.provider)?,
                host_url: r.host_url,
                login: r.login,
                created_at: r.created_at,
            })
        })
        .collect())
}

/// 送り先のサービス・サーバーで登録したアカウントがあるか。
fn account_matches(account: &IssueAccount, tracker: &IssueTracker) -> bool {
    account.provider == tracker.provider && account.host_url == tracker.host_url()
}

/// Issue を作るためのトークン。送り先と同じサービス・サーバーで登録したものだけ。
async fn load_token(
    state: &AppState,
    user_id: i64,
    tracker: &IssueTracker,
) -> AppResult<Option<Secret>> {
    let row: Option<(String, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT host_url, token_nonce, token_cipher FROM issue_accounts
         WHERE user_id = ? AND provider = ?",
    )
    .bind(user_id)
    .bind(tracker.provider.as_str())
    .fetch_optional(&state.db)
    .await?;
    let Some((host_url, nonce, sealed)) = row else {
        return Ok(None);
    };
    if host_url != tracker.host_url() {
        return Ok(None);
    }
    let aad = token_aad(user_id, tracker.provider, &host_url);
    cipher(state)?.open(&nonce, &sealed, &aad).map(Some).ok_or_else(|| {
        AppError::Conflict(
            "登録したトークンを読めません（サーバーの鍵が変わった可能性があります）。⚙ のアカウントで登録し直してください"
                .into(),
        )
    })
}

// ───────────── サービスの API ─────────────

/// API の起点（GitHub は固定、GitLab は設定したサーバーの /api/v4）。
fn api_base(provider: IssueProvider, gitlab_url: &str) -> String {
    match provider {
        IssueProvider::Github => GITHUB_API.into(),
        IssueProvider::Gitlab => format!("{gitlab_url}/api/v4"),
    }
}

fn authorized(
    req: reqwest::RequestBuilder,
    provider: IssueProvider,
    token: &str,
) -> reqwest::RequestBuilder {
    match provider {
        IssueProvider::Github => req
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28"),
        IssueProvider::Gitlab => req.header("PRIVATE-TOKEN", token),
    }
}

/// Issue を作る body。ラベルは、権限の無い利用者ならサービスが黙って捨てる（本文の末尾にも書いておく）。
fn create_issue_body(provider: IssueProvider, title: &str, body: &str, labels: &[String]) -> Value {
    let title: String = title.chars().take(MAX_ISSUE_TITLE_CHARS).collect();
    let mut v = match provider {
        IssueProvider::Github => json!({ "title": title, "body": body }),
        IssueProvider::Gitlab => json!({ "title": title, "description": body }),
    };
    if !labels.is_empty() {
        v["labels"] = match provider {
            IssueProvider::Github => json!(labels),
            IssueProvider::Gitlab => json!(labels.join(",")),
        };
    }
    v
}

/// プロジェクト（GitHub はリポジトリ）の Issue の API の URL。
fn issues_api_url(tracker: &IssueTracker) -> String {
    let base = api_base(tracker.provider, &tracker.gitlab_url);
    match tracker.provider {
        IssueProvider::Github => format!("{base}/repos/{}/issues", tracker.repo),
        IssueProvider::Gitlab => {
            format!(
                "{base}/projects/{}/issues",
                tracker.repo.replace('/', "%2F")
            )
        }
    }
}

/// Issue の一覧の URL（新しい順。ページは 1..=MAX_ISSUE_PAGE に収める）。
fn list_issues_url(tracker: &IssueTracker, state: IssueStateFilter, page: u32) -> String {
    let state = match (tracker.provider, state) {
        (IssueProvider::Github, IssueStateFilter::Open) => "open",
        (IssueProvider::Gitlab, IssueStateFilter::Open) => "opened",
        (_, IssueStateFilter::Closed) => "closed",
    };
    let page = page.clamp(1, MAX_ISSUE_PAGE);
    format!(
        "{}?state={state}&per_page={ISSUE_PAGE_SIZE}&page={page}",
        issues_api_url(tracker)
    )
}

/// 1 行の文字列にし、制御文字を落として長さを抑える。
fn one_line(s: &str, max: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

/// ユーザー名・ラベルなど短い名前（制御文字を含む・長すぎるものは捨てる）。
fn short_name(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?.trim();
    (!s.is_empty() && s.chars().count() <= MAX_LOGIN_CHARS && s.chars().all(|c| !c.is_control()))
        .then(|| s.to_string())
}

/// 一覧の 1 行を読む。プルリクエスト（GitHub は Issue の一覧に混ぜて返す）と番号の無い行は None。
fn parse_issue(tracker: &IssueTracker, v: &Value) -> Option<IssueSummary> {
    let github = tracker.provider == IssueProvider::Github;
    if github && v.get("pull_request").is_some() {
        return None;
    }
    let (num_key, url_key, author_key, login_key, comments_key) = if github {
        ("number", "html_url", "user", "login", "comments")
    } else {
        ("iid", "web_url", "author", "username", "user_notes_count")
    };
    let number = u32::try_from(v.get(num_key)?.as_u64()?).ok()?;
    // 画面のリンクにするので、送り先のリポジトリの URL だけを使い、違えば番号から組み立てる
    let built = issue_url(tracker, number);
    let url = v
        .get(url_key)
        .and_then(Value::as_str)
        .filter(|u| *u == built)
        .map_or(built.clone(), str::to_string);
    // GitHub はラベルをオブジェクト、GitLab は文字列で返す
    let labels = v
        .get("labels")
        .and_then(Value::as_array)
        .map(|ls| {
            ls.iter()
                .filter_map(|l| short_name(l.get("name").or(Some(l))))
                .collect()
        })
        .unwrap_or_default();
    Some(IssueSummary {
        number,
        title: one_line(
            v.get("title").and_then(Value::as_str).unwrap_or_default(),
            MAX_ISSUE_TITLE_CHARS,
        ),
        open: matches!(
            v.get("state").and_then(Value::as_str),
            Some("open" | "opened")
        ),
        url,
        author: short_name(v.get(author_key).and_then(|a| a.get(login_key))).unwrap_or_default(),
        labels,
        comments: v
            .get(comments_key)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        created_at: one_line(
            v.get("created_at")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            40,
        ),
    })
}

/// Issue の一覧の応答を読む（配列でなければ空）。
fn parse_issue_list(tracker: &IssueTracker, v: &Value) -> Vec<IssueSummary> {
    v.as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|r| parse_issue(tracker, r))
                .collect()
        })
        .unwrap_or_default()
}

/// 次のページがあるか（GitHub は Link の rel="next"、GitLab は X-Next-Page）。
fn has_next_page(provider: IssueProvider, headers: &reqwest::header::HeaderMap) -> bool {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    match provider {
        IssueProvider::Github => header("link").is_some_and(|link| {
            link.split(',')
                .any(|part| part.trim_end().ends_with(r#"rel="next""#))
        }),
        IssueProvider::Gitlab => header("x-next-page").is_some_and(|n| !n.trim().is_empty()),
    }
}

/// 自分のユーザー名（GitHub: login、GitLab: username）。
fn parse_login(provider: IssueProvider, v: &Value) -> Option<String> {
    let key = match provider {
        IssueProvider::Github => "login",
        IssueProvider::Gitlab => "username",
    };
    let login = v.get(key)?.as_str()?.trim();
    (!login.is_empty()
        && login.chars().count() <= MAX_LOGIN_CHARS
        && login.chars().all(|c| !c.is_control()))
    .then(|| login.to_string())
}

/// 作った Issue の (番号, URL)。GitLab はプロジェクト内の番号（iid）。
/// 画面のリンクにするので、URL は送り先のサービスのものだけを使い、違えば（GitLab の external_url が違うなど）番号から組み立てる。
fn parse_created(tracker: &IssueTracker, v: &Value) -> Option<(u32, String)> {
    let (num_key, url_key) = match tracker.provider {
        IssueProvider::Github => ("number", "html_url"),
        IssueProvider::Gitlab => ("iid", "web_url"),
    };
    let number = u32::try_from(v.get(num_key)?.as_u64()?).ok()?;
    let prefix = format!("{}/", tracker.host_url());
    let url = v
        .get(url_key)
        .and_then(Value::as_str)
        .filter(|u| u.starts_with(&prefix))
        .map_or_else(|| issue_url(tracker, number), str::to_string);
    Some((number, url))
}

/// Issue の画面の URL を番号から組み立てる。
fn issue_url(tracker: &IssueTracker, number: u32) -> String {
    match tracker.provider {
        IssueProvider::Github => format!("{}/issues/{number}", tracker.repo_url()),
        IssueProvider::Gitlab => format!("{}/-/issues/{number}", tracker.repo_url()),
    }
}

/// 回数制限で断られたか（GitHub は 403 でも返す。x-ratelimit-remaining: 0 か retry-after が付く）。
fn is_rate_limited(resp: &reqwest::Response) -> bool {
    let headers = resp.headers();
    resp.status().as_u16() == 429
        || headers.contains_key("retry-after")
        || headers
            .get("x-ratelimit-remaining")
            .is_some_and(|v| v.as_bytes() == b"0")
}

/// サービスが断った応答をエラーにする（本文は出さない）。トークン・入力の問題は 400、サービス側の問題は 502。
fn rejection(provider: IssueProvider, resp: &reqwest::Response, creating: bool) -> AppError {
    let status = resp.status().as_u16();
    let status = if is_rate_limited(resp) { 429 } else { status };
    let message = rejection_message(provider, status, creating);
    match status {
        400..=428 if !creating => AppError::BadRequest(message),
        _ => AppError::Upstream(message),
    }
}

/// サービスが断ったときの文言。
fn rejection_message(provider: IssueProvider, status: u16, creating: bool) -> String {
    let name = provider.label();
    match status {
        401 => format!(
            "{name} がトークンを受け付けませんでした（期限切れか取り消された可能性があります）。⚙ のアカウントで登録し直してください"
        ),
        403 if creating => {
            format!("{name} のトークンに、このリポジトリの Issue を作る権限がありません")
        }
        403 => format!("{name} のトークンに必要な権限がありません"),
        404 if creating => format!(
            "{name} でリポジトリが見つからないか、トークンで見られません（送り先の設定とトークンの権限を確かめてください）"
        ),
        410 => format!("{name} のリポジトリで Issue が無効になっています"),
        422 | 400 => format!("{name} が Issue の内容を受け付けませんでした"),
        429 => format!("{name} の API の回数制限に達しました。しばらくしてから試してください"),
        s => format!("{name} の API がエラーを返しました（HTTP {s}）"),
    }
}

fn send_error(provider: IssueProvider, e: &reqwest::Error) -> AppError {
    if e.is_timeout() {
        AppError::UpstreamTimeout(format!("{} が応答しません", provider.label()))
    } else {
        tracing::warn!(provider = provider.as_str(), error = %e, "issue api request failed");
        AppError::Upstream(format!("{} に接続できません", provider.label()))
    }
}

/// トークンでサービスに問い合わせ、そのアカウントのユーザー名を返す。
async fn fetch_login(
    http: &reqwest::Client,
    provider: IssueProvider,
    gitlab_url: &str,
    token: &str,
) -> AppResult<String> {
    let url = format!("{}/user", api_base(provider, gitlab_url));
    let resp = authorized(http.get(&url), provider, token)
        .send()
        .await
        .map_err(|e| send_error(provider, &e))?;
    if !resp.status().is_success() {
        return Err(rejection(provider, &resp, false));
    }
    let v: Value = resp
        .json()
        .await
        .map_err(|_| AppError::Upstream(format!("{} の応答を読めません", provider.label())))?;
    parse_login(provider, &v)
        .ok_or_else(|| AppError::Upstream(format!("{} の応答を読めません", provider.label())))
}

async fn post_issue(
    http: &reqwest::Client,
    tracker: &IssueTracker,
    token: &str,
    issue: &NewIssue<'_>,
) -> AppResult<(u32, String)> {
    let provider = tracker.provider;
    let resp = authorized(http.post(issues_api_url(tracker)), provider, token)
        .json(&create_issue_body(
            provider,
            issue.title,
            issue.body,
            issue.labels,
        ))
        .send()
        .await
        .map_err(|e| send_error(provider, &e))?;
    if !resp.status().is_success() {
        return Err(rejection(provider, &resp, true));
    }
    // ここからは Issue ができている。読めなくても、作ったことが分かるように知らせる（押し直すと 2 つになる）
    let created = resp.json::<Value>().await.ok();
    created
        .as_ref()
        .and_then(|v| parse_created(tracker, v))
        .ok_or_else(|| {
            tracing::warn!(provider = provider.as_str(), repo = %tracker.repo, "issue created but response unreadable");
            AppError::Upstream(format!(
                "{} に Issue はできましたが、番号を読めませんでした。{} で確かめてください（押し直すと 2 つになります）",
                provider.label(),
                tracker.repo_url()
            ))
        })
}

// ───────────── ほかのモジュールから ─────────────

/// 送り先と、この利用者がそこで Issue を作れるか（フィードバックの一覧に添える）。
pub async fn status_for(
    pool: &SqlitePool,
    user_id: i64,
) -> sqlx::Result<(Option<IssueTracker>, bool)> {
    let (tracker, _) = load_tracker(pool).await?;
    let Some(tracker) = tracker else {
        return Ok((None, false));
    };
    let can = list_accounts(pool, user_id)
        .await?
        .iter()
        .any(|a| account_matches(a, &tracker));
    Ok((Some(tracker), can))
}

/// これから作る Issue。
pub struct NewIssue<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub labels: &'a [String],
}

/// 送り先（未設定なら 409）。
async fn require_tracker(pool: &SqlitePool) -> AppResult<IssueTracker> {
    load_tracker(pool).await?.0.ok_or_else(|| {
        AppError::Conflict(
            "Issue の送り先が設定されていません（Webアプリのアドミンが ⚙ で設定します）".into(),
        )
    })
}

/// 利用者の登録したアカウントで、設定した送り先に Issue を作る。
/// 同じ利用者が続けて押しても、作っている間は 2 つ目を断る。
pub async fn create_issue(
    state: &AppState,
    user_id: i64,
    issue: &NewIssue<'_>,
) -> AppResult<IssueCreated> {
    let tracker = require_tracker(&state.db).await?;
    let token = load_token(state, user_id, &tracker).await?.ok_or_else(|| {
        AppError::Conflict(format!(
            "{} のアカウントが登録されていません。⚙ のアカウントで、自分の {} のトークンを登録してください",
            tracker.provider.label(),
            tracker.provider.label()
        ))
    })?;
    let _claim = state.issues.claim(user_id).ok_or_else(|| {
        AppError::Conflict("いま Issue を作っています。少し待ってください".into())
    })?;
    let (number, url) = post_issue(&state.issue_http, &tracker, token.expose(), issue).await?;
    tracing::info!(
        user = user_id,
        provider = tracker.provider.as_str(),
        number,
        "issue created"
    );
    Ok(IssueCreated { number, url })
}

/// Issue の一覧の 1 ページを取る。token が None なら認証なし（公開リポジトリだけ見られる）。
async fn fetch_issue_list(
    http: &reqwest::Client,
    tracker: &IssueTracker,
    token: Option<&str>,
    filter: IssueStateFilter,
    page: u32,
) -> AppResult<(Vec<IssueSummary>, bool)> {
    let provider = tracker.provider;
    let req = http.get(list_issues_url(tracker, filter, page));
    let req = match token {
        Some(t) => authorized(req, provider, t),
        None if provider == IssueProvider::Github => req
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28"),
        None => req,
    };
    let resp = req.send().await.map_err(|e| send_error(provider, &e))?;
    let status = resp.status().as_u16();
    if token.is_none() && matches!(status, 401 | 403 | 404) && !is_rate_limited(&resp) {
        return Err(AppError::Conflict(format!(
            "{} のリポジトリを認証なしでは見られません（非公開の可能性があります）。⚙ のアカウントで、自分の {} のトークンを登録してください",
            provider.label(),
            provider.label()
        )));
    }
    if !resp.status().is_success() {
        let err = rejection(provider, &resp, false);
        // 認証なしの枠（GitHub は 1 時間に 60 回）はサーバー全体で共有する
        if token.is_none() && is_rate_limited(&resp) {
            return Err(AppError::Upstream(format!(
                "{} の認証なしの読み取りの回数制限に達しました。⚙ のアカウントで自分の {} のトークンを登録すると読めます",
                provider.label(),
                provider.label()
            )));
        }
        return Err(err);
    }
    let has_next = has_next_page(provider, resp.headers());
    let unreadable = || AppError::Upstream(format!("{} の応答を読めません", provider.label()));
    let body = read_limited(resp, MAX_LIST_RESPONSE_BYTES)
        .await
        .map_err(|e| send_error(provider, &e))?
        .ok_or_else(unreadable)?;
    let v: Value = serde_json::from_slice(&body).map_err(|_| unreadable())?;
    Ok((parse_issue_list(tracker, &v), has_next))
}

/// 応答の本文を上限まで読む（超えたら None）。
async fn read_limited(
    mut resp: reqwest::Response,
    max: usize,
) -> Result<Option<Vec<u8>>, reqwest::Error> {
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if body.len() + chunk.len() > max {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

// ───────────── ハンドラ ─────────────

fn parse<T>(body: Result<Json<T>, JsonRejection>) -> AppResult<T> {
    body.map(|Json(b)| b)
        .map_err(|_| AppError::BadRequest("入力が正しくありません".into()))
}

/// `GET /api/issue-tracker` — 送り先（ログインしていれば誰でも。登録するアカウントを選ぶため）。
pub async fn get_tracker(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> AppResult<Json<IssueTrackerResponse>> {
    let (tracker, gitlab_url) = load_tracker(&state.db).await?;
    Ok(Json(IssueTrackerResponse {
        tracker,
        gitlab_url,
        store_db: crate::stored_issues::store_db(&state.db).await?,
    }))
}

/// `PUT /api/issue-tracker` の body。provider が None なら送り先を外す（GitLab の URL は覚えておく）。
#[derive(Debug, Deserialize, serde::Serialize)]
pub struct TrackerPut {
    pub provider: Option<IssueProvider>,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub gitlab_url: String,
    /// 送り先ではなく、このサーバーの DB に保存するか（#80。省けば変えない）
    #[serde(default)]
    pub store_db: Option<bool>,
}

/// 管理者の入力を確かめて、保存する値にする。
fn validate_tracker(put: &TrackerPut) -> Result<(Option<IssueProvider>, String, String), String> {
    let gitlab_url = normalize_gitlab_url(&put.gitlab_url)?;
    let repo = match put.provider {
        Some(p) => normalize_repo(p, &put.repo)?,
        None => String::new(),
    };
    Ok((put.provider, repo, gitlab_url))
}

/// `PUT /api/issue-tracker` — 送り先を設定する（管理者だけ）。
pub async fn put_tracker(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<TrackerPut>, JsonRejection>,
) -> AppResult<Json<IssueTrackerResponse>> {
    user.require_admin()?;
    let put = parse(body)?;
    let (provider, repo, gitlab_url) = validate_tracker(&put).map_err(AppError::BadRequest)?;
    save_tracker(&state.db, provider, &repo, &gitlab_url).await?;
    if let Some(on) = put.store_db {
        crate::stored_issues::set_store_db(&state.db, on).await?;
    }
    tracing::info!(
        provider = provider.map(IssueProvider::as_str),
        %repo,
        %gitlab_url,
        store_db = put.store_db,
        "issue tracker updated"
    );
    let (tracker, gitlab_url) = load_tracker(&state.db).await?;
    Ok(Json(IssueTrackerResponse {
        tracker,
        gitlab_url,
        store_db: crate::stored_issues::store_db(&state.db).await?,
    }))
}

/// `GET /api/issue-accounts` — 自分が登録したアカウント（トークンは返さない）。
pub async fn get_accounts(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<IssueAccountsResponse>> {
    Ok(Json(IssueAccountsResponse {
        accounts: list_accounts(&state.db, user.id).await?,
        can_register: state
            .config
            .issue_token_key
            .as_ref()
            .is_some_and(|k| TokenCipher::from_hex(k.expose()).is_some()),
    }))
}

/// `PUT /api/issue-accounts` — 自分のアカウントを登録する（置き換える）。
/// トークンでサービスに問い合わせ、受け付けられたものだけ、暗号化して保存する。GitLab は今の送り先の設定のサーバー。
pub async fn put_account(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<IssueAccountPut>, JsonRejection>,
) -> AppResult<Json<IssueAccountsResponse>> {
    let put = parse(body)?;
    let token = validate_token(&put.token).map_err(AppError::BadRequest)?;
    let cipher = cipher(&state)?;
    if !state.issues.allow_register(user.id, Instant::now()) {
        return Err(AppError::BadRequest(
            "少し待ってから登録し直してください".into(),
        ));
    }
    let (_, gitlab_url) = load_tracker(&state.db).await?;
    let host_url = match put.provider {
        IssueProvider::Github => GITHUB_WEB.to_string(),
        IssueProvider::Gitlab => gitlab_url.clone(),
    };
    let login = fetch_login(&state.issue_http, put.provider, &gitlab_url, token).await?;
    let aad = token_aad(user.id, put.provider, &host_url);
    let (nonce, sealed) = cipher.seal(token, &aad)?;
    sqlx::query(
        "INSERT INTO issue_accounts (user_id, provider, host_url, login, token_nonce, token_cipher, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id, provider) DO UPDATE SET host_url = excluded.host_url, login = excluded.login,
           token_nonce = excluded.token_nonce, token_cipher = excluded.token_cipher, created_at = excluded.created_at",
    )
    .bind(user.id)
    .bind(put.provider.as_str())
    .bind(&host_url)
    .bind(&login)
    .bind(nonce)
    .bind(sealed)
    .bind(now_secs())
    .execute(&state.db)
    .await?;
    tracing::info!(
        user = user.id,
        provider = put.provider.as_str(),
        "issue account registered"
    );
    get_accounts(State(state), user).await
}

#[derive(Debug, Deserialize)]
pub struct AccountQuery {
    pub provider: IssueProvider,
}

/// `DELETE /api/issue-accounts?provider=` — 自分のアカウントの登録を外す（サーバーからトークンを消す）。
pub async fn delete_account(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<AccountQuery>, QueryRejection>,
) -> AppResult<Json<IssueAccountsResponse>> {
    let Query(q) = query.map_err(|_| {
        AppError::BadRequest("provider（github か gitlab）を指定してください".into())
    })?;
    sqlx::query("DELETE FROM issue_accounts WHERE user_id = ? AND provider = ?")
        .bind(user.id)
        .bind(q.provider.as_str())
        .execute(&state.db)
        .await?;
    get_accounts(State(state), user).await
}

#[derive(Debug, Default, Deserialize)]
pub struct IssueListQuery {
    #[serde(default)]
    pub state: IssueStateFilter,
    #[serde(default)]
    pub page: Option<u32>,
}

/// `GET /api/issues?state=open|closed&page=N` — 送り先のリポジトリの Issue の一覧（新しい順）。
/// 自分のトークンを登録していればそれで、無ければ認証なしで取る。送り先が無ければ空。
pub async fn get_issues(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<IssueListQuery>, QueryRejection>,
) -> AppResult<Json<IssueListResponse>> {
    let Query(q) = query
        .map_err(|_| AppError::BadRequest("state は open か closed を指定してください".into()))?;
    let Some(tracker) = load_tracker(&state.db).await?.0 else {
        return Ok(Json(IssueListResponse::default()));
    };
    // トークンを読めない（鍵が無い・変わった）ときは、認証なしで取る（画面には authenticated: false で知らせる）
    let token = load_token(&state, user.id, &tracker)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(user = user.id, error = %e, "issue token unreadable; listing anonymously");
            None
        });
    let page = q.page.unwrap_or(1);
    let (items, has_next) = fetch_issue_list(
        &state.issue_http,
        &tracker,
        token.as_ref().map(Secret::expose),
        q.state,
        page,
    )
    .await?;
    Ok(Json(IssueListResponse {
        has_next: has_next && page < MAX_ISSUE_PAGE,
        authenticated: token.is_some(),
        tracker: Some(tracker),
        items,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    fn gitlab() -> IssueTracker {
        IssueTracker {
            provider: IssueProvider::Gitlab,
            repo: "group/sub/proj".into(),
            gitlab_url: "https://gitlab.example.com".into(),
        }
    }

    fn github() -> IssueTracker {
        IssueTracker {
            provider: IssueProvider::Github,
            repo: "owner/name".into(),
            gitlab_url: GITLAB_DEFAULT_URL.into(),
        }
    }

    #[test]
    fn token_round_trips_only_with_same_owner() {
        let c = TokenCipher::from_hex(KEY).unwrap();
        let aad = token_aad(1, IssueProvider::Github, GITHUB_WEB);
        let (nonce, sealed) = c.seal("ghp_secret", &aad).unwrap();
        assert!(!sealed.windows(10).any(|w| w == b"ghp_secret"));
        assert_eq!(
            c.open(&nonce, &sealed, &aad).unwrap().expose(),
            "ghp_secret"
        );
        // ほかの利用者・サービス・サーバーの行に写しても読めない
        let other = token_aad(2, IssueProvider::Github, GITHUB_WEB);
        assert!(c.open(&nonce, &sealed, &other).is_none());
        let host = token_aad(1, IssueProvider::Gitlab, "https://gitlab.com");
        assert!(c.open(&nonce, &sealed, &host).is_none());
        // 鍵が違えば読めない
        let c2 = TokenCipher::from_hex(&KEY.replace("00", "ff")).unwrap();
        assert!(c2.open(&nonce, &sealed, &aad).is_none());
        // 毎回ちがう nonce
        assert_ne!(c.seal("ghp_secret", &aad).unwrap().0, nonce);
    }

    #[test]
    fn claims_each_user_once() {
        let state = IssueState::default();
        let first = state.claim(1).unwrap();
        assert!(state.claim(1).is_none());
        assert!(state.claim(2).is_some());
        drop(first);
        assert!(state.claim(1).is_some());
    }

    #[test]
    fn throttles_registration_per_user() {
        let state = IssueState::default();
        let t0 = Instant::now();
        assert!(state.allow_register(1, t0));
        assert!(!state.allow_register(1, t0 + Duration::from_secs(1)));
        assert!(state.allow_register(2, t0 + Duration::from_secs(1)));
        assert!(state.allow_register(1, t0 + REGISTER_INTERVAL));
    }

    #[test]
    fn rejects_bad_keys() {
        assert!(TokenCipher::from_hex(&format!("+{}", &KEY[1..])).is_none());
        assert!(TokenCipher::from_hex("").is_none());
        assert!(TokenCipher::from_hex("abcd").is_none());
        assert!(TokenCipher::from_hex(&"zz".repeat(32)).is_none());
        assert!(TokenCipher::from_hex(&format!(" {KEY} ")).is_some());
    }

    #[test]
    fn issue_urls() {
        assert_eq!(
            issues_api_url(&github()),
            "https://api.github.com/repos/owner/name/issues"
        );
        assert_eq!(
            issues_api_url(&gitlab()),
            "https://gitlab.example.com/api/v4/projects/group%2Fsub%2Fproj/issues"
        );
        assert_eq!(
            api_base(IssueProvider::Gitlab, "https://gitlab.com"),
            "https://gitlab.com/api/v4"
        );
    }

    #[test]
    fn issue_bodies() {
        let gh = create_issue_body(IssueProvider::Github, "t", "b", &[]);
        assert_eq!(gh, json!({"title": "t", "body": "b"}));
        let gl = create_issue_body(IssueProvider::Gitlab, "t", "b", &[]);
        assert_eq!(gl, json!({"title": "t", "description": "b"}));
        let labels = ["bug".to_string(), "area:pdf".to_string()];
        let gh = create_issue_body(IssueProvider::Github, "t", "b", &labels);
        assert_eq!(gh["labels"], json!(["bug", "area:pdf"]));
        // GitLab はカンマ区切りの文字列
        let gl = create_issue_body(IssueProvider::Gitlab, "t", "b", &labels);
        assert_eq!(gl["labels"], json!("bug,area:pdf"));
        let long = create_issue_body(IssueProvider::Github, &"あ".repeat(400), "b", &[]);
        assert_eq!(
            long["title"].as_str().unwrap().chars().count(),
            MAX_ISSUE_TITLE_CHARS
        );
    }

    #[test]
    fn issue_list_urls() {
        assert_eq!(
            list_issues_url(&github(), IssueStateFilter::Open, 1),
            "https://api.github.com/repos/owner/name/issues?state=open&per_page=30&page=1"
        );
        assert_eq!(
            list_issues_url(&gitlab(), IssueStateFilter::Closed, 3),
            "https://gitlab.example.com/api/v4/projects/group%2Fsub%2Fproj/issues?state=closed&per_page=30&page=3"
        );
        // GitLab の open は "opened"
        assert!(list_issues_url(&gitlab(), IssueStateFilter::Open, 1).contains("state=opened&"));
        // ページは 1..=MAX_ISSUE_PAGE に収める
        assert!(list_issues_url(&github(), IssueStateFilter::Open, 0).ends_with("&page=1"));
        assert!(
            list_issues_url(&github(), IssueStateFilter::Open, 10_000)
                .ends_with(&format!("&page={MAX_ISSUE_PAGE}"))
        );
    }

    #[test]
    fn github_issue_list_skips_pull_requests() {
        let v = json!([
            {
                "number": 7, "title": "落ちる", "state": "open",
                "html_url": "https://github.com/owner/name/issues/7",
                "user": {"login": "octo"},
                "labels": [{"name": "bug"}, {"name": "area:pdf"}],
                "comments": 2, "created_at": "2026-12-01T00:00:00Z"
            },
            {
                "number": 8, "title": "PR", "state": "open",
                "html_url": "https://github.com/owner/name/pull/8",
                "pull_request": {"url": "x"}, "user": {"login": "octo"}
            }
        ]);
        let items = parse_issue_list(&github(), &v);
        assert_eq!(
            items,
            vec![IssueSummary {
                number: 7,
                title: "落ちる".into(),
                open: true,
                url: "https://github.com/owner/name/issues/7".into(),
                author: "octo".into(),
                labels: vec!["bug".into(), "area:pdf".into()],
                comments: 2,
                created_at: "2026-12-01T00:00:00Z".into(),
            }]
        );
    }

    #[test]
    fn gitlab_issue_list() {
        let v = json!([{
            "iid": 4, "id": 999, "title": "要望", "state": "closed",
            "web_url": "https://gitlab.example.com/group/sub/proj/-/issues/4",
            "author": {"username": "tanuki"},
            "labels": ["feature"], "user_notes_count": 5,
            "created_at": "2026-11-30T12:00:00.000Z"
        }]);
        let items = parse_issue_list(&gitlab(), &v);
        assert_eq!(items.len(), 1);
        let it = &items[0];
        assert_eq!((it.number, it.open, it.comments), (4, false, 5));
        assert_eq!(it.author, "tanuki");
        assert_eq!(it.labels, vec!["feature".to_string()]);
        assert_eq!(
            it.url,
            "https://gitlab.example.com/group/sub/proj/-/issues/4"
        );
    }

    #[test]
    fn issue_list_urls_stay_in_the_repository() {
        // 送り先のリポジトリ以外の URL は使わず、番号から組み立てる（画面のリンクになるため）
        for url in [
            "https://evil.example/x",
            "javascript:alert(1)",
            "https://github.com/other/repo/issues/1",
            "https://github.com/owner/name.evil/issues/1",
        ] {
            let v = json!([{"number": 1, "title": "t", "state": "open", "html_url": url}]);
            assert_eq!(
                parse_issue_list(&github(), &v)[0].url,
                "https://github.com/owner/name/issues/1",
                "{url}"
            );
        }
        // 番号が無い行・配列でない応答は捨てる
        let v = json!([{"title": "t", "state": "open"}]);
        assert!(parse_issue_list(&github(), &v).is_empty());
        assert!(parse_issue_list(&github(), &json!({"message": "x"})).is_empty());
    }

    #[test]
    fn issue_list_titles_are_cleaned() {
        let v = json!([{
            "number": 1, "title": format!("a\nb{}", "x".repeat(400)), "state": "open",
            "user": {"login": "a\u{0007}b"}, "labels": [{"name": 3}]
        }]);
        let it = &parse_issue_list(&github(), &v)[0];
        assert!(!it.title.contains('\n'));
        assert!(it.title.chars().count() <= MAX_ISSUE_TITLE_CHARS);
        assert_eq!(it.author, "");
        assert!(it.labels.is_empty());
    }

    #[test]
    fn next_pages() {
        let mut h = reqwest::header::HeaderMap::new();
        assert!(!has_next_page(IssueProvider::Github, &h));
        h.insert(
            "link",
            r#"<https://api.github.com/x?page=2>; rel="next", <https://api.github.com/x?page=5>; rel="last""#
                .parse()
                .unwrap(),
        );
        assert!(has_next_page(IssueProvider::Github, &h));
        h.insert(
            "link",
            r#"<https://api.github.com/x?page=1>; rel="prev""#.parse().unwrap(),
        );
        assert!(!has_next_page(IssueProvider::Github, &h));

        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-next-page", "".parse().unwrap());
        assert!(!has_next_page(IssueProvider::Gitlab, &h));
        h.insert("x-next-page", "3".parse().unwrap());
        assert!(has_next_page(IssueProvider::Gitlab, &h));
    }

    #[test]
    fn logins() {
        let gh = IssueProvider::Github;
        let gl = IssueProvider::Gitlab;
        assert_eq!(
            parse_login(gh, &json!({"login": "octo"})).as_deref(),
            Some("octo")
        );
        assert_eq!(
            parse_login(gl, &json!({"username": "tanuki"})).as_deref(),
            Some("tanuki")
        );
        assert!(parse_login(gh, &json!({"username": "x"})).is_none());
        assert!(parse_login(gh, &json!({"login": ""})).is_none());
        assert!(parse_login(gh, &json!({"login": "a\nb"})).is_none());
        assert!(parse_login(gh, &json!({"login": "x".repeat(101)})).is_none());
    }

    #[test]
    fn created_issues() {
        let v = json!({"number": 12, "html_url": "https://github.com/owner/name/issues/12"});
        assert_eq!(
            parse_created(&github(), &v),
            Some((12, "https://github.com/owner/name/issues/12".into()))
        );
        let v = json!({"iid": 3, "id": 999, "web_url": "https://gitlab.example.com/group/sub/proj/-/issues/3"});
        assert_eq!(parse_created(&gitlab(), &v).unwrap().0, 3);
        // 送り先と違うサービスの URL は使わず、番号から組み立てる（画面のリンクになるため。Issue はできているので失敗にはしない）
        let built = "https://github.com/owner/name/issues/1";
        for url in [
            "https://evil.example/x",
            "javascript:alert(1)",
            "https://github.com.evil.example/x",
        ] {
            let v = json!({"number": 1, "html_url": url});
            assert_eq!(parse_created(&github(), &v).unwrap().1, built, "{url}");
        }
        // GitLab の external_url がサーバーの設定と違う
        let v =
            json!({"iid": 4, "web_url": "http://gitlab.internal:8080/group/sub/proj/-/issues/4"});
        assert_eq!(
            parse_created(&gitlab(), &v).unwrap().1,
            "https://gitlab.example.com/group/sub/proj/-/issues/4"
        );
        assert!(parse_created(&github(), &json!({"number": 2})).is_some());
        assert!(parse_created(&github(), &json!({"number": -1, "html_url": "x"})).is_none());
    }

    #[test]
    fn accounts_match_tracker_service_and_server() {
        let account = IssueAccount {
            provider: IssueProvider::Gitlab,
            host_url: "https://gitlab.example.com".into(),
            login: "me".into(),
            created_at: 0,
        };
        assert!(account_matches(&account, &gitlab()));
        let moved = IssueTracker {
            gitlab_url: "https://gitlab.com".into(),
            ..gitlab()
        };
        assert!(!account_matches(&account, &moved));
        assert!(!account_matches(&account, &github()));
    }

    #[test]
    fn tracker_input() {
        let put = TrackerPut {
            provider: Some(IssueProvider::Github),
            repo: " owner/name ".into(),
            gitlab_url: String::new(),
            store_db: None,
        };
        assert_eq!(
            validate_tracker(&put).unwrap(),
            (
                Some(IssueProvider::Github),
                "owner/name".into(),
                GITLAB_DEFAULT_URL.into()
            )
        );
        let off = TrackerPut {
            provider: None,
            repo: "ignored".into(),
            gitlab_url: "https://git.example.com".into(),
            store_db: None,
        };
        assert_eq!(
            validate_tracker(&off).unwrap(),
            (None, String::new(), "https://git.example.com".into())
        );
        let bad = TrackerPut {
            provider: Some(IssueProvider::Gitlab),
            repo: "g/p".into(),
            gitlab_url: "http://127.0.0.1".into(),
            store_db: None,
        };
        assert!(validate_tracker(&bad).is_err());
    }

    #[test]
    fn rejection_messages_do_not_echo_responses() {
        let m = rejection_message(IssueProvider::Gitlab, 401, true);
        assert!(m.contains("GitLab") && m.contains("登録し直して"));
        assert!(rejection_message(IssueProvider::Github, 404, true).contains("リポジトリ"));
        assert!(rejection_message(IssueProvider::Github, 500, true).contains("HTTP 500"));
    }
}

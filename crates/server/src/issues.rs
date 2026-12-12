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
    GITHUB_API, GITHUB_WEB, GITLAB_DEFAULT_URL, IssueAccount, IssueAccountPut,
    IssueAccountsResponse, IssueProvider, IssueTracker, IssueTrackerResponse, is_internal_ip,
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
    /// Issue にしている最中のフィードバック（同じ報告から 2 つ作らない）
    in_flight: Mutex<HashSet<i64>>,
    /// 利用者ごとの、最後にアカウントを登録しようとした時刻
    last_register: Mutex<HashMap<i64, Instant>>,
}

/// Issue にしている間だけフィードバックを押さえる（落ちたら外す）。
pub struct FeedbackClaim<'a> {
    state: &'a IssueState,
    id: i64,
}

impl Drop for FeedbackClaim<'_> {
    fn drop(&mut self) {
        if let Ok(mut set) = self.state.in_flight.lock() {
            set.remove(&self.id);
        }
    }
}

impl IssueState {
    /// フィードバックを押さえる。ほかの要求が Issue にしている最中なら None。
    pub fn claim(&self, id: i64) -> Option<FeedbackClaim<'_>> {
        let mut set = self.in_flight.lock().ok()?;
        // then_some だと、押さえられなかったときも FeedbackClaim を作って捨て、ロック中に Drop が走る
        set.insert(id).then(|| FeedbackClaim { state: self, id })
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
            "サーバーに ISSUE_TOKEN_KEY が設定されていないため、アカウントを登録・利用できません（管理者に伝えてください）"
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

/// Issue を作る URL。GitLab のプロジェクトはパスを URL エンコードして ID の代わりにする。
fn create_issue_url(tracker: &IssueTracker) -> String {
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

fn create_issue_body(provider: IssueProvider, title: &str, body: &str) -> Value {
    let title: String = title.chars().take(MAX_ISSUE_TITLE_CHARS).collect();
    match provider {
        IssueProvider::Github => json!({ "title": title, "body": body }),
        IssueProvider::Gitlab => json!({ "title": title, "description": body }),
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

/// サービスが断った応答をエラーにする（本文は出さない）。トークン・入力の問題は 400、サービス側の問題は 502。
fn rejection(provider: IssueProvider, resp: &reqwest::Response, creating: bool) -> AppError {
    let status = resp.status().as_u16();
    // GitHub は回数制限を 403 でも返す（x-ratelimit-remaining: 0 か retry-after が付く）
    let headers = resp.headers();
    let limited = status == 429
        || headers.contains_key("retry-after")
        || headers
            .get("x-ratelimit-remaining")
            .is_some_and(|v| v.as_bytes() == b"0");
    let status = if limited { 429 } else { status };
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
    title: &str,
    body: &str,
) -> AppResult<(u32, String)> {
    let provider = tracker.provider;
    let resp = authorized(http.post(create_issue_url(tracker)), provider, token)
        .json(&create_issue_body(provider, title, body))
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

/// 利用者の登録したアカウントで、設定した送り先に Issue を作る。(番号, URL)
pub async fn create_issue(
    state: &AppState,
    user_id: i64,
    title: &str,
    body: &str,
) -> AppResult<(u32, String)> {
    let (tracker, _) = load_tracker(&state.db).await?;
    let tracker = tracker.ok_or_else(|| {
        AppError::Conflict("Issue の送り先が設定されていません（管理者が ⚙ で設定します）".into())
    })?;
    let token = load_token(state, user_id, &tracker).await?.ok_or_else(|| {
        AppError::Conflict(format!(
            "{} のアカウントが登録されていません。⚙ のアカウントで、自分の {} のトークンを登録してください",
            tracker.provider.label(),
            tracker.provider.label()
        ))
    })?;
    post_issue(&state.issue_http, &tracker, token.expose(), title, body).await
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
    tracing::info!(
        provider = provider.map(IssueProvider::as_str),
        %repo,
        %gitlab_url,
        "issue tracker updated"
    );
    let (tracker, gitlab_url) = load_tracker(&state.db).await?;
    Ok(Json(IssueTrackerResponse {
        tracker,
        gitlab_url,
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
    fn claims_each_feedback_once() {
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
            create_issue_url(&github()),
            "https://api.github.com/repos/owner/name/issues"
        );
        assert_eq!(
            create_issue_url(&gitlab()),
            "https://gitlab.example.com/api/v4/projects/group%2Fsub%2Fproj/issues"
        );
        assert_eq!(
            api_base(IssueProvider::Gitlab, "https://gitlab.com"),
            "https://gitlab.com/api/v4"
        );
    }

    #[test]
    fn issue_bodies() {
        let gh = create_issue_body(IssueProvider::Github, "t", "b");
        assert_eq!(gh, json!({"title": "t", "body": "b"}));
        let gl = create_issue_body(IssueProvider::Gitlab, "t", "b");
        assert_eq!(gl, json!({"title": "t", "description": "b"}));
        let long = create_issue_body(IssueProvider::Github, &"あ".repeat(400), "b");
        assert_eq!(
            long["title"].as_str().unwrap().chars().count(),
            MAX_ISSUE_TITLE_CHARS
        );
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
        };
        assert_eq!(
            validate_tracker(&off).unwrap(),
            (None, String::new(), "https://git.example.com".into())
        );
        let bad = TrackerPut {
            provider: Some(IssueProvider::Gitlab),
            repo: "g/p".into(),
            gitlab_url: "http://127.0.0.1".into(),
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

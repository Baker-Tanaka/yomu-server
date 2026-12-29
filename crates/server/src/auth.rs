//! アカウント: ログイン（ID とパスワード）、セッション、利用者の管理（`/api/auth/*`, `/api/users`）。
//!
//! - パスワードは PBKDF2-HMAC-SHA256（ソルト付き）でハッシュにして保存する。平文は保存もログ出力もしない
//! - ログインすると、ランダムなトークンを HttpOnly・SameSite=Strict の Cookie に入れる。DB にはトークンの sha256 だけを残す
//! - `/api` は（ログイン・初期設定・疎通確認などを除き）ログインが要る。ハンドラは [`CurrentUser`] で利用者を受け取る
//! - 最初の管理者を作る初期設定は、利用者が 1 人もいないときに、tailnet の利用者か Mac 上からだけ行える
//! - アカウントを作る前のデータ（user_id = 0）は、管理者が利用者を作るときに「引き継ぐ」を選ぶと、その利用者のものになる

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, FromRequestParts, Path, Request, State};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hmac::{Hmac, KeyInit, Mac};
use paper_reader_shared::account::{
    AuthStatus, ChangePasswordRequest, LoginRequest, NewUserRequest, UpdateUserRequest, UserInfo,
    UserListItem, UserListResponse, validate_password, validate_user_name,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::AppState;
use crate::clock::now_secs;
use crate::error::json_body;
use crate::error::{AppError, AppResult};

/// セッションの Cookie の名前
pub const SESSION_COOKIE: &str = "pr_session";
/// セッションの有効期間
const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// PBKDF2 の繰り返し回数（OWASP の推奨値）
const PBKDF2_ROUNDS: u32 = 600_000;
/// 続けて失敗したらしばらくログインさせない回数と時間
/// 同じ名前・同じ送信元で続けて失敗できる回数
const MAX_FAILURES: u32 = 5;
/// 1 つの送信元が、いろいろな名前で失敗できる回数
const MAX_FAILURES_PER_SOURCE: u32 = 60;
/// 1 つの名前に、いろいろな送信元から失敗できる回数
const MAX_FAILURES_PER_NAME: u32 = 100;
const LOCKOUT: Duration = Duration::from_secs(60);
/// 失敗を覚えておく利用者名の数の上限（いろいろな名前を送られてもメモリを増やし続けない）
const MAX_TRACKED: usize = 10_000;

/// アカウントを作る前のデータの持ち主（まだ誰のものでもない）
pub const LEGACY_USER_ID: i64 = 0;

/// ログインしている利用者。ハンドラの引数にすると、ログインしていない要求は 401 になる。
#[derive(Debug, Clone)]
pub struct CurrentUser {
    pub id: i64,
    pub name: String,
    pub admin: bool,
}

impl CurrentUser {
    pub fn require_admin(&self) -> AppResult<()> {
        if self.admin {
            Ok(())
        } else {
            Err(AppError::Forbidden(
                "Webアプリのアドミンだけが使える機能です".into(),
            ))
        }
    }

    fn info(&self) -> UserInfo {
        UserInfo {
            id: self.id,
            name: self.name.clone(),
            admin: self.admin,
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for CurrentUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<CurrentUser>()
            .cloned()
            .ok_or_else(not_logged_in)
    }
}

fn not_logged_in() -> AppError {
    AppError::Unauthorized("ログインしてください".into())
}

/// ログインの失敗回数（メモリだけに持つ）。
///
/// - 名前と送信元の組で数える。名前だけで数えると、他人が失敗を重ねるだけで本人を締め出せる
/// - 送信元ごと（いろいろな名前での総当たり）と、名前ごと（いろいろな送信元からの総当たり）にも、ゆるい上限を付ける
/// - 照合（PBKDF2）に時間がかかるあいだに並列で送られても数えられるよう、照合の**前**に 1 回分を数え（`begin`）、
///   成功したら消す（`succeed`）。判定と数え始めは 1 つのロックの中で行う
#[derive(Default)]
pub struct LoginGuard {
    failures: Mutex<HashMap<GuardKey, (u32, Instant)>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum GuardKey {
    Both(String, String),
    Source(String),
    Name(String),
}

impl GuardKey {
    fn limit(&self) -> u32 {
        match self {
            GuardKey::Both(..) => MAX_FAILURES,
            GuardKey::Source(_) => MAX_FAILURES_PER_SOURCE,
            GuardKey::Name(_) => MAX_FAILURES_PER_NAME,
        }
    }
}

/// ログインを試せない理由。
#[derive(Debug, PartialEq, Eq)]
pub enum LoginBlocked {
    /// この名前で続けて失敗している
    Locked,
    /// 覚えている名前が上限に達している（いろいろな名前で総当たりされている）
    Busy,
}

impl LoginGuard {
    fn with<R>(&self, f: impl FnOnce(&mut HashMap<GuardKey, (u32, Instant)>) -> R) -> R {
        let mut g = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut g)
    }

    /// 照合の前に呼ぶ。ロック中なら Err、そうでなければ失敗 1 回分を先に数える。
    pub fn begin(&self, name: &str, source: &str) -> Result<(), LoginBlocked> {
        let keys = [
            GuardKey::Both(name.into(), source.into()),
            GuardKey::Source(source.into()),
            GuardKey::Name(name.into()),
        ];
        self.with(|m| {
            let full = |m: &HashMap<GuardKey, (u32, Instant)>, k: &GuardKey| {
                m.get(k)
                    .is_some_and(|(n, at)| at.elapsed() < LOCKOUT && *n >= k.limit())
            };
            // 断った分は数えない（送り続けるだけで、名前ごとの上限まで使い切れないように）
            if keys.iter().any(|k| full(m, k)) {
                return Err(LoginBlocked::Locked);
            }
            if m.len() + keys.len() > MAX_TRACKED {
                // 期限の切れた記録だけを捨てる（古いものを追い出すと、狙った名前の記録も消せてしまう）
                m.retain(|_, (_, at)| at.elapsed() < LOCKOUT);
                if m.len() + keys.len() > MAX_TRACKED {
                    return Err(LoginBlocked::Busy);
                }
            }
            for k in keys {
                let e = m.entry(k).or_insert((0, Instant::now()));
                if e.1.elapsed() >= LOCKOUT {
                    e.0 = 0;
                }
                *e = (e.0 + 1, Instant::now());
            }
            Ok(())
        })
    }

    /// 照合に成功したら、この名前の記録を消す。送信元の分は、先に数えた 1 回だけを戻す
    /// （自分のアカウントに入り直して、ほかの名前の総当たりを続けられないように）。
    pub fn succeed(&self, name: &str, source: &str) {
        self.with(|m| {
            m.remove(&GuardKey::Both(name.into(), source.into()));
            m.remove(&GuardKey::Name(name.into()));
            if let Some(e) = m.get_mut(&GuardKey::Source(source.into())) {
                e.0 = e.0.saturating_sub(1);
            }
        });
    }
}

// ───────────── パスワード・トークン ─────────────

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

pub(crate) fn random_bytes<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("乱数を作れません: {e}"))?;
    Ok(buf)
}

/// PBKDF2-HMAC-SHA256（出力 32 バイト、1 ブロック）。
fn pbkdf2(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let Ok(prf) = <Hmac<Sha256> as KeyInit>::new_from_slice(password) else {
        // HMAC は任意の長さの鍵を受け付けるので、ここには来ない
        return [0; 32];
    };
    let mut mac = prf.clone();
    mac.update(salt);
    mac.update(&1u32.to_be_bytes());
    let mut u: [u8; 32] = mac.finalize().into_bytes().into();
    let mut out = u;
    for _ in 1..rounds {
        let mut mac = prf.clone();
        mac.update(&u);
        u = mac.finalize().into_bytes().into();
        for (o, x) in out.iter_mut().zip(u.iter()) {
            *o ^= x;
        }
    }
    out
}

fn hash_password_with(password: &str, rounds: u32) -> anyhow::Result<String> {
    let salt = random_bytes::<16>()?;
    let hash = pbkdf2(password.as_bytes(), &salt, rounds);
    Ok(format!(
        "pbkdf2-sha256${rounds}${}${}",
        hex(&salt),
        hex(&hash)
    ))
}

fn verify_password(password: &str, stored: &str) -> bool {
    let mut parts = stored.split('$');
    let (Some("pbkdf2-sha256"), Some(rounds), Some(salt), Some(hash), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    let (Ok(rounds), Some(salt), Some(hash)) = (rounds.parse::<u32>(), unhex(salt), unhex(hash))
    else {
        return false;
    };
    if rounds == 0 {
        return false;
    }
    let got = pbkdf2(password.as_bytes(), &salt, rounds);
    constant_time_eq(&got, &hash)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 重い計算なので、ほかの要求を詰まらせないよう blocking のスレッドで行う。
async fn hash_password(password: String) -> AppResult<String> {
    tokio::task::spawn_blocking(move || hash_password_with(&password, PBKDF2_ROUNDS))
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .map_err(AppError::Internal)
}

async fn check_password(password: String, stored: String) -> AppResult<bool> {
    tokio::task::spawn_blocking(move || verify_password(&password, &stored))
        .await
        .map_err(|e| AppError::Internal(e.into()))
}

pub(crate) fn token_hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// Cookie ヘッダーからセッションのトークンを取り出す。
pub fn session_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == SESSION_COOKIE)
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn session_cookie(token: &str) -> String {
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={}",
        SESSION_TTL.as_secs()
    )
}

fn clear_cookie() -> String {
    format!("{SESSION_COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0")
}

// ───────────── DB ─────────────

type UserRow = (i64, String, bool);

async fn user_by_session(pool: &SqlitePool, token: &str) -> sqlx::Result<Option<CurrentUser>> {
    let row: Option<UserRow> = sqlx::query_as(
        "SELECT u.id, u.name, u.is_admin FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ? AND s.expires_at > ?",
    )
    .bind(token_hash(token))
    .bind(now_secs())
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, name, admin)| CurrentUser { id, name, admin }))
}

async fn create_session(pool: &SqlitePool, user_id: i64) -> AppResult<String> {
    let token = hex(&random_bytes::<32>()?);
    let now = now_secs();
    // 期限切れのセッションはついでに消す
    sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(now)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, created_at, expires_at) VALUES (?, ?, ?, ?)",
    )
    .bind(token_hash(&token))
    .bind(user_id)
    .bind(now)
    .bind(now + SESSION_TTL.as_secs() as i64)
    .execute(pool)
    .await?;
    Ok(token)
}

async fn user_count(pool: &SqlitePool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await
}

/// 管理者にする・外す。最後の 1 人は外せない（false。人数の確かめと変更を 1 つの文で行う）。
async fn set_admin(pool: &SqlitePool, id: i64, admin: bool) -> sqlx::Result<bool> {
    let n = sqlx::query(
        "UPDATE users SET is_admin = ?1 WHERE id = ?2 AND (?1 OR is_admin = 0
           OR EXISTS (SELECT 1 FROM users WHERE is_admin <> 0 AND id <> ?2))",
    )
    .bind(admin)
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n > 0)
}

#[cfg(test)]
async fn admin_count(pool: &SqlitePool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE is_admin <> 0")
        .fetch_one(pool)
        .await
}

/// 個人のデータを持つテーブル（user_id の列がある）
const PERSONAL_TABLES: &[&str] = &[
    "word_notes",
    "paper_bookmarks",
    "read_later",
    "paper_visits",
    "paper_visit_days",
    "history",
    "word_lookups",
    "ranking_state",
    "knowledge",
    "pdf_docs",
    "user_settings",
    "library_nodes",
    "library_suggestions",
    "issue_accounts",
    "paper_notes",
    "user_access",
    "paper_origins",
    "sheaves",
    "sheaf_items",
    "sheaf_papers",
    "sheaf_drafts",
    "sheaf_chats",
    "agent_runs",
    "copilot_accounts",
    "my_library",
    "paper_tags",
    "tag_notes",
    "paper_secrecy",
    "item_biblio",
    "doc_passages",
    "doc_titles",
    "paper_cards",
    "watches",
    "watch_items",
    "watch_reads",
    "agent_prefs",
    "researches",
    "research_items",
    "share_viewers",
];

/// `PERSONAL_TABLES` に入れない、利用者の列を持つテーブルと、利用者を消したときの扱い。
#[cfg(test)]
const OTHER_USER_TABLES: &[(&str, &str)] = &[
    ("sessions", "消す（remove_user で先に消す）"),
    ("group_members", "消す（グループから外す）"),
    ("library_trees", "消す（共有の範囲・Sheaf の紐づけごと）"),
    ("lineage_charts", "消す（共有の範囲・Sheaf の紐づけごと）"),
    (
        "shares",
        "公開を取り消し、記録は残す（取り込んだ人の手元のものは消さない）",
    ),
    (
        "group_comments",
        "残す（抄読会の議論の記録。名前は「退会した利用者」と出す）",
    ),
    (
        "glossary_terms",
        "自分だけの用語は消し、グループの用語は残す（ほかの人が使う）",
    ),
    ("audit_log", "残す（監査の記録。設定の日数で消える）"),
    (
        "stored_issues",
        "残す（ログイン中の全員が見る Issue の記録）",
    ),
];

/// アカウントを作る前のデータが残っているか。
pub async fn has_legacy_data(pool: &SqlitePool) -> sqlx::Result<bool> {
    for table in PERSONAL_TABLES {
        // テーブル名は上の固定の一覧から選ぶ（外からの値は入らない）
        let found: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT 1 FROM {table} WHERE user_id = ? LIMIT 1"
        )))
        .bind(LEGACY_USER_ID)
        .fetch_optional(pool)
        .await?;
        if found.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 利用者を作る。`inherit_legacy` なら、アカウントを作る前のデータをその利用者に付け替える。
pub async fn insert_user(
    pool: &SqlitePool,
    name: &str,
    password_hash: &str,
    admin: bool,
    inherit_legacy: bool,
) -> AppResult<i64> {
    let mut tx = pool.begin().await?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE name = ?")
        .bind(name)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_some() {
        return Err(AppError::Conflict(format!(
            "利用者名「{name}」はもう使われています"
        )));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO users (name, password_hash, is_admin, created_at) VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(name)
    .bind(password_hash)
    .bind(admin)
    .bind(now_secs())
    .fetch_one(&mut *tx)
    .await?;
    if inherit_legacy {
        for table in PERSONAL_TABLES {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET user_id = ? WHERE user_id = ?"
            )))
            .bind(id)
            .bind(LEGACY_USER_ID)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("UPDATE shares SET owner_id = ? WHERE owner_id = ?")
            .bind(id)
            .bind(LEGACY_USER_ID)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// 利用者と、その人の個人のデータ・セッションを消す。
async fn remove_user(pool: &SqlitePool, id: i64) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    // 最後の管理者は消さない（2 人が同時に消し合ったときも）
    let n = sqlx::query("DELETE FROM users WHERE id = ?1 AND (is_admin = 0 OR EXISTS (SELECT 1 FROM users WHERE is_admin <> 0 AND id <> ?1))")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Ok(false);
    }
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // Sheaf の共有の範囲（Sheaf そのものは下で消える）
    sqlx::query(
        "DELETE FROM sheaf_groups WHERE sheaf_id IN (SELECT id FROM sheaves WHERE user_id = ?)",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    for sql in [
        "DELETE FROM sheaf_chats WHERE sheaf_id IN (SELECT id FROM sheaves WHERE user_id = ?)",
        "DELETE FROM watch_groups WHERE watch_id IN (SELECT id FROM watches WHERE user_id = ?)",
        "DELETE FROM watch_reads WHERE watch_id IN (SELECT id FROM watches WHERE user_id = ?)",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    for table in PERSONAL_TABLES {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE user_id = ?"
        )))
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    // グループのメンバーから外す。作っていたツリー（#100）は共有の範囲ごと消す（中の論文はほかの個人のデータと同じく消える）
    sqlx::query("DELETE FROM group_members WHERE user_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // ほかの人の Sheaf（#119）からも、この人のツリー・系統図を外す
    for sql in [
        "DELETE FROM sheaf_items WHERE kind = 'tree' AND ref_id IN (SELECT id FROM library_trees WHERE owner_id = ?)",
        "DELETE FROM sheaf_items WHERE kind = 'lineage' AND ref_id IN (SELECT id FROM lineage_charts WHERE owner_id = ?)",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    sqlx::query("DELETE FROM library_tree_groups WHERE tree_id IN (SELECT id FROM library_trees WHERE owner_id = ?)")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM library_trees WHERE owner_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // 自分だけの用語集
    sqlx::query("DELETE FROM glossary_terms WHERE owner_id = ? AND group_id = 0")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // 作っていた系統図も共有の範囲ごと消す
    sqlx::query("DELETE FROM lineage_chart_groups WHERE chart_id IN (SELECT id FROM lineage_charts WHERE owner_id = ?)")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM lineage_charts WHERE owner_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // 公開していたものは取り消す（記録は残す。取り込んだ人の手元のものは消さない）
    sqlx::query("UPDATE shares SET revoked_at = ? WHERE owner_id = ? AND revoked_at IS NULL")
        .bind(now_secs())
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(n > 0)
}

// ───────────── ミドルウェア ─────────────

/// ログインせずに使える API（`/api` より後ろのパス）
fn is_public(path: &str) -> bool {
    let path = path.strip_prefix("/api").unwrap_or(path);
    // 組版を保った翻訳から LLM への入口。動いている仕事の合言葉と、この Mac からの直接の要求かを layout_translate で確かめる
    if path.starts_with("/jobs/llm/") {
        return true;
    }
    matches!(
        path,
        "/health" | "/auth/me" | "/auth/login" | "/auth/logout" | "/auth/setup"
            // 127.0.0.1 から直接の要求だけを受け付ける（grammar_api で確かめる）
            | "/admin/reload-grammar"
    )
}

/// `/api` の要求でセッションを確かめ、利用者を [`CurrentUser`] として渡す。
pub async fn require_login(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    // 操作の記録: 記録する要求だけ、終わってから 1 件書く（audit.rs）
    let path = req.uri().path().trim_start_matches("/api").to_string();
    let method = req.method().clone();
    let action = paper_reader_shared::governance::audit_action(method.as_str(), &path);
    let query = action.and_then(|_| req.uri().query().map(str::to_string));
    let user = match session_token(req.headers()) {
        Some(token) => match user_by_session(&state.db, &token).await {
            Ok(u) => u,
            Err(e) => return AppError::Internal(e.into()).into_response(),
        },
        None => None,
    };
    let actor = user.as_ref().map(|u| (u.id, u.name.clone()));
    match user {
        Some(user) => {
            // アクセス数（#83）: 開いた回数は /api/auth/me で数える
            let open = req.uri().path().trim_start_matches("/api") == "/auth/me";
            let day = paper_reader_shared::dashboard::day_of(now_secs());
            state.access.record(user.id, day, open);
            req.extensions_mut().insert(user);
        }
        None if is_public(req.uri().path()) => {}
        None => return not_logged_in().into_response(),
    }
    let Some(action) = action else {
        return next.run(req).await;
    };
    let (resp, note) = crate::audit::scope(next.run(req)).await;
    let status = resp.status().as_u16();
    let (id, name, action, target) = match (action, actor) {
        // ログインの前なので、利用者はハンドラが知らせた名前で残す
        ("login", _) => {
            let action = if status < 400 {
                "login"
            } else {
                "login_failed"
            };
            (
                LEGACY_USER_ID,
                note.unwrap_or_default(),
                action,
                String::new(),
            )
        }
        (_, Some((id, name))) => {
            let target = note.unwrap_or_else(|| {
                crate::audit::default_target(method.as_str(), &path, query.as_deref())
            });
            (id, name, action, target)
        }
        (_, None) => {
            let target = crate::audit::default_target(method.as_str(), &path, None);
            (LEGACY_USER_ID, String::new(), action, target)
        }
    };
    crate::audit::record(&state.db, id, &name, action, &target, status).await;
    resp
}

// ───────────── ハンドラ ─────────────

fn with_cookie(mut resp: Response, cookie: &str) -> Response {
    if let Ok(v) = HeaderValue::from_str(cookie) {
        resp.headers_mut().append(SET_COOKIE, v);
    }
    resp
}

/// `GET /api/auth/me` — ログインしている利用者（いなければ null）と、初期設定が要るか。
pub async fn get_me(
    State(state): State<AppState>,
    user: Option<CurrentUser>,
) -> AppResult<Json<AuthStatus>> {
    let setup_required = user.is_none() && user_count(&state.db).await? == 0;
    Ok(Json(AuthStatus {
        user: user.map(|u| u.info()),
        setup_required,
    }))
}

impl<S: Send + Sync> axum::extract::OptionalFromRequestParts<S> for CurrentUser {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> Result<Option<Self>, Self::Rejection> {
        Ok(parts.extensions.get::<CurrentUser>().cloned())
    }
}

/// `POST /api/auth/login`
pub async fn post_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<LoginRequest>, JsonRejection>,
) -> AppResult<Response> {
    let req = json_body(body)?;
    let name = req.name.trim().to_string();
    let key = login_key(&name)?;
    let source = login_source(&headers);
    match state.login_guard.begin(&key, &source) {
        Ok(()) => {}
        Err(LoginBlocked::Locked) => {
            return Err(AppError::Unauthorized(
                "ログインに続けて失敗したので、1 分ほど待ってからもう一度試してください".into(),
            ));
        }
        Err(LoginBlocked::Busy) => {
            tracing::warn!("login rejected: too many names are being tried");
            return Err(AppError::ServiceUnavailable(
                "ログインの試行が多すぎます。1 分ほど待ってからもう一度試してください".into(),
            ));
        }
    }
    let row: Option<(i64, String, bool, String)> =
        sqlx::query_as("SELECT id, name, is_admin, password_hash FROM users WHERE name = ?")
            .bind(&name)
            .fetch_optional(&state.db)
            .await?;
    // 操作の記録に残す名前。登録の無い名前は残さない（利用者名の欄に打ったパスワードなどを残さないため）
    crate::audit::note(match &row {
        Some((_, name, _, _)) => name.as_str(),
        None => "（登録の無い利用者名）",
    });
    let ok = match &row {
        Some((_, _, _, hash)) => check_password(req.password, hash.clone()).await?,
        None => {
            // 利用者がいないときも同じくらい時間をかけ、利用者名の有無を時間で漏らさない
            let _ = check_password(req.password, DUMMY_HASH.to_string()).await?;
            false
        }
    };
    let Some((id, name, admin, _)) = row.filter(|_| ok) else {
        // 失敗の 1 回は begin で数えてある
        tracing::warn!("login failed");
        return Err(AppError::Unauthorized(
            "利用者名かパスワードが違います".into(),
        ));
    };
    state.login_guard.succeed(&key, &source);
    let token = create_session(&state.db, id).await?;
    tracing::info!(user = %name, "logged in");
    let info = UserInfo { id, name, admin };
    Ok(with_cookie(
        Json(AuthStatus {
            user: Some(info),
            setup_required: false,
        })
        .into_response(),
        &session_cookie(&token),
    ))
}

/// 存在しない利用者でログインを試したときに比べるハッシュ（中身に意味は無い）
const DUMMY_HASH: &str = "pbkdf2-sha256$600000$00000000000000000000000000000000$0000000000000000000000000000000000000000000000000000000000000000";

/// 失敗を数えるときの名前。ありえない長さの名前は、覚える前に断る（メモリを使い切らせない）。
fn login_key(name: &str) -> AppResult<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > paper_reader_shared::account::MAX_USER_NAME_CHARS {
        return Err(AppError::Unauthorized(
            "利用者名かパスワードが違います".into(),
        ));
    }
    Ok(name.to_lowercase())
}

/// ログインの送信元。tailscale serve が付ける利用者名（端末からは偽れない）か、すぐ前の中継が書いた IP。どちらも無ければ空。
fn login_source(headers: &HeaderMap) -> String {
    const MAX_CHARS: usize = 200;
    let last = |name: &str| {
        let v = headers.get_all(name).iter().next_back()?.to_str().ok()?;
        let v = v.rsplit(',').next().unwrap_or("").trim();
        (!v.is_empty()).then(|| v.chars().take(MAX_CHARS).collect::<String>())
    };
    last("tailscale-user-login")
        .or_else(|| last("x-forwarded-for"))
        .unwrap_or_default()
}

/// `POST /api/auth/logout`
pub async fn post_logout(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Response> {
    if let Some(token) = session_token(&headers) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(token_hash(&token))
            .execute(&state.db)
            .await?;
    }
    Ok(with_cookie(
        Json(AuthStatus::default()).into_response(),
        &clear_cookie(),
    ))
}

/// 初期設定を受け付ける要求か。サーバーは 127.0.0.1 だけで待ち受けるので、届くのは Mac 上のプロセスか tailscale serve。
/// - tailscale serve 経由で、tailnet の利用者として届いた要求（`Tailscale-User-Login` は tailscale serve が付け直し、
///   端末からは偽れない。tagged の端末やインターネットからの要求には付かない）
/// - 転送ヘッダーの無い、Mac 上からの直接の要求
fn trusted_local(peer: &SocketAddr, headers: &HeaderMap) -> bool {
    if !peer.ip().is_loopback() {
        return false;
    }
    let ts_user = headers
        .get("tailscale-user-login")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.trim().is_empty());
    ts_user || crate::grammar_api::is_direct_local(peer, headers)
}

/// `POST /api/auth/setup` — 利用者が 1 人もいないときに、最初の管理者を作ってログインする。
/// tailnet の利用者か Mac 上からの要求だけ受け付ける。
pub async fn post_setup(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<LoginRequest>, JsonRejection>,
) -> AppResult<Response> {
    if !trusted_local(&peer, &headers) {
        return Err(AppError::Forbidden(
            "初期設定は tailnet の利用者か、Mac 上からだけ行えます".into(),
        ));
    }
    let req = json_body(body)?;
    let name = req.name.trim().to_string();
    validate_user_name(&name).map_err(AppError::BadRequest)?;
    validate_password(&req.password).map_err(AppError::BadRequest)?;
    if user_count(&state.db).await? > 0 {
        return Err(AppError::Conflict(
            "初期設定は済んでいます。ログインしてください".into(),
        ));
    }
    let hash = hash_password(req.password).await?;
    // 既存のデータは管理者には引き継がない（管理者が利用者を作るときに選ぶ）
    let id = insert_user(&state.db, &name, &hash, true, false).await?;
    // 2 つの要求が同時に来たときは、先に作った 1 人だけを残す
    let first: Option<i64> = sqlx::query_scalar("SELECT MIN(id) FROM users")
        .fetch_one(&state.db)
        .await?;
    if first != Some(id) {
        let _ = remove_user(&state.db, id).await;
        return Err(AppError::Conflict(
            "初期設定は済んでいます。ログインしてください".into(),
        ));
    }
    tracing::info!(user = %name, "first admin created");
    let token = create_session(&state.db, id).await?;
    Ok(with_cookie(
        Json(AuthStatus {
            user: Some(UserInfo {
                id,
                name,
                admin: true,
            }),
            setup_required: false,
        })
        .into_response(),
        &session_cookie(&token),
    ))
}

/// `POST /api/auth/password` — 自分のパスワードを変える。ほかの端末のセッションは切る。
pub async fn post_password(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    body: Result<Json<ChangePasswordRequest>, JsonRejection>,
) -> AppResult<Json<Value>> {
    let req = json_body(body)?;
    validate_password(&req.new).map_err(AppError::BadRequest)?;
    let stored: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(user.id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(not_logged_in)?;
    if !check_password(req.current, stored).await? {
        return Err(AppError::BadRequest("今のパスワードが違います".into()));
    }
    let hash = hash_password(req.new).await?;
    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(hash)
        .bind(user.id)
        .execute(&state.db)
        .await?;
    let keep = session_token(&headers).map(|t| token_hash(&t));
    revoke_sessions(&state.db, user.id, keep.as_deref()).await?;
    Ok(Json(json!({ "ok": true })))
}

/// 利用者のセッションを消す。`keep`（トークンのハッシュ）があれば、そのセッションだけ残す。
async fn revoke_sessions(pool: &SqlitePool, user_id: i64, keep: Option<&str>) -> sqlx::Result<u64> {
    let r = sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token_hash <> COALESCE(?, '')")
        .bind(user_id)
        .bind(keep)
        .execute(pool)
        .await?;
    Ok(r.rows_affected())
}

/// `GET /api/users`（管理者）
pub async fn get_users(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<UserListResponse>> {
    user.require_admin()?;
    let rows: Vec<(i64, String, bool, i64)> =
        sqlx::query_as("SELECT id, name, is_admin, created_at FROM users ORDER BY id")
            .fetch_all(&state.db)
            .await?;
    Ok(Json(UserListResponse {
        users: rows
            .into_iter()
            .map(|(id, name, admin, created_at)| UserListItem {
                id,
                name,
                admin,
                created_at,
            })
            .collect(),
        legacy_data: has_legacy_data(&state.db).await?,
    }))
}

/// `POST /api/users`（管理者）— 利用者を追加する。
pub async fn post_user(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<NewUserRequest>, JsonRejection>,
) -> AppResult<Json<UserListItem>> {
    user.require_admin()?;
    let req = json_body(body)?;
    let name = req.name.trim().to_string();
    validate_user_name(&name).map_err(AppError::BadRequest)?;
    validate_password(&req.password).map_err(AppError::BadRequest)?;
    let hash = hash_password(req.password).await?;
    let id = insert_user(&state.db, &name, &hash, req.admin, req.inherit_legacy).await?;
    tracing::info!(by = %user.name, user = %name, admin = req.admin, inherit = req.inherit_legacy, "user created");
    Ok(Json(UserListItem {
        id,
        name,
        admin: req.admin,
        created_at: now_secs(),
    }))
}

/// `POST /api/users/{id}`（管理者）— パスワードの再設定・権限の変更。
pub async fn post_update_user(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    Path(id): Path<i64>,
    body: Result<Json<UpdateUserRequest>, JsonRejection>,
) -> AppResult<Json<Value>> {
    user.require_admin()?;
    let req = json_body(body)?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound("その利用者はいません".into()));
    }
    if let Some(admin) = req.admin
        && !set_admin(&state.db, id, admin).await?
    {
        return Err(AppError::BadRequest(
            "Webアプリのアドミンが 1 人もいなくなるので、外せません".into(),
        ));
    }
    if let Some(password) = req.password {
        validate_password(&password).map_err(AppError::BadRequest)?;
        let hash = hash_password(password).await?;
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
            .bind(hash)
            .bind(id)
            .execute(&state.db)
            .await?;
        // 再設定したら、自分自身なら今の端末（Cookie のセッション）以外を、ほかの人ならその人のセッションをすべて切る
        let keep = if id == user.id {
            session_token(&headers).map(|t| token_hash(&t))
        } else {
            None
        };
        revoke_sessions(&state.db, id, keep.as_deref()).await?;
    }
    tracing::info!(by = %user.name, id, "user updated");
    Ok(Json(json!({ "ok": true })))
}

/// `DELETE /api/users/{id}`（管理者）— 利用者とその人の個人のデータを消す。
pub async fn delete_user(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    user.require_admin()?;
    if id == user.id {
        return Err(AppError::BadRequest("自分は削除できません".into()));
    }
    if !remove_user(&state.db, id).await? {
        return Err(AppError::NotFound("その利用者はいません".into()));
    }
    // 知識の索引からも外す
    crate::knowledge::forget_user(&state, id);
    tracing::info!(by = %user.name, id, "user deleted");
    Ok(Json(json!({ "deleted": id })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_only_from_tailnet_users_or_the_mac() {
        let local: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let remote: SocketAddr = "100.64.0.2:5000".parse().unwrap();
        assert!(trusted_local(&local, &HeaderMap::new()));
        assert!(!trusted_local(&remote, &HeaderMap::new()));
        // tailscale serve 経由で、tailnet の利用者
        let mut ts = HeaderMap::new();
        ts.insert(
            "tailscale-user-login",
            HeaderValue::from_static("a@example.com"),
        );
        ts.insert("x-forwarded-for", HeaderValue::from_static("100.64.0.3"));
        assert!(trusted_local(&local, &ts));
        // 転送されてきたが、tailnet の利用者ではない（Funnel など）
        let mut proxied = HeaderMap::new();
        proxied.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.1"));
        assert!(!trusted_local(&local, &proxied));
        ts.insert("tailscale-user-login", HeaderValue::from_static("  "));
        assert!(!trusted_local(&local, &ts));
    }

    #[test]
    fn password_hash_roundtrip() {
        let h = hash_password_with("correct horse", 1000).unwrap();
        assert!(h.starts_with("pbkdf2-sha256$1000$"));
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("correct horsE", &h));
        assert!(!verify_password("", &h));
        // 同じパスワードでもソルトが違えば別のハッシュになる
        assert_ne!(h, hash_password_with("correct horse", 1000).unwrap());
        // 壊れた値は受け付けない
        assert!(!verify_password("x", "plain"));
        assert!(!verify_password("x", "pbkdf2-sha256$0$00$00"));
        assert!(!verify_password("x", DUMMY_HASH));
    }

    #[test]
    fn pbkdf2_known_vector() {
        // RFC 7914 の PBKDF2-HMAC-SHA256 のテストベクタ（P="passwd", S="salt", c=1）の先頭 32 バイト
        let out = pbkdf2(b"passwd", b"salt", 1);
        assert_eq!(
            hex(&out),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc"
        );
    }

    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert(
            COOKIE,
            HeaderValue::from_static("a=1; pr_session=abc123 ; b=2"),
        );
        assert_eq!(session_token(&h).as_deref(), Some("abc123"));
        let mut h = HeaderMap::new();
        h.insert(COOKIE, HeaderValue::from_static("pr_session="));
        assert_eq!(session_token(&h), None);
        assert_eq!(session_token(&HeaderMap::new()), None);
        assert!(session_cookie("t").contains("HttpOnly"));
        assert!(session_cookie("t").contains("SameSite=Strict"));
    }

    #[test]
    fn public_paths() {
        assert!(is_public("/health"));
        assert!(is_public("/api/auth/login"));
        assert!(is_public("/auth/setup"));
        assert!(!is_public("/words"));
        assert!(!is_public("/api/users"));
        assert!(!is_public("/auth/password"));
    }

    const SRC: &str = "";

    #[test]
    fn lockout_after_failures() {
        let g = LoginGuard::default();
        for _ in 0..MAX_FAILURES {
            assert_eq!(g.begin("a", SRC), Ok(()));
        }
        assert_eq!(g.begin("a", SRC), Err(LoginBlocked::Locked));
        assert_eq!(g.begin("b", SRC), Ok(()));
        g.succeed("a", SRC);
        assert_eq!(g.begin("a", SRC), Ok(()));
        // 成功すると先に数えた分も消える
        g.succeed("b", SRC);
        for _ in 0..MAX_FAILURES {
            assert_eq!(g.begin("b", SRC), Ok(()));
        }
    }

    #[test]
    fn parallel_attempts_are_counted_before_checking() {
        // 照合を待たずに 40 件同時に始めても、照合まで進めるのは MAX_FAILURES 件だけ
        let g = std::sync::Arc::new(LoginGuard::default());
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(40));
        let handles: Vec<_> = (0..40)
            .map(|_| {
                let (g, barrier) = (g.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    g.begin("victim", SRC).is_ok()
                })
            })
            .collect();
        let passed = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(passed, MAX_FAILURES as usize);
    }

    #[test]
    fn someone_elses_failures_do_not_lock_the_owner_out() {
        let g = LoginGuard::default();
        for _ in 0..50 {
            let _ = g.begin("alice", "mallory@example.com");
        }
        assert_eq!(
            g.begin("alice", "mallory@example.com"),
            Err(LoginBlocked::Locked)
        );
        // 本人は、別の送信元からいつもどおり入れる
        assert_eq!(g.begin("alice", "alice@example.com"), Ok(()));
    }

    #[test]
    fn one_source_cannot_fill_the_memory_with_names() {
        let g = LoginGuard::default();
        let passed = (0..1_000)
            .filter(|i| g.begin(&format!("u{i}"), "mallory").is_ok())
            .count();
        assert_eq!(passed, MAX_FAILURES_PER_SOURCE as usize);
        // ほかの人のログインは止まらない
        assert_eq!(g.begin("alice", "alice"), Ok(()));
        // 自分のアカウントに入り直しても、数え直しにはならない
        g.succeed("u0", "mallory");
        assert_eq!(g.begin("x", "mallory"), Ok(()));
        assert_eq!(g.begin("y", "mallory"), Err(LoginBlocked::Locked));
    }

    #[test]
    fn many_sources_cannot_guess_one_password_quickly() {
        let g = LoginGuard::default();
        let passed = (0..1_000)
            .filter(|i| g.begin("alice", &format!("s{i}")).is_ok())
            .count();
        assert_eq!(passed, MAX_FAILURES_PER_NAME as usize);
    }

    #[test]
    fn huge_names_are_refused_before_they_are_remembered() {
        assert!(login_key("Alice ").is_ok_and(|k| k == "alice"));
        assert!(login_key(&"x".repeat(2_000)).is_err());
        assert!(login_key("").is_err());
    }

    #[test]
    fn the_source_comes_from_what_tailscale_adds() {
        let mut h = HeaderMap::new();
        assert_eq!(login_source(&h), "");
        h.insert(
            "x-forwarded-for",
            HeaderValue::from_static("6.6.6.6, 100.64.0.3"),
        );
        // 前のほうは端末が書ける。最後の 1 つだけが、すぐ前の中継の書いたもの
        assert_eq!(login_source(&h), "100.64.0.3");
        h.insert(
            "tailscale-user-login",
            HeaderValue::from_static("a@example.com"),
        );
        assert_eq!(login_source(&h), "a@example.com");
    }

    #[tokio::test]
    async fn the_last_admin_cannot_be_removed_even_at_the_same_time() {
        let pool = crate::test_db::with_users(&[(1, "a", true), (2, "b", true)]).await;
        assert!(set_admin(&pool, 1, false).await.unwrap());
        assert!(!set_admin(&pool, 2, false).await.unwrap());
        assert_eq!(admin_count(&pool).await.unwrap(), 1);
        assert!(set_admin(&pool, 1, true).await.unwrap());
    }

    #[tokio::test]
    async fn password_reset_revokes_sessions() {
        let pool = crate::test_db::empty().await;
        for (hash, user) in [
            ("me-now", 1),
            ("me-phone", 1),
            ("other-1", 2),
            ("other-2", 2),
        ] {
            sqlx::query("INSERT INTO sessions (token_hash, user_id, created_at, expires_at) VALUES (?, ?, 0, 9999999999)")
                .bind(hash)
                .bind(user)
                .execute(&pool)
                .await
                .unwrap();
        }
        let left = |pool: SqlitePool| async move {
            let rows: Vec<(String,)> =
                sqlx::query_as("SELECT token_hash FROM sessions ORDER BY token_hash")
                    .fetch_all(&pool)
                    .await
                    .unwrap();
            rows.into_iter().map(|(h,)| h).collect::<Vec<_>>()
        };
        // 自分を再設定: 今の Cookie のセッションだけ残す
        assert_eq!(revoke_sessions(&pool, 1, Some("me-now")).await.unwrap(), 1);
        assert_eq!(left(pool.clone()).await, ["me-now", "other-1", "other-2"]);
        // 他人を再設定: その人のセッションをすべて消す
        assert_eq!(revoke_sessions(&pool, 2, None).await.unwrap(), 2);
        assert_eq!(left(pool.clone()).await, ["me-now"]);
    }

    #[tokio::test]
    async fn legacy_data_moves_to_new_user_and_is_removed_with_user() {
        let pool = crate::test_db::empty().await;
        sqlx::query("INSERT INTO read_later (user_id, paper_id, title, authors, added_at, seq) VALUES (0, '1', 't', '[]', 0, 1)")
            .execute(&pool)
            .await
            .unwrap();
        assert!(has_legacy_data(&pool).await.unwrap());
        let admin = insert_user(&pool, "admin", "h", true, false).await.unwrap();
        assert!(has_legacy_data(&pool).await.unwrap());
        let me = insert_user(&pool, "me", "h", false, true).await.unwrap();
        assert!(!has_legacy_data(&pool).await.unwrap());
        let owner: i64 = sqlx::query_scalar("SELECT user_id FROM read_later")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(owner, me);
        assert_ne!(owner, admin);
        // 同じ名前（大文字小文字違い）は作れない
        assert!(insert_user(&pool, "ME", "h", false, false).await.is_err());
        assert!(remove_user(&pool, me).await.unwrap());
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM read_later")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
    }

    /// 利用者の列を持つテーブルは、消すか残すかを必ず決めておく（docs/conventions.md の 2）。
    #[tokio::test]
    async fn every_table_with_a_user_column_is_covered_when_a_user_is_removed() {
        let pool = crate::groups::tests::pool().await;
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) p
             WHERE m.type = 'table' AND p.name IN ('user_id', 'owner_id') ORDER BY m.name",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(tables.len() > PERSONAL_TABLES.len());
        let missing: Vec<&String> = tables
            .iter()
            .filter(|t| {
                !PERSONAL_TABLES.contains(&t.as_str())
                    && !OTHER_USER_TABLES.iter().any(|(name, _)| name == t)
            })
            .collect();
        assert!(
            missing.is_empty(),
            "扱いを決めていないテーブル: {missing:?}"
        );
    }

    #[tokio::test]
    async fn removing_a_user_deletes_their_library_and_tags_only() {
        let pool = crate::groups::tests::pool().await;
        for uid in [1, 2] {
            for sql in [
                "INSERT INTO my_library (user_id, paper_id, title, added_at) VALUES (?, '1111.00001', 'P', 0)",
                "INSERT INTO paper_tags (user_id, item_key, tag, created_at) VALUES (?, '1111.00001', 'VLA', 0)",
                "INSERT INTO tag_notes (user_id, tag, name, description, updated_at) VALUES (?, 'vla', 'VLA', 'd', 0)",
            ] {
                sqlx::query(sql).bind(uid).execute(&pool).await.unwrap();
            }
        }
        assert!(remove_user(&pool, 1).await.unwrap());
        for table in ["my_library", "paper_tags", "tag_notes"] {
            let left: Vec<i64> =
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT user_id FROM {table}")))
                    .fetch_all(&pool)
                    .await
                    .unwrap();
            assert_eq!(left, [2], "{table}");
        }
    }
}

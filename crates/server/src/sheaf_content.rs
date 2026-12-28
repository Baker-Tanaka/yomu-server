//! Sheaf の中身（知りたいこと・結論・未解決の点・比較表）の読み書き（`/api/sheaves/{id}`・`/body`）。
//!
//! - 書けるのは持ち主だけ。見ていた番号（`rev`）が古ければ断る（別のタブ・反映とぶつかったとき）
//! - 共有された人には、社外秘の論文のマスと、社外秘の論文があるときの結論を見せない
//! - 引用の照合の結果は、画面から来た値を使わず、サーバーで確かめ直す

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use paper_reader_shared::sheaf::{SheafBodyPut, SheafDetail};
use paper_reader_shared::sheaf_body::{SheafBody, SheafCell, check_quote, clean_body, public_body};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};
use crate::research::{self, Pick};

/// 中身と番号（見てよいかは呼ぶ側が確かめる）。
pub async fn load_body(pool: &SqlitePool, id: i64) -> AppResult<(SheafBody, i64)> {
    let (json, rev): (String, i64) = sqlx::query_as("SELECT body, rev FROM sheaves WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("その Sheaf はありません".into()))?;
    let body = serde_json::from_str(&json).map_err(|e| AppError::Internal(e.into()))?;
    Ok((body, rev))
}

/// 中身を置き換える。`rev` から変わっていたら断る。
pub async fn store_body(
    tx: &mut sqlx::SqliteConnection,
    id: i64,
    rev: i64,
    body: &SheafBody,
) -> AppResult<()> {
    let json = serde_json::to_string(body).map_err(|e| AppError::Internal(e.into()))?;
    let n = sqlx::query(
        "UPDATE sheaves SET body = ?, rev = rev + 1, updated_at = ? WHERE id = ? AND rev = ?",
    )
    .bind(json)
    .bind(now_secs())
    .bind(id)
    .bind(rev)
    .execute(tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::Conflict(
            "この Sheaf はほかの所で変わりました。読み直してから、もう一度直してください".into(),
        ));
    }
    Ok(())
}

/// マスの引用を、手元の本文と照らす。`closed` の論文の本文は読まない（照合の結果から中身を探れないように）。
pub async fn check_cells(
    pool: &SqlitePool,
    user_id: i64,
    cells: &mut [SheafCell],
    closed: &HashSet<String>,
) -> sqlx::Result<()> {
    let mut texts: HashMap<String, Vec<String>> = HashMap::new();
    for c in cells {
        if !c.quote.trim().is_empty() && !closed.contains(&c.paper) && !texts.contains_key(&c.paper)
        {
            let found = crate::passages::of_doc(pool, user_id, &c.paper).await?;
            texts.insert(c.paper.clone(), found.into_iter().map(|f| f.text).collect());
        }
        let text: Vec<&str> = texts
            .get(&c.paper)
            .map(|t| t.iter().map(String::as_str).collect())
            .unwrap_or_default();
        c.check = check_quote(&c.value, &c.quote, &text);
    }
    Ok(())
}

/// 利用者が画面で直した中身を保存する。
pub async fn save_body(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    req: &SheafBodyPut,
) -> AppResult<()> {
    let mut body = clean_body(&req.body).map_err(AppError::BadRequest)?;
    {
        let mut conn = pool.acquire().await?;
        crate::sheaves::check_owner(&mut conn, user.id, id).await?;
    }
    let keys = crate::sheaves::paper_keys(pool, id).await?;
    body.cells.retain(|c| keys.contains(&c.paper));
    check_cells(pool, user.id, &mut body.cells, &HashSet::new()).await?;
    // だれが書いたかは画面の値を使わない。中身を変えた欄は、利用者のものになる
    let (old, _) = load_body(pool, id).await?;
    body.ai_written = old.ai_written.clone();
    body.ai_written.retain(|field| match field.as_str() {
        "question" => body.question == old.question,
        "conclusion" => body.conclusion == old.conclusion,
        "open_points" => body.open_points == old.open_points,
        _ => false,
    });
    let mut tx = pool.begin().await?;
    store_body(&mut tx, id, req.rev, &body).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn detail(pool: &SqlitePool, user: &CurrentUser, id: i64) -> AppResult<SheafDetail> {
    let owner = crate::sheaves::owner_of(pool, user, id).await?;
    let (body, rev) = load_body(pool, id).await?;
    if owner != user.id {
        let (hidden, has_hidden) = hidden_in(pool, owner, id).await?;
        return Ok(SheafDetail {
            id,
            body: public_body(&body, &hidden, has_hidden),
            rev,
            withheld: has_hidden,
            ..Default::default()
        });
    }
    let (draft, seq) = crate::sheaf_draft::load_draft(pool, user.id, id)
        .await?
        .map_or((None, 0), |(d, seq)| (Some(d), seq));
    let closed = crate::agent::hidden(pool, user.id).await?;
    let mut secret: Vec<String> = crate::sheaves::paper_keys(pool, id)
        .await?
        .into_iter()
        .filter(|k| closed.contains(k))
        .collect();
    secret.sort();
    Ok(SheafDetail {
        id,
        body,
        rev,
        withheld: false,
        secret,
        draft,
        seq,
        history: research::load(pool, user.id, Pick::Sheaf(id)).await?,
    })
}

/// 持ち主の社外秘の鍵と、この Sheaf にその論文があるか。
pub async fn hidden_in(
    pool: &SqlitePool,
    owner: i64,
    id: i64,
) -> AppResult<(HashSet<String>, bool)> {
    let hidden = crate::agent::hidden(pool, owner).await?;
    let keys = crate::sheaves::paper_keys(pool, id).await?;
    let any = keys.iter().any(|k| hidden.contains(k));
    Ok((hidden, any))
}

/// `GET /api/sheaves/{id}`
pub async fn get_detail(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<SheafDetail>> {
    Ok(Json(detail(&state.db, &user, id).await?))
}

/// `PUT /api/sheaves/{id}/body`
pub async fn put_body(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<SheafBodyPut>, JsonRejection>,
) -> AppResult<Json<SheafDetail>> {
    save_body(&state.db, &user, id, &json_body(body)?).await?;
    Ok(Json(detail(&state.db, &user, id).await?))
}

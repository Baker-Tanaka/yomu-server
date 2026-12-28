//! 用語集（`/api/glossary`）。自分だけのものと、グループのメンバーに効くもの。
//! 選んだ文章に出てくる用語だけをプロンプトに添える（[`section_for`]）。

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use paper_reader_shared::glossary::{
    GlossaryImport, GlossaryResponse, MAX_TERMS, Term, TermPut, clean_term, matches_in,
    parse_table, prompt_section,
};
use paper_reader_shared::group::can_manage;
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};

type Row = (i64, i64, i64, String, String, String);

/// 自分に効く用語（自分のものが先。次にグループのもの）。
async fn rows(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<Row>> {
    sqlx::query_as(
        "SELECT id, owner_id, group_id, source, target, note FROM glossary_terms
         WHERE (group_id = 0 AND owner_id = ?1)
            OR group_id IN (SELECT group_id FROM group_members WHERE user_id = ?1)
         ORDER BY group_id <> 0, group_id, source COLLATE NOCASE",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

fn to_term((id, _, group_id, source, target, note): Row) -> Term {
    Term {
        id,
        group_id,
        source,
        target,
        note,
        can_edit: false,
    }
}

/// `text` に出てくる用語の節（プロンプトに足す。無ければ空）。
pub async fn section_for(pool: &SqlitePool, user_id: i64, text: &str) -> String {
    let rows = match rows(pool, user_id).await {
        Ok(r) => r,
        Err(e) => {
            // 用語集が読めなくても解説は出す
            tracing::warn!(error = %e, "failed to read glossary");
            return String::new();
        }
    };
    let terms: Vec<Term> = rows.into_iter().map(to_term).collect();
    prompt_section(&matches_in(&terms, text))
}

/// 自分に効く用語の全部（原語, 訳）。同じ原語は、先にある自分のものだけ。
pub async fn all_for(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for r in rows(pool, user_id).await? {
        if seen.insert(r.3.to_lowercase()) {
            out.push((r.3, r.4));
        }
    }
    Ok(out)
}

/// 辞書の結果の上に出す、決まった訳。
pub async fn exact(pool: &SqlitePool, user_id: i64, words: &[&str]) -> sqlx::Result<Vec<String>> {
    Ok(rows(pool, user_id)
        .await?
        .into_iter()
        .filter(|r| words.iter().any(|w| r.3.eq_ignore_ascii_case(w)))
        .map(|r| r.4)
        .collect())
}

async fn list(pool: &SqlitePool, user: &CurrentUser) -> AppResult<GlossaryResponse> {
    let mut terms = Vec::new();
    let groups = crate::groups::list_for(pool, user).await?.groups;
    for r in rows(pool, user.id).await? {
        let manage = groups.iter().any(|g| g.id == r.2 && g.can_manage);
        let can_edit = r.1 == user.id || manage;
        terms.push(Term {
            can_edit,
            ..to_term(r)
        });
    }
    Ok(GlossaryResponse { terms })
}

/// そのグループの用語集に書けるか（メンバーなら足せる。ほかの人の用語を直すのは管理者）。
async fn check_group(pool: &SqlitePool, user: &CurrentUser, group_id: i64) -> AppResult<()> {
    if group_id == 0
        || crate::groups::role_of(pool, group_id, user.id)
            .await?
            .is_some()
    {
        Ok(())
    } else {
        Err(AppError::Forbidden(
            "入っているグループの用語集だけに書けます".into(),
        ))
    }
}

async fn put(pool: &SqlitePool, user: &CurrentUser, t: &TermPut) -> AppResult<()> {
    let existing: Option<(i64, i64)> = sqlx::query_as(
        "SELECT id, owner_id FROM glossary_terms
         WHERE group_id = ?1 AND source = ?2 AND (?1 <> 0 OR owner_id = ?3)",
    )
    .bind(t.group_id)
    .bind(&t.source)
    .bind(user.id)
    .fetch_optional(pool)
    .await?;
    if let Some((id, owner)) = existing {
        check_edit(pool, user, owner, t.group_id).await?;
        sqlx::query("UPDATE glossary_terms SET source = ?, target = ?, note = ?, updated_at = ? WHERE id = ?")
            .bind(&t.source)
            .bind(&t.target)
            .bind(&t.note)
            .bind(now_secs())
            .bind(id)
            .execute(pool)
            .await?;
        return Ok(());
    }
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM glossary_terms WHERE group_id = ?1 AND (?1 <> 0 OR owner_id = ?2)",
    )
    .bind(t.group_id)
    .bind(user.id)
    .fetch_one(pool)
    .await?;
    if n as usize >= MAX_TERMS {
        return Err(AppError::BadRequest(format!(
            "用語は {MAX_TERMS} 件までです"
        )));
    }
    sqlx::query(
        "INSERT INTO glossary_terms (owner_id, group_id, source, target, note, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(user.id)
    .bind(t.group_id)
    .bind(&t.source)
    .bind(&t.target)
    .bind(&t.note)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(())
}

async fn check_edit(
    pool: &SqlitePool,
    user: &CurrentUser,
    owner: i64,
    group_id: i64,
) -> AppResult<()> {
    let role = crate::groups::role_of(pool, group_id, user.id).await?;
    if owner == user.id || (group_id != 0 && can_manage(user.admin, role)) {
        Ok(())
    } else {
        Err(AppError::Forbidden(
            "ほかの人が登録した用語を直せるのは、グループの管理者だけです".into(),
        ))
    }
}

/// `GET /api/glossary`
pub async fn get_glossary(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<GlossaryResponse>> {
    Ok(Json(list(&state.db, &user).await?))
}

/// `POST /api/glossary` — 1 つ登録する（同じ原語があれば直す）。
pub async fn post_term(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<TermPut>, JsonRejection>,
) -> AppResult<Json<GlossaryResponse>> {
    let t = clean_term(&json_body(body)?).map_err(AppError::BadRequest)?;
    check_group(&state.db, &user, t.group_id).await?;
    put(&state.db, &user, &t).await?;
    Ok(Json(list(&state.db, &user).await?))
}

/// `POST /api/glossary/import` — 表をまとめて登録する。読めない行があれば何も登録しない。
pub async fn post_import(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<GlossaryImport>, JsonRejection>,
) -> AppResult<Json<GlossaryResponse>> {
    let req = json_body(body)?;
    check_group(&state.db, &user, req.group_id).await?;
    let (terms, bad) = parse_table(&req.text, req.group_id);
    if !bad.is_empty() {
        let lines: Vec<String> = bad.iter().take(5).map(usize::to_string).collect();
        return Err(AppError::BadRequest(format!(
            "{} 行目を読めません（「原語・訳・メモ」をタブかカンマで区切ってください）",
            lines.join("・")
        )));
    }
    if terms.is_empty() || terms.len() > MAX_TERMS {
        return Err(AppError::BadRequest(format!(
            "一度に登録できるのは 1〜{MAX_TERMS} 件です"
        )));
    }
    for t in &terms {
        put(&state.db, &user, t).await?;
    }
    Ok(Json(list(&state.db, &user).await?))
}

/// `DELETE /api/glossary/{id}`
pub async fn delete_term(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    let row: Option<(i64, i64)> =
        sqlx::query_as("SELECT owner_id, group_id FROM glossary_terms WHERE id = ?")
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let missing = || AppError::NotFound("その用語はありません".into());
    let (owner, group_id) = row.ok_or_else(missing)?;
    // 見えない用語は、あることも知らせない
    if owner != user.id
        && crate::groups::role_of(&state.db, group_id, user.id)
            .await?
            .is_none()
        && !user.admin
    {
        return Err(missing());
    }
    check_edit(&state.db, &user, owner, group_id).await?;
    sqlx::query("DELETE FROM glossary_terms WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: i64) -> CurrentUser {
        CurrentUser {
            id,
            name: format!("u{id}"),
            admin: id == 9,
        }
    }

    fn t(group_id: i64, source: &str, target: &str) -> TermPut {
        TermPut {
            group_id,
            source: source.into(),
            target: target.into(),
            note: String::new(),
        }
    }

    #[tokio::test]
    async fn terms_apply_to_the_owner_or_the_group_members() {
        let pool = crate::test_db::with_users(&[
            (1, "a", false),
            (2, "b", false),
            (3, "c", false),
            (9, "r", true),
        ])
        .await;
        let g = crate::groups::create_group(&pool, "G", 9).await.unwrap();
        for m in [1, 2] {
            crate::groups::set_member(&pool, g, m, paper_reader_shared::group::GroupRole::Member)
                .await
                .unwrap();
        }
        put(&pool, &user(1), &t(g, "Cell", "セル")).await.unwrap();
        put(&pool, &user(1), &t(0, "anode", "負極")).await.unwrap();
        let text = "The cell has an anode.";
        assert!(section_for(&pool, 1, text).await.contains("anode → 負極"));
        let b = section_for(&pool, 2, text).await;
        assert!(b.contains("Cell → セル") && !b.contains("負極"));
        assert!(section_for(&pool, 3, text).await.is_empty());
        // 自分の訳は、グループの訳より優先する
        put(&pool, &user(2), &t(0, "cell", "電池")).await.unwrap();
        assert!(section_for(&pool, 2, text).await.contains("cell → 電池"));
        // ほかのメンバーが登録した用語は、管理者でなければ直せない
        assert!(put(&pool, &user(2), &t(g, "CELL", "x")).await.is_err());
        assert!(check_group(&pool, &user(3), g).await.is_err());
        put(&pool, &user(9), &t(g, "cell", "単セル")).await.unwrap();
        assert_eq!(exact(&pool, 1, &["cell"]).await.unwrap(), ["単セル"]);
    }
}

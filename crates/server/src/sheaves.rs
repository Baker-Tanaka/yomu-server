//! Sheaf（#119）: `/api/sheaves`。論文整理のまとまりに、論文と、論文グラフのツリー・系統図を紐づける。
//!
//! - 自分の Sheaf だけを読み書きする。紐づけるのは自分が見られるツリー・系統図だけ
//! - 共有が止まって見られなくなったものは一覧に出さない（題名も返さない）。また見られるようになれば戻る
//! - 論文は鍵と、紐づけたときの題名を持つ。マイライブラリから外しても残る。見られなくなった PDF は出さない
//! - ツリー・系統図が消えたら、紐づけも消す（`forget`）

use std::collections::HashMap;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use paper_reader_shared::mylib::is_article_key;
use paper_reader_shared::sheaf::{
    MAX_SHEAF_ITEMS, MAX_SHEAF_PAPERS, MAX_SHEAF_PAPERS_AT_ONCE, MAX_SHEAVES, SheafEntry,
    SheafInfo, SheafItem, SheafKind, SheafPaper, SheafPut, SheafUpdate, SheavesResponse, linkable,
    normalize_name, normalize_note, resolve,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::json_body;
use crate::error::{AppError, AppResult};
use crate::read_later::{clean_authors, clean_text};

const MAX_TITLE_CHARS: usize = 500;

fn too_many_items() -> AppError {
    AppError::BadRequest(format!(
        "1 つの Sheaf に紐づけられるのは {MAX_SHEAF_ITEMS} 件までです"
    ))
}

/// いま見られるツリーと系統図。
async fn visible_entries(pool: &SqlitePool, user: &CurrentUser) -> AppResult<Vec<SheafEntry>> {
    let trees = crate::trees::list_trees(pool, user).await?;
    let charts = crate::lineage::list_charts(pool, user).await?;
    Ok(linkable(&trees, &charts))
}

/// 紐づける論文を確かめて、保存する形にする。題名・著者・URL は、マイライブラリにあればそちらを使う。
async fn check_papers(
    pool: &SqlitePool,
    uid: i64,
    papers: &[SheafPaper],
) -> AppResult<Vec<SheafPaper>> {
    if papers.is_empty() {
        return Ok(Vec::new());
    }
    let library = crate::my_library::list_items(pool, uid).await?;
    let mut out = Vec::with_capacity(papers.len());
    for p in papers {
        let key = crate::my_library::valid_tag_key(&p.key).map_err(AppError::BadRequest)?;
        if !crate::passages::readable(pool, uid, &key).await? {
            return Err(AppError::BadRequest(
                "その PDF は自分の PDF に無いので、紐づけられません".into(),
            ));
        }
        let known = library.iter().find(|i| i.paper_id == key);
        if known.is_none() && is_article_key(&key) {
            return Err(AppError::BadRequest(
                "ネット記事は、先にマイライブラリに登録してください".into(),
            ));
        }
        let title = clean_text(known.map_or(&p.title, |k| &k.title), MAX_TITLE_CHARS);
        if title.is_empty() {
            return Err(AppError::BadRequest("論文の題名がありません".into()));
        }
        out.push(SheafPaper {
            key,
            title,
            authors: clean_authors(known.map_or(&p.authors, |k| &k.authors)),
            url: known.map(|k| k.url.clone()).unwrap_or_default(),
            added_at: 0,
        });
    }
    Ok(out)
}

/// 自分の Sheaf か（ほかの人のものは、あることも知らせない）。
async fn check_owner(conn: &mut sqlx::SqliteConnection, uid: i64, id: i64) -> AppResult<()> {
    let own: Option<i64> = sqlx::query_scalar("SELECT 1 FROM sheaves WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(uid)
        .fetch_optional(conn)
        .await?;
    own.map(|_| ())
        .ok_or_else(|| AppError::NotFound("その Sheaf はありません".into()))
}

type PaperRow = (i64, String, String, String, String, i64);

/// 自分の Sheaf（最後に変えた順）。
pub async fn list(pool: &SqlitePool, user: &CurrentUser) -> AppResult<Vec<SheafInfo>> {
    let rows: Vec<(i64, String, String, i64)> = sqlx::query_as(
        "SELECT id, name, note, updated_at FROM sheaves WHERE user_id = ? ORDER BY updated_at DESC, id DESC",
    )
    .bind(user.id)
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let links: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT sheaf_id, kind, ref_id FROM sheaf_items WHERE user_id = ? ORDER BY id",
    )
    .bind(user.id)
    .fetch_all(pool)
    .await?;
    let visible = visible_entries(pool, user).await?;
    // 期限が過ぎた・消した PDF は、題名も出さない
    let papers: Vec<PaperRow> = sqlx::query_as(
        "SELECT p.sheaf_id, p.item_key, p.title, p.authors, p.url, p.added_at FROM sheaf_papers p
         WHERE p.user_id = ? AND (p.item_key NOT LIKE 'pdf:%' OR EXISTS (
             SELECT 1 FROM pdf_docs d WHERE d.user_id = p.user_id AND 'pdf:' || d.sha256 = p.item_key
               AND (d.expires_at IS NULL OR d.expires_at > unixepoch())))
         ORDER BY p.id DESC",
    )
    .bind(user.id)
    .fetch_all(pool)
    .await?;
    let mut by_sheaf: HashMap<i64, Vec<SheafPaper>> = HashMap::new();
    for (sheaf, key, title, authors, url, added_at) in papers {
        by_sheaf.entry(sheaf).or_default().push(SheafPaper {
            key,
            title,
            authors: serde_json::from_str(&authors).unwrap_or_default(),
            url,
            added_at,
        });
    }
    Ok(rows
        .into_iter()
        .map(|(id, name, note, updated_at)| {
            let items: Vec<SheafItem> = links
                .iter()
                .filter(|l| l.0 == id)
                .filter_map(|l| SheafKind::parse(&l.1).map(|kind| SheafItem { kind, id: l.2 }))
                .collect();
            SheafInfo {
                id,
                name,
                note,
                items: resolve(&items, &visible),
                papers: by_sheaf.remove(&id).unwrap_or_default(),
                updated_at,
            }
        })
        .collect())
}

pub async fn create(pool: &SqlitePool, uid: i64, req: &SheafPut) -> AppResult<i64> {
    let name = normalize_name(&req.name).map_err(AppError::BadRequest)?;
    let note = normalize_note(&req.note).map_err(AppError::BadRequest)?;
    let mut tx = pool.begin().await?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaves WHERE user_id = ?")
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
    if n as usize >= MAX_SHEAVES {
        return Err(AppError::BadRequest(format!(
            "Sheaf は {MAX_SHEAVES} 個までです。使わないものを消してください"
        )));
    }
    let id = sqlx::query_scalar(
        "INSERT INTO sheaves (user_id, name, note, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4) RETURNING id",
    )
    .bind(uid)
    .bind(&name)
    .bind(&note)
    .bind(now_secs())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// 名前・説明・紐づけを変える（自分の Sheaf だけ）。
pub async fn update(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    req: &SheafUpdate,
) -> AppResult<()> {
    let name = req.name.as_deref().map(normalize_name).transpose();
    let name = name.map_err(AppError::BadRequest)?;
    let note = req.note.as_deref().map(normalize_note).transpose();
    let note = note.map_err(AppError::BadRequest)?;
    if req.add.len() > MAX_SHEAF_ITEMS || req.remove.len() > MAX_SHEAF_ITEMS {
        return Err(too_many_items());
    }
    if req.add_papers.len() > MAX_SHEAF_PAPERS_AT_ONCE
        || req.remove_papers.len() > MAX_SHEAF_PAPERS_AT_ONCE
    {
        return Err(AppError::BadRequest(format!(
            "一度に変えられる論文は {MAX_SHEAF_PAPERS_AT_ONCE} 件までです"
        )));
    }
    let papers = check_papers(pool, user.id, &req.add_papers).await?;
    if !req.add.is_empty() {
        let visible = visible_entries(pool, user).await?;
        if resolve(&req.add, &visible).len() != req.add.len() {
            return Err(AppError::BadRequest(
                "その論文グラフ・系統図は見られないので、紐づけられません".into(),
            ));
        }
    }
    let mut tx = pool.begin().await?;
    check_owner(&mut tx, user.id, id).await?;
    sqlx::query(
        "UPDATE sheaves SET name = COALESCE(?, name), note = COALESCE(?, note), updated_at = ? WHERE id = ?",
    )
    .bind(name)
    .bind(note)
    .bind(now_secs())
    .bind(id)
    .execute(&mut *tx)
    .await?;
    for item in &req.remove {
        sqlx::query("DELETE FROM sheaf_items WHERE sheaf_id = ? AND kind = ? AND ref_id = ?")
            .bind(id)
            .bind(item.kind.as_str())
            .bind(item.id)
            .execute(&mut *tx)
            .await?;
    }
    for item in &req.add {
        sqlx::query(
            "INSERT OR IGNORE INTO sheaf_items (sheaf_id, user_id, kind, ref_id) VALUES (?, ?, ?, ?)",
        )
        .bind(id)
        .bind(user.id)
        .bind(item.kind.as_str())
        .bind(item.id)
        .execute(&mut *tx)
        .await?;
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_items WHERE sheaf_id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if n as usize > MAX_SHEAF_ITEMS {
        return Err(too_many_items());
    }
    for key in &req.remove_papers {
        sqlx::query("DELETE FROM sheaf_papers WHERE sheaf_id = ? AND item_key = ?")
            .bind(id)
            .bind(key.trim())
            .execute(&mut *tx)
            .await?;
    }
    for p in &papers {
        let authors = serde_json::to_string(&p.authors).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT OR IGNORE INTO sheaf_papers (sheaf_id, user_id, item_key, title, authors, url, added_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(user.id)
        .bind(&p.key)
        .bind(&p.title)
        .bind(authors)
        .bind(&p.url)
        .bind(now_secs())
        .execute(&mut *tx)
        .await?;
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_papers WHERE sheaf_id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if n as usize > MAX_SHEAF_PAPERS {
        return Err(AppError::BadRequest(format!(
            "1 つの Sheaf に紐づけられる論文は {MAX_SHEAF_PAPERS} 件までです"
        )));
    }
    tx.commit().await?;
    Ok(())
}

/// 消す（自分の Sheaf だけ。紐づけた論文・ツリー・系統図は残る）。
pub async fn delete(pool: &SqlitePool, uid: i64, id: i64) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    check_owner(&mut tx, uid, id).await?;
    for sql in [
        "DELETE FROM sheaf_items WHERE sheaf_id = ?",
        "DELETE FROM sheaf_papers WHERE sheaf_id = ?",
        "DELETE FROM sheaves WHERE id = ?",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// ツリー・系統図が消えたとき、どの Sheaf からも外す。
pub async fn forget(
    conn: &mut sqlx::SqliteConnection,
    kind: SheafKind,
    ref_id: i64,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sheaf_items WHERE kind = ? AND ref_id = ?")
        .bind(kind.as_str())
        .bind(ref_id)
        .execute(conn)
        .await?;
    Ok(())
}

// ───────────── ハンドラ ─────────────

/// `GET /api/sheaves`
pub async fn get_list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<SheavesResponse>> {
    Ok(Json(SheavesResponse {
        sheaves: list(&state.db, &user).await?,
    }))
}

/// `POST /api/sheaves` — 作る。
pub async fn post_create(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<SheafPut>, JsonRejection>,
) -> AppResult<Json<SheavesResponse>> {
    create(&state.db, user.id, &json_body(body)?).await?;
    get_list(State(state), user).await
}

/// `POST /api/sheaves/{id}` — 名前・説明・紐づけを変える。
pub async fn post_update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<SheafUpdate>, JsonRejection>,
) -> AppResult<Json<SheavesResponse>> {
    update(&state.db, &user, id, &json_body(body)?).await?;
    get_list(State(state), user).await
}

/// `DELETE /api/sheaves/{id}` — 消す（紐づけたものは残る）。
pub async fn delete_handler(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<SheavesResponse>> {
    delete(&state.db, user.id, id).await?;
    get_list(State(state), user).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::groups::tests::{pool, user};
    use paper_reader_shared::library::TreeUpdate;

    fn named(name: &str) -> SheafPut {
        SheafPut {
            name: name.into(),
            note: String::new(),
        }
    }

    fn tree(id: i64) -> SheafItem {
        SheafItem {
            kind: SheafKind::Tree,
            id,
        }
    }

    fn add(items: &[SheafItem]) -> SheafUpdate {
        SheafUpdate {
            add: items.to_vec(),
            ..Default::default()
        }
    }

    async fn chart(pool: &SqlitePool, owner: i64, title: &str) -> SheafItem {
        let id = sqlx::query_scalar(
            "INSERT INTO lineage_charts (owner_id, title, xml, papers, created_at, updated_at)
             VALUES (?, ?, '', 2, 0, 0) RETURNING id",
        )
        .bind(owner)
        .bind(title)
        .fetch_one(pool)
        .await
        .unwrap();
        SheafItem {
            kind: SheafKind::Lineage,
            id,
        }
    }

    fn titles(s: &SheafInfo) -> Vec<&str> {
        s.items.iter().map(|i| i.title.as_str()).collect()
    }

    #[tokio::test]
    async fn trees_and_charts_are_linked_to_several_sheaves_and_unlinked() {
        let pool = pool().await;
        let me = user(1, false);
        let t = crate::trees::create_tree(&pool, 1, "VLA").await.unwrap();
        let c = chart(&pool, 1, "系統").await;
        let a = create(&pool, 1, &named(" 調査 A ")).await.unwrap();
        let b = create(&pool, 1, &named("調査 B")).await.unwrap();
        update(&pool, &me, a, &add(&[c, tree(t), tree(0)]))
            .await
            .unwrap();
        // 同じものをもう一度紐づけても増えない
        update(&pool, &me, a, &add(&[tree(t)])).await.unwrap();
        update(&pool, &me, b, &add(&[tree(t)])).await.unwrap();
        let all = list(&pool, &me).await.unwrap();
        let of = |id: i64| all.iter().find(|s| s.id == id).unwrap();
        assert_eq!(of(a).name, "調査 A");
        assert_eq!(titles(of(a)), ["系統", "VLA", "マイツリー"]);
        assert_eq!(titles(of(b)), ["VLA"]);

        let req = SheafUpdate {
            name: Some("改名".into()),
            note: Some("メモ".into()),
            remove: vec![c],
            ..Default::default()
        };
        update(&pool, &me, a, &req).await.unwrap();
        let all = list(&pool, &me).await.unwrap();
        let s = all.iter().find(|s| s.id == a).unwrap();
        assert_eq!((s.name.as_str(), s.note.as_str()), ("改名", "メモ"));
        assert_eq!(titles(s), ["VLA", "マイツリー"]);

        // Sheaf を消してもツリーは残る
        delete(&pool, 1, a).await.unwrap();
        assert_eq!(list(&pool, &me).await.unwrap().len(), 1);
        assert!(crate::trees::check_own_tree(&pool, 1, t).await.is_ok());
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_items WHERE sheaf_id = ?")
            .bind(a)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    fn paper(key: &str, title: &str) -> SheafPaper {
        SheafPaper {
            key: key.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    fn add_papers(papers: &[SheafPaper]) -> SheafUpdate {
        SheafUpdate {
            add_papers: papers.to_vec(),
            ..Default::default()
        }
    }

    fn keys(s: &SheafInfo) -> Vec<&str> {
        s.papers.iter().map(|p| p.key.as_str()).collect()
    }

    #[tokio::test]
    async fn papers_are_linked_to_several_sheaves_and_survive_the_library() {
        let pool = pool().await;
        let me = user(1, false);
        let a = create(&pool, 1, &named("A")).await.unwrap();
        let b = create(&pool, 1, &named("B")).await.unwrap();
        crate::my_library::put_item(&pool, 1, "1706.03762", "Attention", &["V".into()], 10)
            .await
            .unwrap();
        let two = [
            paper("1706.03762", "ちがう題名"),
            paper("1512.03385", "ResNet"),
        ];
        update(&pool, &me, a, &add_papers(&two)).await.unwrap();
        // もう一度入れても増えない
        update(&pool, &me, a, &add_papers(&two[..1])).await.unwrap();
        update(&pool, &me, b, &add_papers(&two[..1])).await.unwrap();
        let all = list(&pool, &me).await.unwrap();
        let of = |id: i64| all.iter().find(|s| s.id == id).unwrap();
        assert_eq!(keys(of(a)), ["1512.03385", "1706.03762"]);
        // マイライブラリの題名・著者を使う
        assert_eq!(of(b).papers[0].title, "Attention");
        assert_eq!(of(b).papers[0].authors, ["V"]);
        assert!(of(b).has_paper("1706.03762v5") && !of(b).has_paper("1512.03385"));
        // マイライブラリから外しても、Sheaf には残る
        crate::my_library::delete_item(&pool, 1, "1706.03762")
            .await
            .unwrap();
        let req = SheafUpdate {
            remove_papers: vec!["1512.03385".into()],
            ..Default::default()
        };
        update(&pool, &me, a, &req).await.unwrap();
        delete(&pool, 1, b).await.unwrap();
        let all = list(&pool, &me).await.unwrap();
        assert_eq!(keys(&all[0]), ["1706.03762"]);
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_papers")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 1);
    }

    #[tokio::test]
    async fn only_readable_papers_are_linked_and_shown() {
        let pool = pool().await;
        let me = user(1, false);
        let a = create(&pool, 1, &named("A")).await.unwrap();
        let pdf = format!("pdf:{}", "a".repeat(64));
        let web = paper_reader_shared::mylib::article_key("https://example.com/x");
        // 持っていない PDF・登録していない記事・題名の無い論文・壊れた ID は入らず、一緒に頼んだものも入らない
        for bad in [
            paper(&pdf, "PDF"),
            paper(&web, "記事"),
            paper("1512.03385", " "),
            paper("../etc", "x"),
        ] {
            let req = add_papers(&[paper("1706.03762", "ok"), bad]);
            assert!(update(&pool, &me, a, &req).await.is_err());
        }
        assert!(list(&pool, &me).await.unwrap()[0].papers.is_empty());
        // 記事は、マイライブラリの URL を使う（画面から来た URL は使わない）
        crate::my_library::put_article(&pool, 1, &web, "記事", "https://example.com/x", 10)
            .await
            .unwrap();
        let fake = SheafPaper {
            url: "javascript:alert(1)".into(),
            ..paper(&web, "記事")
        };
        update(&pool, &me, a, &add_papers(&[fake])).await.unwrap();
        assert_eq!(
            list(&pool, &me).await.unwrap()[0].papers[0].url,
            "https://example.com/x"
        );
        // 期限が過ぎた PDF は、題名も出さない
        sqlx::query(
            "INSERT INTO sheaf_papers (sheaf_id, user_id, item_key, title, added_at) VALUES (?, 1, ?, 'ひみつ', 0)",
        )
        .bind(a)
        .bind(&pdf)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(list(&pool, &me).await.unwrap()[0].papers.len(), 1);
        // ほかの人の Sheaf には入れられない
        let other = user(2, false);
        let req = add_papers(&[paper("1706.03762", "x")]);
        assert!(update(&pool, &other, a, &req).await.is_err());
    }

    #[tokio::test]
    async fn the_number_of_papers_is_capped() {
        let pool = pool().await;
        let me = user(1, false);
        let a = create(&pool, 1, &named("A")).await.unwrap();
        let many: Vec<SheafPaper> = (0..MAX_SHEAF_PAPERS + 1)
            .map(|i| paper(&format!("2301.{i:05}"), "t"))
            .collect();
        assert!(update(&pool, &me, a, &add_papers(&many)).await.is_err());
        for part in many[..MAX_SHEAF_PAPERS].chunks(MAX_SHEAF_PAPERS_AT_ONCE) {
            update(&pool, &me, a, &add_papers(part)).await.unwrap();
        }
        let last = &many[MAX_SHEAF_PAPERS..];
        assert!(update(&pool, &me, a, &add_papers(last)).await.is_err());
        assert_eq!(
            list(&pool, &me).await.unwrap()[0].papers.len(),
            MAX_SHEAF_PAPERS
        );
    }

    #[tokio::test]
    async fn sheaves_belong_to_their_owner() {
        let pool = pool().await;
        let (me, other) = (user(1, false), user(2, false));
        let a = create(&pool, 1, &named("A")).await.unwrap();
        assert!(list(&pool, &other).await.unwrap().is_empty());
        let rename = SheafUpdate {
            name: Some("x".into()),
            ..Default::default()
        };
        assert!(update(&pool, &other, a, &rename).await.is_err());
        assert!(update(&pool, &other, a, &add(&[tree(0)])).await.is_err());
        assert!(delete(&pool, 2, a).await.is_err());
        let mine = list(&pool, &me).await.unwrap();
        assert_eq!((mine[0].name.as_str(), mine[0].items.len()), ("A", 0));
    }

    #[tokio::test]
    async fn only_visible_things_are_linked_and_shown() {
        let pool = pool().await;
        let me = user(1, false);
        let a = create(&pool, 1, &named("A")).await.unwrap();
        let t = crate::trees::create_tree(&pool, 2, "ひみつ").await.unwrap();
        let c = chart(&pool, 2, "ひみつの図").await;
        for item in [tree(t), c, tree(999)] {
            assert!(update(&pool, &me, a, &add(&[item])).await.is_err());
        }
        let share = |on: bool| TreeUpdate {
            shared: Some(on),
            ..Default::default()
        };
        let owner = user(2, false);
        crate::trees::update_tree(&pool, &owner, t, &share(true))
            .await
            .unwrap();
        update(&pool, &me, a, &add(&[tree(t)])).await.unwrap();
        assert_eq!(titles(&list(&pool, &me).await.unwrap()[0]), ["ひみつ"]);
        // 共有が止まったら題名も出さず、戻せばまた出る
        crate::trees::update_tree(&pool, &owner, t, &share(false))
            .await
            .unwrap();
        assert!(list(&pool, &me).await.unwrap()[0].items.is_empty());
        crate::trees::update_tree(&pool, &owner, t, &share(true))
            .await
            .unwrap();
        assert_eq!(list(&pool, &me).await.unwrap()[0].items.len(), 1);
    }

    #[tokio::test]
    async fn deleting_a_tree_or_chart_removes_the_link() {
        let pool = pool().await;
        let me = user(1, false);
        let t = crate::trees::create_tree(&pool, 1, "T").await.unwrap();
        let c = chart(&pool, 1, "C").await;
        let a = create(&pool, 1, &named("A")).await.unwrap();
        update(&pool, &me, a, &add(&[tree(t), c])).await.unwrap();
        crate::trees::delete_tree(&pool, 1, t).await.unwrap();
        crate::lineage::delete_chart(&pool, 1, c.id).await.unwrap();
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_items")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn bad_requests_change_nothing_and_counts_are_capped() {
        let pool = pool().await;
        let me = user(1, false);
        assert!(create(&pool, 1, &named(" ")).await.is_err());
        let a = create(&pool, 1, &named("A")).await.unwrap();
        // 途中で断られたら、名前も変えない
        let req = SheafUpdate {
            name: Some("B".into()),
            add: vec![tree(999)],
            ..Default::default()
        };
        assert!(update(&pool, &me, a, &req).await.is_err());
        assert_eq!(list(&pool, &me).await.unwrap()[0].name, "A");
        let many = vec![tree(0); MAX_SHEAF_ITEMS + 1];
        assert!(update(&pool, &me, a, &add(&many)).await.is_err());
        for i in 1..MAX_SHEAVES {
            create(&pool, 1, &named(&format!("S{i}"))).await.unwrap();
        }
        assert!(create(&pool, 1, &named("多すぎ")).await.is_err());
        assert!(create(&pool, 2, &named("別の人")).await.is_ok());
    }
}

//! マイライブラリとタグ（#73）: `GET` / `PUT /api/my-library`、`DELETE /api/my-library?paper_id=`、
//! `POST /api/my-library/delete`、`PUT /api/tags`、`PUT /api/tags/note`。すべてログイン中の利用者の分だけを読み書きする。
//!
//! - 論文は版なしの ID で 1 件。後から登録したものを上に並べる。上限は MAX_MY_LIBRARY 件
//! - タグは論文（版なしの ID）か、共有された PDF（`pdf:<共有キー>`）に付ける。付け直すと置き換える
//! - タグの説明は、大文字・小文字を区別しない名前ごとに 1 つ。空にすると消す

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use paper_reader_shared::cleanup::MAX_DELETE_PAPERS;
use paper_reader_shared::mylib::{
    MAX_MY_LIBRARY, MAX_TAG_NOTE_CHARS, MAX_TAG_NOTES, MAX_TAGGED_ITEMS, MyLibraryDelete,
    MyLibraryItem, MyLibraryPut, MyLibraryQuery, MyLibraryResponse, TagInfo, TagNotePut, TagsPut,
    article_fallback_title, article_key, is_article_key, normalize_article_url, normalize_tag,
    normalize_tags,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::json_body;
use crate::error::{AppError, AppResult};
use crate::read_later::{clean_authors, clean_text, valid_openable_base_id};

const MAX_TITLE_CHARS: usize = 500;

// ───────────── ハンドラ ─────────────

/// いまのマイライブラリとタグ（書き換えたあとも、これを返す）。
async fn response(pool: &SqlitePool, user_id: i64) -> AppResult<Json<MyLibraryResponse>> {
    let items = list_items(pool, user_id).await?;
    let (tags, item_tags) = list_tags(pool, user_id).await?;
    let origins = crate::ai_import::origins_for(pool, user_id).await?;
    Ok(Json(MyLibraryResponse {
        items,
        tags,
        item_tags,
        origins,
        secrecy: crate::secrecy::list_for(pool, user_id).await?,
        noted: sqlx::query_scalar("SELECT item_key FROM paper_notes WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(pool)
            .await?,
    }))
}

/// `GET /api/my-library`
pub async fn get_list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<MyLibraryResponse>> {
    response(&state.db, user.id).await
}

/// `PUT /api/my-library` — 登録する（同じ論文なら一番上に移す）。
pub async fn put(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<MyLibraryPut>, JsonRejection>,
) -> AppResult<Json<MyLibraryResponse>> {
    let req = json_body(body)?;
    let added = if req.url.trim().is_empty() {
        let id = &crate::biblio::valid_node_id(&state.db, user.id, &req.paper_id).await?;
        let title = clean_text(&req.title, MAX_TITLE_CHARS);
        if title.is_empty() {
            return Err(AppError::BadRequest("論文の題名がありません".into()));
        }
        let authors = clean_authors(&req.authors);
        put_item(&state.db, user.id, id, &title, &authors, MAX_MY_LIBRARY).await?
    } else {
        // ネット記事（#79）: URL を確かめて覚えるだけ（取得はしない）
        let url = normalize_article_url(&req.url).map_err(AppError::BadRequest)?;
        let mut title = clean_text(&req.title, MAX_TITLE_CHARS);
        if title.is_empty() {
            title = clean_text(&article_fallback_title(&url), MAX_TITLE_CHARS);
        }
        put_article(
            &state.db,
            user.id,
            &article_key(&url),
            &title,
            &url,
            MAX_MY_LIBRARY,
        )
        .await?
    };
    if !added {
        return Err(AppError::BadRequest(format!(
            "マイライブラリがいっぱいです（上限 {MAX_MY_LIBRARY} 件）。要らないものを外してください"
        )));
    }
    response(&state.db, user.id).await
}

/// `DELETE /api/my-library?paper_id=` — 外す（付けたタグは残す。共有された論文と同じタグを使うため）。
pub async fn delete(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<MyLibraryQuery>, QueryRejection>,
) -> AppResult<Json<MyLibraryResponse>> {
    let Query(q) = query.map_err(|_| AppError::BadRequest("paper_id を指定してください".into()))?;
    let id = valid_item_id(&q.paper_id)?;
    delete_item(&state.db, user.id, id).await?;
    response(&state.db, user.id).await
}

/// `POST /api/my-library/delete` — 選んだものをまとめて外す（タグ・メモは残す）。
pub async fn post_delete(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<MyLibraryDelete>, JsonRejection>,
) -> AppResult<Json<MyLibraryResponse>> {
    let ids = check_delete_ids(&json_body(body)?.ids)?;
    delete_items(&state.db, user.id, &ids).await?;
    response(&state.db, user.id).await
}

/// 外すものの鍵（論文は版なしの ID、ネット記事は `web:…`）。
fn valid_item_id(key: &str) -> AppResult<&str> {
    let key = key.trim();
    if is_article_key(key) || crate::biblio::valid_node_form(key).is_ok_and(|k| k == key) {
        Ok(key)
    } else {
        valid_openable_base_id(key)
    }
}

/// まとめて外すものの鍵を確かめ、重なりを除く。
fn check_delete_ids(ids: &[String]) -> AppResult<Vec<String>> {
    if ids.is_empty() {
        return Err(AppError::BadRequest("論文を選んでください".into()));
    }
    if ids.len() > MAX_DELETE_PAPERS {
        return Err(AppError::BadRequest(format!(
            "一度に外せるのは {MAX_DELETE_PAPERS} 件までです"
        )));
    }
    let ids: BTreeSet<&str> = ids
        .iter()
        .map(|id| valid_item_id(id))
        .collect::<AppResult<_>>()?;
    Ok(ids.into_iter().map(str::to_string).collect())
}

/// `PUT /api/tags` — 論文（か共有された PDF）のタグを置き換える。
pub async fn put_tags(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<TagsPut>, JsonRejection>,
) -> AppResult<Json<MyLibraryResponse>> {
    let req = json_body(body)?;
    let key = valid_tag_key(&req.key).map_err(AppError::BadRequest)?;
    let tags = normalize_tags(&req.tags).map_err(AppError::BadRequest)?;
    if !set_tags(&state.db, user.id, &key, &tags, MAX_TAGGED_ITEMS).await? {
        return Err(AppError::BadRequest(format!(
            "タグを付けた論文が上限（{MAX_TAGGED_ITEMS} 件）に達しました。要らないタグを外してください"
        )));
    }
    response(&state.db, user.id).await
}

/// `PUT /api/tags/note` — タグの説明を置く（空なら消す）。
pub async fn put_note(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<TagNotePut>, JsonRejection>,
) -> AppResult<Json<MyLibraryResponse>> {
    let req = json_body(body)?;
    let tag = normalize_tag(&req.tag).map_err(AppError::BadRequest)?;
    if req.description.chars().count() > MAX_TAG_NOTE_CHARS {
        return Err(AppError::BadRequest(format!(
            "タグの説明は {MAX_TAG_NOTE_CHARS} 文字までです"
        )));
    }
    if req.description.chars().any(|c| c.is_control() && c != '\n') {
        return Err(AppError::BadRequest("説明に使えない文字があります".into()));
    }
    if !set_note(&state.db, user.id, &tag, &req.description, MAX_TAG_NOTES).await? {
        return Err(AppError::BadRequest(format!(
            "タグの説明が上限（{MAX_TAG_NOTES} 件）に達しました。要らない説明を消してください"
        )));
    }
    response(&state.db, user.id).await
}

// ───────────── DB ─────────────

/// 登録する（同じ論文なら題名・著者・時刻を新しくする）。上限に達していて新しく足せなければ false。
pub async fn put_item(
    pool: &SqlitePool,
    user_id: i64,
    paper_id: &str,
    title: &str,
    authors: &[String],
    max: usize,
) -> sqlx::Result<bool> {
    put_entry(pool, user_id, paper_id, title, authors, "", max).await
}

/// ネット記事（#79）を登録する（`key` は [`article_key`]、`url` は整えたもの）。上限は論文と合わせて数える。
pub async fn put_article(
    pool: &SqlitePool,
    user_id: i64,
    key: &str,
    title: &str,
    url: &str,
    max: usize,
) -> sqlx::Result<bool> {
    put_entry(pool, user_id, key, title, &[], url, max).await
}

async fn put_entry(
    pool: &SqlitePool,
    user_id: i64,
    paper_id: &str,
    title: &str,
    authors: &[String],
    url: &str,
    max: usize,
) -> sqlx::Result<bool> {
    // 数の確かめ・時刻の決め・書き込みを 1 つのトランザクションで（同時の登録で上限を超えないように）
    let mut tx = pool.begin().await?;
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM my_library WHERE user_id = ? AND paper_id = ?")
            .bind(user_id)
            .bind(paper_id)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM my_library WHERE user_id = ?")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
        if n as usize >= max {
            return Ok(false);
        }
    }
    let authors = serde_json::to_string(authors).unwrap_or_else(|_| "[]".into());
    // 登録し直したものも一番上に来るよう、これまでの時刻より必ず後にする（同じ秒に続けて登録しても順が決まる）
    let latest: Option<i64> =
        sqlx::query_scalar("SELECT MAX(added_at) FROM my_library WHERE user_id = ?")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
    let added_at = latest.map_or(now_secs(), |l| now_secs().max(l + 1));
    sqlx::query(
        "INSERT INTO my_library (user_id, paper_id, title, authors, added_at, url) VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id, paper_id) DO UPDATE SET title = excluded.title, authors = excluded.authors,
           added_at = excluded.added_at, url = excluded.url",
    )
    .bind(user_id)
    .bind(paper_id)
    .bind(title)
    .bind(authors)
    .bind(added_at)
    .bind(url)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn delete_item(pool: &SqlitePool, user_id: i64, paper_id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM my_library WHERE user_id = ? AND paper_id = ?")
        .bind(user_id)
        .bind(paper_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// まとめて外す（途中で失敗したら 1 件も外さない）。
pub async fn delete_items(pool: &SqlitePool, user_id: i64, ids: &[String]) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    for id in ids {
        sqlx::query("DELETE FROM my_library WHERE user_id = ? AND paper_id = ?")
            .bind(user_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// 後から登録したものが上。
pub async fn list_items(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<MyLibraryItem>> {
    let rows: Vec<(String, String, String, i64, String)> = sqlx::query_as(
        "SELECT paper_id, title, authors, added_at, url FROM my_library WHERE user_id = ?
         ORDER BY added_at DESC, rowid DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(paper_id, title, authors, added_at, url)| MyLibraryItem {
            paper_id,
            title,
            authors: serde_json::from_str(&authors).unwrap_or_default(),
            added_at,
            url,
        })
        .collect())
}

/// `key` のタグを `tags`（整えたもの）で置き換える。すでにあるタグと大文字・小文字だけ違うものは、前の書き方にそろえる。
/// タグを付けた論文が `max_items` に達していて、新しい論文に付けようとしたら false（付け直し・外すのはできる）。
pub async fn set_tags(
    pool: &SqlitePool,
    user_id: i64,
    key: &str,
    tags: &[String],
    max_items: usize,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    if !tags.is_empty() {
        let tagged: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM paper_tags WHERE user_id = ? AND item_key = ? LIMIT 1",
        )
        .bind(user_id)
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;
        if tagged.is_none() {
            let n: i64 = sqlx::query_scalar(
                "SELECT COUNT(DISTINCT item_key) FROM paper_tags WHERE user_id = ?",
            )
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
            if n as usize >= max_items {
                return Ok(false);
            }
        }
    }
    let known: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT tag FROM paper_tags WHERE user_id = ? AND item_key != ?",
    )
    .bind(user_id)
    .bind(key)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM paper_tags WHERE user_id = ? AND item_key = ?")
        .bind(user_id)
        .bind(key)
        .execute(&mut *tx)
        .await?;
    let now = now_secs();
    for (i, tag) in tags.iter().enumerate() {
        let lower = tag.to_lowercase();
        let tag = known
            .iter()
            .find(|k| k.to_lowercase() == lower)
            .unwrap_or(tag);
        sqlx::query(
            "INSERT OR IGNORE INTO paper_tags (user_id, item_key, tag, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(user_id)
        .bind(key)
        .bind(tag)
        // 付けた順を保つ
        .bind(now + i as i64)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// タグの説明を置く（空なら消す）。名前は大文字・小文字を区別しない（小文字にしたものを鍵にし、書いた形も残す）。
/// 説明が `max_notes` に達していて、新しいタグの説明を足そうとしたら false。
pub async fn set_note(
    pool: &SqlitePool,
    user_id: i64,
    tag: &str,
    description: &str,
    max_notes: usize,
) -> sqlx::Result<bool> {
    let key = tag.to_lowercase();
    let description = description.trim();
    if description.is_empty() {
        sqlx::query("DELETE FROM tag_notes WHERE user_id = ? AND tag = ?")
            .bind(user_id)
            .bind(&key)
            .execute(pool)
            .await?;
        return Ok(true);
    }
    let mut tx = pool.begin().await?;
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM tag_notes WHERE user_id = ? AND tag = ?")
            .bind(user_id)
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tag_notes WHERE user_id = ?")
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await?;
        if n as usize >= max_notes {
            return Ok(false);
        }
    }
    sqlx::query(
        "INSERT INTO tag_notes (user_id, tag, name, description, updated_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(user_id, tag) DO UPDATE SET description = excluded.description,
           updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(&key)
    .bind(tag)
    .bind(description)
    .bind(now_secs())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// 自分のタグ（付けた数の多い順。説明だけあるタグも出す）と、論文ごとのタグ。
pub async fn list_tags(
    pool: &SqlitePool,
    user_id: i64,
) -> sqlx::Result<(Vec<TagInfo>, Vec<(String, Vec<String>)>)> {
    use std::collections::HashMap;
    let rows: Vec<(String, String)> = sqlx::query_as(
        // 外したネット記事は開き直せないので、そのタグは出さない
        "SELECT item_key, tag FROM paper_tags t WHERE user_id = ?1
           AND (item_key NOT LIKE 'web:%' OR EXISTS
                (SELECT 1 FROM my_library m WHERE m.user_id = ?1 AND m.paper_id = t.item_key))
         ORDER BY item_key, created_at, tag",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    // 小文字の名前 → (書いた形, 説明)
    let notes: Vec<(String, String, String)> =
        sqlx::query_as("SELECT tag, name, description FROM tag_notes WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(pool)
            .await?;
    let notes: HashMap<String, (String, String)> = notes
        .into_iter()
        .map(|(key, name, description)| (key, (name, description)))
        .collect();
    let mut item_tags: Vec<(String, Vec<String>)> = Vec::new();
    // 小文字の名前 → (書いた形, 数)。出てきた順を保つ
    let mut counts: Vec<(String, u32)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (key, tag) in rows {
        match item_tags.last_mut() {
            Some((k, tags)) if *k == key => tags.push(tag.clone()),
            _ => item_tags.push((key, vec![tag.clone()])),
        }
        let lower = tag.to_lowercase();
        match index.get(&lower) {
            Some(&i) => counts[i].1 += 1,
            None => {
                index.insert(lower, counts.len());
                counts.push((tag, 1));
            }
        }
    }
    let mut tags: Vec<TagInfo> = counts
        .iter()
        .map(|(name, count)| TagInfo {
            name: name.clone(),
            description: notes
                .get(&name.to_lowercase())
                .map(|(_, d)| d.clone())
                .unwrap_or_default(),
            count: *count,
        })
        .collect();
    for (key, (name, description)) in &notes {
        if !index.contains_key(key) {
            tags.push(TagInfo {
                name: name.clone(),
                description: description.clone(),
                count: 0,
            });
        }
    }
    tags.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    Ok((tags, item_tags))
}

/// タグを付けるもののキーを確かめる（論文の版なしの ID か `pdf:<64 桁の 16 進>`）。
pub fn valid_tag_key(key: &str) -> Result<String, String> {
    let key = key.trim();
    if key.starts_with(paper_reader_shared::mylib::ARTICLE_KEY_PREFIX) {
        return if is_article_key(key) {
            Ok(key.to_ascii_lowercase())
        } else {
            Err("ネット記事の鍵が不正です".into())
        };
    }
    if let Some(share) = key.strip_prefix("pdf:") {
        let ok = share.len() == 64 && share.bytes().all(|b| b.is_ascii_hexdigit());
        return if ok {
            Ok(key.to_ascii_lowercase())
        } else {
            Err("PDF の共有キーが不正です".into())
        };
    }
    crate::read_later::valid_openable_base_id(key)
        .map(str::to_string)
        .map_err(|_| "論文 ID が不正です".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_db::empty as pool;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[tokio::test]
    async fn bulk_delete_removes_only_the_chosen_items_of_that_user_and_keeps_tags() {
        let pool = pool().await;
        let url = "https://example.com/news/1";
        let key = article_key(url);
        for uid in [1, 2] {
            for id in ["1111.00001", "1111.00002"] {
                assert!(put_item(&pool, uid, id, "P", &[], 10).await.unwrap());
            }
            assert!(put_article(&pool, uid, &key, "N", url, 10).await.unwrap());
        }
        assert!(
            set_tags(&pool, 1, "1111.00001", &s(&["VLA"]), 10)
                .await
                .unwrap()
        );
        delete_items(&pool, 1, &["1111.00001".to_string(), key])
            .await
            .unwrap();
        let left = list_items(&pool, 1).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].paper_id, "1111.00002");
        // ほかの人の分と、付けたタグは残る
        assert_eq!(list_items(&pool, 2).await.unwrap().len(), 3);
        let (_, item_tags) = list_tags(&pool, 1).await.unwrap();
        assert_eq!(item_tags[0].0, "1111.00001");
    }

    #[test]
    fn bulk_delete_ids_are_checked() {
        let key = article_key("https://example.com/a");
        let ids = check_delete_ids(&s(&[" 1111.00001 ", &key, "1111.00001"])).unwrap();
        assert_eq!(ids, ["1111.00001".to_string(), key]);
        assert!(check_delete_ids(&[]).is_err());
        assert!(check_delete_ids(&s(&["1111.00001", "web:nothex"])).is_err());
        let many = vec!["1111.00001".to_string(); MAX_DELETE_PAPERS + 1];
        assert!(check_delete_ids(&many).is_err());
    }

    #[tokio::test]
    async fn articles_are_stored_with_their_url_next_to_papers() {
        let pool = pool().await;
        let url = "https://example.com/news/1";
        let key = paper_reader_shared::mylib::article_key(url);
        assert!(
            put_item(&pool, 1, "1111.00001", "Paper", &[], 10)
                .await
                .unwrap()
        );
        assert!(put_article(&pool, 1, &key, "News", url, 10).await.unwrap());
        let items = list_items(&pool, 1).await.unwrap();
        assert_eq!(items[0].paper_id, key);
        assert_eq!(items[0].url, url);
        assert_eq!(items[1].url, "", "論文の URL は空");
        // ネット記事にもタグを付けられる
        assert_eq!(valid_tag_key(&key).unwrap(), key);
        assert!(valid_tag_key("web:nothex").is_err());
        // 外せる
        delete_item(&pool, 1, &key).await.unwrap();
        assert_eq!(list_items(&pool, 1).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn items_are_per_user_newest_first_and_limited() {
        let pool = pool().await;
        assert!(
            put_item(&pool, 1, "1111.00001", "A", &s(&["X"]), 2)
                .await
                .unwrap()
        );
        assert!(put_item(&pool, 1, "1111.00002", "B", &[], 2).await.unwrap());
        // 上限は新しく足すときだけ（登録済みの更新はできる）
        assert!(!put_item(&pool, 1, "1111.00003", "C", &[], 2).await.unwrap());
        assert!(
            put_item(&pool, 1, "1111.00001", "A2", &[], 2)
                .await
                .unwrap()
        );
        let items = list_items(&pool, 1).await.unwrap();
        let ids: Vec<_> = items.iter().map(|i| i.paper_id.as_str()).collect();
        assert_eq!(ids, ["1111.00001", "1111.00002"]);
        assert_eq!(items[0].title, "A2");
        // ほかの利用者からは見えない
        assert!(list_items(&pool, 2).await.unwrap().is_empty());
        delete_item(&pool, 1, "1111.00001").await.unwrap();
        assert_eq!(list_items(&pool, 1).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn tags_replace_count_and_stay_per_user() {
        let pool = pool().await;
        set_tags(&pool, 1, "1111.00001", &s(&["VLA", "RL"]), 100)
            .await
            .unwrap();
        set_tags(&pool, 1, "1111.00002", &s(&["VLA"]), 100)
            .await
            .unwrap();
        set_tags(&pool, 1, "pdf:abc", &s(&["survey"]), 100)
            .await
            .unwrap();
        set_tags(&pool, 2, "1111.00001", &s(&["other"]), 100)
            .await
            .unwrap();
        // 付け直すと置き換える
        set_tags(&pool, 1, "1111.00001", &s(&["VLA"]), 100)
            .await
            .unwrap();
        set_note(&pool, 1, "vla", "視覚・言語・行動のモデル", 100)
            .await
            .unwrap();
        // 説明だけのタグも出す
        set_note(&pool, 1, "メモ", "あとで整理", 100).await.unwrap();
        let (tags, items) = list_tags(&pool, 1).await.unwrap();
        let names: Vec<_> = tags.iter().map(|t| (t.name.as_str(), t.count)).collect();
        assert_eq!(names, [("VLA", 2), ("survey", 1), ("メモ", 0)]);
        assert_eq!(tags[0].description, "視覚・言語・行動のモデル");
        let mut items = items;
        items.sort();
        assert_eq!(
            items,
            vec![
                ("1111.00001".to_string(), s(&["VLA"])),
                ("1111.00002".to_string(), s(&["VLA"])),
                ("pdf:abc".to_string(), s(&["survey"])),
            ]
        );
        // 空にするとタグを外し、説明を空にすると消す
        set_tags(&pool, 1, "pdf:abc", &[], 100).await.unwrap();
        set_note(&pool, 1, "メモ", "  ", 100).await.unwrap();
        let (tags, _) = list_tags(&pool, 1).await.unwrap();
        assert_eq!(tags.len(), 1);
        let (other, _) = list_tags(&pool, 2).await.unwrap();
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].name, "other");
    }

    #[tokio::test]
    async fn tagged_items_and_notes_are_capped() {
        let pool = pool().await;
        assert!(
            set_tags(&pool, 1, "1111.00001", &s(&["a"]), 2)
                .await
                .unwrap()
        );
        assert!(
            set_tags(&pool, 1, "1111.00002", &s(&["a"]), 2)
                .await
                .unwrap()
        );
        // 3 つ目の論文にはもう付けられない（付けてある論文の付け直し・外すのはできる）
        assert!(
            !set_tags(&pool, 1, "1111.00003", &s(&["a"]), 2)
                .await
                .unwrap()
        );
        assert!(
            set_tags(&pool, 1, "1111.00001", &s(&["b"]), 2)
                .await
                .unwrap()
        );
        assert!(set_tags(&pool, 1, "1111.00003", &[], 2).await.unwrap());
        assert!(set_note(&pool, 1, "a", "x", 1).await.unwrap());
        assert!(!set_note(&pool, 1, "b", "y", 1).await.unwrap());
        // 説明の書き直しと、大文字・小文字だけ違う名前（同じタグ）はできる
        assert!(set_note(&pool, 1, "A", "z", 1).await.unwrap());
        let (tags, _) = list_tags(&pool, 1).await.unwrap();
        let a = tags
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case("a"))
            .unwrap();
        assert_eq!(a.description, "z");
    }

    #[tokio::test]
    async fn notes_match_tags_case_insensitively_beyond_ascii() {
        let pool = pool().await;
        set_tags(&pool, 1, "1111.00001", &s(&["École"]), 10)
            .await
            .unwrap();
        set_note(&pool, 1, "école", "学校", 10).await.unwrap();
        set_note(&pool, 1, "ÉCOLE", "学校（直した）", 10)
            .await
            .unwrap();
        let (tags, _) = list_tags(&pool, 1).await.unwrap();
        assert_eq!(tags.len(), 1, "{tags:?}");
        assert_eq!(tags[0].name, "École");
        assert_eq!(tags[0].description, "学校（直した）");
    }

    #[test]
    fn tag_keys_are_validated() {
        assert_eq!(valid_tag_key("2509.19480v2").unwrap(), "2509.19480");
        let key = format!("pdf:{}", "a".repeat(64));
        assert_eq!(valid_tag_key(&key).unwrap(), key);
        assert!(valid_tag_key("pdf:xyz").is_err());
        assert!(valid_tag_key("https://evil.example/").is_err());
        assert!(valid_tag_key("").is_err());
    }

    #[tokio::test]
    async fn a_removed_article_takes_its_tags_out_of_the_list_but_papers_keep_theirs() {
        let pool = pool().await;
        let url = "https://example.com/news/2";
        let key = article_key(url);
        assert!(put_article(&pool, 1, &key, "N", url, 10).await.unwrap());
        assert!(
            put_item(&pool, 1, "1111.00001", "P", &[], 10)
                .await
                .unwrap()
        );
        assert!(set_tags(&pool, 1, &key, &s(&["記事"]), 10).await.unwrap());
        assert!(
            set_tags(&pool, 1, "1111.00001", &s(&["論文"]), 10)
                .await
                .unwrap()
        );
        delete_items(&pool, 1, &[key.clone(), "1111.00001".to_string()])
            .await
            .unwrap();
        let (tags, items) = list_tags(&pool, 1).await.unwrap();
        // 記事は開き直せないので、タグは一覧に出さない。論文は後から開けるので残す
        assert_eq!(tags.len(), 1, "{tags:?}");
        assert_eq!(items.len(), 1, "{items:?}");
    }
}

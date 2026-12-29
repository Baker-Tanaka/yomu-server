//! SQLite の接続とキャッシュ操作。

use crate::clock::now_secs;
use std::collections::HashMap;
use std::str::FromStr;

use anyhow::{Context, Result};
use paper_reader_shared::cleanup::RECENT_DAYS;
use paper_reader_shared::dashboard::day_of;
use paper_reader_shared::{
    Bookmark, HistoryRecord, Mode, PaperCacheStats, PaperResponse, ReadLaterItem, RecentPaper,
};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

pub async fn connect(database_url: &str) -> Result<SqlitePool> {
    let options = SqliteConnectOptions::from_str(database_url)
        .with_context(|| format!("DATABASE_URL を解釈できません: {database_url}"))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal);
    if let Some(parent) = options.get_filename().parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("{} を作成できません", parent.display()))?;
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .context("SQLite に接続できません")?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("マイグレーションに失敗しました")?;
    Ok(pool)
}

pub async fn get_paper(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<PaperResponse>> {
    let row: Option<(String, String, String, String)> =
        sqlx::query_as("SELECT id, title, html, source_url FROM paper_cache WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(id, title, html, source_url)| PaperResponse {
        id,
        title,
        html,
        source_url,
        bookmark: None,
        pdf: None,
    }))
}

pub async fn put_paper(pool: &SqlitePool, paper: &PaperResponse) -> sqlx::Result<()> {
    let now = now_secs();
    sqlx::query(
        "INSERT INTO paper_cache (id, title, html, source_url, fetched_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET title = excluded.title, html = excluded.html,
           source_url = excluded.source_url, fetched_at = excluded.fetched_at",
    )
    .bind(&paper.id)
    .bind(&paper.title)
    .bind(&paper.html)
    .bind(&paper.source_url)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// キャッシュした解説（Markdown と、英文なら検出した文法タグの JSON）。
pub async fn get_explanation(
    pool: &SqlitePool,
    key: &str,
) -> sqlx::Result<Option<(String, Option<String>)>> {
    sqlx::query_as("SELECT markdown, tags FROM explain_cache WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
}

pub struct NewExplanation<'a> {
    pub key: &'a str,
    pub model: &'a str,
    pub mode: Mode,
    pub text: &'a str,
    pub markdown: &'a str,
    pub prompt_version: u32,
    /// 検出した文法タグの JSON（英文のみ）
    pub tags: Option<&'a str>,
}

pub async fn put_explanation(pool: &SqlitePool, e: &NewExplanation<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO explain_cache (key, model, mode, text, markdown, prompt_version, created_at, tags)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET markdown = excluded.markdown, created_at = excluded.created_at,
           tags = excluded.tags",
    )
    .bind(e.key)
    .bind(e.model)
    .bind(e.mode.as_str())
    .bind(e.text)
    .bind(e.markdown)
    .bind(e.prompt_version as i64)
    .bind(now_secs())
    .bind(e.tags)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn explanation_exists(pool: &SqlitePool, key: &str) -> sqlx::Result<bool> {
    let row: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM explain_cache WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(row.is_some())
}

/// 履歴を追加する。同じ論文・mode・text があれば文脈と時刻を更新して先頭に上げる。
/// 文法タグは空でなければ置き換え、空なら既存の値を残す。
pub async fn put_history(pool: &SqlitePool, uid: i64, r: &HistoryRecord) -> sqlx::Result<()> {
    let tags = serde_json::to_string(&r.tags).unwrap_or_else(|_| "[]".into());
    sqlx::query(
        "INSERT INTO history (user_id, paper_id, paper_title, mode, text, context, updated_at, tags)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id, paper_id, mode, text) DO UPDATE SET paper_title = excluded.paper_title,
           context = excluded.context, updated_at = excluded.updated_at,
           tags = CASE WHEN excluded.tags = '[]' THEN history.tags ELSE excluded.tags END",
    )
    .bind(uid)
    .bind(&r.paper_id)
    .bind(&r.paper_title)
    .bind(r.mode.as_str())
    .bind(&r.text)
    .bind(&r.context)
    .bind(now_secs())
    .bind(tags)
    .execute(pool)
    .await?;
    Ok(())
}

/// 履歴の行（has_explanation は呼び出し側で埋める）。最後は文法タグの JSON。
pub type HistoryRow = (i64, String, String, String, String, String, i64, String);

pub async fn list_history(
    pool: &SqlitePool,
    uid: i64,
    paper: Option<&str>,
    limit: i64,
) -> sqlx::Result<Vec<HistoryRow>> {
    sqlx::query_as(
        "SELECT id, paper_id, paper_title, mode, text, context, updated_at, tags FROM history
         WHERE user_id = ?3 AND (?1 IS NULL OR paper_id = ?1)
         ORDER BY updated_at DESC, id DESC LIMIT ?2",
    )
    .bind(paper)
    .bind(limit)
    .bind(uid)
    .fetch_all(pool)
    .await
}

/// 履歴を 1 件削除する（自分の履歴だけ）。消えたら true。
pub async fn delete_history(pool: &SqlitePool, uid: i64, id: i64) -> sqlx::Result<bool> {
    let r = sqlx::query("DELETE FROM history WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(uid)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}

/// 文法タグごとの出現回数（そのタグを含む自分の履歴の英文の数）。
pub async fn tag_counts(pool: &SqlitePool, uid: i64) -> sqlx::Result<Vec<(String, i64)>> {
    sqlx::query_as(
        "SELECT j.value, COUNT(*) FROM history, json_each(history.tags) AS j
         WHERE history.user_id = ? AND json_valid(history.tags) GROUP BY j.value",
    )
    .bind(uid)
    .fetch_all(pool)
    .await
}

/// 論文を開いたことを記録する（見た論文の一覧）。
pub async fn record_visit(pool: &SqlitePool, uid: i64, paper: &PaperResponse) -> sqlx::Result<()> {
    let visit = Visit {
        paper_id: &paper.id,
        title: &paper.title,
        source_url: &paper.source_url,
    };
    record_visit_at(pool, uid, &visit, now_secs()).await
}

/// `record_visit` の中身（時刻を渡す）。合計の回数と、日ごとの回数を足す。
pub async fn record_visit_at(
    pool: &SqlitePool,
    uid: i64,
    visit: &Visit<'_>,
    now: i64,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO paper_visits (user_id, paper_id, title, source_url, first_opened_at, last_opened_at, open_count)
         VALUES (?, ?, ?, ?, ?, ?, 1)
         ON CONFLICT(user_id, paper_id) DO UPDATE SET title = excluded.title, source_url = excluded.source_url,
           last_opened_at = excluded.last_opened_at, open_count = paper_visits.open_count + 1",
    )
    .bind(uid)
    .bind(visit.paper_id)
    .bind(visit.title)
    .bind(visit.source_url)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    count_visit_day(&mut tx, uid, visit.paper_id, now).await?;
    tx.commit().await
}

/// その日に開いた回数を 1 つ足す（#118）。数えるのに使わない古い日は消す。
pub async fn count_visit_day(
    conn: &mut sqlx::SqliteConnection,
    uid: i64,
    paper_id: &str,
    now: i64,
) -> sqlx::Result<()> {
    let today = day_of(now);
    sqlx::query(
        "INSERT INTO paper_visit_days (user_id, paper_id, day, opens) VALUES (?, ?, ?, 1)
         ON CONFLICT(user_id, paper_id, day) DO UPDATE SET opens = opens + 1",
    )
    .bind(uid)
    .bind(paper_id)
    .bind(today)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM paper_visit_days WHERE user_id = ? AND day <= ?")
        .bind(uid)
        .bind(today - RECENT_DAYS[RECENT_DAYS.len() - 1])
        .execute(&mut *conn)
        .await?;
    Ok(())
}

type VisitRow = (String, String, String, i64, i64, i64, i64, bool);

/// 見た論文（最後に開いた順）。履歴の単語・英文の数と、本文がキャッシュにあるかも付ける。
pub async fn list_visits(
    pool: &SqlitePool,
    uid: i64,
    limit: i64,
) -> sqlx::Result<Vec<RecentPaper>> {
    list_visits_at(pool, uid, limit, now_secs()).await
}

/// 直近 7・30・90 日に開いた回数（論文 ID → 回数）。今日を含めて数える。
async fn recent_opens(
    pool: &SqlitePool,
    uid: i64,
    now: i64,
) -> sqlx::Result<HashMap<String, [i64; 3]>> {
    let today = day_of(now);
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT paper_id, day, opens FROM paper_visit_days WHERE user_id = ? AND day > ?",
    )
    .bind(uid)
    .bind(today - RECENT_DAYS[RECENT_DAYS.len() - 1])
    .fetch_all(pool)
    .await?;
    let mut out: HashMap<String, [i64; 3]> = HashMap::new();
    for (id, day, opens) in rows {
        let counts = out.entry(id).or_default();
        for (count, days) in counts.iter_mut().zip(RECENT_DAYS) {
            if day > today - days {
                *count += opens;
            }
        }
    }
    Ok(out)
}

/// `list_visits` の中身（時刻を渡す）。
pub async fn list_visits_at(
    pool: &SqlitePool,
    uid: i64,
    limit: i64,
    now: i64,
) -> sqlx::Result<Vec<RecentPaper>> {
    let recent = recent_opens(pool, uid, now).await?;
    let rows: Vec<VisitRow> = sqlx::query_as(
        "SELECT v.paper_id, v.title, v.source_url, v.last_opened_at, v.open_count,
           (SELECT COUNT(*) FROM history h
             WHERE h.user_id = v.user_id AND h.paper_id = v.paper_id AND h.mode = 'word'),
           (SELECT COUNT(*) FROM history h
             WHERE h.user_id = v.user_id AND h.paper_id = v.paper_id AND h.mode = 'sentence'),
           EXISTS (SELECT 1 FROM paper_cache c WHERE c.id = v.paper_id)
         FROM paper_visits v WHERE v.user_id = ? ORDER BY v.last_opened_at DESC LIMIT ?",
    )
    .bind(uid)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                title,
                source_url,
                last_opened_at,
                open_count,
                word_count,
                sentence_count,
                cached,
            )| {
                RecentPaper {
                    recent_opens: recent.get(&id).copied().unwrap_or_default(),
                    id,
                    title,
                    source_url,
                    last_opened_at,
                    open_count,
                    word_count,
                    sentence_count,
                    cached,
                    bookmarked: false,
                }
            },
        )
        .collect())
}

/// 開いた論文。
pub struct Visit<'a> {
    pub paper_id: &'a str,
    pub title: &'a str,
    pub source_url: &'a str,
}

/// 見た論文から外す（版違い `<id>v1` なども含めて）。`purge` なら本文と図のキャッシュも消す
/// （単語・英文の履歴は残す。キャッシュは全員で共有なので、ほかの利用者も次は取得し直す）。消えたら true。
pub async fn delete_visit(
    pool: &SqlitePool,
    uid: i64,
    id: &str,
    purge: bool,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let (removed, purged) = delete_visit_in(&mut tx, uid, id, purge).await?;
    tx.commit().await?;
    Ok(removed || purged)
}

/// まとめて見た論文から外す（#118。1 つでも失敗したら何も外さない）。外した論文の数を返す。
pub async fn delete_visits(
    pool: &SqlitePool,
    uid: i64,
    ids: &[String],
    purge: bool,
) -> sqlx::Result<i64> {
    let mut tx = pool.begin().await?;
    let mut deleted = 0;
    for id in ids {
        let (removed, _) = delete_visit_in(&mut tx, uid, id, purge).await?;
        deleted += i64::from(removed);
    }
    tx.commit().await?;
    Ok(deleted)
}

/// 1 件分。（一覧から外れたか, キャッシュが消えたか）を返す。
async fn delete_visit_in(
    conn: &mut sqlx::SqliteConnection,
    uid: i64,
    id: &str,
    purge: bool,
) -> sqlx::Result<(bool, bool)> {
    let base = crate::arxiv::base_id(id);
    // LIKE の特殊文字（% _）は論文 ID に含まれない（呼び出し側で検証済み）
    let versions = format!("{base}v%");
    let mut removed = 0;
    for (i, sql) in [
        "DELETE FROM paper_visits WHERE user_id = ? AND (paper_id = ? OR paper_id LIKE ?)",
        "DELETE FROM paper_visit_days WHERE user_id = ? AND (paper_id = ? OR paper_id LIKE ?)",
    ]
    .into_iter()
    .enumerate()
    {
        let n = sqlx::query(sql)
            .bind(uid)
            .bind(base)
            .bind(&versions)
            .execute(&mut *conn)
            .await?
            .rows_affected();
        if i == 0 {
            removed = n;
        }
    }
    let mut purged = 0;
    // 本文と図は全員で使うので、見ていた人だけが、ほかに見ている人のいないときに消せる
    let others: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM paper_visits WHERE paper_id = ? OR paper_id LIKE ?)",
    )
    .bind(base)
    .bind(&versions)
    .fetch_one(&mut *conn)
    .await?;
    if purge && removed > 0 && !others {
        purged = sqlx::query("DELETE FROM paper_cache WHERE id = ? OR id LIKE ?")
            .bind(base)
            .bind(&versions)
            .execute(&mut *conn)
            .await?
            .rows_affected();
        sqlx::query("DELETE FROM paper_assets WHERE paper_id = ?")
            .bind(base)
            .execute(&mut *conn)
            .await?;
    }
    // 一覧から外した論文の付箋も消す（読み終えた・もう読まない論文とみなす）
    sqlx::query("DELETE FROM paper_bookmarks WHERE user_id = ? AND paper_id = ?")
        .bind(uid)
        .bind(base)
        .execute(&mut *conn)
        .await?;
    Ok((removed > 0, purged > 0))
}

/// 論文の付箋（`base` は版なしの ID）。
pub async fn get_bookmark(
    pool: &SqlitePool,
    uid: i64,
    base: &str,
) -> sqlx::Result<Option<Bookmark>> {
    let row: Option<(i64, i64, String, i64)> = sqlx::query_as(
        "SELECT block, char_offset, snippet, updated_at FROM paper_bookmarks
         WHERE user_id = ? AND paper_id = ?",
    )
    .bind(uid)
    .bind(base)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(block, offset, snippet, updated_at)| Bookmark {
        block: u32::try_from(block).unwrap_or(0),
        offset: u32::try_from(offset).unwrap_or(0),
        snippet,
        updated_at,
    }))
}

/// 付箋を貼る（1 論文に 1 枚。貼り直したら置き換える）。
pub async fn put_bookmark(
    pool: &SqlitePool,
    uid: i64,
    base: &str,
    block: u32,
    offset: u32,
    snippet: &str,
) -> sqlx::Result<Bookmark> {
    let now = now_secs();
    sqlx::query(
        "INSERT INTO paper_bookmarks (user_id, paper_id, block, char_offset, snippet, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id, paper_id) DO UPDATE SET block = excluded.block,
           char_offset = excluded.char_offset, snippet = excluded.snippet,
           updated_at = excluded.updated_at",
    )
    .bind(uid)
    .bind(base)
    .bind(i64::from(block))
    .bind(i64::from(offset))
    .bind(snippet)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(Bookmark {
        block,
        offset,
        snippet: snippet.to_string(),
        updated_at: now,
    })
}

pub async fn delete_bookmark(pool: &SqlitePool, uid: i64, base: &str) -> sqlx::Result<bool> {
    let n = sqlx::query("DELETE FROM paper_bookmarks WHERE user_id = ? AND paper_id = ?")
        .bind(uid)
        .bind(base)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(n > 0)
}

/// 後で読む論文（後から積んだ順）。
pub async fn list_read_later(pool: &SqlitePool, uid: i64) -> sqlx::Result<Vec<ReadLaterItem>> {
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT paper_id, title, authors, added_at FROM read_later WHERE user_id = ?
         ORDER BY seq DESC",
    )
    .bind(uid)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, authors, added_at)| ReadLaterItem {
            id,
            title,
            authors: serde_json::from_str(&authors).unwrap_or_default(),
            added_at,
        })
        .collect())
}

/// 後で読む論文を一番上に積む（すでにあれば積み直す）。
/// 新しい論文で、すでに `max` 件あれば積まずに false。
pub async fn put_read_later(
    pool: &SqlitePool,
    uid: i64,
    base: &str,
    title: &str,
    authors: &[String],
    max: i64,
) -> sqlx::Result<bool> {
    let authors = serde_json::to_string(authors).unwrap_or_else(|_| "[]".into());
    // 件数の確認と追加を 1 つの文で行い、同時の要求でも上限を超えないようにする
    let n = sqlx::query(
        "INSERT INTO read_later (user_id, paper_id, title, authors, added_at, seq)
         SELECT ?6, ?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(seq), 0) + 1 FROM read_later WHERE user_id = ?6)
         WHERE EXISTS (SELECT 1 FROM read_later WHERE user_id = ?6 AND paper_id = ?1)
            OR (SELECT COUNT(*) FROM read_later WHERE user_id = ?6) < ?5
         ON CONFLICT(user_id, paper_id) DO UPDATE SET title = excluded.title, authors = excluded.authors,
           added_at = excluded.added_at, seq = excluded.seq",
    )
    .bind(base)
    .bind(title)
    .bind(authors)
    .bind(now_secs())
    .bind(max)
    .bind(uid)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n > 0)
}

pub async fn delete_read_later(pool: &SqlitePool, uid: i64, base: &str) -> sqlx::Result<bool> {
    let n = sqlx::query("DELETE FROM read_later WHERE user_id = ? AND paper_id = ?")
        .bind(uid)
        .bind(base)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(n > 0)
}

/// 付箋を貼っている論文（版なしの ID）。
pub async fn bookmarked_papers(pool: &SqlitePool, uid: i64) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT paper_id FROM paper_bookmarks WHERE user_id = ?")
        .bind(uid)
        .fetch_all(pool)
        .await
}

pub async fn cache_stats(pool: &SqlitePool) -> sqlx::Result<PaperCacheStats> {
    let (papers, html_bytes): (i64, i64) =
        sqlx::query_as("SELECT COUNT(*), COALESCE(SUM(LENGTH(html)), 0) FROM paper_cache")
            .fetch_one(pool)
            .await?;
    let (assets, asset_bytes): (i64, i64) =
        sqlx::query_as("SELECT COUNT(*), COALESCE(SUM(LENGTH(data)), 0) FROM paper_assets")
            .fetch_one(pool)
            .await?;
    Ok(PaperCacheStats {
        papers,
        html_bytes,
        assets,
        asset_bytes,
    })
}

/// キャッシュした図（Content-Type と中身）。
pub async fn get_asset(pool: &SqlitePool, url: &str) -> sqlx::Result<Option<(String, Vec<u8>)>> {
    sqlx::query_as("SELECT content_type, data FROM paper_assets WHERE url = ?")
        .bind(url)
        .fetch_optional(pool)
        .await
}

pub async fn put_asset(
    pool: &SqlitePool,
    url: &str,
    paper_id: &str,
    content_type: &str,
    data: &[u8],
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO paper_assets (url, paper_id, content_type, data, fetched_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(url) DO UPDATE SET content_type = excluded.content_type, data = excluded.data,
           fetched_at = excluded.fetched_at",
    )
    .bind(url)
    .bind(paper_id)
    .bind(content_type)
    .bind(data)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(())
}
